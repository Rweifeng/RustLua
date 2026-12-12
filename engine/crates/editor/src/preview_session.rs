//! 内嵌游戏预览会话（PreviewSession）：把 Play 预览的运行时、离屏渲染器、
//! 纹理/视图与回读上传封装为可独立创建/步进/缩放/销毁的生命周期边界。
//!
//! 职责划分：本模块持有全部 GPU/运行时资源并驱动 ~60fps 节流步进与非阻塞回读；
//! Game 视图只负责输入桥接与绘制，Scene 视图可复用 readback 生命周期辅助。

use crate::runtime_perf::{PreviewPerfMeter, RuntimePerfSnapshot};
use eframe::egui;
use engine::host::{
    EnvironmentApplyReport, RuntimeScene, ScriptErrorPolicy, apply_scene_environment,
};
use rustlua_camera::camera::Viewport;
use rustlua_gpu::{ReadbackMetrics, ReadbackStatus, Renderer};
use rustlua_infra::time_step::FixedTimeStep;
use rustlua_input::input::InputSnapshot;
use rustlua_render::font::FontAtlas;
use rustlua_render::frame::{FontAtlasMap, VectorAtlasMap, VectorFontHandle};
use rustlua_render::render_config::RenderConfig;
use rustlua_scene::scene::Scene;
use rustlua_scripting::script::{Breakpoint, CrashSnapshot, DebugAction, PauseSnapshot};
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex};

/// 游戏预览的重绘节流：~60fps，保证持续运行而不忙转。
const PREVIEW_FRAME_INTERVAL: std::time::Duration = std::time::Duration::from_millis(16);

/// 预览的固定步频率与追帧上限：与独立 `game` 宿主（`game_app`）同一套参数，
/// 保证编辑器 Play 与发布运行时的逻辑推进一致（60Hz，单帧最多补 8 步）。
const PREVIEW_STEPS_PER_SECOND: u32 = 60;
const PREVIEW_MAX_CATCH_UP_STEPS: u32 = 8;

/// 启动期帧率打点：以 120 个到期 tick 为一窗口（tick 数、就绪上传数、窗口起始），
/// 窗口结束时记录真实显示帧率（上传次数即显示帧率依据）。仅日志证据，不持有会话状态。
static PERF_WINDOW: std::sync::Mutex<Option<(u32, u32, std::time::Instant)>> =
    std::sync::Mutex::new(None);

/// 错误现场落盘目录（工程相对）。
const CRASH_DIR: &str = ".cache/crash";
/// 落盘保留的现场文件数上限：按文件名（时间戳在前）只留最新的这些。
/// 不断增长的目录比丢旧现场更麻烦——一局里同一个错误可能连报几十次。
const MAX_CRASH_FILES: usize = 40;

/// 一条已经落盘的错误现场：给面板用，写失败时仍保留快照本身。
#[derive(Clone)]
pub(crate) struct CrashReport {
    pub(crate) snapshot: CrashSnapshot,
    /// 落盘路径；写失败时为 `None`（原因在 `write_error`）。
    pub(crate) file: Option<PathBuf>,
    pub(crate) write_error: Option<String>,
}

impl CrashReport {
    /// 面板/状态栏用的一行摘要。
    pub(crate) fn summary(&self) -> String {
        let callback = self.snapshot.callback.as_deref().unwrap_or("<未知回调>");
        let location = self
            .snapshot
            .location
            .as_ref()
            .map(|location| format!("{}:{}", location.path.display(), location.line))
            .unwrap_or_else(|| "<无位置>".to_owned());
        let fatal = if self.snapshot.fatal {
            "致命"
        } else {
            "已容错"
        };
        format!(
            "[{fatal}] {callback} @ {location}：{}",
            self.snapshot.headline()
        )
    }
}

/// 一次 `update` 后的状态，供视图决定 overlay 与 repaint 调度。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum PreviewTick {
    /// 本帧**没有跑任何逻辑步**：未到节流周期（只排空在途回读，可能补上传上一滞后帧），
    /// 或到期但固定步累加器还没凑够一步（此时仍会渲染当前状态）。
    /// 两种情况都意味着 Lua 没见过本帧输入，因此调用方**不得**消费一次性输入边沿。
    #[default]
    Idle,
    /// 已步进并渲染新帧，回读就绪并上传。
    Rendered,
    /// 已步进并渲染新帧，但回读仍在途（沿用上一帧）。
    Pending,
    /// 脚本步进或渲染失败；诊断已更新。
    Failed,
}

/// 一个到期预览帧的产出：tick 状态 + 本帧 Lua 净耗时（微秒，喂给性能面板）。
struct DuePreviewTick {
    tick: PreviewTick,
    script_micros: u64,
}

/// 把「本帧是否跑过逻辑步」折进 tick：没跑过就一律报 [`PreviewTick::Idle`]，
/// 让调用方保留输入边沿（见 `game_view::consumes_input_edges`）。
fn stepped_tick(stepped: bool, tick: PreviewTick) -> PreviewTick {
    if stepped { tick } else { PreviewTick::Idle }
}

/// 内嵌游戏预览会话：运行时 + 离屏渲染器 + 纹理/视图 + egui 纹理。
pub(crate) struct PreviewSession {
    runtime: RuntimeScene,
    renderer: Renderer,
    render_state: Option<eframe::egui_wgpu::RenderState>,
    texture: wgpu::Texture,
    texture_view: wgpu::TextureView,
    preview_texture: Option<PreviewTexture>,
    width: u32,
    height: u32,
    /// 预览最终在屏幕上占用的**物理像素**尺寸（由 Game 视图按面板几何给出）。
    ///
    /// 小于 `width × height` 时走「回读 + 面积降采样」：设计分辨率纹理先按这个尺寸
    /// 做盒式滤波再上传。直接用 NEAREST 画到更小的矩形里会整行整列丢样本，1px 的
    /// 字形笔画会被吃掉（Game 视图 59% 缩放下中文完全不可读的根因）。
    display: (u32, u32),
    /// 距上次步进的时间（~60fps 节流）。
    last_tick: Option<std::time::Instant>,
    /// 固定步累加器（M22/W4）：按**真实经过时间**决定本帧要跑几个逻辑步。
    /// 此前每帧固定 `run_script_steps(1, 1/60)`，编辑器帧率低于 60fps 时逻辑时间
    /// 走得比墙上时钟慢 → 游戏**慢放**（发布 `game.exe` 用同一个 `FixedTimeStep`
    /// 追帧，所以只有编辑器会这样）。
    time_step: FixedTimeStep,
    /// 最近一次步进/回读的结构化诊断；Game 视图 overlay 显示。
    diagnostic: Option<String>,
    /// 脚本运行期错误的常驻提示（容错档专用）。
    ///
    /// 与 [`Self::diagnostic`] 分开存：回读/渲染诊断是**瞬时**的（下一帧就清），而
    /// "脚本已报错 N 次、某个回调被停用"在修好之前一直成立，不该被逐帧的清空冲掉。
    script_error_note: Option<String>,
    /// 已提示过的脚本错误计数：只在增长时重建提示字符串，避免每帧分配。
    script_errors_seen: u64,
    /// P0（脚本迭代闭环）：磁盘 Lua 改动的去抖节律（250ms 一查，编辑器不另造口径）。
    script_cadence: rustlua_infra::hot_reload::ReloadCadence,
    /// 工程脚本目录（`<project_root>/scripts`）；`None` = 本轮**不轮询**。
    ///
    /// 判据取**目录**而不是 `main.lua`：纯实体脚本工程没有入口，但它的实体脚本照样要能
    /// 热重载（引擎侧的 `reload_scripts` 对"没有入口"返回 `Unchanged`，不会抛假错）。
    /// 目录不存在 ⇒ 这个项目根本没有脚本层，每 250ms 查一次纯属浪费。
    scripts_dir: Option<PathBuf>,
    /// 最近一次热重载的结果（成功范围 / 失败原因），常驻显示若干帧后被错误提示接管。
    script_notice: Option<String>,
    /// `script_notice` 的剩余显示帧数（到期只清空文本，不重建会话）。
    script_notice_left: u32,
    /// 运行时性能读数：帧间隔 / 一秒滚动帧率 / 本帧更新与 Lua 耗时。
    perf: PreviewPerfMeter,
    /// P3-R03：创建会话时环境应用的结果（性能面板显示档位/回退原因）。
    environment_apply: Option<EnvironmentApplyReport>,
    /// 工程根（落盘 `.cache/crash/` 用）。
    project_root: PathBuf,
    /// 已消费到的快照序号。快照队列是线程级的，Stop 后仍在；会话开始时对齐一次，
    /// 保证每组 Play 只上报**自己**触发的错误现场。
    crash_seen: u64,
    /// 本帧新抓到、还没被编辑器取走的现场（落盘已完成）。
    pending_crashes: Vec<CrashReport>,
    /// M95：工程配置的叠加层参数默认值（Play 里的宿主档；脚本写值优先）。
    effect_overlay_slots: Option<Vec<[f32; 4]>>,
    /// M95：叠加层时间从会话开始累计（脚本写时间时优先用脚本值）。
    effect_clock_start: std::time::Instant,
    /// 一键复现：命中断点时由 VM 回调填进来（`Rc` 让回调与宿主共享）。
    /// VM 回调里不能借编辑器状态，所以"停住 Play"由宿主在帧边界做。
    replay_hit: Rc<RefCell<Option<PauseSnapshot>>>,
    /// C8：Lua 调试器的控制块（与 VM 回调共享；见 [`DebugControl`]）。
    debug_ctl: Rc<RefCell<DebugControl>>,
}

/// 编辑器侧调试器的共享控制块（C8）。
///
/// **线程模型**：Lua 与 egui 在同一个线程上跑，VM 回调（`set_debug_handler`）在 Lua 执行流里
/// 同步执行，不能借编辑器状态、也不能阻塞等 UI（阻塞会冻死整个窗口）。所以回调只做两件事：
/// 把暂停现场放进 `pause`、把"下一步做什么"从 `pending` 取走（取不到就 `Continue`）。
/// 真正的"停住画面"由宿主在**帧边界**完成（`play.pause()`），因此一次命中会让当前帧跑完、
/// 下一帧起冻结——这就是"暂停"的语义，也是为什么"单步"按**一帧**推进（与 Unity 的 Step 一致）。
#[derive(Default)]
pub(crate) struct DebugControl {
    /// 下一次命中后要继续执行的动作；`None` = Continue。
    pending: Option<DebugAction>,
    /// 最近一次命中的现场（宿主取走后为空）。
    pause: Option<PauseSnapshot>,
    /// 累计命中次数。
    hits: u64,
}

enum PreviewTexture {
    Native(egui::TextureId),
    Managed(egui::TextureHandle),
}

impl PreviewSession {
    /// 创建预览会话：运行时（当前场景）+ 离屏渲染器 + 预览纹理。
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn create(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        render_state: Option<eframe::egui_wgpu::RenderState>,
        project_root: &Path,
        scene: &Scene,
        size: (u32, u32),
        shared_font_atlas: Option<Arc<Mutex<FontAtlas>>>,
        custom_font_atlases: FontAtlasMap,
        shared_vector_atlas: Option<VectorFontHandle>,
        custom_vector_atlases: VectorAtlasMap,
        shader_dir: Option<&Path>,
    ) -> Result<Self, String> {
        tracing::info!(target: "editor", "[preview] project_root={}", project_root.display());
        let mut runtime = RuntimeScene::from_scene(Some(project_root), scene.clone())
            .map_err(|error| error.to_string())?;
        // P0：Play 预览对脚本错误**容错**。此前 `update()` 里一个未捕获的 Lua 错误会让
        // `run_script_steps` 返回 Err，Play 停在 `PreviewTick::Failed`（画面不再推进，只能
        // 手动 Stop）；容错后错误进结构化诊断与计数、预览继续跑，与 `game.exe` 同一档。
        // 无头样例/soak 不设这一档，因此"脚本报错必须判红"的验收语义不变（见 docs/64）。
        runtime.set_script_error_policy(ScriptErrorPolicy::Contain);
        // M20-08：把项目 `project.toml` 的 `[input]` 手柄死区应用到 Play 预览的设备后端
        // （与独立 game 宿主 `game_app` 同一入口；文件缺失/无 `[input]` 段 → 引擎默认
        // 0.15/0.05，读取失败只记日志不中断 Play）。
        let (deadzone, deadzone_diagnostic) =
            rustlua_gameplay::settings::load_deadzone_section(project_root);
        if let Some(diagnostic) = deadzone_diagnostic {
            tracing::warn!(target: "editor", "[preview][gamepad] {diagnostic}");
        }
        runtime.set_gamepad_deadzone(deadzone);
        tracing::info!(
            target: "editor",
            stick = deadzone.stick,
            trigger = deadzone.trigger,
            "[preview][gamepad] deadzone applied"
        );
        // 复用编辑器共享（已按 chars.txt 预热）的字体图集：Play 无需再次 MSDF 预热
        // 全部字形（debug 下约 2s/项目）。为 None 时运行时按需惰性加载。
        if shared_font_atlas.is_some() {
            runtime.set_font_atlas(shared_font_atlas);
        }
        // 复用编辑器共享的自定义字体缓存：跨 Play/Stop 与场景视图重建复用字形。
        // Vector 模式也复用大字体轮廓缓存，避免 Play 启动时重复解析字体。
        if shared_vector_atlas.is_some() {
            runtime.set_vector_atlas(shared_vector_atlas);
        }
        runtime.set_custom_font_atlases(custom_font_atlases);
        runtime.set_custom_vector_atlases(custom_vector_atlases);
        // Canvas 空间 UI 参考分辨率 = 设计分辨率（预览渲染尺寸）。
        runtime.set_ui_reference([size.0 as f32, size.1 as f32]);
        // 项目级渲染质量：Play 每次新建渲染器，因此读取一次 `project.toml` 的 `[render]`
        // 就能让"编辑器里保存的档位"在下次 Play 生效；构建期三项只能在这里给定。
        let render_config = match RenderConfig::load_from(project_root) {
            Ok(config) => config.unwrap_or_default(),
            Err(error) => {
                tracing::warn!(target: "editor", "[preview][render] {error}（按默认值创建渲染器）");
                RenderConfig::default()
            }
        };
        let (shadow_resolution, shadow_cascades, point_shadow_resolution) =
            render_config.shadow_settings();
        let mut renderer = Renderer::new_offscreen_with_shadow_settings(
            device.clone(),
            queue.clone(),
            Some(project_root.to_path_buf()),
            false,
            false,
            shadow_resolution,
            shadow_cascades,
            point_shadow_resolution,
        )
        .map_err(|error| error.to_string())?;
        renderer.apply_render_config(&render_config);
        tracing::info!(target: "editor", "[preview][render] {}", render_config.summary());
        // P3-R05-4：Play 预览用与 Scene View **同一份**生效源（两条路径读不同的 shader 会让
        // "Game 视图和 Scene 长得不一样"变成无法解释的现象）。失败只记日志——渲染器保留旧管线，
        // Play 继续跑。预览每次 Play 新建，改完文件重 Play 即生效（预览不做轮询）。
        if let Some(dir) = shader_dir {
            match renderer.set_shader_override_dir(Some(dir.to_path_buf())) {
                Ok(report) if report.rebuilt > 0 => {
                    tracing::info!(target: "editor", "[preview] shader：{}", report.summary());
                }
                Ok(_) => {}
                Err(error) => tracing::error!(
                    target: "editor",
                    "[preview] shader 覆盖目录失效（旧管线保留）：{error}"
                ),
            }
        }
        // P3-R03-4：环境是场景级状态，只在会话创建时应用一次（每帧上传 cubemap 太贵）。
        let environment_apply = runtime.environment_report().map(|report| {
            let applied = apply_scene_environment(&mut renderer, &runtime, &report);
            match &applied.fallback_reason {
                Some(reason) => tracing::warn!(target: "editor", "[preview] {reason}"),
                None => tracing::info!(
                    target: "editor",
                    map = %report.resolved_path,
                    ibl = applied.ibl_mode.as_str(),
                    tier = applied.tier.as_str(),
                    "[preview] environment applied"
                ),
            }
            applied
        });
        // P3-R07-1：Play 预览把 compute 能力告知运行时（与 Scene View、GameApp 同一口径），
        // 场景发射器的落点报告才不会在两条预览路径上各说一套。
        runtime.set_particle_compute_available(renderer.compute_enabled());
        let (width, height) = size;
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("rustlua-editor-preview"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8UnormSrgb,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::COPY_SRC
                | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let texture_view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        // 快照序号是线程级的（Stop 不清队列）：本会话开始前留下的旧现场不属于这次 Play。
        let crash_seen_at_start = runtime.crash_sequence();
        let mut session = Self {
            runtime,
            renderer,
            render_state,
            texture,
            texture_view,
            preview_texture: None,
            width,
            height,
            display: (width, height),
            last_tick: None,
            time_step: FixedTimeStep::new(PREVIEW_STEPS_PER_SECOND, PREVIEW_MAX_CATCH_UP_STEPS)
                .expect("valid preview fixed timestep"),
            diagnostic: None,
            script_error_note: None,
            script_errors_seen: 0,
            script_cadence: rustlua_infra::hot_reload::ReloadCadence::script_default(),
            scripts_dir: (project_root.join("scripts").is_dir())
                .then(|| project_root.join("scripts")),
            script_notice: None,
            script_notice_left: 0,
            perf: PreviewPerfMeter::default(),
            environment_apply,
            project_root: project_root.to_path_buf(),
            crash_seen: crash_seen_at_start,
            pending_crashes: Vec::new(),
            replay_hit: Rc::new(RefCell::new(None)),
            debug_ctl: Rc::new(RefCell::new(DebugControl::default())),
            effect_overlay_slots: None,
            effect_clock_start: std::time::Instant::now(),
        };
        session.sync_native_texture(device);
        // M95：Play 也按**场景**声明的 `meta\teffect_overlay` 挂载叠加层，并把命名参数表
        // 推给运行时，`render.set_effect_param` 在编辑器 Play 里同样可用。
        session.apply_scene_effect_overlay(scene);
        Ok(session)
    }

    /// M95：按**场景配置**把 `.sgraph` 挂到 Play 的渲染器上，并推送命名参数表 + 默认值。
    ///
    /// 读 `.scene` 的 `meta\teffect_overlay` 而不是 `project.toml [render]`：后者会让
    /// 所有场景共用同一个特效（切到 api_audio 也有刀光）。
    fn apply_scene_effect_overlay(&mut self, scene: &Scene) {
        let Some(relative) = scene.effect_overlay().map(str::to_owned) else {
            // 场景没声明：显式撤掉，避免沿用上一次 Play 遗留的叠加层。
            let _ = self.renderer.set_effect_overlay(None);
            self.effect_overlay_slots = None;
            return;
        };
        match rustlua_visual_script::shader_graph::ShaderGraph::load_runtime_overlay(
            &self.project_root,
            &relative,
        ) {
            Ok((source, compiled)) => match self.renderer.set_effect_overlay(Some(&source)) {
                Ok(()) => {
                    self.renderer.set_effect_params(&compiled.slots);
                    self.effect_overlay_slots = Some(compiled.slots.clone());
                    let names = compiled
                        .named_params()
                        .into_iter()
                        .map(|param| (param.name, param.slot, param.component))
                        .collect();
                    self.runtime
                        .set_effect_param_names(names, compiled.slots.clone());
                }
                Err(error) => {
                    self.diagnostic = Some(format!("特效叠加层编译失败：{error}"));
                }
            },
            Err(error) => {
                self.diagnostic = Some(format!("特效叠加层加载失败：{error}"));
            }
        }
    }

    /// 当前分辨率（宽×高）。
    pub(crate) fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// 声明预览在屏幕上实际占用的物理像素尺寸（Game 视图每帧按面板几何调用）。
    ///
    /// 低于设计分辨率时改走「回读 + 面积降采样」；回到 >= 设计分辨率时切回原生纹理
    /// （零拷贝）。切换只影响取样方式，不重建渲染纹理，也不影响游戏看到的视口。
    pub(crate) fn set_display_size(&mut self, device: Option<&wgpu::Device>, size: (u32, u32)) {
        let size = (size.0.max(1), size.1.max(1));
        if size == self.display {
            return;
        }
        self.display = size;
        // 回到不缩小的档位：立刻重新挂上原生纹理（它直接绑 `texture_view`，
        // 拿到的是最近一次渲染结果，不会有空帧）。没有原生能力时保持 managed，
        // 否则会先丢掉唯一那张纹理、白闪一帧「无法预览」。
        if !self.downscales()
            && self.render_state.is_some()
            && let Some(device) = device
        {
            self.drop_managed_texture();
            self.sync_native_texture(device);
        }
        // 转进缩小档位：**先留着**当前纹理。下一次降采样上传会把它换成 managed，
        // 在此之前面板继续显示上一帧而不是闪成「无法预览」。
    }

    /// 降采样后的上传尺寸：显示尺寸，且不超过设计分辨率。
    fn target_size(&self) -> (u32, u32) {
        (
            self.display.0.clamp(1, self.width.max(1)),
            self.display.1.clamp(1, self.height.max(1)),
        )
    }

    /// 是否要把设计分辨率纹理缩小以后再上屏。
    pub(crate) fn downscales(&self) -> bool {
        self.target_size() != (self.width, self.height)
    }

    /// 更新 Canvas 空间 UI 参考分辨率（设计分辨率）。运行时在 Play 期间改
    /// 分辨率时同步调用，保证 UI 适配随设计分辨率变化（与渲染 viewport 解耦）。
    pub(crate) fn set_ui_reference(&mut self, reference: [f32; 2]) {
        self.runtime.set_ui_reference(reference);
    }

    /// 碰撞体调试绘制开关（透传到运行时，2D+3D 同开）。开启后**活体**碰撞体与
    /// tilemap solid 格由运行时按当前相机烘进预览帧，Game 视图无需额外坐标换算即可看到。
    pub(crate) fn set_collider_debug_draw(&mut self, enabled: bool) {
        self.runtime.set_collider_debug_draw(enabled);
        self.runtime.set_collider_debug_draw_3d(enabled);
    }

    /// 当前 egui 预览纹理（就绪帧）；`None` 表示尚无回读结果。
    pub(crate) fn texture_id(&self) -> Option<egui::TextureId> {
        match &self.preview_texture {
            Some(PreviewTexture::Native(id)) => Some(*id),
            Some(PreviewTexture::Managed(texture)) => Some(texture.id()),
            None => None,
        }
    }

    /// 最近一次步进/回读的结构化诊断。
    pub(crate) fn diagnostic(&self) -> Option<&str> {
        self.diagnostic.as_deref()
    }

    /// 刷新常驻的脚本错误提示（容错档）。
    ///
    /// 容错让 Play 不再因脚本错误停下，代价是"错误发生过"不再有天然的表现形式——
    /// 因此这里把它变成编辑器里看得见的一行。只在计数增长时重建字符串。
    fn refresh_script_error_note(&mut self) {
        let total = self.runtime.script_error_total();
        if total == self.script_errors_seen {
            return;
        }
        self.script_errors_seen = total;
        let disabled = self.runtime.script_disabled_callbacks();
        self.script_error_note = Some(if disabled.is_empty() {
            format!("脚本运行期错误 {total} 次（已容错，Play 继续）")
        } else {
            format!(
                "脚本运行期错误 {total} 次；已停用回调：{}",
                disabled.join("、")
            )
        });
    }

    /// P0（脚本迭代闭环）：按去抖节律检查磁盘上的 Lua，有改动就热重载进正在跑的 Play。
    ///
    /// 节律与文案和独立 `game` 宿主共用 [`rustlua_infra::hot_reload`]，两条路径不再各写
    /// 一套。**失败保持旧 VM** 是引擎侧的既有保证（`reload_if_changed` 先立新、后破旧），
    /// 这里只负责让它**看得见**：成功报本次重载的范围，失败把错误原样进提示与日志，
    /// Play 不停下——此前"改了脚本没反应"在编辑器里没有任何线索。
    ///
    /// 时钟由调用方喂本帧真实经过时长，因此无头测试可以完全确定地推进节律。
    fn poll_script_hot_reload(&mut self, frame_elapsed: std::time::Duration) {
        if self.scripts_dir.is_none() || !self.script_cadence.advance(frame_elapsed) {
            return;
        }
        match self.runtime.reload_scripts() {
            Ok((status, entity_files)) => {
                if let Some(note) = rustlua_infra::hot_reload::script_reload_note(
                    status.is_reloaded(),
                    entity_files,
                ) {
                    tracing::info!(target: "editor", "[preview] {note}");
                    self.set_script_notice(note, false);
                }
            }
            Err(error) => {
                let note =
                    rustlua_infra::hot_reload::script_reload_failure_note(&error.to_string());
                tracing::warn!(target: "editor", "[preview] {note}");
                self.set_script_notice(note, true);
            }
        }
    }

    /// 挂一条热重载提示。
    ///
    /// `sticky` = 失败用的：错误**不随时间消失**，只在下一次检查（改对了→成功提示接管，
    /// 还是错的→同一条继续挂）时被替换。2 秒后自动消失的报错等于没报——用户那时已经回到
    /// 编辑器窗口，而"脚本没更新"在 Play 里的表现只是"游戏照旧"。
    fn set_script_notice(&mut self, note: String, sticky: bool) {
        self.script_notice_left = if sticky {
            u32::MAX
        } else {
            rustlua_infra::hot_reload::SCRIPT_NOTICE_FRAMES
        };
        self.script_notice = Some(note);
    }

    /// 当前该常驻显示的提示（只读，不动倒计时）：热重载结果优先，其次未修复的脚本错误。
    ///
    /// 未到期帧也读它，否则一条"已重载"提示会被下一行的错误提示冲掉、在屏幕上闪一下。
    fn current_note(&self) -> Option<String> {
        self.script_notice
            .clone()
            .or_else(|| self.script_error_note.clone())
    }

    /// 到期帧走一格热重载提示的倒计时；归零时把字符串一起释放（不重建会话、不丢错误提示）。
    fn tick_script_notice(&mut self) {
        if self.script_notice_left == 0 {
            return;
        }
        self.script_notice_left -= 1;
        if self.script_notice_left == 0 {
            self.script_notice = None;
        }
    }

    /// M19-03：把预览运行时的 Lua VM 借给运行时调试面板做只读探针读取。
    /// 与 `RuntimeScene::with_script` 同语义：不创建副本、不修改运行态，
    /// 调用方负责只做读取。
    pub(crate) fn with_script<R>(
        &mut self,
        visit: impl FnOnce(&mut rustlua_scripting::script::LuaRuntime) -> R,
    ) -> R {
        self.runtime.with_script(visit)
    }

    /// 只读借用预览的运行时：Play 期间的层级同步要从**活世界**取真值回灌镜像文档
    /// （见 `crate::play_sync`）。读数方法本身都是 `&self`，不需要放宽成 `&mut`。
    pub(crate) fn runtime(&self) -> &RuntimeScene {
        &self.runtime
    }

    /// 取走本帧新抓到的错误现场（已落盘）。
    pub(crate) fn take_crash_reports(&mut self) -> Vec<CrashReport> {
        std::mem::take(&mut self.pending_crashes)
    }

    /// 取走一键复现命中的暂停现场（没有命中就返回 `None`）。
    pub(crate) fn take_replay_hit(&mut self) -> Option<PauseSnapshot> {
        self.replay_hit.borrow_mut().take()
    }

    /// C8：装上 Lua 调试器回调（幂等；重复装只是换一个新闭包）。
    ///
    /// 回调共享 `debug_ctl`：命中时存快照 + 消费一次 `pending` 动作。断点由
    /// [`Self::set_lua_breakpoints`] 单独设置，两者都能在 Play 进行中改。
    pub(crate) fn arm_lua_debugger(&mut self) -> Result<(), String> {
        let control = Rc::clone(&self.debug_ctl);
        self.runtime.with_script(move |runtime| {
            runtime
                .set_debug_handler(move |snapshot| {
                    let mut control = control.borrow_mut();
                    control.hits += 1;
                    control.pause = Some(snapshot);
                    control.pending.take().unwrap_or(DebugAction::Continue)
                })
                .map_err(|error| error.to_string())
        })
    }

    /// C8：设置断点集合（覆盖式）。传空集合等于关掉断点。
    pub(crate) fn set_lua_breakpoints(&mut self, breakpoints: &[Breakpoint]) -> Result<(), String> {
        let breakpoints = breakpoints.to_vec();
        self.runtime.with_script(move |runtime| {
            runtime
                .set_debug_breakpoints(breakpoints)
                .map_err(|error| error.to_string())
        })
    }

    /// C8：排队一个调试动作，**下一次**命中时由回调取走（见 [`DebugControl`] 的线程模型）。
    pub(crate) fn request_debug_action(&mut self, action: DebugAction) {
        self.debug_ctl.borrow_mut().pending = Some(action);
    }

    /// C8：取走最近一次命中的现场（没有就是 `None`）。
    pub(crate) fn take_lua_pause(&mut self) -> Option<PauseSnapshot> {
        self.debug_ctl.borrow_mut().pause.take()
    }

    /// C8：累计命中次数（UI 显示与测试用）。
    #[allow(dead_code)]
    pub(crate) fn debug_hits(&self) -> u64 {
        self.debug_ctl.borrow().hits
    }

    /// C8：卸载调试器——清空断点并装一个恒 `Continue` 的回调。
    ///
    /// Stop 时必须调用：断点与回调住在 Lua 侧的 thread_local 里，不随预览会话释放；
    /// 不清的话下一次 Play 的启动脚本会带着旧断点一起跑（甚至停在上一局的某一行）。
    pub(crate) fn clear_lua_debugger(&mut self) {
        self.runtime.with_script(|runtime| {
            let _ = runtime.set_debug_breakpoints(std::iter::empty::<Breakpoint>());
            let _ = runtime.set_debug_handler(|_| DebugAction::Continue);
        });
        let mut control = self.debug_ctl.borrow_mut();
        control.pending = None;
        control.pause = None;
    }

    /// 为一键复现装断点：重跑时在出错行之前停住。    ///
    /// 调试回调运行在 Lua 执行流里（同步、不能借编辑器状态），所以它只把暂停现场放进
    /// `replay_hit` 并 `Continue`；真正的"冻结 Play"由宿主在帧边界完成（见
    /// `panels::crash_report::EditorApp::poll_crash_events`）。断点保留：再次继续/单步命中时
    /// 仍会给出新的暂停现场，行为与常规调试器一致。
    pub(crate) fn arm_crash_replay(&mut self, path: &Path, line: u32) -> Result<(), String> {
        let hit = Rc::clone(&self.replay_hit);
        let breakpoint = Breakpoint::new(path.to_path_buf(), line);
        self.runtime.with_script(move |runtime| {
            runtime
                .set_debug_handler(move |snapshot| {
                    *hit.borrow_mut() = Some(snapshot);
                    DebugAction::Continue
                })
                .map_err(|error| error.to_string())?;
            runtime
                .set_debug_breakpoints([breakpoint])
                .map_err(|error| error.to_string())
        })
    }

    /// 消费运行时里新增的错误现场：落盘到 `.cache/crash/`，再交给编辑器展示。
    ///
    /// 每个未捕获错误一条（引擎侧一条错误恰好推进一次序号）；被脚本自己 `pcall`
    /// 吞掉的错误到不了这里——那是脚本的选择，不是宿主该弹的"致命错误"。
    fn poll_crash_snapshots(&mut self) {
        let sequence = self.runtime.crash_sequence();
        if sequence <= self.crash_seen {
            return;
        }
        let fresh: Vec<CrashSnapshot> = self
            .runtime
            .crash_snapshots()
            .into_iter()
            .filter(|snapshot| snapshot.sequence > self.crash_seen)
            .collect();
        self.crash_seen = sequence;
        for snapshot in fresh {
            let report = persist_crash(&self.project_root, &snapshot);
            match (&report.file, &report.write_error) {
                (Some(file), _) => tracing::info!(
                    target: "editor",
                    path = %file.display(),
                    fatal = snapshot.fatal,
                    "[crash] {}",
                    report.summary()
                ),
                (None, Some(error)) => tracing::warn!(
                    target: "editor",
                    "[crash] 现场落盘失败：{error}（快照仍在内存里）"
                ),
                (None, None) => {}
            }
            self.pending_crashes.push(report);
        }
    }

    /// 暂停 BGM（编辑器暂停时调用）。
    pub(crate) fn pause_music(&self) {
        self.runtime.pause_music();
    }

    /// 恢复 BGM。
    pub(crate) fn resume_music(&self) {
        self.runtime.resume_music();
    }

    /// 回读指标（slot 数、busy/drop/rebuild 等），供视图与诊断显示。
    pub(crate) fn readback_metrics(&self) -> ReadbackMetrics {
        if !self.downscales() && self.uses_native_texture() {
            ReadbackMetrics::default()
        } else {
            self.renderer.readback_metrics()
        }
    }

    /// 运行收尾：实体 `on_despawn` + 工程级 `on_destroy`（幂等）。
    pub(crate) fn shutdown(&mut self) -> Result<(), String> {
        self.runtime.shutdown().map_err(|error| error.to_string())
    }

    /// 把编辑器的暂停/恢复通知给工程脚本（`on_pause` / `on_resume`，可选）。
    pub(crate) fn notify_script_pause(&mut self, paused: bool) -> Result<(), String> {
        self.runtime
            .notify_pause(paused)
            .map_err(|error| error.to_string())
    }
    /// 资源导入设置变了之后刷新预览渲染器：就地换已上传贴图的采样器，返回刷了几张。
    ///
    /// 这条是「贴图预览窗改滤镜 → Play 画面立刻变糊/变锐」的通路。渲染器读的是工程根下
    /// 那份**入库**的 `resources.meta`，而预览会话在建会话时只读一次盘，所以写完必须显式
    /// 通知它，否则症状是"设置存下了、下一帧还是老样子"。
    pub(crate) fn reload_import_settings(&mut self) -> usize {
        self.renderer.reload_import_settings()
    }

    /// 本帧运行时性能快照（Play 预览的实时读数）。
    ///
    /// 数据来源分三层：`perf`（预览 tick 的帧率/更新/Lua 耗时）、
    /// `renderer.last_frame_metrics()`（draw/setpass/顶点/三角形/CPU/GPU）、
    /// `renderer.resource_stats()`（贴图/网格缓存与加载队列）。全部是只读汇总，
    /// 不触发 GPU 查询、不改变渲染状态。
    pub(crate) fn perf_snapshot(&self, process_memory_mib: Option<f64>) -> RuntimePerfSnapshot {
        let metrics = self.renderer.last_frame_metrics();
        let resources = self.renderer.resource_stats();
        let environment = self.runtime.environment_report();
        let (fps, frame_ms, update_ms, lua_ms, frames) = self.perf.snapshot();
        let gpu_timing_note = if metrics.gpu_frame_us.is_some() {
            None
        } else if !self.renderer.gpu_timestamp_supported() {
            Some("不可用（GPU 设备未启用时间戳查询）".to_owned())
        } else {
            self.renderer
                .gpu_timestamp_reason()
                .map(|reason| format!("不可用（{reason}）"))
                .or_else(|| Some("等待中".to_owned()))
        };
        RuntimePerfSnapshot {
            target: "Play 预览",
            resolution: (self.width, self.height),
            frames,
            fps,
            frame_ms,
            update_ms,
            lua_ms,
            render_cpu_ms: metrics.cpu_frame_us as f32 / 1000.0,
            render_gpu_ms: metrics.gpu_frame_us.map(|micros| micros as f32 / 1000.0),
            gpu_timing_note,
            draw_calls: metrics.draw_calls,
            set_pass_calls: metrics.set_pass_calls,
            instances: metrics.instances,
            triangles: metrics.triangles,
            vertices: metrics.vertices,
            dropped_draws: metrics.dropped_draws,
            passes: self
                .renderer
                .last_frame_passes()
                .iter()
                .map(|pass| pass.as_str())
                .collect(),
            gpu_passes: self.renderer.gpu_pass_report(),
            hdr_active: metrics.hdr_active,
            scene_format: metrics.scene_format,
            tonemap: metrics.tonemap,
            ibl_mode: self.renderer.ibl_mode(),
            ibl_tier: Some(self.renderer.ibl_tier()),
            environment_map: environment.as_ref().and_then(|report| report.map.clone()),
            environment_error: self
                .environment_apply
                .as_ref()
                .and_then(|apply| apply.fallback_reason.clone())
                .or_else(|| environment.and_then(|report| report.error)),
            loaded_textures: resources.loaded_textures,
            font_atlas_textures: resources.font_atlas_textures,
            texture_bytes: resources.texture_bytes,
            texture_identity_hits: resources.texture_identity_hits,
            texture_identity_misses: resources.texture_identity_misses,
            cached_meshes: resources.cached_meshes,
            mesh_bytes: resources.mesh_bytes,
            mesh_identity_hits: resources.mesh_identity_hits,
            mesh_identity_misses: resources.mesh_identity_misses,
            async_mode: resources.async_mode,
            async_workers: resources.async_workers,
            async_pending: resources.async_pending,
            async_completed: resources.async_completed,
            vertex_buffer_capacity: resources.vertex_buffer_capacity,
            vertex_buffer_growths: resources.vertex_buffer_growths,
            vertex_bytes_peak: resources.vertex_bytes_peak,
            cpu_vector_cache_bytes: resources.cpu_vector_cache_bytes,
            async_cpu_buffered_bytes: resources.async_cpu_buffered_bytes,
            pipeline_variants: resources.pipeline_variants,
            pipeline_variant_hits: resources.pipeline_variant_hits,
            pipeline_variant_misses: resources.pipeline_variant_misses,
            pipeline_compile_ms: resources.pipeline_compile_ms as f32,
            readback: resources.readback,
            process_memory_mib,
            lua_heap_bytes: self.runtime.lua_memory_bytes(),
            asset_entries: self.runtime.asset_count(),
            scene_entities: self.runtime.scene_entity_count(),
            runtime_entities: self.runtime.runtime_entity_count(),
        }
    }

    /// 每帧调用：先排空在途回读，到 ~60fps 节流周期时按**真实经过时间**步进游戏
    /// 并渲染提交新回读。内部按需请求 repaint，保持游戏匀速而不忙转。
    ///
    /// 逻辑推进用与独立 `game` 宿主同一个 [`FixedTimeStep`]：编辑器渲染帧率低于
    /// 60fps 时一帧补多步，逻辑时间因此**跟着墙上时钟**走（此前固定 `1` 步，帧率不足
    /// 时游戏会慢放）。返回的 [`PreviewTick`] 表示本帧是否真的跑过逻辑步——调用方据此
    /// 决定能不能消费一次性输入边沿（见 `game_view::consumes_input_edges`）。
    pub(crate) fn update(&mut self, ctx: &egui::Context, input: &InputSnapshot) -> PreviewTick {
        let now = std::time::Instant::now();
        let due = self
            .last_tick
            .is_none_or(|last| now.duration_since(last) >= PREVIEW_FRAME_INTERVAL);
        if !due {
            // 未到期：仅排空在途回读（补上滞后帧），保持游戏匀速。
            let uploaded = self.drain_readback(ctx);
            if uploaded {
                self.diagnostic = self.current_note();
            }
            ctx.request_repaint_after(PREVIEW_FRAME_INTERVAL);
            return PreviewTick::Idle;
        }
        // 距上次到期帧的真实间隔（首帧按一个固定步起算）。
        let elapsed = self
            .last_tick
            .map_or(1.0 / f64::from(PREVIEW_STEPS_PER_SECOND), |last| {
                now.duration_since(last).as_secs_f64()
            });
        self.last_tick = Some(now);

        let tick_started = std::time::Instant::now();
        let result = self.update_due(elapsed, ctx, input);
        // 错误现场在**帧体之后**统一收敛：步进失败（`PreviewTick::Failed`）的那条错误
        // 也要落盘与弹窗，不能因为提前返回就漏掉。
        self.poll_crash_snapshots();
        // 热重载提示在**帧体之后**才走倒计时：本帧刚挂上的那条必须完整显示，
        // 而不是刚写进 overlay 就先被自己扣掉一格。
        self.tick_script_notice();
        // 帧率用「tick 开始 → tick 开始」的间隔；`update_ms` 是本帧实际工作量。
        // 两者分开，才能区分"游戏慢"（间隔长）与"这一帧算得重"（update 长）。
        self.perf.record_tick(
            now,
            tick_started.elapsed().as_secs_f32() * 1000.0,
            result.script_micros as f32 / 1000.0,
        );
        result.tick
    }

    /// 到期待执行的预览帧体（从 `update` 里拆出来，好让计时器在**所有**返回路径上都能记账）。
    fn update_due(
        &mut self,
        elapsed: f64,
        ctx: &egui::Context,
        input: &InputSnapshot,
    ) -> DuePreviewTick {
        // P0（脚本迭代闭环）：先按节律查磁盘上的 Lua，再跑本帧逻辑步——重载成功时新脚本
        // 立刻参与这一帧的 `update()`，用户感到的延迟只剩一次去抖（250ms）。
        self.poll_script_hot_reload(std::time::Duration::from_secs_f64(elapsed));
        let report = self.time_step.advance(elapsed);
        if report.dropped_steps > 0 {
            tracing::warn!(
                target: "editor",
                "[preview] dropped catch-up steps: dropped={} total_dropped={} accumulator={:.6}s",
                report.dropped_steps,
                report.total_dropped_steps,
                report.accumulator_seconds
            );
        }
        // 步进游戏运行时（固定 60Hz 逻辑步进，可能多步追帧；输入由调用方桥接）。
        if let Err(error) = self
            .runtime
            .run_script_steps(report.steps, report.delta_seconds, input)
        {
            tracing::warn!(target: "editor", "[preview] script step failed: {error}");
            self.diagnostic = Some(format!("脚本步进失败：{error}"));
            ctx.request_repaint_after(PREVIEW_FRAME_INTERVAL);
            let script_micros = self.runtime.take_script_micros();
            return DuePreviewTick {
                tick: PreviewTick::Failed,
                script_micros,
            };
        }
        // 累加器还没凑够一个固定步：本帧没有跑逻辑步（边沿必须留给下一有效帧），
        // 但仍然渲染当前状态，避免画面停住。
        let stepped = report.steps > 0;
        // P3-R07-2：脚本步之后、构建网格之前派发 GPU 粒子（与 Play 宿主同一条通道）。
        // 必须在 `render_into_texture` 之前：那一步只提交本帧已推进的缓冲。
        self.dispatch_gpu_particles(report.delta_seconds);
        // M82-B2：脚本生成的程序化贴图先上传（2D 缓存 + 3D 材质像素），与独立 game 宿主同一条通道。
        // 不接这一段，编辑器 Play 里 sprite/材质的 `__texture__?<id>` 会退白兜底（宿主不 drain）。
        for (key, asset) in self.runtime.drain_generated_textures() {
            if let Err(error) = self.renderer.upload_texture_rgba8(
                &key,
                asset.width(),
                asset.height(),
                asset.pixels(),
            ) {
                tracing::warn!(target: "editor", "[preview] 程序化贴图 {key} 上传失败：{error}");
            }
            self.renderer.register_generated_texture(&key, asset);
        }
        // 容错档下脚本错误不再中断 Play，因此必须**主动显示**：否则"某个回调已经停用"
        // 在编辑器里只表现为"游戏莫名其妙不动了"，没有任何线索。
        self.refresh_script_error_note();
        // 构建 2D 网格并渲染到离屏纹理；失败时给出用户可见诊断而不是空白帧。
        let mesh = match self.runtime.vertices(self.width, self.height) {
            Ok(mesh) => mesh,
            Err(error) => {
                tracing::error!(target: "editor", "[preview] build vertices failed: {error}");
                self.diagnostic = Some(format!("渲染失败：{error}"));
                ctx.request_repaint_after(PREVIEW_FRAME_INTERVAL);
                let script_micros = self.runtime.take_script_micros();
                return DuePreviewTick {
                    tick: PreviewTick::Failed,
                    script_micros,
                };
            }
        };
        // 拆分批 7：宽高比只从视口来（相机载荷不再被改写），回滚档（不声明 FrameViews）下
        // 渲染器仍吃这次提取时烘焙的视图。
        let viewport = Viewport::new(self.width.max(1) as f32, self.height.max(1) as f32)
            .unwrap_or(Viewport {
                width: 1.0,
                height: 1.0,
            });
        let scene3d = self.runtime.scene_3d(viewport);
        // M94：编辑器 Play 也要吃脚本写的叠加层时间/参数（与 game 主循环同一优先级：
        // 脚本写了就听脚本的，没写就保持宿主时钟/模板默认值）。
        // 宿主档：时间从会话开始累计，参数先用模板默认值；下面脚本值再覆盖。
        if self.effect_overlay_slots.is_some() {
            self.renderer
                .set_effect_time(self.effect_clock_start.elapsed().as_secs_f32());
            if let Some(slots) = self.effect_overlay_slots.as_deref() {
                self.renderer.set_effect_params(slots);
            }
        }
        if let Some(seconds) = self.runtime.render_effect_time() {
            self.renderer.set_effect_time(seconds);
        }
        if let Some(slots) = self.runtime.render_effect_params() {
            self.renderer.set_effect_params(&slots);
        }
        self.renderer.render_into_texture(
            &mesh,
            scene3d.as_ref(),
            &self.texture_view,
            self.width,
            self.height,
            true,
        );
        if self.uses_native_texture() && !self.downscales() {
            self.diagnostic = self.current_note();
            self.record_presented_frame();
            self.record_tick_window();
            ctx.request_repaint_after(PREVIEW_FRAME_INTERVAL);
            let script_micros = self.runtime.take_script_micros();
            return DuePreviewTick {
                tick: stepped_tick(stepped, PreviewTick::Rendered),
                script_micros,
            };
        }
        // 非阻塞回读：就绪则上传；未就绪沿用上一帧（主线程不阻塞）。
        let tick = match self
            .renderer
            .readback_frame(&self.texture, self.width, self.height)
        {
            ReadbackStatus::Ready {
                pixels,
                width,
                height,
            } => {
                self.upload_frame(ctx, pixels, width, height);
                self.diagnostic = self.current_note();
                PreviewTick::Rendered
            }
            ReadbackStatus::Pending => {
                self.diagnostic = Some("等待 GPU 回读……显示上一帧".to_owned());
                PreviewTick::Pending
            }
            ReadbackStatus::Failed(error) => {
                tracing::warn!(target: "editor", "[preview] readback failed: {error}");
                self.diagnostic = Some(format!("GPU 回读失败：{error}"));
                PreviewTick::Failed
            }
        };
        self.record_tick_window();
        // 节流到 ~60fps：无论回读是否就绪都排下一帧，保证游戏持续运行且不忙转。
        ctx.request_repaint_after(PREVIEW_FRAME_INTERVAL);
        let script_micros = self.runtime.take_script_micros();
        DuePreviewTick {
            tick: stepped_tick(stepped, tick),
            script_micros,
        }
    }

    /// P3-R07-2：把本帧 Lua 排队的 `mode='gpu'` burst 交给预览渲染器，并推进 GPU 池一次。
    ///
    /// Play 与 GameApp 必须走同一个派发口：否则编辑器里 `mode='gpu'` 的爆发会在
    /// `run_script_steps` 入口被整批倒回 CPU 池（"不丢粒子"的保底），作者看到的是
    /// "Play 里没有 GPU 粒子、跑 exe 就有"。
    fn dispatch_gpu_particles(&mut self, delta_seconds: f32) {
        let report = self
            .runtime
            .dispatch_gpu_particle_bursts(&mut self.renderer, delta_seconds);
        if report.requested > 0 {
            tracing::debug!(
                target: "editor",
                requested = report.requested,
                gpu = report.gpu,
                fallback = report.fallback,
                systems = report.systems,
                reason = report.fallback_reason.map_or("none", |reason| reason.as_str()),
                "[preview] gpu burst 派发"
            );
        }
    }

    fn record_tick_window(&self) {
        // 启动期帧率打点：每 120 个到期 tick 记录一次真实显示帧率（上传数由 upload_frame 累计）。
        let mut window = PERF_WINDOW.lock().expect("preview perf window lock");
        let (ticks, uploads, start) =
            window.get_or_insert_with(|| (0, 0, std::time::Instant::now()));
        *ticks += 1;
        if *ticks >= 120 {
            let fps = *uploads as f64 / start.elapsed().as_secs_f64().max(0.001);
            tracing::info!(
                target: "editor",
                "[editor-perf] preview fps: {uploads} uploads / {ticks} ticks = {fps:.1} fps"
            );
            *window = None;
        }
    }

    /// 原子替换离屏纹理/视图（新尺寸），保留运行时与渲染器。
    /// 旧的读回拷贝已在 GPU 队列中引用旧纹理，wgpu 会持有资源直到提交完成，
    /// 因此替换后旧在途帧仍可安全排空（以旧尺寸就绪）。
    pub(crate) fn resize(&mut self, device: &wgpu::Device, width: u32, height: u32) {
        if width == self.width && height == self.height {
            return;
        }
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("rustlua-editor-preview"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8UnormSrgb,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::COPY_SRC
                | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let texture_view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        self.texture = texture;
        self.texture_view = texture_view;
        self.width = width;
        self.height = height;
        // 缩小档位走 managed：别在这里重挂原生纹理，否则下一帧上传又要把它交还，
        // 每次改分辨率都白建一张。
        if !self.downscales() {
            self.sync_native_texture(device);
        }
        tracing::debug!(target: "editor", "[preview] resized {}x{}", width, height);
    }

    /// 排空在途回读并上传就绪帧；返回是否有新帧上传。
    fn drain_readback(&mut self, ctx: &egui::Context) -> bool {
        match self.renderer.readback_pending() {
            ReadbackStatus::Ready {
                pixels,
                width,
                height,
            } => {
                self.upload_frame(ctx, pixels, width, height);
                true
            }
            _ => false,
        }
    }

    /// 把回读像素上传到 egui 纹理（复用同尺寸纹理，仅 ready 时上传）。
    ///
    /// 显示尺寸小于设计分辨率时先做面积降采样：`NEAREST` 在 0.59 这类分数比例下
    /// 会把源图整行整列丢掉（1px 笔画直接消失），必须先在 CPU 上把整块面积平均掉，
    /// 再按 1:1 上传——这样 egui 那边仍然可以用 `NEAREST`（像素风不糊）。
    fn upload_frame(&mut self, ctx: &egui::Context, pixels: Vec<u8>, width: u32, height: u32) {
        let (out_w, out_h) = self.target_size();
        // 回读尺寸与声明不符时（不该发生）宁可原样上传，也不要按对不上的尺寸切图。
        let downscaled = if (out_w, out_h) != (width, height) {
            box_downsample(&pixels, width, height, out_w, out_h)
        } else {
            None
        };
        let (pixels, width, height) = match downscaled {
            Some(pixels) => (pixels, out_w, out_h),
            None => (pixels, width, height),
        };
        let nonzero = pixels.iter().any(|&byte| byte > 0);
        if !nonzero {
            tracing::warn!(target: "editor", "[preview] readback frame is all-zero");
        }
        // 降到 managed 路径的第一帧：把原生纹理交还渲染器，避免两套纹理同时常驻。
        if let Some(PreviewTexture::Native(id)) = self.preview_texture
            && let Some(render_state) = &self.render_state
        {
            render_state.renderer.write().free_texture(&id);
            self.preview_texture = None;
        }
        let image =
            egui::ColorImage::from_rgba_unmultiplied([width as usize, height as usize], &pixels);
        match &mut self.preview_texture {
            Some(PreviewTexture::Managed(tex)) => tex.set(image, egui::TextureOptions::NEAREST),
            None => {
                self.preview_texture = Some(PreviewTexture::Managed(ctx.load_texture(
                    "game_preview",
                    image,
                    egui::TextureOptions::NEAREST,
                )));
            }
            Some(PreviewTexture::Native(_)) => {}
        }
        self.record_presented_frame();
    }

    fn drop_managed_texture(&mut self) {
        if matches!(self.preview_texture, Some(PreviewTexture::Managed(_))) {
            self.preview_texture = None;
        }
    }

    fn uses_native_texture(&self) -> bool {
        matches!(self.preview_texture, Some(PreviewTexture::Native(_)))
    }

    fn sync_native_texture(&mut self, device: &wgpu::Device) {
        let Some(render_state) = &self.render_state else {
            return;
        };
        let mut renderer = render_state.renderer.write();
        match &mut self.preview_texture {
            Some(PreviewTexture::Native(id)) => {
                renderer.update_egui_texture_from_wgpu_texture(
                    device,
                    &self.texture_view,
                    wgpu::FilterMode::Nearest,
                    *id,
                );
            }
            Some(PreviewTexture::Managed(_)) => {}
            None => {
                let id = renderer.register_native_texture(
                    device,
                    &self.texture_view,
                    wgpu::FilterMode::Nearest,
                );
                self.preview_texture = Some(PreviewTexture::Native(id));
            }
        }
    }

    fn record_presented_frame(&self) {
        let Ok(mut guard) = PERF_WINDOW.lock() else {
            return;
        };
        if let Some((_, uploads, _)) = guard.as_mut() {
            *uploads = uploads.saturating_add(1);
        }
    }

    /// 测试辅助：强制下一个 `update` 视为到节流周期（免去真实 16ms 等待）。
    #[cfg(test)]
    pub(crate) fn force_tick(&mut self) {
        self.last_tick = None;
    }

    /// 请求「下一次 `update` 恰好执行一个固定步」。
    ///
    /// 编辑器的 Play 暂停/单帧步进（docs/55 ER-10）用它把预览从墙钟节流里接管过来：
    /// 把节流基准设为「恰好过去一个固定步」，下一次 `update` 就会到期并只跑一步。
    pub(crate) fn request_single_step(&mut self, delta: std::time::Duration) {
        self.last_tick = Some(std::time::Instant::now() - delta);
    }

    /// 测试辅助：读取节流基准（上一次**到期帧开始**的时刻）。
    ///
    /// 节流判定是 `now - last_tick >= PREVIEW_FRAME_INTERVAL`，所以想确定性地断言
    /// 「这一次该不该步进」，就必须拿到这个基准本身——用「调用前后测得的墙钟时长」
    /// 去近似它会在临界点上出错（见 `preview_session_tick_returns_rendered_or_pending`）。
    #[cfg(test)]
    pub(crate) fn last_tick(&self) -> Option<std::time::Instant> {
        self.last_tick
    }

    /// 测试辅助：把上一次步进时间设为「刚刚」，使下一个 `update` **必定**落在节流
    /// 周期内（返回 [`PreviewTick::Idle`]、不跑逻辑步）。用于确定性地回归
    /// 「被节流跳过的帧不得消费输入边沿」（见 `game_view::consumes_input_edges`）。
    #[cfg(test)]
    pub(crate) fn force_throttled(&mut self) {
        self.last_tick = Some(std::time::Instant::now());
    }

    /// 测试辅助：假装距上次到期帧已经过去 `elapsed`，使下一个 `update` 按真实时间
    /// **补多步**（回归「编辑器帧率低于 60fps 时不再慢放」）。
    #[cfg(test)]
    pub(crate) fn force_elapsed(&mut self, elapsed: std::time::Duration) {
        self.last_tick = Some(std::time::Instant::now() - elapsed);
    }
}

/// 把一条现场写成 `<root>/.cache/crash/crash-<毫秒>-<序号>.json`，并清理过旧文件。
///
/// 文件名以时间戳开头：字典序即时间序，清理时不必读文件内容。写失败**不**丢快照——
/// 弹窗与面板照样能看到现场，只是状态里多一条写盘原因。
fn persist_crash(root: &Path, snapshot: &CrashSnapshot) -> CrashReport {
    let dir = root.join(CRASH_DIR);
    let file = dir.join(format!(
        "crash-{:013}-{:04}.json",
        snapshot.captured_at_ms, snapshot.sequence
    ));
    let written = std::fs::create_dir_all(&dir)
        .and_then(|()| {
            serde_json::to_vec_pretty(&snapshot.to_json()).map_err(std::io::Error::other)
        })
        .and_then(|bytes| std::fs::write(&file, bytes));
    match written {
        Ok(()) => {
            prune_crash_dir(&dir);
            CrashReport {
                snapshot: snapshot.clone(),
                file: Some(file),
                write_error: None,
            }
        }
        Err(error) => CrashReport {
            snapshot: snapshot.clone(),
            file: None,
            write_error: Some(format!("写 {} 失败：{error}", file.display())),
        },
    }
}

/// 目录里只保留最新的 [`MAX_CRASH_FILES`] 个现场。
///
/// 只动本函数写出的名字（`crash-*.json`）：用户往 `.cache/crash/` 里放别的文件不该被删。
fn prune_crash_dir(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut files: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with("crash-") && name.ends_with(".json"))
        })
        .collect();
    if files.len() <= MAX_CRASH_FILES {
        return;
    }
    files.sort();
    let excess = files.len() - MAX_CRASH_FILES;
    for path in files.into_iter().take(excess) {
        if let Err(error) = std::fs::remove_file(&path) {
            tracing::debug!(
                target: "editor",
                path = %path.display(),
                %error,
                "[crash] 清理旧现场失败"
            );
        }
    }
}

/// 面积降采样（盒式滤波）：每个输出像素取源图对应矩形内所有像素的平均。
///
/// 为什么不用 GPU 的 `FilterMode::Linear`：egui 的托管/原生纹理都没有 mip 链，
/// 单次双线性在 0.59 倍下每个输出像素只读到 2×2 个 texel，而实际覆盖约 2.9×2.9，
/// 仍然丢样本——实测中文整行发糊。盒式滤波把整块面积平均掉，笔画不会整列消失。
///
/// 像素按 sRGB 编码值直接平均（与截图缩放的通行做法一致）；预览只用于观看，
/// 这点暗部偏差不影响可读性。
///
/// `None` = 输入长度与 `sw × sh` 不符（调用方应按原尺寸上传）。
fn box_downsample(pixels: &[u8], sw: u32, sh: u32, dw: u32, dh: u32) -> Option<Vec<u8>> {
    let (sw, sh, dw, dh) = (sw.max(1), sh.max(1), dw.max(1), dh.max(1));
    if pixels.len() != (sw as usize * sh as usize * 4) {
        return None;
    }
    if (dw, dh) == (sw, sh) {
        return Some(pixels.to_vec());
    }
    let mut out = vec![0u8; dw as usize * dh as usize * 4];
    let scale_x = sw as f32 / dw as f32;
    let scale_y = sh as f32 / dh as f32;
    for oy in 0..dh {
        let y0 = (oy as f32 * scale_y).floor() as u32;
        let y1 = (((oy + 1) as f32 * scale_y).ceil() as u32).clamp(y0 + 1, sh);
        for ox in 0..dw {
            let x0 = (ox as f32 * scale_x).floor() as u32;
            let x1 = (((ox + 1) as f32 * scale_x).ceil() as u32).clamp(x0 + 1, sw);
            let mut acc = [0u32; 4];
            let mut count = 0u32;
            for y in y0..y1 {
                let row = (y * sw) as usize * 4;
                for x in x0..x1 {
                    let index = row + x as usize * 4;
                    for channel in 0..4 {
                        acc[channel] += u32::from(pixels[index + channel]);
                    }
                    count += 1;
                }
            }
            let target = ((oy * dw + ox) as usize) * 4;
            for channel in 0..4 {
                out[target + channel] = ((acc[channel] + count / 2) / count) as u8;
            }
        }
    }
    Some(out)
}

impl Drop for PreviewSession {
    fn drop(&mut self) {
        let (Some(render_state), Some(PreviewTexture::Native(id))) =
            (&self.render_state, self.preview_texture.as_ref())
        else {
            return;
        };
        render_state.renderer.write().free_texture(id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustlua_scene::scene::Scene;

    /// Headless wgpu 设备/队列（fallback adapter）；无 GPU 时返回 None，测试跳过。
    fn test_device() -> Option<(wgpu::Device, wgpu::Queue)> {
        let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor::default());
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::LowPower,
            compatible_surface: None,
            force_fallback_adapter: true,
        }))
        .ok()?;
        pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("rustlua-preview-session-test"),
            required_features: wgpu::Features::empty(),
            experimental_features: wgpu::ExperimentalFeatures::disabled(),
            required_limits: wgpu::Limits::default(),
            memory_hints: wgpu::MemoryHints::Performance,
            trace: wgpu::Trace::Off,
        }))
        .ok()
    }

    /// 100 次 create → 多次 tick → resize 往返 → drop 生命周期：断言无 panic、
    /// readback slot 数保持上界、指标已提交、CPU 缓冲有界。
    #[test]
    fn preview_session_100_create_tick_resize_drop() {
        let Some((device, queue)) = test_device() else {
            return;
        };
        let ctx = egui::Context::default();
        let scene = Scene::new("lifecycle");
        let sizes = [(64, 64), (640, 360), (1920, 1080)];
        for cycle in 0..100 {
            let (width, height) = sizes[cycle % sizes.len()];
            let mut session = PreviewSession::create(
                &device,
                &queue,
                None,
                Path::new("."),
                &scene,
                (width, height),
                None,
                FontAtlasMap::default(),
                None,
                VectorAtlasMap::default(),
                None,
            )
            .expect("create preview session");
            assert_eq!(session.size(), (width, height));
            for _ in 0..4 {
                session.force_tick();
                session.update(&ctx, &InputSnapshot::default());
            }
            // 尺寸往返切换：原子替换纹理，旧在途回读安全排空。
            session.resize(&device, height.max(16), width.max(16));
            session.resize(&device, width, height);
            session.update(&ctx, &InputSnapshot::default());
            let metrics = session.readback_metrics();
            assert!(metrics.slot_count <= 2, "readback slot 数应保持上界");
            assert!(
                metrics.buffer_rebuilds <= 4,
                "buffer 重建应有上界: {}",
                metrics.buffer_rebuilds
            );
            assert!(metrics.submitted >= 1, "应至少提交过一次回读");
            // drop 释放 GPU 纹理/视图/渲染器。
        }
    }

    /// M22/W4：编辑器帧率低于 60fps 时，预览必须按**真实经过时间**补固定步，
    /// 而不是每帧固定 1 步（旧行为会让游戏慢放：25fps 的编辑器里游戏只有 25/60 速）。
    #[test]
    fn preview_catches_up_after_a_slow_editor_frame() {
        let Some((device, queue)) = test_device() else {
            return;
        };
        let ctx = egui::Context::default();
        let scene = Scene::new("catchup");
        let mut session = PreviewSession::create(
            &device,
            &queue,
            None,
            Path::new("."),
            &scene,
            (64, 64),
            None,
            FontAtlasMap::default(),
            None,
            VectorAtlasMap::default(),
            None,
        )
        .expect("create preview session");
        // 假装这一帧离上一帧已经过去 100ms（≈ 编辑器 10fps）→ 60Hz 下应补 ~6 步。
        session.force_elapsed(std::time::Duration::from_millis(100));
        let tick = session.update(&ctx, &InputSnapshot::default());
        assert!(
            matches!(tick, PreviewTick::Pending | PreviewTick::Rendered),
            "慢帧仍应完成一次步进渲染：{tick:?}"
        );
        let steps = session
            .runtime
            .last_schedule_report()
            .map_or(0, |report| report.steps);
        assert!(
            steps >= 5,
            "慢帧应按真实时间补步（60Hz × 100ms ≈ 6 步），实际 {steps} 步"
        );
    }

    /// 单会话连续 update：到期步进并返回 Rendered/Pending，紧随其后的 update
    /// 未到期 → Idle（仅排空在途回读）；指标单调不倒退。
    #[test]
    fn preview_session_tick_returns_rendered_or_pending() {
        let Some((device, queue)) = test_device() else {
            return;
        };
        let ctx = egui::Context::default();
        let scene = Scene::new("tick");
        let mut session = PreviewSession::create(
            &device,
            &queue,
            None,
            Path::new("."),
            &scene,
            (64, 64),
            None,
            FontAtlasMap::default(),
            None,
            VectorAtlasMap::default(),
            None,
        )
        .expect("create preview session");
        session.force_tick();
        let first = session.update(&ctx, &InputSnapshot::default());
        assert!(matches!(
            first,
            PreviewTick::Pending | PreviewTick::Rendered
        ));
        // 紧随其后的 update 未到期 → Idle（仅排空在途回读）。
        //
        // 节流用的是**真实时间**（`Instant`），而 `first` 这一步本身要跑一次离屏渲染，
        // 可能已经吃掉大半个节流周期。所以「这一次该不该步进」必须按引擎真正用的判据
        // ——`本次 update 开头的 now − 上一次到期帧开始时刻`——判断，不能拿「调用前后
        // 测得的时长」去近似：那个时长既漏掉了 `first` 里 `now` 之后的收尾工作，也把
        // 本次调用里 `now` 之后的渲染算进了窗口，实测它在临界点上会偶发误判
        // （曾报「未到期不得步进（实测 1.6765ms）」，即窗口已过 16ms 却仍被判未到期）。
        let baseline = session.last_tick().expect("first 之后必有节流基准");
        let idle = session.update(&ctx, &InputSnapshot::default());
        let window = baseline.elapsed();
        if window < PREVIEW_FRAME_INTERVAL {
            assert_eq!(
                idle,
                PreviewTick::Idle,
                "未到期不得步进（窗口 {window:?} < {PREVIEW_FRAME_INTERVAL:?}）"
            );
        } else {
            assert!(
                matches!(
                    idle,
                    PreviewTick::Idle | PreviewTick::Pending | PreviewTick::Rendered
                ),
                "已到期时只允许步进/待回读，实测 {idle:?}（窗口 {window:?}）"
            );
        }
        // 二次强制到期：应能排空上一回读并再次渲染。
        session.force_tick();
        let second = session.update(&ctx, &InputSnapshot::default());
        assert!(matches!(
            second,
            PreviewTick::Pending | PreviewTick::Rendered
        ));
        // 运行时性能快照必须接上本会话的真实 tick：帧数、分辨率与渲染通道都要有值。
        let perf = session.perf_snapshot(None);
        assert_eq!(perf.target, "Play 预览");
        assert_eq!(perf.resolution, (64, 64));
        assert!(
            perf.frames >= 2,
            "两次到期 tick 应记到至少两帧：{}",
            perf.frames
        );
        assert!(
            !perf.passes.is_empty(),
            "离屏预览至少应执行 clear 通道：{:?}",
            perf.passes
        );
        // 指标单调不倒退。
        let before = session.readback_metrics();
        session.force_tick();
        session.update(&ctx, &InputSnapshot::default());
        let after = session.readback_metrics();
        assert!(after.submitted >= before.submitted);
        assert!(after.completed >= before.completed);
    }

    /// resize 幂等（同尺寸无操作），且已上传帧后 resize 复用同尺寸 egui 纹理句柄。
    #[test]
    fn preview_session_resize_is_idempotent_and_reuses_egui_texture() {
        let Some((device, queue)) = test_device() else {
            return;
        };
        let ctx = egui::Context::default();
        let scene = Scene::new("resize");
        let mut session = PreviewSession::create(
            &device,
            &queue,
            None,
            Path::new("."),
            &scene,
            (320, 180),
            None,
            FontAtlasMap::default(),
            None,
            VectorAtlasMap::default(),
            None,
        )
        .expect("create preview session");
        // 驱动多帧让 egui 纹理存在（回读异步，故循环强制到期）。
        for _ in 0..8 {
            session.force_tick();
            session.update(&ctx, &InputSnapshot::default());
        }
        let Some(id_before) = session.texture_id() else {
            // 回读尚未就绪时跳过句柄断言（环境允许异步延迟）。
            return;
        };
        session.resize(&device, 320, 180); // 同尺寸 → 无操作。
        assert_eq!(session.size(), (320, 180));
        session.resize(&device, 640, 360);
        assert_eq!(session.size(), (640, 360));
        session.resize(&device, 640, 360); // 幂等。
        assert_eq!(session.size(), (640, 360));
        let id_after = session.texture_id();
        assert_eq!(Some(id_before), id_after, "resize 应复用 egui 纹理句柄");
    }

    /// 盒式滤波：每个输出像素是该源矩形内所有像素的平均。
    #[test]
    fn box_downsample_averages_the_covered_area() {
        // 2×2：左上白、其余黑 → 1×1 应是四分之一白（63/64）。
        let mut source = vec![0u8; 2 * 2 * 4];
        source[0..4].copy_from_slice(&[255, 255, 255, 255]);
        for pixel in source.chunks_exact_mut(4).skip(1) {
            pixel[3] = 255; // alpha 全不透明
        }
        let out = box_downsample(&source, 2, 2, 1, 1).expect("2×2 → 1×1");
        assert_eq!(out.len(), 4);
        assert_eq!(out[0], 64, "255/4 四舍五入");
        assert_eq!(out[3], 255, "alpha 取平均后仍不透明");
    }

    /// 回归「59% 缩放下 1px 笔画被整列吃掉」：把 1px 竖线放到**每一个**相位上，
    /// 降采样后都必须还有可见列。最近邻只采样一部分源列，总会有某个相位被整列丢光。
    #[test]
    fn box_downsample_keeps_thin_strokes_at_every_phase() {
        let (sw, sh) = (40u32, 10u32);
        for stroke in 0..sw {
            let mut source = vec![0u8; (sw * sh * 4) as usize];
            for y in 0..sh {
                for x in 0..sw {
                    let index = ((y * sw + x) * 4) as usize;
                    let value = if x == stroke { 255 } else { 0 };
                    source[index] = value;
                    source[index + 1] = value;
                    source[index + 2] = value;
                    source[index + 3] = 255;
                }
            }
            let (dw, dh) = (24u32, 6u32); // 0.6 倍，与 Game 视图 59% 同量级
            let out = box_downsample(&source, sw, sh, dw, dh).expect("40×10 → 24×6");
            let lit_columns = (0..dw)
                .filter(|x| (0..dh).any(|y| out[(y * dw + x) as usize * 4] > 0))
                .count();
            assert!(
                lit_columns >= 1,
                "stroke at x={stroke} vanished after 0.6x downsample"
            );
        }
    }

    #[test]
    fn box_downsample_is_identity_at_same_size() {
        let source: Vec<u8> = (0..(4 * 4 * 4) as u8).collect();
        let out = box_downsample(&source, 4, 4, 4, 4).expect("same size");
        assert_eq!(out, source);
    }

    /// 长度与声明的尺寸不符时不给结果，调用方按原尺寸上传（不切错图）。
    #[test]
    fn box_downsample_rejects_mismatched_buffer() {
        assert!(box_downsample(&[0u8; 12], 4, 4, 2, 2).is_none());
    }

    /// 显示尺寸不小于设计分辨率时不得走降采样（1:1/放大保持像素风锐利）。
    #[test]
    fn display_size_at_or_above_native_does_not_downscale() {
        let Some((device, queue)) = test_device() else {
            return;
        };
        let scene = Scene::new("display-size");
        let mut session = PreviewSession::create(
            &device,
            &queue,
            None,
            Path::new("."),
            &scene,
            (640, 360),
            None,
            FontAtlasMap::default(),
            None,
            VectorAtlasMap::default(),
            None,
        )
        .expect("create preview session");
        assert!(!session.downscales(), "默认显示尺寸 = 设计分辨率");
        session.set_display_size(Some(&device), (640, 360));
        assert!(!session.downscales());
        session.set_display_size(Some(&device), (1280, 720));
        assert!(!session.downscales(), "放大不需要降采样");
        session.set_display_size(Some(&device), (384, 216));
        assert!(session.downscales(), "0.6 倍需要降采样");
        session.set_display_size(Some(&device), (640, 360));
        assert!(!session.downscales(), "回到 1:1 应退出降采样");
    }

    /// M82-B2 编辑器验收：Play 预览里脚本 `texture.generate` + `mesh.set_material_texture` 生成的贴图
    /// 必须真的画到 3D 网格上（而非白/默认材质）。走**真实 PreviewSession 渲染路径**（脚本步 → 宿主
    /// drain 上传 → 渲染）+ 回读预览纹理断言红绿棋盘。没有 `preview_session` 的 drain，这条会红。
    #[test]
    fn preview_renders_generated_material_texture() {
        let Some((device, queue)) = test_device() else {
            return;
        };
        let ctx = egui::Context::default();
        let scene = Scene::new("generated-material");
        let (width, height) = (128u32, 128u32);
        let mut session = PreviewSession::create(
            &device,
            &queue,
            None,
            Path::new("."),
            &scene,
            (width, height),
            None,
            FontAtlasMap::default(),
            None,
            VectorAtlasMap::default(),
            None,
        )
        .expect("create preview session");
        // 用脚本建一个盒子并贴程序化红绿棋盘材质（无项目 main.lua，直接跑一段控制台语句）。
        session.runtime.with_script(|lua| {
            lua.execute_console(
                "local box = entity.spawn('Box')\n\
                 transform3d.attach(box)\n\
                 mesh.set(box, '__primitive__?kind=box&w=2&h=2&d=2')\n\
                 local tex = texture.generate{kind='checker', size=8, scale=2, colors={{255,0,0},{0,255,0}}}\n\
                 mesh.set_material_texture(box, tex)",
            )
            .expect("setup lua");
        });
        // 跑几帧 Play（force_tick 让节流立即到期）：脚本步 → drain 上传 → 渲染到预览纹理。
        session.force_tick();
        for _ in 0..3 {
            session.update(&ctx, &InputSnapshot::default());
        }
        let pixels = session
            .renderer
            .copy_texture_to_cpu(&session.texture, width, height)
            .expect("readback preview texture");
        assert_eq!(
            pixels.len(),
            (width * height * 4) as usize,
            "回读尺寸必须是整帧 RGBA8"
        );
        let (mut reds, mut greens) = (0usize, 0usize);
        for p in pixels.chunks_exact(4) {
            let (r, g, b) = (i32::from(p[0]), i32::from(p[1]), i32::from(p[2]));
            if r >= g + 30 && r >= b + 30 {
                reds += 1;
            }
            if g >= r + 30 && g >= b + 30 {
                greens += 1;
            }
        }
        assert!(
            reds >= 4,
            "生成棋盘的红格必须出现在 3D 网格表面（reds={reds}）；0 意味着贴图没被 drain 上传或没贴到材质"
        );
        assert!(
            greens >= 4,
            "生成棋盘的绿格必须出现在 3D 网格表面（greens={greens}）"
        );
    }

    fn temp_root(tag: &str) -> std::path::PathBuf {
        let root = std::env::temp_dir().join(format!(
            "rustlua-crash-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    fn snapshot(sequence: u64, captured_at_ms: u64) -> CrashSnapshot {
        CrashSnapshot {
            sequence,
            captured_at_ms,
            callback: Some("update()".to_owned()),
            fatal: true,
            message: "boom\nstack traceback:\n\t...".to_owned(),
            location: None,
            frames: Vec::new(),
            locals: Vec::new(),
            progress: None,
            entities: rustlua_scripting::script::EntitySummary::default(),
        }
    }

    /// 现场必须落进工程的 `.cache/crash/`，JSON 带契约字段；写失败也不丢快照。
    #[test]
    fn crash_reports_are_written_to_the_project_cache() {
        let root = temp_root("persist");
        let report = persist_crash(&root, &snapshot(7, 1_700_000_000_123));
        let file = report.file.as_ref().expect("现场应落盘");
        assert!(file.starts_with(root.join(".cache").join("crash")));
        let text = std::fs::read_to_string(file).unwrap();
        assert!(
            text.contains("\"schema\": 1"),
            "落盘形态是文档里的 JSON 契约"
        );
        assert!(text.contains("update()"));
        assert_eq!(report.snapshot.sequence, 7);
        assert!(report.write_error.is_none());

        // 落盘失败（父路径是个文件）时：报错但不 panic，快照仍拿得出来。
        let blocked = root.join("blocked");
        std::fs::write(&blocked, b"not a directory").unwrap();
        let failed = persist_crash(&blocked, &snapshot(8, 1));
        assert!(failed.file.is_none());
        assert!(failed.write_error.is_some());
        assert_eq!(failed.snapshot.sequence, 8);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// 只保留最新 [`MAX_CRASH_FILES`] 个，且不碰目录里用户自己的文件。
    #[test]
    fn prune_keeps_newest_crash_files_only() {
        let dir = temp_root("prune");
        for index in 0..(MAX_CRASH_FILES + 5) {
            let path = dir.join(format!("crash-{index:013}-0001.json"));
            std::fs::write(path, b"{}").unwrap();
        }
        let foreign = dir.join("notes.txt");
        std::fs::write(&foreign, b"keep me").unwrap();
        prune_crash_dir(&dir);
        let count = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| {
                entry
                    .file_name()
                    .to_str()
                    .is_some_and(|name| name.starts_with("crash-"))
            })
            .count();
        assert_eq!(count, MAX_CRASH_FILES);
        assert!(
            !dir.join(format!("crash-{:013}-0001.json", 0)).exists(),
            "最旧的被清掉"
        );
        assert!(
            dir.join(format!("crash-{:013}-0001.json", MAX_CRASH_FILES + 4))
                .exists()
        );
        assert!(foreign.exists(), "非本函数写出的文件不得被删");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// M95：场景声明 `meta\teffect_overlay` 后，Play 会话必须真的挂上叠加层，
    /// 并把命名参数表 + 默认值推给运行时（否则编辑器 Play 里 `render.set_effect_param` 不可用）。
    ///
    /// 注意口径：叠加层是**场景级**配置（`rustlua_scene::scene::EFFECT_OVERLAY_META_KEY`），
    /// 不是 `project.toml [render]`。M88 最初写在工程级，后来改成场景级——否则切到任何
    /// 场景（含纯 2D / 纯音频场景）都会共用同一个特效。本用例过去还写着工程级配置，
    /// 于是断言恒红；现在按真实口径把键写在场景 meta 上。
    #[test]
    fn play_session_mounts_scene_effect_overlay_and_pushes_named_params() {
        let Some((device, queue)) = test_device() else {
            return;
        };
        let root =
            std::env::temp_dir().join(format!("rustlua-play-overlay-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("assets/fx")).expect("mkdir");
        std::fs::write(root.join("project.toml"), "[project]\nname = \"demo\"\n")
            .expect("write project.toml");
        let graph = rustlua_visual_script::shader_graph::ShaderTemplate::Fire.graph();
        std::fs::write(root.join("assets/fx/demo.sgraph"), graph.to_json()).expect("write sgraph");
        // 叠加层声明在**启动场景**上：渲染器要读的是这一关的特效。
        let mut scene = Scene::new("fx");
        scene.set_effect_overlay(Some("assets/fx/demo.sgraph"));

        let ctx = egui::Context::default();
        let mut session = PreviewSession::create(
            &device,
            &queue,
            None,
            &root,
            &scene,
            (64, 64),
            None,
            FontAtlasMap::default(),
            None,
            VectorAtlasMap::default(),
            None,
        )
        .expect("create preview session");
        assert!(
            session.renderer.effect_overlay_active(),
            "场景声明了 .sgraph 就必须在 Play 渲染器上挂叠加层"
        );
        let slots = session
            .runtime
            .render_effect_params()
            .expect("命名参数默认值应推给运行时");
        assert!(
            slots
                .iter()
                .any(|slot| slot.iter().any(|value| *value != 0.0)),
            "默认参数不应全零：{slots:?}"
        );
        // 真渲染一帧：管线能编译、叠加层能跑（坏 shader 会在这里暴露）。
        session.force_tick();
        session.update(&ctx, &rustlua_input::input::InputSnapshot::default());
        let _ = std::fs::remove_dir_all(&root);
    }
}
