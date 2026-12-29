//! docs/55 阶段 0：**真实窗口**的 GUI/GPU 证据与长会话 soak 运行器。
//!
//! 计划的阶段 0 验收里有三项只能在真实窗口里完成，`crate::framegate` 的合成帧替代不了：
//!
//! 1. Windows **100% / 150% / 200% DPI** 截图；
//! 2. 窗口 **resize** 之后的真实重绘；
//! 3. **30 分钟 Play/Stop 循环**与长会话 soak 的现场数据（含真实进程内存）。
//!
//! 因此这里做成"脚本化的一次真实运行"：由环境变量打开，在 `EditorApp::draw_frame` 里按帧推进，
//! 每一步设好 DPI 与窗口尺寸 → 等布局与 GPU 稳定 → 请求 `ViewportCommand::Screenshot` →
//! 把回传的 `Event::Screenshot` 落成 PNG，同时记录该步的几何/耗时/内存数据；跑完写
//! `manifest.json` 与 `summary.txt` 再关窗。产物直接进 `artifacts/acceptance/`，可复核、可复现。
//!
//! ## 环境变量
//!
//! | 变量 | 含义 |
//! |---|---|
//! | `RUSTLUA_EDITOR_GUI_EVIDENCE=<目录>` | 打开证据运行，产物写到该目录 |
//! | `RUSTLUA_EDITOR_GUI_EVIDENCE_WARMUP=<帧数>` | 每步截图前等待的帧数（默认 20） |
//! | `RUSTLUA_EDITOR_EVIDENCE_BREAKPOINT=<路径:行号>` | 调试证据步下的 Lua 断点位置（默认 `scripts/main.lua:15`，`examples/game_api` 的 `update()` 行）；不同工程的 `main.lua` 行号不同，用本变量指向其真实 `update()` 行 |
//! | `RUSTLUA_EDITOR_SOAK=<秒>` | 打开 soak（真实窗口内循环 Play/Stop + 编辑），每秒采样一次内存 |
//! | `RUSTLUA_EDITOR_SOAK_PLAY_SECONDS=<秒>` | soak 里每个 Play 阶段持续多久（默认 2 秒） |
//! | `RUSTLUA_EDITOR_SOAK_STEP_SECONDS=<秒>` | 两次采样之间的间隔（默认 1 秒） |
//! | `RUSTLUA_EDITOR_SOAK_CHURN_SECONDS=<秒>` | 每做一轮**编辑负载**（dock 重排 + 拖放导入）的间隔；不设则只循环 Play/Stop（与 docs/55 阶段 0 同构） |
//! | `RUSTLUA_EDITOR_SOAK_DROP_EVERY=<轮>` | 几轮做一次拖放导入（dock 重排每轮都做，默认 1） |
//! | `RUSTLUA_EDITOR_SOAK_DROP_SOURCE=<文件>` | 拖放导入的源文件覆盖（默认自动在工程外找一张真实纹理） |
//!
//! 退出码：`RUSTLUA_EDITOR_GUI_EVIDENCE` 模式下若有步骤没拿到截图，进程退出码为 2
//! （由 `run_gui_evidence` 在关闭窗口前记录，`main` 在 `run_native` 之后核对）。

use crate::EditorApp;
use eframe::egui;
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

/// 每一步开始时的"收敛帧"数：DPI 与窗口尺寸都要重发几帧才会同时落地（见 `tick`）。
const SETTLE_FRAMES: usize = 6;

/// soak 每个阶段（Play / 非 Play）最多留多少帧读数。
///
/// 8 小时 × 60fps 是 170 万个 f32；超限后**隔一个丢一个**（分布形状不变，代价是样本数减半），
/// 于是分位数仍然覆盖整段会话，而不是只剩最后 N 帧。
const SOAK_FRAME_CAP: usize = 20_000;

/// 追加一个帧读数，并在超过上限时丢弃一半（保留每隔一个）。
fn push_frame_sample(samples: &mut Vec<f32>, value: f32) {
    samples.push(value);
    if samples.len() <= SOAK_FRAME_CAP {
        return;
    }
    let mut keep = true;
    samples.retain(|_| {
        keep = !keep;
        keep
    });
}

/// soak 的 Play / Stop / 空闲三段节奏，本帧要做的动作（纯函数，便于单测）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PlayCycleStep {
    /// 正在 Play，间隔未到。
    Running,
    /// Play 间隔到点：按 Play 边界做差，再 Stop。
    StopPlay,
    /// 空闲间隔未到：什么都不做，只收非 Play 帧的读数。
    HoldIdle,
    /// 该进 Play 了。
    StartPlay,
}

/// 决定本帧动作。`idle_seconds = 0` 时空闲段只有一帧（下一帧就到点），节奏与引入
/// 空闲段之前的归档一致——Play 占空比不变，只是 idle 那一行取不到样本。
fn play_cycle_step(
    playing_since: Option<Instant>,
    idle_since: Option<Instant>,
    now: Instant,
    play_seconds: Duration,
    idle_seconds: Duration,
) -> PlayCycleStep {
    if let Some(since) = playing_since {
        return if now.duration_since(since) >= play_seconds {
            PlayCycleStep::StopPlay
        } else {
            PlayCycleStep::Running
        };
    }
    match idle_since {
        Some(since) if now.duration_since(since) < idle_seconds => PlayCycleStep::HoldIdle,
        _ => PlayCycleStep::StartPlay,
    }
}

/// 面板累计读数（`total_ms` 与**真实记录条数**）。
///
/// 只在 Play 边界上各取一次（`report()` 会克隆 counters/gauges/panels，逐帧调它就是在改被测对象）。
/// 取 `records` 而不是 `samples`：后者是保留窗口的占用量，在容量（240）处封顶，做差得到的是
/// "占用量变化"而不是"这一段做了多少次"，除出来的每帧平均值能差好几倍。
fn panel_totals(app: &EditorApp) -> BTreeMap<String, (f64, u64)> {
    app.profiler
        .report()
        .panels
        .into_iter()
        .map(|panel| (panel.name, (panel.total_ms, panel.records)))
        .collect()
}

/// 把一段 Play 的差量（`end - start`）并进累计表。
///
/// 读数倒退说明用户在 Play 中途按了性能面板的「清空采样」（`EditorProfiler::clear_samples`
/// 把 `total_ms`、样本环与记录条数一起归零）。这时**从 0 起算**才是这一段真实花掉的时间；
/// 直接做差会得到负值，写进报告就是假数据。
fn accumulate_panel_totals(
    totals: &mut BTreeMap<String, (f64, u64)>,
    start: &BTreeMap<String, (f64, u64)>,
    end: &BTreeMap<String, (f64, u64)>,
) {
    for (name, (total_ms, samples)) in end {
        let (base_ms, base_samples) = start.get(name).copied().unwrap_or((0.0, 0));
        let (total_ms, samples) = (*total_ms, *samples);
        let entry = totals.entry(name.clone()).or_insert((0.0, 0));
        entry.0 += if total_ms < base_ms {
            total_ms
        } else {
            total_ms - base_ms
        };
        entry.1 += if samples < base_samples {
            samples
        } else {
            samples - base_samples
        };
    }
}

/// 帧读数的分位数摘要（空桶返回 `None`，报告里显式写"没取到样本"而不是 0）。
fn frame_summary(samples: &[f32]) -> Option<editor::Percentiles> {
    editor::percentiles_ms(samples)
}

/// 截图那一刻的**逻辑尺寸**（点）。
fn measured_screen_pts(context: &egui::Context) -> (f32, f32) {
    context.input(|input| {
        let rect = input.content_rect();
        (rect.width(), rect.height())
    })
}

/// 一步证据采集。
#[derive(Clone, Debug)]
struct EvidenceStep {
    label: String,
    pixels_per_point: f32,
    inner_size: egui::Vec2,
    /// 采集前是否切到 3D 视口（覆盖 3D 相机的真实 GPU 路径）。
    view_3d: bool,
    /// 采集前是否进入 Play（覆盖内嵌预览的真实 GPU 路径）。
    play: bool,
    /// 采集前是否聚焦内置 AI 助手标签（M75-03 验收门：证据目录必须包含新面板）。
    assistant: bool,
    /// 采集前是否打开 UI Studio 标签并加载演示文档（M76-04 验收门：真窗口证据）。
    ui_studio: bool,
    /// 采集前是否聚焦 Game 标签且**不进入 Play**（编辑期游戏画面预览的真窗口证据）。
    game: bool,
    /// 采集前是否聚焦 Shader Graph 标签并展开「生成预设」抽屉（M96 真窗口证据）。
    shader_preset: bool,
    /// 采集前是否在资源面板选中一份 `.sgraph` 并停在属性面板（M99 真窗口证据：
    /// 属性面板里的就地预览）。
    shader_asset: bool,
    /// 采集前是否启用某台机型预设（`DEVICE_PRESETS` 下标；设备模拟真机证据）。
    /// 窗口尺寸同步设为该机型设计分辨率，Game 视图按机型 letterbox。
    device: Option<usize>,
    /// 采集前打开 Lua 调试面板并在 `scripts/main.lua:15` 下断点（真实断点命中证据）。
    debugger: bool,
    /// 调试步：命中后点一次「单帧步进」，并把"仍然暂停"写进报告。
    debugger_step: bool,
}

/// 一次采集的记录。
///
/// `requested_*` 是脚本要求的值，`measured_*` 是**截图那一刻从 egui 读回来的实际值**。
/// 两者都要记：第一版只记请求值，结果 200% 那一档的图其实是 150% 渲染的
/// （`InnerSize` 由 eframe 按**当前** `pixels_per_point` 换算成物理像素，而 DPI 覆盖要到
/// 下一次 pass 才生效），报告却写着 ppi=2——这种"标签与内容不一致"的证据比没有证据更糟。
#[derive(Clone, Debug)]
struct CaptureRecord {
    label: String,
    requested_pixels_per_point: f32,
    requested_inner_size: (f32, f32),
    measured_pixels_per_point: f32,
    measured_screen_pts: (f32, f32),
    play: bool,
    view_3d: bool,
    assistant: bool,
    ui_studio: bool,
    game: bool,
    shader_preset: bool,
    shader_asset: bool,
    image_size: (u32, u32),
    /// 非黑像素比例：证明"窗口真的渲染出了东西"，而不是一张全黑图。
    lit_ratio: f32,
    mean_luma: f32,
    working_set_mib: f64,
    /// 设备模拟读数（验收门①）：机型名（`None` = 非设备步）。
    device: Option<String>,
    /// 实测设计分辨率（`preview_resolution`，切预设后 = 机型设计分辨率）。
    device_design: (u32, u32),
    /// 实测显示缩放档（设备像素 / 设计像素）。
    device_dpi: f32,
    /// 实测安全区四边内缩 [左,上,右,下]（机型上报口径，已按设计分辨率钳制）。
    device_safe: [f32; 4],
    /// 调试证据步：命中的断点位置（`path:line`；`None` = 没命中）。
    lua_pause: Option<String>,
    /// 调试证据步：截图后点「继续」是否真的回到运行（证明暂停/继续闭环）。
    lua_resumed: bool,
    /// 调试步：是否真的发过「单帧步进」请求（且之后仍停在暂停态）。
    lua_stepped: bool,
    file: Option<String>,
    error: Option<String>,
}

/// 真实窗口证据运行器（每帧被 `EditorApp::draw_frame` 推进一次）。
pub(crate) struct GuiEvidence {
    out_dir: PathBuf,
    steps: Vec<EvidenceStep>,
    index: usize,
    warmup: usize,
    waited: usize,
    requested: bool,
    records: Vec<CaptureRecord>,
    started: Instant,
    active_step: Option<EvidenceStep>,
    finished: bool,
    /// 准备阶段是否结束（打开场景 + 等启动资源导入跑完）。
    prepared: bool,
    /// 准备阶段实际等了多久（写进报告，避免"截图里还挂着导入进度窗"）。
    prepare_seconds: f32,
    /// 准备阶段经过的帧数：启动资源导入是在**首帧之后**才发起的，头几帧
    /// `progress.running` 还是 false，不能据此认定"已经空闲"。
    prepare_frames: u32,
    /// 准备阶段打开的场景（报告里点名，保证截图内容可追溯）。
    opened_scene: Option<String>,
    /// 准备完成时的布局文件快照（`<项目>/.cache/editor/layout.json`）。设备模拟步会
    /// 改 `preview_resolution`/`device_sim` 并触发自动落盘，收尾时把文件原样还回去，
    /// 保证证据运行不给工程留下"最后一台机型"的布局残留。
    layout_snapshot: Option<Vec<u8>>,
    layout_snapshot_path: Option<PathBuf>,
    /// 调试步是否已经点过一次「单帧步进」（每步只点一次）。
    stepped: bool,
    /// 准备完成时的设备模拟状态（收尾时一并还原）。
    saved_device_sim: crate::device_sim::DeviceSimState,
    saved_preview_resolution: (u32, u32),
    /// 调试证据步下的断点位置（`path:line`）；可由环境变量按工程覆写。
    breakpoint: (String, u32),
}

/// 解析 `RUSTLUA_EDITOR_EVIDENCE_BREAKPOINT=<路径:行号>`；路径非空且行号 > 0 才合法。
/// 用 `rsplit_once(':')` 以兼容 Windows 盘符路径（如 `D:/…/main.lua:10`）。
fn parse_evidence_breakpoint(raw: &str) -> Option<(String, u32)> {
    let (path, line) = raw.rsplit_once(':')?;
    let path = path.trim();
    match (path.is_empty(), line.trim().parse::<u32>()) {
        (false, Ok(line)) if line > 0 => Some((path.to_owned(), line)),
        _ => None,
    }
}

/// 调试证据步的断点位置：`RUSTLUA_EDITOR_EVIDENCE_BREAKPOINT=<路径:行号>`，
/// 缺省为 `examples/game_api/scripts/main.lua:15`。非法值回退默认值，
/// 不让一份错误的环境变量悄悄把证据变成"永远命不中"。
fn evidence_breakpoint() -> (String, u32) {
    std::env::var("RUSTLUA_EDITOR_EVIDENCE_BREAKPOINT")
        .ok()
        .and_then(|raw| parse_evidence_breakpoint(&raw))
        .unwrap_or_else(|| ("scripts/main.lua".to_owned(), 15_u32))
}

impl GuiEvidence {
    /// 从环境变量构造（未打开时返回 `None`，生产路径零开销——只有一个 `Option` 判断）。
    pub(crate) fn from_env() -> Option<Self> {
        let out_dir = std::env::var("RUSTLUA_EDITOR_GUI_EVIDENCE").ok()?;
        let warmup = std::env::var("RUSTLUA_EDITOR_GUI_EVIDENCE_WARMUP")
            .ok()
            .and_then(|raw| raw.parse::<usize>().ok())
            .filter(|value| *value > 0)
            .unwrap_or(20);
        let out_dir = PathBuf::from(out_dir);
        Some(Self {
            out_dir,
            steps: evidence_steps(),
            index: 0,
            warmup,
            waited: 0,
            requested: false,
            records: Vec::new(),
            started: Instant::now(),
            active_step: None,
            finished: false,
            prepared: false,
            prepare_seconds: 0.0,
            prepare_frames: 0,
            opened_scene: None,
            layout_snapshot: None,
            layout_snapshot_path: None,
            stepped: false,
            saved_device_sim: crate::device_sim::DeviceSimState::default(),
            saved_preview_resolution: (1280, 720),
            breakpoint: evidence_breakpoint(),
        })
    }

    /// 已跑完（`main` 用它决定退出码）。
    ///
    /// 失败判据有三条，缺一不可：
    /// 1. 没拿到图（`file` 为空或带 `error`）；
    /// 2. 图基本是黑的（`lit_ratio` 太低 = 窗口没渲染出内容）；
    /// 3. **实际 DPI 与请求不符**（写成 200% 的图其实是 150% 渲染的）。
    pub(crate) fn failed(&self) -> bool {
        self.records.iter().any(|record| {
            record.file.is_none()
                || record.error.is_some()
                || record.lit_ratio < 0.2
                || (record.measured_pixels_per_point - record.requested_pixels_per_point).abs()
                    > 0.01
                // 调试证据步：没命中断点 = 这条证据没证明任何东西。
                || (record.label.contains("lua-debugger") && record.lua_pause.is_none())
                || (record.label.contains("lua-debugger-step") && !record.lua_stepped)
        })
    }

    /// 产物目录（`main` 用它准备/清理归档目录）。
    pub(crate) fn output_dir(&self) -> &Path {
        &self.out_dir
    }

    /// 每帧推进一次。返回 `true` 表示已经请求关闭窗口。
    pub(crate) fn tick(&mut self, app: &mut EditorApp, context: &egui::Context) -> bool {
        if self.finished {
            return true;
        }
        // 准备阶段：先把场景打开、等启动时的资源导入跑完。
        //
        // 这一段是必需的：编辑器启动时会在后台导入整个工程的资源，**导入进度窗会盖住工作台**
        // （第一版证据的 200% DPI 截图里就是一块"导入资源 86%"的弹窗）。不等到它结束，
        // 归档的就是"启动瞬间"而不是"编辑器界面"。
        if !self.prepared {
            self.prepare(app, context);
            return false;
        }
        // 先把已经回传的截图收下来（egui 在请求之后的某一帧通过事件送回图像）。
        self.collect_screenshots(app, context);

        if self.index >= self.steps.len() {
            self.finish(app);
            return true;
        }
        if self.active_step.is_none() {
            let step = self.steps[self.index].clone();
            self.apply_step(app, context, &step);
            self.active_step = Some(step);
            self.stepped = false;
            self.waited = 0;
            self.requested = false;
            context.request_repaint();
            return false;
        }
        if !self.requested {
            let step = self.active_step.clone().expect("step");
            // 收敛帧：`set_pixels_per_point` 在下一次 pass 生效，而 `InnerSize` 是 eframe 用
            // **当时的** `pixels_per_point` 换算成物理像素的。两件事都要重发几帧才能同时落地，
            // 否则会出现"窗口按旧 DPI 定了尺寸、界面按新 DPI 排版"的错配。
            if self.waited < SETTLE_FRAMES {
                self.apply_step(app, context, &step);
            }
            self.waited += 1;
            if step.debugger_step && !self.stepped && app.play.is_paused() {
                app.debug_step_frame();
                self.stepped = true;
            }
            if self.waited >= SETTLE_FRAMES + self.warmup {
                context.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::UserData::new(
                    step.label.clone(),
                )));
                self.requested = true;
            }
            context.request_repaint();
            return false;
        }
        // 已经请求，等截图事件；再等若干帧仍没有就记一次失败，避免卡死。
        self.waited += 1;
        if self.waited > SETTLE_FRAMES + self.warmup + 120 {
            let step = self.active_step.clone().expect("step");
            self.records.push(CaptureRecord {
                label: step.label.clone(),
                requested_pixels_per_point: step.pixels_per_point,
                requested_inner_size: (step.inner_size.x, step.inner_size.y),
                measured_pixels_per_point: context.pixels_per_point(),
                measured_screen_pts: measured_screen_pts(context),
                play: step.play,
                view_3d: step.view_3d,
                assistant: step.assistant,
                ui_studio: step.ui_studio,
                game: step.game,
                shader_preset: step.shader_preset,
                shader_asset: step.shader_asset,
                image_size: (0, 0),
                lit_ratio: 0.0,
                mean_luma: 0.0,
                working_set_mib: working_set_mib(),
                device: step
                    .device
                    .and_then(|index| crate::device_sim::DEVICE_PRESETS.get(index))
                    .map(|preset| preset.name.to_owned()),
                device_design: app.preview_resolution,
                device_dpi: app.device_sim.dpi(),
                device_safe: app.display_canvas_config().safe_area,
                lua_pause: None,
                lua_resumed: false,
                lua_stepped: false,
                file: None,
                error: Some("截图事件在超时帧数内没有回传".to_owned()),
            });
            self.next_step(app);
        }
        context.request_repaint();
        false
    }

    /// 准备阶段：打开场景、等后台资源导入结束（最长等 180 秒，超时也继续并如实记录）。
    fn prepare(&mut self, app: &mut EditorApp, context: &egui::Context) {
        if app.document.current_scene.is_none() {
            let relative = std::env::var("RUSTLUA_EDITOR_EVIDENCE_SCENE")
                .unwrap_or_else(|_| "scenes/main.scene".to_owned());
            app.open_scene_resource(PathBuf::from(&relative));
            if app.document.current_scene.is_some() {
                self.opened_scene = Some(relative);
            } else {
                tracing::warn!(
                    target: "editor",
                    "[gui-evidence] 打开场景 {relative} 没有生效，状态={}",
                    app.status
                );
            }
        }
        let elapsed = self.started.elapsed().as_secs_f32();
        self.prepare_seconds = elapsed;
        self.prepare_frames += 1;
        // `start_resource_import` 在首帧末尾才发起，头几帧 `progress.running` 仍是 false；
        // 所以"空闲"要配合一个最小等待帧数，否则会在导入进度窗弹出前就开始截图。
        let waited_enough = self.prepare_frames >= 45;
        let idle = app.document.current_scene.is_some() && !app.progress.running;
        if waited_enough && idle {
            self.prepared = true;
            self.snapshot_layout(app);
            self.started = Instant::now();
            tracing::info!(
                target: "editor",
                "[gui-evidence] 准备完成（{elapsed:.1}s / {} 帧，场景={:?}），开始采集",
                self.prepare_frames,
                self.opened_scene
            );
        } else if elapsed > 180.0 {
            self.prepared = true;
            self.snapshot_layout(app);
            self.started = Instant::now();
            tracing::warn!(
                target: "editor",
                "[gui-evidence] 准备超时（{elapsed:.1}s），带着当前状态开始采集"
            );
        }
        context.request_repaint();
    }

    /// 准备完成时抓一次工程布局快照（文件字节 + 设备模拟状态），收尾时原样还原。
    /// 设备模拟步会改 `preview_resolution`/`device_sim` 并触发自动落盘，没有这份
    /// 快照的话，证据跑完工程布局会停在最后一台机型上。
    fn snapshot_layout(&mut self, app: &mut EditorApp) {
        self.saved_device_sim = app.device_sim;
        self.saved_preview_resolution = app.preview_resolution;
        let root = crate::util::strip_verbatim_prefix(&app.project.root);
        let path = editor::layout_path(&root);
        self.layout_snapshot = std::fs::read(&path).ok();
        self.layout_snapshot_path = Some(path);
    }

    /// 收尾：把设备模拟状态与布局文件还原为准备时的样子（防止证据运行污染工程）。
    fn restore_layout(&mut self, app: &mut EditorApp) {
        app.device_sim = self.saved_device_sim;
        app.preview_resolution = self.saved_preview_resolution;
        if let (Some(bytes), Some(path)) = (
            self.layout_snapshot.take(),
            self.layout_snapshot_path.take(),
        ) {
            let _ = std::fs::write(&path, bytes);
        }
    }

    fn apply_step(&mut self, app: &mut EditorApp, context: &egui::Context, step: &EvidenceStep) {
        context.set_pixels_per_point(step.pixels_per_point);
        context.send_viewport_cmd(egui::ViewportCommand::InnerSize(step.inner_size));
        app.scene_view_mode = if step.view_3d {
            crate::SceneViewMode::View3D
        } else {
            crate::SceneViewMode::View2D
        };
        // 设备模拟步：切到指定机型（设计分辨率/DPI/安全区/竖屏锁定一起生效）。
        // `game: true` 会在下面聚焦 Game 标签；窗口已按机型设计分辨率设置。
        if let Some(index) = step.device {
            app.apply_device_preset(Some(index));
        }
        // 2D/3D 步展示的是 Scene 页签：布局可能停在 Game/AI 页签（上一次证据或用户拖拽
        // 会把它持久化），不先聚焦就会拍到别的标签。Play/助手/UI Studio/Game 步各有
        // 自己的目标页签，不在这里抢焦点。
        if !step.play
            && !step.assistant
            && !step.ui_studio
            && !step.game
            && let Some(state) = app.dock_state.as_mut()
        {
            crate::dock::focus_tab(state, crate::dock::DockTab::Scene);
        }
        // M75-03：证据目录必须包含内置助手面板。面板可能被 View 菜单关掉过，
        // 先确保开关为真；标签不在树里则等本帧 `sync_visibility` 补回后再聚焦。
        if step.assistant {
            app.show_assistant_panel = true;
            if let Some(state) = app.dock_state.as_mut() {
                crate::dock::focus_tab(state, crate::dock::DockTab::Assistant);
            }
        }
        // M76-04：证据目录必须包含 UI Studio 面板。演示文档写进 `.cache/`（工程内相对
        // 路径、已在 .gitignore），不碰用户工程的 `ui/` 目录。
        if step.ui_studio {
            app.show_ui_studio = true;
            let root = crate::util::strip_verbatim_prefix(&app.project.root);
            let document = ".cache/gui_evidence/ui_studio.ui.json";
            let path = root.join(document);
            if !path.exists() {
                if let Some(parent) = path.parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                let _ = std::fs::write(&path, UI_STUDIO_DEMO_SPEC);
            }
            if app.ui_studio_panel.studio.is_none() {
                let mut studio = editor::ui_studio::UiStudio::new(root);
                match studio.open(document) {
                    Ok(()) => {
                        app.ui_studio_panel.document_input = document.to_owned();
                        app.ui_studio_panel.studio = Some(studio);
                    }
                    Err(error) => tracing::warn!(
                        target: "editor",
                        "[gui-evidence] 打开 UI Studio 演示文档失败：{error}"
                    ),
                }
            }
            // M80：标签可能刚补进树，聚焦请求挂给 `show_workspace`；属性面板据此
            // 切到内嵌的 UI 节点检查器，证据图里能看到这块联动。
            app.pending_ui_studio_focus = true;
            if let Some(state) = app.dock_state.as_mut() {
                crate::dock::focus_tab(state, crate::dock::DockTab::UiStudio);
            }
        }
        // 编辑期游戏画面预览：聚焦 Game 标签但**不 Play**（`step.play` 为假时下面的分支
        // 会确保退出 Play）。Game 与 Scene 同叶，聚焦即让 Scene 失活——正好证明画面由
        // Game 自己渲染，而不是蹭 Tab 还开着时 Scene 的那张纹理。
        if step.game {
            app.show_game_view = true;
            if let Some(state) = app.dock_state.as_mut() {
                crate::dock::focus_tab(state, crate::dock::DockTab::Game);
            }
        }
        // M99：资源面板选中一份 `.sgraph`，让属性面板显示它的就地预览。
        // 选工程里真实存在的那张（`project.toml` 挂的炎刃斩击），保证预览一定有内容。
        if step.shader_asset {
            app.show_inspector_panel = true;
            if let Some(state) = app.dock_state.as_mut() {
                crate::dock::focus_tab(state, crate::dock::DockTab::Inspector);
            }
            // 从**资源索引**里挑第一条 Shader Graph：属性面板的资源分支按索引入口匹配
            // （`entries().iter().find`），自己 join 一个路径与索引里的 `path` 未必逐字相等
            // （大小写/分隔符），那样会落到"资源信息不可用"。
            if app.selected_resource.is_none() {
                let pick = app
                    .resources
                    .entries()
                    .iter()
                    .find(|entry| {
                        entry.kind == rustlua_assets::resource_kind::ResourceKind::ShaderGraph
                    })
                    .map(|entry| entry.path.clone());
                match pick {
                    Some(path) => app.select_resource(path),
                    None => tracing::warn!(
                        target: "editor",
                        "[gui-evidence] 资源索引里没有 Shader Graph，属性面板预览证据可能为空"
                    ),
                }
            }
        }
        // M96：Shader Graph 标签 + 生成预设抽屉。抽屉的开关与参数初值都由面板自己维护，
        // 这里只负责"切过去并让它开着"——每帧都设一次，覆盖掉用户上次留下的关闭状态。
        if step.shader_preset {
            app.show_shader_graph = true;
            if let Some(state) = app.dock_state.as_mut() {
                crate::dock::focus_tab(state, crate::dock::DockTab::ShaderGraph);
            }
            if !app.shader_graph.preset_drawer_open() {
                app.shader_graph.toggle_preset_drawer_for_evidence();
            }
        }
        if step.debugger {
            app.lua_debug.open = true;
            app.show_game_view = true;
            if let Some(state) = app.dock_state.as_mut() {
                crate::dock::focus_tab(state, crate::dock::DockTab::Game);
            }
            // 默认 `scripts/main.lua:15` 是 `examples/game_api` 入口 `update()` 里的
            // `route.update()`：Play 启动后每个固定步都会执行，断点必中（第 8 行的 chunk
            // 加载发生在调试器武装之前）。其它工程用 `RUSTLUA_EDITOR_EVIDENCE_BREAKPOINT`
            // 指向自己的 `update()` 行（例如 M92-14/16/17 样例工程的第 10 行）。
            app.lua_debug
                .breakpoints
                .insert(crate::panels::lua_debugger::LuaBreakpoint {
                    path: self.breakpoint.0.clone(),
                    line: self.breakpoint.1,
                });
        }
        if step.play {
            if !app.is_playing() && app.document.current_scene.is_some() {
                app.play();
            }
        } else if app.is_playing() {
            app.stop();
        }
    }

    fn next_step(&mut self, app: &mut EditorApp) {
        if app.is_playing() {
            app.stop();
        }
        self.index += 1;
        self.active_step = None;
        self.waited = 0;
        self.requested = false;
    }

    fn collect_screenshots(&mut self, app: &mut EditorApp, context: &egui::Context) {
        let events = context.input(|input| input.raw.events.clone());
        for event in events {
            let egui::Event::Screenshot {
                image, user_data, ..
            } = event
            else {
                continue;
            };
            let label = user_data
                .data
                .as_ref()
                .and_then(|value| value.downcast_ref::<String>())
                .cloned()
                .unwrap_or_else(|| "screenshot".to_owned())
                .replace(['/', '\\', ':'], "_");
            let step = self.active_step.clone().unwrap_or_else(|| EvidenceStep {
                label: label.clone(),
                pixels_per_point: context.pixels_per_point(),
                inner_size: egui::vec2(0.0, 0.0),
                view_3d: false,
                play: app.is_playing(),
                assistant: false,
                ui_studio: false,
                game: false,
                shader_preset: false,
                shader_asset: false,
                device: None,
                debugger: false,
                debugger_step: false,
            });
            let (width, height) = (image.width() as u32, image.height() as u32);
            // 截图那一刻的**实测** DPI 与点尺寸：报告里的标签必须来自这里，而不是脚本的请求值。
            let measured_ppi = context.pixels_per_point();
            let measured_pts = measured_screen_pts(context);
            let mut lit = 0_usize;
            let mut luma_sum = 0.0_f64;
            let total = (width as usize * height as usize).max(1);
            let mut rgba = Vec::with_capacity(total * 4);
            for pixel in &image.pixels {
                let [r, g, b, a] = pixel.to_array();
                luma_sum +=
                    (0.2126 * f64::from(r) + 0.7152 * f64::from(g) + 0.0722 * f64::from(b)) / 255.0;
                if r > 8 || g > 8 || b > 8 {
                    lit += 1;
                }
                rgba.extend_from_slice(&[r, g, b, a]);
            }
            let mean_luma = (luma_sum / total as f64) as f32;
            let lit_ratio = lit as f32 / total as f32;
            // 设备模拟读数（验收门①）：截图那一刻从 app 实测，报告/清单直接可断言。
            // 设计分辨率 = `preview_resolution`（切预设后即机型分辨率）；显示缩放档 =
            // `device_sim.dpi()`；安全区四边 = `display_canvas_config().safe_area`。
            let device = step
                .device
                .and_then(|index| crate::device_sim::DEVICE_PRESETS.get(index))
                .map(|preset| preset.name.to_owned());
            let device_design = app.preview_resolution;
            let device_dpi = app.device_sim.dpi();
            let device_safe = app.display_canvas_config().safe_area;
            let lua_pause = if step.debugger {
                app.lua_debug.last_pause.as_ref().map(|pause| {
                    format!("{}:{}", pause.location.path.display(), pause.location.line)
                })
            } else {
                None
            };
            // 截图完成后点「继续」：真实窗口里验证暂停→继续闭环，并把结果写进报告。
            let lua_resumed = if step.debugger && app.play.is_paused() {
                app.debug_continue();
                !app.play.is_paused()
            } else {
                false
            };
            let file_name = format!("{:02}-{}.png", self.index + 1, label);
            let path = self.out_dir.join(&file_name);
            let error = match rustlua_render::texture::save_png_rgba8(&path, width, height, &rgba) {
                Ok(()) => None,
                Err(error) => Some(error.to_string()),
            };
            self.records.push(CaptureRecord {
                label: step.label.clone(),
                requested_pixels_per_point: step.pixels_per_point,
                requested_inner_size: (step.inner_size.x, step.inner_size.y),
                measured_pixels_per_point: measured_ppi,
                measured_screen_pts: measured_pts,
                play: step.play,
                view_3d: step.view_3d,
                assistant: step.assistant,
                ui_studio: step.ui_studio,
                game: step.game,
                shader_preset: step.shader_preset,
                shader_asset: step.shader_asset,
                image_size: (width, height),
                lit_ratio,
                mean_luma,
                working_set_mib: working_set_mib(),
                device,
                device_design,
                device_dpi,
                device_safe,
                lua_pause,
                lua_resumed,
                lua_stepped: step.debugger_step && self.stepped,
                file: error.as_ref().map_or(Some(file_name), |_| None),
                error,
            });
            self.next_step(app);
        }
    }

    fn finish(&mut self, app: &mut EditorApp) {
        if app.is_playing() {
            app.stop();
        }
        self.write_manifest(app);
        // 设备模拟状态与布局文件还原（见 `snapshot_layout`），随后关窗。
        self.restore_layout(app);
        self.finished = true;
    }

    fn write_manifest(&self, app: &mut EditorApp) {
        let profile = app.profiler.report();
        let mut text = String::new();
        text.push_str("=== RustLua editor GUI/GPU evidence (docs/55 阶段 0) ===\n");
        text.push_str(&format!(
            "profile={} os={} started_unix={}\n",
            if cfg!(debug_assertions) {
                "debug"
            } else {
                "release"
            },
            std::env::consts::OS,
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|elapsed| elapsed.as_secs())
                .unwrap_or_default()
        ));
        text.push_str(&format!(
            "windows={} wall_seconds={:.1} prepare_seconds={:.1} scene={}\n\n",
            self.records.len(),
            self.started.elapsed().as_secs_f32(),
            self.prepare_seconds,
            self.opened_scene.as_deref().unwrap_or("<未打开>")
        ));
        text.push_str(
            "note: pixels_per_point 是 egui 的 DPI 覆盖（等价于显示器缩放 100/150/200%），\n\
             \x20     不是操作系统设置本身；每张截图都带非黑像素比例，全黑图会被判定为失败。\n\n",
        );
        for record in &self.records {
            let settled = (record.measured_pixels_per_point - record.requested_pixels_per_point)
                .abs()
                <= 0.01;
            let device_text = record.device.as_ref().map_or_else(String::new, |name| {
                format!(
                    " device={name} design={}x{} dpi={} safe=[{},{},{},{}]",
                    record.device_design.0,
                    record.device_design.1,
                    record.device_dpi,
                    record.device_safe[0],
                    record.device_safe[1],
                    record.device_safe[2],
                    record.device_safe[3],
                )
            });
            let lua_text = match (&record.lua_pause, record.lua_resumed) {
                (Some(pause), resumed) => format!(
                    " lua={pause} resumed={resumed} stepped={}",
                    record.lua_stepped
                ),
                (None, _) => String::new(),
            };
            text.push_str(&format!(
                "{:<28} req_ppi={:<4} act_ppi={:<4} req={:.0}x{:.0} screen={:.0}x{:.0} play={:<5} 3d={:<5} assistant={:<5} studio={:<5} game={:<5} image={}x{} lit={:.3} luma={:.3} ws={:.1}MiB{}{}{}\n",
                record.label,
                record.requested_pixels_per_point,
                record.measured_pixels_per_point,
                record.requested_inner_size.0,
                record.requested_inner_size.1,
                record.measured_screen_pts.0,
                record.measured_screen_pts.1,
                record.play,
                record.view_3d,
                record.assistant,
                record.ui_studio,
                record.game,
                record.image_size.0,
                record.image_size.1,
                record.lit_ratio,
                record.mean_luma,
                record.working_set_mib,
                device_text,
                lua_text,
                record.file.clone().unwrap_or_else(|| format!(
                    "FAILED{}: {}",
                    if settled { "" } else { "(DPI 未收敛)" },
                    record.error.clone().unwrap_or_default()
                ))
            ));
        }
        text.push_str(&format!(
            "\nframe_samples={} panels={} commands={}\n",
            profile.frame_samples,
            profile.panels.len(),
            profile.commands.len()
        ));
        text.push_str(&profile.to_text());
        let failed = self.records.iter().filter(|r| r.file.is_none()).count();
        text.push_str(&format!(
            "\ncaptures={} failed={} result={}\n",
            self.records.len(),
            failed,
            if failed == 0 { "ok" } else { "FAILED" }
        ));

        if let Err(error) = fs::create_dir_all(&self.out_dir) {
            tracing::error!(target: "editor", "[gui-evidence] 创建目录失败 {}: {error}", self.out_dir.display());
            return;
        }
        let _ = fs::write(self.out_dir.join("summary.txt"), &text);
        let _ = fs::write(self.out_dir.join("manifest.json"), self.manifest_json());
        tracing::info!(
            target: "editor",
            "[gui-evidence] 采集 {} 张截图，失败 {}，报告={}",
            self.records.len(),
            failed,
            self.out_dir.display()
        );
    }

    fn manifest_json(&self) -> String {
        let captures: Vec<serde_json::Value> = self
            .records
            .iter()
            .map(|record| {
                serde_json::json!({
                    "label": record.label,
                    "requested_pixels_per_point": record.requested_pixels_per_point,
                    "measured_pixels_per_point": record.measured_pixels_per_point,
                    "requested_inner_size_pts": [record.requested_inner_size.0, record.requested_inner_size.1],
                    "measured_screen_pts": [record.measured_screen_pts.0, record.measured_screen_pts.1],
                    "play": record.play,
                    "view_3d": record.view_3d,
                    "assistant": record.assistant,
                    "ui_studio": record.ui_studio,
                    "game": record.game,
                    "shader_preset": record.shader_preset,
                    "shader_asset": record.shader_asset,
                    "image_size": [record.image_size.0, record.image_size.1],
                    "lit_ratio": record.lit_ratio,
                    "mean_luma": record.mean_luma,
                    "working_set_mib": record.working_set_mib,
                    "device": record.device,
                    "device_design": [record.device_design.0, record.device_design.1],
                    "device_dpi": record.device_dpi,
                    "device_safe": record.device_safe,
                    "file": record.file,
                    "error": record.error,
                })
            })
            .collect();
        serde_json::to_string_pretty(&serde_json::json!({
            "kind": "docs55-phase0-gui-evidence",
            "os": std::env::consts::OS,
            "profile": if cfg!(debug_assertions) { "debug" } else { "release" },
            "scene": self.opened_scene,
            "prepare_seconds": self.prepare_seconds,
            "wall_seconds": self.started.elapsed().as_secs_f32(),
            "captures": captures,
        }))
        .unwrap_or_else(|error| format!("{{\"error\":\"{error}\"}}"))
    }
}

/// 采集脚本：3 档 DPI × 3 档窗口尺寸（含 2D 与 3D），外加一次 Play 下的内嵌预览、
/// 一次**未 Play 的 Game 标签**（编辑期游戏画面预览）、助手面板与 UI Studio，
/// 以及 6 台机型预设的设备模拟验收步（见 [`crate::device_sim::DEVICE_PRESETS`]）。
fn evidence_steps() -> Vec<EvidenceStep> {
    let mut steps = Vec::new();
    for pixels_per_point in [1.0_f32, 1.5, 2.0] {
        for (width, height) in [(1280.0_f32, 720.0_f32), (1024.0, 700.0), (1600.0, 900.0)] {
            steps.push(EvidenceStep {
                label: format!("dpi{pixels_per_point}-{width:.0}x{height:.0}-2d"),
                pixels_per_point,
                inner_size: egui::vec2(width, height),
                view_3d: false,
                play: false,
                assistant: false,
                ui_studio: false,
                game: false,
                shader_preset: false,
                shader_asset: false,
                device: None,
                debugger: false,
                debugger_step: false,
            });
        }
    }
    steps.push(EvidenceStep {
        label: "dpi1.5-1280x720-3d".to_owned(),
        pixels_per_point: 1.5,
        inner_size: egui::vec2(1280.0, 720.0),
        view_3d: true,
        play: false,
        assistant: false,
        ui_studio: false,
        game: false,
        shader_preset: false,
        shader_asset: false,
        device: None,
        debugger: false,
        debugger_step: false,
    });
    steps.push(EvidenceStep {
        label: "dpi1.5-1280x720-play".to_owned(),
        pixels_per_point: 1.5,
        inner_size: egui::vec2(1280.0, 720.0),
        view_3d: false,
        play: true,
        assistant: false,
        ui_studio: false,
        game: false,
        shader_preset: false,
        shader_asset: false,
        device: None,
        debugger: false,
        debugger_step: false,
    });
    // M75-03 验收门 3：同一份真实窗口证据里必须有一张**助手面板**截图。
    // 放在最后：切到助手标签后不再回到属性，不影响前面各步的默认观感。
    steps.push(EvidenceStep {
        label: "dpi1.5-1280x720-assistant".to_owned(),
        pixels_per_point: 1.5,
        inner_size: egui::vec2(1280.0, 720.0),
        view_3d: false,
        play: false,
        assistant: true,
        ui_studio: false,
        game: false,
        shader_preset: false,
        shader_asset: false,
        device: None,
        debugger: false,
        debugger_step: false,
    });
    // M76-04 验收门：UI Studio 的面板/画布必须在**真实窗口**里留下一张 PNG。
    // 放在助手之后：切到 UI Studio 标签会关掉助手标签的观感，前面各步不受影响。
    steps.push(EvidenceStep {
        label: "dpi1.5-1280x720-ui-studio".to_owned(),
        pixels_per_point: 1.5,
        inner_size: egui::vec2(1280.0, 720.0),
        view_3d: false,
        play: false,
        assistant: false,
        ui_studio: true,
        game: false,
        shader_preset: false,
        shader_asset: false,
        device: None,
        debugger: false,
        debugger_step: false,
    });
    // 编辑期游戏画面预览：Game 标签在**不 Play** 时也必须画出当前场景。追加在末尾，
    // 前面各步的截图序号（归档文档里按序号引用）保持不变。
    steps.push(EvidenceStep {
        label: "dpi1.5-1280x720-edit-game".to_owned(),
        pixels_per_point: 1.5,
        inner_size: egui::vec2(1280.0, 720.0),
        view_3d: false,
        play: false,
        assistant: false,
        ui_studio: false,
        game: true,
        shader_preset: false,
        shader_asset: false,
        device: None,
        debugger: false,
        debugger_step: false,
    });
    // M92-03 阶段 4：真实窗口里的 Lua 断点命中证据（Play + 断点 + 面板 + 继续）。
    // 放在最后：它会让 Play 停在一帧上，后续步骤不受影响。
    steps.push(EvidenceStep {
        label: "dpi1.5-1280x720-lua-debugger".to_owned(),
        pixels_per_point: 1.5,
        inner_size: egui::vec2(1280.0, 720.0),
        view_3d: false,
        play: true,
        assistant: false,
        ui_studio: false,
        game: true,
        shader_preset: false,
        shader_asset: false,
        device: None,
        debugger: true,
        debugger_step: false,
    });
    // M92-03 阶段 4：真实窗口里的「单帧步进」——命中后点一次步进，仍停在暂停态。
    steps.push(EvidenceStep {
        label: "dpi1.5-1280x720-lua-debugger-step".to_owned(),
        pixels_per_point: 1.5,
        inner_size: egui::vec2(1280.0, 720.0),
        view_3d: false,
        play: true,
        assistant: false,
        ui_studio: false,
        game: true,
        shader_preset: false,
        shader_asset: false,
        device: None,
        debugger: true,
        debugger_step: true,
    });
    // M96：Shader 面板 + 生成预设抽屉必须有一张真窗口证据——这条流程的价值全在
    // "滑块摆在哪、按钮点得到"，单测证明不了排版。放在设备模拟之前。
    steps.push(EvidenceStep {
        label: "dpi1.5-1280x720-shader-preset".to_owned(),
        pixels_per_point: 1.5,
        inner_size: egui::vec2(1280.0, 720.0),
        view_3d: false,
        play: false,
        assistant: false,
        ui_studio: false,
        game: false,
        shader_preset: true,
        shader_asset: false,
        device: None,
        debugger: false,
        debugger_step: false,
    });
    // M99：属性面板里的 `.sgraph` 就地预览。选中资源 → 属性面板显示预览图与模板说明。
    steps.push(EvidenceStep {
        label: "dpi1.5-1280x720-shader-asset".to_owned(),
        pixels_per_point: 1.5,
        inner_size: egui::vec2(1280.0, 720.0),
        view_3d: false,
        play: false,
        assistant: false,
        ui_studio: false,
        game: false,
        shader_preset: false,
        shader_asset: true,
        device: None,
        debugger: false,
        debugger_step: false,
    });
    // 设备模拟验收门①：每台机型预设留一张真实窗口截图（Game 标签、不 Play）。
    // 窗口尺寸 = 机型设计分辨率（Game 视图按机型 letterbox + 安全区覆盖层），
    // 报告里带三项读数（design/dpi/safe），验收不用人肉改窗口。
    for (index, preset) in crate::device_sim::DEVICE_PRESETS.iter().enumerate() {
        let (width, height) = preset.resolution;
        steps.push(EvidenceStep {
            label: format!("device-{}-{width}x{height}", preset.name),
            pixels_per_point: 1.0,
            inner_size: egui::vec2(width as f32, height as f32),
            view_3d: false,
            play: false,
            assistant: false,
            ui_studio: false,
            game: true,
            shader_preset: false,
            shader_asset: false,
            device: Some(index),
            debugger: false,
            debugger_step: false,
        });
    }
    steps
}

/// UI Studio 证据步骤加载的演示文档（写进工程 `.cache/`，不污染 `ui/`）。
const UI_STUDIO_DEMO_SPEC: &str = r##"{
  "spec_version": 1,
  "document": {"kind": "widget", "name": "gui_evidence"},
  "tokens": {"color.surface": "#101014", "color.accent": "#d09040"},
  "styles": {},
  "root": {
    "key": "root",
    "type": "panel",
    "layout": {"anchor": "center", "size": [640.0, 360.0]},
    "children": [
      {
        "key": "title",
        "type": "text",
        "text": "UI Studio",
        "layout": {"anchor": "top_center", "size": [320.0, 48.0]}
      },
      {
        "key": "buy",
        "type": "button",
        "text": "Buy",
        "layout": {"anchor": "center", "size": [160.0, 48.0]},
        "events": {"click": "shop.buy"}
      }
    ]
  }
}
"##;

// ---------------------------------------------------------------------------
// 长会话 soak
// ---------------------------------------------------------------------------
/// 一次内存采样。
///
/// 除了进程工作集，还记 **egui 纹理账**（数量 / 字节）：长会话里"内存阶跃"最常见的来源
/// 就是纹理缓存（Scene View 离屏目标、资源缩略图、Play 预览），把它一起量下来，
/// 报告才说得清"涨的是谁"而不是只有一条总曲线。
#[derive(Clone, Debug)]
struct SoakSample {
    elapsed_seconds: f32,
    working_set_mib: f64,
    egui_textures: usize,
    egui_texture_bytes: usize,
    playing: bool,
    frames: u64,
    entities: usize,
    undo_entries: usize,
    console_lines: usize,
    /// 截至本采样点做过的负载轮数（未开负载时恒为 0）。
    /// 放在采样里而不是只看总数：**内存台阶要和负载对齐**才能归因，
    /// 只有总计数就分不出"涨在第 40 分钟"是导入造成的还是缓存造成的。
    churn_rounds: u64,
}

/// 真实窗口长会话 soak：循环 Play/Stop + 编辑 + 资源刷新，定时采样内存。
pub(crate) struct GuiSoak {
    out_dir: PathBuf,
    duration: Duration,
    play_seconds: Duration,
    /// 每段 Stop 之后停多久再进下一次 Play（`0` = 与旧归档同构，idle 那一行取不到样本）。
    idle_seconds: Duration,
    step_seconds: Duration,
    started: Instant,
    last_sample: Instant,
    playing_since: Option<Instant>,
    /// 本次 Stop 的时刻（空闲间隔用它算）。
    idle_since: Option<Instant>,
    samples: Vec<SoakSample>,
    /// Play 阶段的逐帧耗时（读的是上一帧，见 `EditorProfiler::last_frame_ms`）。
    play_frame_ms: Vec<f32>,
    /// 非 Play 阶段（编辑/空闲）的逐帧耗时——**对照用**：Play 的毫秒里本来就有多少属于编辑器帧。
    idle_frame_ms: Vec<f32>,
    /// 进入 Play 时的面板累计读数（停止时做差，才拿得到"Play 期间"各面板花了多少）。
    panels_at_play_start: Option<BTreeMap<String, (f64, u64)>>,
    /// 历次 Play 阶段的面板耗时合计（`total_ms`）与真实记录条数。
    play_panel_totals: BTreeMap<String, (f64, u64)>,
    frames: u64,
    play_cycles: u64,
    finished: bool,
    failed: bool,
    /// 是否已经完成准备（打开文档）。
    prepared: bool,
    /// M27-03 验收 1 的负载：设了 `RUSTLUA_EDITOR_SOAK_CHURN_SECONDS` 才开。
    /// 没设时 soak 的行为与 docs/55 阶段 0 逐字一致（Play/Stop + 采样），
    /// 这条开关不进入生产路径，也不改变既有归档的可比性。
    churn: Option<ChurnLoad>,
}

/// soak 的编辑负载运行态（M27-03 验收 1：dock 重排 + 拖放导入）。
///
/// 为什么必须**带负载**跑：docs/55 阶段 0 那两档 soak 只循环 Play/Stop，测的是"挂机不动会不会漏"。
/// M27 新加的面板重排、拖放导入、浮动窗增删都发生在**编辑路径**上，空转 soak 一条都碰不到——
/// "≥2h 无增长"如果不含这些动作，就等于没测本期。
struct ChurnLoad {
    /// 每做一轮负载的间隔（一轮 = 一次 dock 重排 + 一次可选的拖放导入）。
    every: Duration,
    /// 上一轮负载的时刻。
    last: Instant,
    /// 每几轮做一次拖放导入（dock 重排每轮都做）。
    drop_every: u64,
    /// 拖放导入的源文件：必须是**工程外**的真实纹理（工程内的文件走"只引用不复制"，
    /// 那条路径压不到复制入库与缩略图）。在准备阶段一次性定好。
    source: Option<PathBuf>,
    /// 上一轮导入留在工程里的副本。它会在**下一轮**开头删掉，而不是当轮删：
    /// 入库是后台任务，当轮删除等于专测"导入被文件消失打断"那条错误路径。
    pending_copy: Option<PathBuf>,
    rounds: u64,
    dock_churns: u64,
    drop_imports: u64,
    drop_cleanups: u64,
    /// 负载返回"跳过…"的次数——非零说明负载在空转，报告要显眼地标出来。
    skipped: u64,
    /// 最近 12 条负载返回值，进报告（证明"确实在动"而不是只加了一个计数器）。
    recent: Vec<String>,
}

impl GuiSoak {
    pub(crate) fn from_env() -> Option<Self> {
        let seconds = std::env::var("RUSTLUA_EDITOR_SOAK")
            .ok()
            .and_then(|raw| raw.parse::<u64>().ok())
            .filter(|value| *value > 0)?;
        let play_seconds = std::env::var("RUSTLUA_EDITOR_SOAK_PLAY_SECONDS")
            .ok()
            .and_then(|raw| raw.parse::<u64>().ok())
            .filter(|value| *value > 0)
            .unwrap_or(2);
        // 空闲段默认 0 秒：Stop 之后下一帧就重新 Play，与 docs/55 阶段 0 那两档归档的
        // Play 占空比逐字一致。要"Play vs 非 Play"的对照读数才显式设这一档。
        let idle_seconds = std::env::var("RUSTLUA_EDITOR_SOAK_IDLE_SECONDS")
            .ok()
            .and_then(|raw| raw.parse::<u64>().ok())
            .filter(|value| *value > 0)
            .unwrap_or(0);
        let step_seconds = std::env::var("RUSTLUA_EDITOR_SOAK_STEP_SECONDS")
            .ok()
            .and_then(|raw| raw.parse::<u64>().ok())
            .filter(|value| *value > 0)
            .unwrap_or(1);
        let out_dir = std::env::var("RUSTLUA_EDITOR_GUI_EVIDENCE")
            .map(PathBuf::from)
            .unwrap_or_else(|_| std::env::temp_dir().join("rustlua-editor-soak"));
        // 负载是**可选**的：没设 CHURN_SECONDS 时 soak 的采样与 Play/Stop 节奏和 docs/55 阶段 0
        // 的既有归档同构（报告里多一列恒为 0 的 churn_rounds，是为了让"没带负载"这件事
        // 在数据里可见，而不是要读者去猜），也不会把编辑动作混进一条本来只测挂机的曲线里。
        let churn = std::env::var("RUSTLUA_EDITOR_SOAK_CHURN_SECONDS")
            .ok()
            .and_then(|raw| raw.parse::<u64>().ok())
            .filter(|value| *value > 0)
            .map(|every| ChurnLoad {
                every: Duration::from_secs(every),
                last: Instant::now(),
                drop_every: std::env::var("RUSTLUA_EDITOR_SOAK_DROP_EVERY")
                    .ok()
                    .and_then(|raw| raw.parse::<u64>().ok())
                    .filter(|value| *value > 0)
                    .unwrap_or(1),
                // 在准备阶段（已经知道工程根）再定源文件。
                source: None,
                pending_copy: None,
                rounds: 0,
                dock_churns: 0,
                drop_imports: 0,
                drop_cleanups: 0,
                skipped: 0,
                recent: Vec::new(),
            });
        Some(Self {
            out_dir,
            duration: Duration::from_secs(seconds),
            play_seconds: Duration::from_secs(play_seconds),
            idle_seconds: Duration::from_secs(idle_seconds),
            step_seconds: Duration::from_secs(step_seconds),
            started: Instant::now(),
            last_sample: Instant::now(),
            playing_since: None,
            idle_since: None,
            samples: Vec::new(),
            play_frame_ms: Vec::new(),
            idle_frame_ms: Vec::new(),
            panels_at_play_start: None,
            play_panel_totals: BTreeMap::new(),
            frames: 0,
            play_cycles: 0,
            finished: false,
            failed: false,
            prepared: false,
            churn,
        })
    }

    pub(crate) fn failed(&self) -> bool {
        self.failed
    }

    /// 产物目录（`main` 用它报出归档位置）。
    pub(crate) fn output_dir(&self) -> &Path {
        &self.out_dir
    }

    /// 每帧推进一次。返回 `true` 表示已经请求关闭窗口。
    pub(crate) fn tick(&mut self, app: &mut EditorApp, context: &egui::Context) -> bool {
        if self.finished {
            return true;
        }
        self.frames += 1;
        let now = Instant::now();
        if !self.prepared {
            // 长会话需要一个打开的文档：没有就自己打开默认场景（soak 的语义是"编辑器开着
            // 一直用"，而不是"空窗口挂着"）。
            if app.document.current_scene.is_none() {
                let relative = std::env::var("RUSTLUA_EDITOR_EVIDENCE_SCENE")
                    .unwrap_or_else(|_| "scenes/main.scene".to_owned());
                app.open_scene_resource(PathBuf::from(&relative));
                if app.document.current_scene.is_none() {
                    tracing::error!(
                        target: "editor",
                        "[soak] 无法打开场景 {relative}（状态={}），终止 soak",
                        app.status
                    );
                    self.failed = true;
                    self.finish(app);
                    return true;
                }
                tracing::info!(target: "editor", "[soak] 已打开场景 {relative}");
            }
            if let Some(load) = &mut self.churn {
                load.source = find_external_drop_source(&app.project.root);
                match &load.source {
                    Some(path) => tracing::info!(
                        target: "editor",
                        "[soak] 拖放负载源（工程外）={}",
                        path.display()
                    ),
                    None => tracing::warn!(
                        target: "editor",
                        "[soak] 没找到工程外的纹理：负载只做 dock 重排，不含拖放导入"
                    ),
                }
            }
            self.prepared = true;
            self.last_sample = now;
        }
        // Play / Stop / 空闲三段循环。
        let transition = match play_cycle_step(
            self.playing_since,
            self.idle_since,
            now,
            self.play_seconds,
            self.idle_seconds,
        ) {
            PlayCycleStep::Running | PlayCycleStep::HoldIdle => false,
            PlayCycleStep::StartPlay => {
                app.play();
                if app.is_playing() {
                    self.playing_since = Some(now);
                    self.idle_since = None;
                    self.panels_at_play_start = Some(panel_totals(app));
                    true
                } else {
                    // Play 起不来（例如坏场景）：下一帧照旧再试，节奏与引入空闲段之前一致。
                    false
                }
            }
            PlayCycleStep::StopPlay => {
                // 先按"进 Play 时的读数"做差，把这一段 Play 的面板耗时并进累计表，再 Stop
                // （`app.stop()` 自己会收尾若干帧，放在后面会把那部分算到 Play 头上）。
                let end = panel_totals(app);
                if let Some(start) = self.panels_at_play_start.take() {
                    accumulate_panel_totals(&mut self.play_panel_totals, &start, &end);
                }
                app.stop();
                self.playing_since = None;
                self.idle_since = Some(now);
                self.play_cycles += 1;
                true
            }
        };
        // 逐帧耗时按阶段归桶（读的是上一帧：本帧的 `end_frame` 还没跑）。
        // Play 与非 Play 必须分开——混在一起的 p95 分不清"Play 慢"还是"编辑器本来就慢"。
        // 切换帧跳过：那一帧的读数属于**上一个**阶段，塞进新阶段就是串味的样本
        // （`idle_seconds=0` 时每个 idle 样本都是这种，整行会成假数据）。
        if !transition {
            let frame_ms = app.profiler.last_frame_ms();
            if app.is_playing() {
                push_frame_sample(&mut self.play_frame_ms, frame_ms);
            } else {
                push_frame_sample(&mut self.idle_frame_ms, frame_ms);
            }
        }
        self.run_churn_round(app, now);
        // 采样：内存 + 会话级计数（历史深度、日志行数、实体数）。
        if now.duration_since(self.last_sample) >= self.step_seconds {
            self.last_sample = now;
            let entities = scene_entity_count(app);
            let console_lines = app.log_sink.len();
            let (egui_textures, egui_texture_bytes) = {
                let manager = context.tex_manager();
                let manager = manager.read();
                (
                    manager.num_allocated(),
                    manager
                        .allocated()
                        .map(|(_, meta)| meta.bytes_used())
                        .sum::<usize>(),
                )
            };
            self.samples.push(SoakSample {
                elapsed_seconds: self.started.elapsed().as_secs_f32(),
                working_set_mib: working_set_mib(),
                egui_textures,
                egui_texture_bytes,
                playing: app.is_playing(),
                frames: self.frames,
                entities,
                undo_entries: app.history.undo_len(),
                console_lines,
                churn_rounds: self.churn.as_ref().map_or(0, |load| load.rounds),
            });
            // **增量落盘**：8 小时这一档如果被外部打断（关窗、机器重启、会话结束），
            // 只在结束时写报告就等于"什么都没留下"。每 12 个采样重写一次，`complete` 字段
            // 明确标记这次落盘是中途快照还是最终报告——半份真实数据比一份完美但没有的数据有用。
            if self.samples.len().is_multiple_of(12) {
                self.write_report(app, false);
            }
        }
        if self.started.elapsed() >= self.duration {
            self.finish(app);
            return true;
        }
        context.request_repaint();
        false
    }

    /// 做一轮 M27-03 验收 1 的编辑负载：一次 dock 重排，外加每 `drop_every` 轮一次
    /// "拖放导入 → 撤销建实体 → （下一轮开头）删掉副本"。
    ///
    /// 为什么导入要撤销、副本要删：泄漏问的是"**同一份工作**重复上百次会不会留住内存"。
    /// 每轮真留一个新文件，资源库、缩略图与 `.cache` 就随轮数单调变大，那条曲线量到的是
    /// "资产变多"而不是"重复工作"，谷值判据当场失去意义。撤销建实体那一步（导入本身是
    /// 文件系统动作、不进历史）再加下一轮的删副本，把工程大小钉成常量，同时把
    /// "复制入库 → 分配 GUID → 后台导入 → 建实体 → 撤销 → 删除 → 依赖重算"整条链每轮跑通。
    fn run_churn_round(&mut self, app: &mut EditorApp, now: Instant) {
        let Some(load) = &mut self.churn else {
            return;
        };
        if now.duration_since(load.last) < load.every {
            return;
        }
        load.last = now;
        load.rounds += 1;
        let round = load.rounds;
        let mut notes: Vec<String> = Vec::new();

        // 1) dock 重排：走 `DockState` 的真实变更 API，与鼠标拖拽改的是同一棵树
        //    （但它不是真实鼠标，这点在 `dock::churn` 的文档注释里写明）。
        //    步号从 0 起：六步里第一步必须是"把控制台拆出去"，从 1 起会让第 1 轮
        //    直接落在"跳过：控制台不在浮动窗口里"上，报告里那条 skipped 就永远是 1。
        let dock_note = match app.dock_state.as_mut() {
            Some(state) => crate::dock::churn(state, (round - 1) as usize),
            None => "跳过：dock 树正被表面绘制借走".to_owned(),
        };
        if dock_note.starts_with("跳过") {
            load.skipped += 1;
        } else {
            load.dock_churns += 1;
        }
        notes.push(dock_note);

        // 2) 拖放导入：只在轮到它、且准备阶段找到了工程外源文件时做。
        let source = if round.is_multiple_of(load.drop_every) {
            load.source.clone()
        } else {
            None
        };
        if let Some(source) = source {
            if let Some(previous) = load.pending_copy.take() {
                match fs::remove_file(&previous) {
                    Ok(()) => {
                        // 删除不需要单独再刷一次：紧随其后的导入自带后台重扫，
                        // `reconcile` 会把已经消失的文件从数据库里剪掉。
                        load.drop_cleanups += 1;
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                    Err(error) => notes.push(format!("跳过：删不掉上一轮的副本 {error}")),
                }
            }
            // Play 期间文档只读、导入会被拒绝，所以先停（这一停是真实动作，计入循环数）。
            if app.is_playing() {
                app.stop();
                self.playing_since = None;
                self.play_cycles += 1;
            }
            // 预测落点：`target_path` 按重名递增，而本轮已经删掉上一轮的副本，名字会重新
            // 可用，于是每轮都往同一路径写同一份内容——工程大小因此是常量。
            let target = crate::dnd::target_path(&app.project.root, &source);
            let entities_before = scene_entity_count(app);
            let note = app.ingest_and_spawn(std::slice::from_ref(&source), None);
            if note.contains("未导入任何文件") || note.starts_with("播放模式下") {
                load.skipped += 1;
            } else {
                load.drop_imports += 1;
                load.pending_copy = Some(target);
                // 只有**真建出实体**才撤销：撤销一次没落地的动作等于弹掉历史里别人的改动。
                if scene_entity_count(app) > entities_before {
                    app.undo();
                }
            }
            let name = source
                .file_name()
                .map_or_else(|| "?".to_owned(), |raw| raw.to_string_lossy().into_owned());
            notes.push(format!("导入 {name}：{note}"));
        }

        for note in notes {
            if load.recent.len() >= 12 {
                load.recent.remove(0);
            }
            load.recent.push(note);
        }
    }

    fn finish(&mut self, app: &mut EditorApp) {
        if app.is_playing() {
            app.stop();
        }
        self.write_report(app, true);
        self.finished = true;
    }

    /// 报告的核心是**趋势**：前 10% 采样的均值对后 10% 的均值。
    ///
    /// `complete = false` 时是**中途快照**（长会话被外部打断也留下可分析的数据）。
    fn write_report(&self, app: &mut EditorApp, complete: bool) {
        let profile = app.profiler.report();
        let mut text = String::new();
        text.push_str("=== RustLua editor soak (docs/55 阶段 0 / §3.2 长会话) ===\n");
        text.push_str(&format!(
            "profile={} os={} requested_seconds={} samples={} frames={} play_cycles={} complete={}\n\
             cadence: play_seconds={} idle_seconds={} step_seconds={}\n\n",
            if cfg!(debug_assertions) { "debug" } else { "release" },
            std::env::consts::OS,
            self.duration.as_secs(),
            self.samples.len(),
            self.frames,
            self.play_cycles,
            complete,
            self.play_seconds.as_secs(),
            self.idle_seconds.as_secs(),
            self.step_seconds.as_secs()
        ));
        if let Some(load) = &self.churn {
            text.push_str(&format!(
                "churn: every_seconds={} drop_every_rounds={} rounds={} dock_churns={} \
                 drop_imports={} drop_cleanups={} skipped={} source={}\n\
                 \x20     rounds/dock_churns/drop_imports 是负载**已做量**：内存台阶要对着这三条线归因；\n\
                 \x20     skipped>0 表示该轮被 Play 锁定或树状态拒绝，负载在空转，曲线不能读成『重排过这么多遍』。\n",
                load.every.as_secs(),
                load.drop_every,
                load.rounds,
                load.dock_churns,
                load.drop_imports,
                load.drop_cleanups,
                load.skipped,
                load.source.as_ref().map_or_else(
                    || "（没找到工程外源文件）".to_owned(),
                    |path| path.display().to_string()
                )
            ));
        }
        text.push_str(
            "note: working_set 是**真实进程工作集**（Windows GetProcessMemoryInfo）；\n\
             \x20     egui_tex/tex_MiB 是 egui 纹理账（数量 / 字节），用于归因内存阶跃；\n\
             \x20     判据看**各窗口的谷值趋势**（窗口 8 段取 min）与首尾均值差，而不是单点绝对值：\n\
             \x20     缓存式锯齿会让均值上下跳，但谷值不抬升；真泄漏会让谷值抬升。\n\n",
        );
        text.push_str(
            "seconds\tworking_set_mib\tegui_tex\ttex_MiB\tplaying\tframes\tentities\tundo\tconsole\tchurn_rounds\n",
        );
        for sample in &self.samples {
            text.push_str(&format!(
                "{:.0}\t{:.1}\t{}\t{:.1}\t{}\t{}\t{}\t{}\t{}\t{}\n",
                sample.elapsed_seconds,
                sample.working_set_mib,
                sample.egui_textures,
                sample.egui_texture_bytes as f64 / (1024.0 * 1024.0),
                sample.playing,
                sample.frames,
                sample.entities,
                sample.undo_entries,
                sample.console_lines,
                sample.churn_rounds
            ));
        }
        let (head, tail) = window_means(&self.samples);
        let growth = tail - head;
        text.push_str(&format!(
            "\nhead_mean_mib={head:.1} tail_mean_mib={tail:.1} growth_mib={growth:.1}\n"
        ));
        // **谷值趋势**：把整段按时长切成 8 个窗口，各取 min/p50/max。
        // 锯齿（缓存涨落）会让均值乱跳而谷值平稳；持续泄漏会让谷值抬升——
        // 这才是 docs/55 §3.2「8 小时无持续内存增长」该看的那条线。
        let windows = memory_windows(&self.samples, 8);
        text.push_str("\nwindow\tmin_mib\tp50_mib\tmax_mib\ttex_min_MiB\ttex_max_MiB\n");
        for (index, window) in windows.iter().enumerate() {
            text.push_str(&format!(
                "{}\t{:.1}\t{:.1}\t{:.1}\t{:.1}\t{:.1}\n",
                index + 1,
                window.min_mib,
                window.p50_mib,
                window.max_mib,
                window.min_texture_mib,
                window.max_texture_mib
            ));
        }
        if let (Some(first), Some(last)) = (windows.first(), windows.last()) {
            let trough_growth = last.min_mib - first.min_mib;
            let amplitude = windows
                .iter()
                .map(|window| window.max_mib - window.min_mib)
                .fold(0.0_f64, f64::max);
            text.push_str(&format!(
                "trough_first_mib={:.1} trough_last_mib={:.1} trough_growth_mib={trough_growth:.1} max_amplitude_mib={amplitude:.1}\n",
                first.min_mib, last.min_mib
            ));
        }
        if let Some(load) = &self.churn {
            // 逐条留痕：只有计数器无法证明负载真的落到了树上，最近 12 条返回值让复核的人
            // 一眼看出"这几百轮里有没有一半在空转"。
            text.push_str(&format!("\nchurn_notes(last={}):\n", load.recent.len()));
            for note in &load.recent {
                text.push_str(&format!("  - {note}\n"));
            }
        }
        // 帧耗时按阶段分开报：`profile.to_text()` 里的帧分位数是**整段会话**的，
        // Play 与编辑混在一起，读不出"Play 到底多花了多少"。
        text.push_str(
            "\nframe_ms（逐帧读数按阶段归桶；idle 是 Play 之外的空闲/编辑帧，用作对照）\n\
             phase\tsamples\tp50_ms\tp95_ms\tp99_ms\tmax_ms\n",
        );
        for (label, samples) in [("play", &self.play_frame_ms), ("idle", &self.idle_frame_ms)] {
            match frame_summary(samples) {
                Some(percentiles) => text.push_str(&format!(
                    "{label}\t{}\t{:.2}\t{:.2}\t{:.2}\t{:.2}\n",
                    samples.len(),
                    percentiles.p50,
                    percentiles.p95,
                    percentiles.p99,
                    percentiles.max
                )),
                None => text.push_str(&format!("{label}\t0\t-\t-\t-\t-\n")),
            }
        }
        text.push_str(
            "note: 帧读数的 p95 是**近 20000 帧**窗口的分位数（超限隔帧抽样），不是全期均值；\n\
             note: idle 行取不到样本 = 没设 `RUSTLUA_EDITOR_SOAK_IDLE_SECONDS`（Stop 之后下一帧就 Play）。\n\
             \x20     切换帧的读数属于上一个阶段，已跳过，所以那种档下 idle 只能空着。\n",
        );
        text.push_str(
            "\nplay_panel_totals（Play 边界上做差得到的该阶段面板耗时；按 total_ms 降序，最多 10 条）\n\
             panel\ttotal_ms\trecords\tavg_ms\n",
        );
        let mut play_panels: Vec<_> = self
            .play_panel_totals
            .iter()
            .map(|(name, (total_ms, records))| (name.clone(), *total_ms, *records))
            .collect();
        play_panels.sort_by(|a, b| b.1.total_cmp(&a.1));
        if play_panels.is_empty() {
            text.push_str("（还没跑完一个 Play 阶段）\n");
        }
        for (name, total_ms, records) in play_panels.iter().take(10) {
            text.push_str(&format!(
                "{name}\t{total_ms:.1}\t{records}\t{}\n",
                if *records == 0 {
                    "-".to_owned()
                } else {
                    format!("{:.2}", total_ms / *records as f64)
                }
            ));
        }
        text.push_str(
            "note: records 是该阶段面板**真实绘制次数**（不是保留窗口占用量，后者在 240 处封顶），\n\
             \x20     avg_ms = total_ms / records = 每次绘制的均值。\n",
        );
        text.push_str(&profile.to_text());
        text.push_str(&format!(
            "\nresult={}\n",
            if self.failed { "FAILED" } else { "ok" }
        ));

        if let Err(error) = fs::create_dir_all(&self.out_dir) {
            tracing::error!(target: "editor", "[soak] 创建目录失败 {}: {error}", self.out_dir.display());
            return;
        }
        let _ = fs::write(self.out_dir.join("soak.txt"), &text);
        let samples: Vec<serde_json::Value> = self
            .samples
            .iter()
            .map(|sample| {
                serde_json::json!({
                    "seconds": sample.elapsed_seconds,
                    "working_set_mib": sample.working_set_mib,
                    "egui_textures": sample.egui_textures,
                    "egui_texture_bytes": sample.egui_texture_bytes,
                    "playing": sample.playing,
                    "frames": sample.frames,
                    "entities": sample.entities,
                    "undo_entries": sample.undo_entries,
                    "console_lines": sample.console_lines,
                    "churn_rounds": sample.churn_rounds,
                })
            })
            .collect();
        let json = serde_json::to_string_pretty(&serde_json::json!({
            "kind": "docs55-phase0-soak",
            "complete": complete,
            "requested_seconds": self.duration.as_secs(),
            "actual_seconds": self.started.elapsed().as_secs_f32(),
            "frames": self.frames,
            "play_cycles": self.play_cycles,
            "churn": self.churn.as_ref().map(|load| {
                serde_json::json!({
                    "every_seconds": load.every.as_secs(),
                    "drop_every_rounds": load.drop_every,
                    "rounds": load.rounds,
                    "dock_churns": load.dock_churns,
                    "drop_imports": load.drop_imports,
                    "drop_cleanups": load.drop_cleanups,
                    "skipped": load.skipped,
                    "source": load.source.as_ref().map(|path| path.display().to_string()),
                    "recent_notes": load.recent,
                })
            }),
            "head_mean_mib": head,
            "tail_mean_mib": tail,
            "growth_mib": growth,
            "frame_ms": {
                "play": frame_summary(&self.play_frame_ms).map(|percentiles| serde_json::json!({
                    "samples": self.play_frame_ms.len(),
                    "p50_ms": percentiles.p50,
                    "p95_ms": percentiles.p95,
                    "p99_ms": percentiles.p99,
                    "max_ms": percentiles.max,
                })),
                "idle": frame_summary(&self.idle_frame_ms).map(|percentiles| serde_json::json!({
                    "samples": self.idle_frame_ms.len(),
                    "p50_ms": percentiles.p50,
                    "p95_ms": percentiles.p95,
                    "p99_ms": percentiles.p99,
                    "max_ms": percentiles.max,
                })),
            },
            "play_panel_totals": play_panels.iter().map(|(name, total_ms, records)| serde_json::json!({
                "panel": name,
                "total_ms": total_ms,
                "records": records,
                "avg_ms": if *records == 0 { None } else { Some(total_ms / *records as f64) },
            })).collect::<Vec<_>>(),
            "failed": self.failed,
            "samples": samples,
        }))
        .unwrap_or_else(|error| format!("{{\"error\":\"{error}\"}}"));
        let _ = fs::write(self.out_dir.join("soak.json"), json);
        if complete {
            tracing::info!(
                target: "editor",
                "[soak] 完成：{} 秒 / {} 帧 / Play 循环 {} / 内存首尾均值 {:.1}→{:.1} MiB",
                self.started.elapsed().as_secs(),
                self.frames,
                self.play_cycles,
                head,
                tail
            );
        } else {
            tracing::info!(
                target: "editor",
                "[soak] 中途快照：{} 秒 / {} 采样 / 内存 {:.1} MiB",
                self.started.elapsed().as_secs(),
                self.samples.len(),
                self.samples.last().map_or(0.0, |sample| sample.working_set_mib)
            );
        }
    }
}

/// 当前文档的实体数：采样的一列，也是"撤销有没有真的落地"的判据。
fn scene_entity_count(app: &EditorApp) -> usize {
    app.document
        .current_scene
        .as_ref()
        .map_or(0, |document| document.scene.entities.len())
}

/// soak 拖放负载可入库的扩展名（纹理 + 模型：能建实体、也能走复制与缩略图）。
const DROP_SOURCE_EXTENSIONS: &[&str] = &["png", "jpg", "jpeg", "tga", "webp", "glb"];

/// 在**工程外**找一个真实可导入的源文件。
///
/// 必须落在工程根之外：`dnd::target_path` 对工程内的文件走"只引用不复制"，那条路径既不复制
/// 也不分配 GUID，拿它当负载等于没测 M27-01 的入库链。候选按示例工程的 `assets` 排，从工程根
/// 和当前工作目录各自向上找 4 层（`cargo run` 时工作目录在 `engine/`，仓库里的示例图就够得着，
/// 不必为测试造临时文件）。找不到返回 `None`：soak 照跑，只是不含拖放导入。
fn find_external_drop_source(root: &Path) -> Option<PathBuf> {
    if let Ok(raw) = std::env::var("RUSTLUA_EDITOR_SOAK_DROP_SOURCE") {
        let path = PathBuf::from(&raw);
        return if path.is_file() && !path_inside(root, &path) {
            Some(path)
        } else {
            None
        };
    }
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    for start in [root.to_path_buf(), cwd] {
        let mut cursor = start.parent().map(PathBuf::from);
        for _ in 0..4 {
            let Some(dir) = cursor else { break };
            for candidate in [dir.join("examples/game_api/assets"), dir.join("assets")] {
                if let Some(found) = first_drop_source_in(&candidate, root, 3) {
                    return Some(found);
                }
            }
            cursor = dir.parent().map(PathBuf::from);
        }
    }
    None
}

/// 在 `dir` 下按字典序递归找第一个可入库的文件（`depth` 限死层数，跳过本地工作目录）。
fn first_drop_source_in(dir: &Path, root: &Path, depth: u8) -> Option<PathBuf> {
    if depth == 0 || !dir.is_dir() {
        return None;
    }
    let mut entries: Vec<PathBuf> = fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|entry| entry.path())
        .collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            let name = path
                .file_name()
                .map_or(String::new(), |raw| raw.to_string_lossy().into_owned());
            if matches!(
                name.as_str(),
                ".cache" | ".temp" | ".git" | "target" | "builds"
            ) {
                continue;
            }
            if let Some(found) = first_drop_source_in(&path, root, depth - 1) {
                return Some(found);
            }
            continue;
        }
        let extension = path
            .extension()
            .map(|raw| raw.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        if DROP_SOURCE_EXTENSIONS.contains(&extension.as_str()) && !path_inside(root, &path) {
            return Some(path);
        }
    }
    None
}

/// `path` 是否位于 `root` 之内。工程根可能来自 `--project` 的相对写法，而候选是绝对路径，
/// 所以两边各自 canonicalize 再比前缀（拿不到 canonical 时退化成原始比较）。
fn path_inside(root: &Path, path: &Path) -> bool {
    let root = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
    let path = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    path.starts_with(&root)
}

/// 一段窗口内的内存与纹理统计（长会话的判据单位）。
#[derive(Clone, Copy, Debug, Default)]
struct MemoryWindow {
    min_mib: f64,
    p50_mib: f64,
    max_mib: f64,
    min_texture_mib: f64,
    max_texture_mib: f64,
}

/// 把采样按**时长**切成 `windows` 段（不是按条数：采样间隔变化时按条数切会歪），
/// 每段给出内存的 min/p50/max 与纹理字节的 min/max。
fn memory_windows(samples: &[SoakSample], windows: usize) -> Vec<MemoryWindow> {
    if samples.is_empty() || windows == 0 {
        return Vec::new();
    }
    let start = samples[0].elapsed_seconds;
    let end = samples[samples.len() - 1].elapsed_seconds;
    let span = (end - start).max(1.0);
    let windows = windows.min(samples.len());
    let mut out = Vec::with_capacity(windows);
    for index in 0..windows {
        let low = start + span * index as f32 / windows as f32;
        let high = start + span * (index + 1) as f32 / windows as f32;
        let mut values: Vec<f64> = Vec::new();
        let mut textures: Vec<f64> = Vec::new();
        for sample in samples {
            let inside = if index + 1 == windows {
                sample.elapsed_seconds >= low && sample.elapsed_seconds <= high
            } else {
                sample.elapsed_seconds >= low && sample.elapsed_seconds < high
            };
            if inside {
                values.push(sample.working_set_mib);
                textures.push(sample.egui_texture_bytes as f64 / (1024.0 * 1024.0));
            }
        }
        if values.is_empty() {
            continue;
        }
        values.sort_by(f64::total_cmp);
        textures.sort_by(f64::total_cmp);
        out.push(MemoryWindow {
            min_mib: values[0],
            p50_mib: values[values.len() / 2],
            max_mib: values[values.len() - 1],
            min_texture_mib: textures[0],
            max_texture_mib: textures[textures.len() - 1],
        });
    }
    out
}

/// 首尾各 10% 采样的均值（采样不足 10 个时退化为"前一半 / 后一半"）。
fn window_means(samples: &[SoakSample]) -> (f64, f64) {
    if samples.is_empty() {
        return (0.0, 0.0);
    }
    let window = (samples.len() / 10).max(1);
    let head: f64 = samples[..window]
        .iter()
        .map(|sample| sample.working_set_mib)
        .sum::<f64>()
        / window as f64;
    let tail_slice = &samples[samples.len() - window..];
    let tail: f64 = tail_slice
        .iter()
        .map(|sample| sample.working_set_mib)
        .sum::<f64>()
        / window as f64;
    (head, tail)
}

/// 当前进程工作集（MiB）。非 Windows 平台返回 0（报告里明确说明这是缺失数据）。
pub(crate) fn working_set_mib() -> f64 {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::ProcessStatus::{
            GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS,
        };
        use windows_sys::Win32::System::Threading::GetCurrentProcess;
        // SAFETY: `GetCurrentProcess` 返回伪句柄，不需要也不能关闭；
        // `PROCESS_MEMORY_COUNTERS` 结构体按文档先写 `cb` 再传入，全部是栈上内存。
        unsafe {
            let mut counters: PROCESS_MEMORY_COUNTERS = std::mem::zeroed();
            counters.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
            let ok = GetProcessMemoryInfo(
                GetCurrentProcess(),
                &mut counters,
                std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
            );
            if ok == 0 {
                return 0.0;
            }
            counters.WorkingSetSize as f64 / (1024.0 * 1024.0)
        }
    }
    #[cfg(not(windows))]
    {
        0.0
    }
}

/// 把证据目录清空重建（避免上一轮的 PNG 混进这一轮的归档）。
pub(crate) fn prepare_output_dir(dir: &Path) -> std::io::Result<()> {
    if dir.exists() {
        fs::remove_dir_all(dir)?;
    }
    fs::create_dir_all(dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evidence_breakpoint_override_parses_path_and_line() {
        assert_eq!(
            parse_evidence_breakpoint("scripts/main.lua:10"),
            Some(("scripts/main.lua".to_owned(), 10))
        );
        assert_eq!(
            parse_evidence_breakpoint("D:/repo/main.lua: 15 "),
            Some(("D:/repo/main.lua".to_owned(), 15))
        );
        assert_eq!(parse_evidence_breakpoint("scripts/main.lua"), None);
        assert_eq!(parse_evidence_breakpoint("scripts/main.lua:0"), None);
        assert_eq!(parse_evidence_breakpoint(":10"), None);
        assert_eq!(parse_evidence_breakpoint("scripts/main.lua:abc"), None);
    }

    #[test]
    fn evidence_script_covers_three_dpis_and_resizes() {
        let steps = evidence_steps();
        let dpis: Vec<f32> = {
            let mut values: Vec<f32> = steps.iter().map(|step| step.pixels_per_point).collect();
            values.sort_by(|a, b| a.total_cmp(b));
            values.dedup();
            values
        };
        assert_eq!(dpis, vec![1.0, 1.5, 2.0], "100/150/200% 三档 DPI 都要采");
        assert!(
            steps.iter().any(|step| step.play),
            "必须有一张 Play 下的内嵌预览截图"
        );
        assert!(
            steps.iter().any(|step| step.view_3d),
            "必须有一张 3D 视口截图"
        );
        assert!(
            steps.iter().any(|step| step.assistant),
            "M75-03：证据目录必须包含内置助手面板截图"
        );
        assert!(
            steps.iter().any(|step| step.ui_studio),
            "M76-04：证据目录必须包含 UI Studio 面板截图"
        );
        assert!(
            steps.iter().any(|step| step.game && !step.play),
            "Game 标签在未 Play 时必须有一张编辑期画面截图"
        );
        let sizes: std::collections::BTreeSet<(i32, i32)> = steps
            .iter()
            .map(|step| (step.inner_size.x as i32, step.inner_size.y as i32))
            .collect();
        assert!(sizes.len() >= 3, "至少覆盖三种窗口尺寸：{sizes:?}");
    }

    /// 设备模拟验收门①：证据脚本必须覆盖全部 6 台机型预设，每步聚焦 Game 标签、
    /// 不进入 Play、窗口尺寸 = 机型设计分辨率。
    #[test]
    fn evidence_script_covers_all_device_presets() {
        let steps = evidence_steps();
        let device_steps: Vec<&EvidenceStep> =
            steps.iter().filter(|step| step.device.is_some()).collect();
        assert_eq!(
            device_steps.len(),
            crate::device_sim::DEVICE_PRESETS.len(),
            "每台机型预设都要有一张真窗口截图"
        );
        for (index, step) in device_steps.iter().enumerate() {
            let preset = &crate::device_sim::DEVICE_PRESETS[index];
            assert_eq!(step.device, Some(index), "设备步按下标顺序与预设表对齐");
            assert!(step.game, "{} 步必须聚焦 Game 标签", preset.name);
            assert!(!step.play, "{} 步是编辑期画面，不应进入 Play", preset.name);
            assert!(!step.view_3d && !step.assistant && !step.ui_studio);
            assert_eq!(
                step.inner_size,
                egui::vec2(preset.resolution.0 as f32, preset.resolution.1 as f32),
                "{} 步的窗口尺寸必须等于机型设计分辨率",
                preset.name
            );
            assert!(
                step.label.starts_with("device-"),
                "标签可读且带 device 前缀：{}",
                step.label
            );
        }
        // 设备步放在脚本末尾：前面各步的截图序号（归档文档按序号引用）保持不变。
        let last_plain = steps
            .iter()
            .rposition(|step| step.device.is_none())
            .expect("前面有非设备步");
        assert_eq!(last_plain + 1, steps.len() - device_steps.len());
    }

    #[test]
    fn frame_samples_stay_bounded_and_keep_the_newest() {
        let mut samples = Vec::new();
        for index in 0..SOAK_FRAME_CAP {
            push_frame_sample(&mut samples, index as f32);
        }
        assert_eq!(samples.len(), SOAK_FRAME_CAP, "未超限时一个都不丢");
        assert_eq!(samples.first().copied(), Some(0.0));

        // 第 CAP+1 个：隔一个丢一个，长度减半（分布形状不变），而不是只留最后 N 帧。
        push_frame_sample(&mut samples, SOAK_FRAME_CAP as f32);
        assert_eq!(samples.len(), SOAK_FRAME_CAP / 2);
        assert_eq!(samples.first().copied(), Some(1.0), "会话开头仍在窗口里");

        let last = SOAK_FRAME_CAP * 3;
        let mut max_len = samples.len();
        for index in (SOAK_FRAME_CAP + 1)..last {
            push_frame_sample(&mut samples, index as f32);
            max_len = max_len.max(samples.len());
        }
        assert!(
            max_len <= SOAK_FRAME_CAP + 1,
            "必须有界，实际峰值 {max_len}"
        );
        assert!(samples.len() >= SOAK_FRAME_CAP / 2, "窗口不会缩成几帧");
        assert_eq!(
            samples.last().copied(),
            Some((last - 1) as f32),
            "最新一帧必须留在窗口里，否则报告只覆盖到会话中段"
        );
    }

    #[test]
    fn play_cycle_cadence_holds_the_idle_phase() {
        let t0 = Instant::now();
        let play = Duration::from_secs(10);
        let idle = Duration::from_secs(5);
        assert_eq!(
            play_cycle_step(None, None, t0, play, idle),
            PlayCycleStep::StartPlay,
            "soak 第一步就该进 Play"
        );
        assert_eq!(
            play_cycle_step(Some(t0), None, t0 + Duration::from_secs(9), play, idle),
            PlayCycleStep::Running
        );
        assert_eq!(
            play_cycle_step(Some(t0), None, t0 + play, play, idle),
            PlayCycleStep::StopPlay
        );
        let stopped = t0 + play;
        assert_eq!(
            play_cycle_step(
                None,
                Some(stopped),
                stopped + Duration::from_secs(4),
                play,
                idle
            ),
            PlayCycleStep::HoldIdle,
            "空闲间隔未到：停在 Stop，这一帧才归到 idle 桶"
        );
        assert_eq!(
            play_cycle_step(None, Some(stopped), stopped + idle, play, idle),
            PlayCycleStep::StartPlay
        );
    }

    #[test]
    fn zero_idle_seconds_replays_the_next_frame_like_old_archives() {
        // 既有归档的节奏是 Stop 之后**下一帧**就 Play（没有空闲段）；默认值必须保持这个
        // 占空比，否则内存台阶与 docs/55 阶段 0 那两档不可比。
        let t0 = Instant::now();
        let play = Duration::from_secs(2);
        assert_eq!(
            play_cycle_step(None, None, t0, play, Duration::ZERO),
            PlayCycleStep::StartPlay
        );
        let stopped = t0 + play;
        assert_eq!(
            play_cycle_step(
                None,
                Some(stopped),
                stopped + Duration::from_millis(16),
                play,
                Duration::ZERO
            ),
            PlayCycleStep::StartPlay
        );
    }

    fn totals_map(entries: &[(&str, (f64, u64))]) -> BTreeMap<String, (f64, u64)> {
        entries
            .iter()
            .map(|(name, value)| ((*name).to_owned(), *value))
            .collect()
    }

    #[test]
    fn play_panel_totals_are_a_boundary_diff_summed_over_cycles() {
        let mut totals = BTreeMap::new();
        let start = totals_map(&[("Scene View", (100.0, 40)), ("Console", (10.0, 40))]);
        let end = totals_map(&[
            ("Scene View", (180.0, 60)),
            ("Console", (16.0, 60)),
            ("Inspector", (5.0, 20)),
        ]);
        accumulate_panel_totals(&mut totals, &start, &end);
        assert_eq!(totals["Scene View"], (80.0, 20));
        assert_eq!(totals["Console"], (6.0, 20));
        assert_eq!(
            totals["Inspector"],
            (5.0, 20),
            "Play 期间新出现的面板从 0 起算"
        );

        // 第二段 Play 在同一张表上累加：多轮 Play 的报告要能加总。
        let next_start = totals_map(&[("Scene View", (180.0, 60))]);
        let next_end = totals_map(&[("Scene View", (200.0, 70))]);
        accumulate_panel_totals(&mut totals, &next_start, &next_end);
        assert_eq!(totals["Scene View"], (100.0, 30));
    }

    #[test]
    fn play_panel_totals_survive_a_mid_play_sample_clear() {
        // 性能面板的「清空采样」把 total_ms 与样本数一起归零，于是 end 读数**小于** start。
        // 直接做差会写出负耗时（看起来像"这个面板没耗时"），必须从 0 起算。
        let mut totals = BTreeMap::new();
        let start = totals_map(&[("Scene View", (900.0, 500))]);
        let end = totals_map(&[("Scene View", (40.0, 25))]);
        accumulate_panel_totals(&mut totals, &start, &end);
        assert_eq!(
            totals["Scene View"],
            (40.0, 25),
            "清空后从 0 起算：既不出现负值，也不回绕成巨大值"
        );
    }

    #[test]
    fn memory_windows_splits_by_time_and_reports_troughs() {
        // 一条"锯齿但谷值不抬升"的序列：均值会上下跳，谷值必须平稳。
        // 锯齿周期（8 个采样）**短于**窗口长度（80/8 = 10 个采样），保证每个窗口都能看到谷与峰。
        let samples: Vec<SoakSample> = (0..80)
            .map(|index| {
                let seconds = index as f32 * 10.0;
                let sawtooth = if index % 8 < 4 { 0.0 } else { 120.0 };
                SoakSample {
                    elapsed_seconds: seconds,
                    working_set_mib: 300.0 + sawtooth,
                    egui_textures: 10,
                    egui_texture_bytes: 1024 * 1024,
                    playing: false,
                    frames: index as u64,
                    entities: 17,
                    undo_entries: 0,
                    console_lines: 500,
                    churn_rounds: 0,
                }
            })
            .collect();
        let windows = memory_windows(&samples, 8);
        assert_eq!(windows.len(), 8);
        // 每个窗口都覆盖到一段锯齿的低谷 → 谷值应当在 300 附近且**不抬升**。
        for window in &windows {
            assert!(
                (window.min_mib - 300.0).abs() < 1e-6,
                "谷值必须落在锯齿低点：{window:?}"
            );
            assert!(window.max_mib > 350.0, "窗口内应当看到锯齿高点");
        }
        assert!(
            (windows[7].min_mib - windows[0].min_mib).abs() < 1e-6,
            "无泄漏时首尾窗口谷值应当一致"
        );
    }

    #[test]
    fn memory_windows_detect_a_rising_trough() {
        // 持续泄漏：每个采样都比上一个高 1 MiB → 谷值必然抬升。
        let samples: Vec<SoakSample> = (0..40)
            .map(|index| SoakSample {
                elapsed_seconds: index as f32 * 10.0,
                working_set_mib: 300.0 + index as f64,
                egui_textures: 10,
                egui_texture_bytes: 1024 * 1024,
                playing: false,
                frames: index as u64,
                entities: 17,
                undo_entries: 0,
                console_lines: 500,
                churn_rounds: 0,
            })
            .collect();
        let windows = memory_windows(&samples, 8);
        let growth = windows[windows.len() - 1].min_mib - windows[0].min_mib;
        assert!(growth > 30.0, "持续泄漏必须体现在谷值抬升上：{growth}");
    }

    #[test]
    fn window_means_handles_short_and_empty_series() {
        assert_eq!(window_means(&[]), (0.0, 0.0));
        let samples: Vec<SoakSample> = (0..4)
            .map(|index| SoakSample {
                elapsed_seconds: index as f32,
                working_set_mib: if index < 2 { 100.0 } else { 130.0 },
                egui_textures: 1,
                egui_texture_bytes: 1024,
                playing: false,
                frames: 0,
                entities: 1,
                undo_entries: 0,
                console_lines: 0,
                churn_rounds: 0,
            })
            .collect();
        let (head, tail) = window_means(&samples);
        assert!((head - 100.0).abs() < f64::EPSILON, "head={head}");
        assert!((tail - 130.0).abs() < f64::EPSILON, "tail={tail}");
    }

    #[test]
    fn working_set_is_readable_on_this_platform() {
        let mib = working_set_mib();
        if cfg!(windows) {
            assert!(mib > 1.0, "进程工作集应当是可读的正数，实测 {mib}");
        }
    }

    fn temp_root(label: &str) -> PathBuf {
        std::env::temp_dir().join(format!("m27-soak-{label}-{}", crate::util::test_token()))
    }

    fn copy_tree(source: &Path, destination: &Path) {
        fs::create_dir_all(destination).expect("建目录");
        for entry in fs::read_dir(source).expect("读目录").flatten() {
            let from = entry.path();
            let to = destination.join(entry.file_name());
            if entry.file_type().expect("文件类型").is_dir() {
                copy_tree(&from, &to);
            } else {
                if let Some(parent) = to.parent() {
                    let _ = fs::create_dir_all(parent);
                }
                fs::copy(&from, &to).expect("复制文件");
            }
        }
    }

    /// 把示例工程整份拷进临时目录：soak 负载会往工程里复制资源，
    /// 直接在 `examples/game_api` 上跑等于把导入产物写进仓库。
    fn copy_sample_project(label: &str) -> PathBuf {
        let source = rustlua_infra::games_dir().join("examples").join("game_api");
        let root = temp_root(label);
        fs::create_dir_all(&root).expect("建临时工程");
        for dir in ["assets", "scenes", "scripts", "data"] {
            if source.join(dir).is_dir() {
                copy_tree(&source.join(dir), &root.join(dir));
            }
        }
        fs::copy(source.join("project.toml"), root.join("project.toml")).expect("拷 project.toml");
        root
    }

    fn file_count(dir: &Path) -> usize {
        if !dir.is_dir() {
            return 0;
        }
        fs::read_dir(dir)
            .expect("读目录")
            .flatten()
            .map(|entry| {
                let path = entry.path();
                if path.is_dir() { file_count(&path) } else { 1 }
            })
            .sum()
    }

    /// 装配一份"每帧都做一轮负载、每轮都拖放导入"的 soak（`every = 0` 是刻意的：
    /// 测试等不起真实间隔，真实间隔由长跑本身验证）。
    fn soak_with_churn(root: &Path, drop_every: u64) -> GuiSoak {
        let source =
            find_external_drop_source(root).expect("仓库示例里应当有工程外的纹理/模型可作为拖放源");
        GuiSoak {
            out_dir: temp_root("soak-report"),
            duration: Duration::from_secs(3_600),
            play_seconds: Duration::from_secs(2),
            idle_seconds: Duration::ZERO,
            step_seconds: Duration::from_secs(1),
            started: Instant::now(),
            last_sample: Instant::now(),
            playing_since: None,
            idle_since: None,
            samples: Vec::new(),
            play_frame_ms: Vec::new(),
            idle_frame_ms: Vec::new(),
            panels_at_play_start: None,
            play_panel_totals: BTreeMap::new(),
            frames: 0,
            play_cycles: 0,
            finished: false,
            failed: false,
            prepared: true,
            churn: Some(ChurnLoad {
                every: Duration::ZERO,
                last: Instant::now(),
                drop_every,
                source: Some(source),
                pending_copy: None,
                rounds: 0,
                dock_churns: 0,
                drop_imports: 0,
                drop_cleanups: 0,
                skipped: 0,
                recent: Vec::new(),
            }),
        }
    }

    /// M27-03 验收 1 的负载半边钉三条：① 每轮都真的改了 dock 树（`skipped == 0`）；
    /// ② 撤销 + 删副本确实把"同一份工作"钉成常量——实体数与 `assets/` 文件数
    /// 不随轮数增长（不然曲线量到的是"资产变多"，泄漏判据当场失去意义）；
    /// ③ 负载计数与逐条留痕真的写进了报告。
    #[test]
    fn churn_load_repeats_the_same_work_without_growing_the_project() {
        let root = copy_sample_project("churn");
        let project = editor::open_project(&root).expect("打开临时工程");
        let mut app = EditorApp::new(project, None, rustlua_infra::logging::LogSink::new(256));
        app.project_loaded = true;
        app.open_scene_resource(PathBuf::from("scenes/main.scene"));
        assert!(
            app.document.current_scene.is_some(),
            "soak 负载要一个打开的文档：{}",
            app.status
        );

        let mut soak = soak_with_churn(&root, 1);
        let source = soak
            .churn
            .as_ref()
            .and_then(|load| load.source.clone())
            .expect("装配负载时已经定好源文件");
        assert!(
            !path_inside(&root, &source),
            "拖放源必须落在工程外，否则走的是『只引用不复制』：{}",
            source.display()
        );

        let entities = scene_entity_count(&app);
        let assets = file_count(&root.join("assets"));
        for _ in 0..30 {
            soak.run_churn_round(&mut app, Instant::now());
        }
        let load = soak.churn.as_ref().expect("负载在装配时就有");

        assert_eq!(load.rounds, 30, "30 次调用就该有 30 轮负载");
        assert_eq!(load.skipped, 0, "有轮次在空转：{}", load.recent.join(" / "));
        assert_eq!(load.dock_churns, 30, "每轮都必须改一次 dock 树");
        assert_eq!(load.drop_imports, 30, "drop_every=1 时每轮都应导入一次");
        assert_eq!(load.drop_cleanups, 29, "第 1 轮没有上一轮的副本可删");
        assert_eq!(scene_entity_count(&app), entities, "撤销没把实体数钉回基线");
        assert!(
            file_count(&root.join("assets")) <= assets + 1,
            "副本没删干净：导入前 {} 个，30 轮后 {}",
            assets,
            file_count(&root.join("assets"))
        );
        assert_eq!(load.recent.len(), 12, "最近留痕应当只留 12 条");

        soak.write_report(&mut app, true);
        let text = fs::read_to_string(soak.out_dir.join("soak.txt")).expect("读 soak.txt");
        assert!(
            text.contains("churn: every_seconds=0 drop_every_rounds=1 rounds=30"),
            "报告头部没有负载计数：{text}"
        );
        assert!(
            text.contains("churn_notes(last=12):"),
            "报告没有逐条留痕：{text}"
        );
        assert!(
            text.contains("churn_rounds\n"),
            "采样表缺 churn_rounds 列：{text}"
        );
        assert!(
            text.contains("cadence: play_seconds=2 idle_seconds=0 step_seconds=1"),
            "报告头部没写 Play/Stop 节奏：读者无法解释 idle 行为什么空：{text}"
        );
        assert!(
            text.contains("play\t0\t-\t-\t-\t-\n"),
            "帧耗时分阶段表缺失或空桶没显式写成 -：{text}"
        );
        let json = fs::read_to_string(soak.out_dir.join("soak.json")).expect("读 soak.json");
        assert!(
            json.contains("\"drop_imports\": 30"),
            "soak.json 缺负载计数：{json}"
        );

        let _ = fs::remove_dir_all(&root);
        let _ = fs::remove_dir_all(&soak.out_dir);
    }

    /// 负载是**间隔到点才做**：把间隔拉成一小时后连续调用必须原地不动。
    /// 这一条守的是可比性——负载若无条件每帧生效，"带负载的这一档"就没法和
    /// docs/55 阶段 0 那两档空转归档放在一起看。
    #[test]
    fn churn_rounds_wait_for_their_interval() {
        let root = temp_root("cadence");
        fs::create_dir_all(&root).expect("建临时工程");
        for dir in ["assets", "scenes", "scripts"] {
            fs::create_dir_all(root.join(dir)).expect("建工程目录");
        }
        fs::write(root.join("project.toml"), "[project]\nname = \"demo\"\n")
            .expect("写 project.toml");
        let project = editor::open_project(&root).expect("打开空工程");
        let mut app = EditorApp::new(project, None, rustlua_infra::logging::LogSink::new(16));
        app.project_loaded = true;
        let mut soak = soak_with_churn(&root, 1);
        soak.churn.as_mut().expect("装配好的负载").every = Duration::from_secs(3_600);
        for _ in 0..5 {
            soak.run_churn_round(&mut app, Instant::now());
        }
        let load = soak.churn.as_ref().expect("负载在装配时就有");
        assert_eq!(load.rounds, 0, "间隔未到却做了负载");
        assert!(load.recent.is_empty(), "没做负载就不该留痕");

        let _ = fs::remove_dir_all(&root);
    }
}
/// M92-03：真实窗口证据必须包含「断点命中」与「单帧步进」两步，且都真的进 Play。
#[test]
fn lua_debugger_evidence_steps_are_playable() {
    let steps = evidence_steps();
    let hit: Vec<&EvidenceStep> = steps.iter().filter(|step| step.debugger).collect();
    assert_eq!(hit.len(), 2, "断点命中 + 单帧步进两步");
    for step in &hit {
        assert!(step.play, "{} 必须进 Play 才能命中", step.label);
        assert!(step.game, "{} 应聚焦 Game 标签", step.label);
    }
    assert!(hit.iter().any(|step| !step.debugger_step));
    assert!(hit.iter().any(|step| step.debugger_step));
    assert!(
        steps
            .iter()
            .any(|step| step.label.contains("lua-debugger-step")),
        "报告里要能按标签找到单帧步进那一步"
    );
}
