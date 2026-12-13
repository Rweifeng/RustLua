//! 行3 Game 视图 + Play/Stop 运行生命周期：内嵌游戏预览。

use crate::EditorApp;
use crate::WorkspaceTab;
use crate::preview_session::{PreviewSession, PreviewTick};
use crate::util::strip_verbatim_prefix;
use editor::PlaySession;
use eframe::egui;
use engine::host::load_project_font_atlas;
use rustlua_infra::preview_diagnostics::PreviewErrorKind;
use rustlua_input::input::{InputSnapshot, MouseButton};
use rustlua_scene::scene::Scene;

/// Game 视图缩放模式（Unity Game 视图的 Scale 选择）。
///
/// 为什么要给用户这个开关：`Fit` 在面板小于设计分辨率时会低于 100%，1280×720 的
/// 12px 文字落到屏幕上是 7px——**能看但读不了**。想看字就得有 1:1。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum GameViewZoom {
    /// 等比适配面板，可能小于 100%（此时会话先做面积降采样，笔画不会整列消失）。
    #[default]
    Fit,
    /// 1 设计像素 = 1 物理像素；超出面板的部分按 `game_view_pan` 平移并裁剪。
    Actual,
}

impl GameViewZoom {
    pub(crate) const ALL: [Self; 2] = [Self::Fit, Self::Actual];

    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Fit => "fit",
            Self::Actual => "actual",
        }
    }

    pub(crate) fn parse(value: &str) -> Option<Self> {
        match value {
            "fit" => Some(Self::Fit),
            "actual" => Some(Self::Actual),
            _ => None,
        }
    }

    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Fit => "适应",
            Self::Actual => "1:1",
        }
    }
}

impl EditorApp {
    /// Game 视图里预览画面实际绘制的矩形（按当前缩放模式解算）。
    fn game_view_rect(&self, panel: egui::Rect, size: (u32, u32), ppp: f32) -> egui::Rect {
        game_view_rect_for(self.game_view_zoom, panel, size, ppp, self.game_view_pan)
    }

    /// 1:1 模式下把平移量夹在「内容仍然铺满面板」的范围内；其它模式复位。
    fn clamp_game_view_pan(&mut self, panel: egui::Rect, size: (u32, u32), ppp: f32) {
        let limit = game_view_pan_limit(self.game_view_zoom, panel, size, ppp);
        self.game_view_pan.x = self.game_view_pan.x.clamp(-limit.x, limit.x);
        self.game_view_pan.y = self.game_view_pan.y.clamp(-limit.y, limit.y);
    }
}

/// Game 视图绘制矩形的纯计算（Fit / 1:1 + 平移）。抽成自由函数便于单测。
fn game_view_rect_for(
    zoom: GameViewZoom,
    panel: egui::Rect,
    size: (u32, u32),
    ppp: f32,
    pan: egui::Vec2,
) -> egui::Rect {
    match zoom {
        GameViewZoom::Fit => fit_rect_to_aspect(panel, size),
        GameViewZoom::Actual => {
            let logical = egui::vec2(size.0 as f32, size.1 as f32) / ppp.max(f32::EPSILON);
            egui::Rect::from_center_size(panel.center() + pan, logical)
        }
    }
}

/// 1:1 模式的平移上限：只在内容比面板大时才允许拖动（各轴独立）。
fn game_view_pan_limit(
    zoom: GameViewZoom,
    panel: egui::Rect,
    size: (u32, u32),
    ppp: f32,
) -> egui::Vec2 {
    if zoom != GameViewZoom::Actual {
        return egui::Vec2::ZERO;
    }
    let logical = egui::vec2(size.0 as f32, size.1 as f32) / ppp.max(f32::EPSILON);
    egui::vec2(
        ((logical.x - panel.width()) * 0.5).max(0.0),
        ((logical.y - panel.height()) * 0.5).max(0.0),
    )
}

impl EditorApp {
    /// 进入 Play：创建内嵌游戏预览（运行 Lua + 物理 + 渲染），并把编辑器场景隔离快照。
    /// M11-01 状态机：`Editing → Starting → Playing`；初始化失败进入 `StartFailed`，
    /// 绝不设置 `play_session`（R-01，编辑器状态与实际运行状态保持一致）。
    pub(crate) fn play(&mut self) {
        if self.is_playing() {
            return;
        }
        let Some(document) = self.current_scene().cloned() else {
            self.status = "请先创建或打开场景".to_owned();
            return;
        };
        // H02：进入 Play 前终止行内重命名会话，避免编辑会话跨运行上下文。
        self.hierarchy_rename = None;
        self.editor_context_snapshot = Some(self.capture_editor_context());
        if let Err(error) = self.play.begin_start() {
            self.status = error.to_string();
            return;
        }
        // 确保共享字体图集已预热：Play 预览复用它，避免进入游戏时再 MSDF 预热
        // 全部字形（debug 下约 2s/项目），Play 立即响应。
        if self.scene_font_atlas.is_none() {
            let root = strip_verbatim_prefix(&self.project.root);
            self.scene_font_atlas = load_project_font_atlas(Some(&root));
        }
        match self.create_preview(&document.scene) {
            Ok(mut preview) => {
                let (width, height) = preview.size();
                tracing::info!(target: "editor", "[preview] created {}x{}", width, height);
                // 一键复现：本次会话第一帧之前就把断点挂好，否则错误可能在挂断点前先发生。
                if let Some(target) = self.crash_panel.take_replay_target() {
                    match preview.arm_crash_replay(&target.path, target.line) {
                        Ok(()) => tracing::info!(
                            target: "editor",
                            path = %target.path.display(),
                            line = target.line,
                            "[crash] 复现断点已挂上"
                        ),
                        Err(error) => {
                            tracing::warn!(target: "editor", "[crash] 复现断点安装失败：{error}");
                            self.status = format!("复现断点没挂上：{error}");
                        }
                    }
                }
                self.preview = Some(preview);
                self.play_session = Some(PlaySession::start(&document));
                // C8：把编辑器侧的断点集合装进这一局（空集合也会装回调，
                // 这样用户在 Play 中加断点时不需要重开一局）。
                self.arm_lua_debugger_for_play();
                if let Err(error) = self.play.mark_running() {
                    tracing::warn!(target: "editor", "[preview] state machine: {error}");
                }
                // 运行预览时自动切到 Game 视图（dock 的活动标签一起动，见 focus_workspace_tab）。
                self.focus_workspace_tab(WorkspaceTab::Game);
                self.status = "已开始运行，运行期改动与编辑数据隔离".to_owned();
            }
            Err(error) => {
                tracing::error!(target: "editor", "[preview] create failed: {error}");
                // 初始化失败不得进入 Playing：不设置 play_session / preview，并清空输入。
                self.preview = None;
                self.play_session = None;
                self.preview_input_state.clear_all();
                self.play.fail_start(format!("游戏预览启动失败：{error}"));
                self.status = format!("游戏预览启动失败：{error}");
            }
        }
    }

    /// 暂停 / 恢复运行（docs/55 ER-10）：暂停时逻辑时间冻结，画面停在当前帧。
    pub(crate) fn toggle_play_pause(&mut self) {
        match self.play.toggle_pause() {
            Ok(editor::PlayState::Paused) => {
                self.status = "已暂停（可单帧步进或继续）".to_owned();
                self.notify_script_pause(true);
            }
            Ok(state) => {
                self.status = format!("已恢复到{}", state.label());
                self.notify_script_pause(false);
            }
            Err(error) => self.status = error.to_string(),
        }
    }

    /// 把 Play 的暂停/恢复通知给工程脚本（可选 `on_pause` / `on_resume`）。
    ///
    /// 没有预览会话（未开跑/已停止）时是 no-op：暂停钩子不该在编辑态凭空触发。
    pub(crate) fn notify_script_pause(&mut self, paused: bool) {
        let Some(preview) = self.preview.as_mut() else {
            return;
        };
        if let Err(error) = preview.notify_script_pause(paused) {
            self.status = format!("脚本暂停钩子失败：{error}");
        }
    }

    /// 单帧步进（暂停语义）：跑固定数量的逻辑帧后再次冻结。
    ///
    /// 真正的推进在下一帧由 `update_preview` 的计划执行（`request_single_step`）。
    pub(crate) fn step_play_frames(&mut self, frames: u32) {
        match self.play.request_step(frames) {
            Ok(()) => self.status = format!("单帧步进 {frames} 帧"),
            Err(error) => self.status = error.to_string(),
        }
    }

    /// 重启运行：释放当前会话后按原编辑器快照重新开始。
    pub(crate) fn restart_play(&mut self) {
        match self.play.request_restart() {
            Ok(true) => {
                // 运行/暂停中：先走既有 stop 网关（释放 GPU/Lua/临时世界并恢复编辑快照），
                // 再重新开始，保证两次运行之间没有残留状态。
                self.stop();
                self.play();
            }
            Ok(false) => self.play(),
            Err(error) => self.status = error.to_string(),
        }
    }

    // `stop()` **已搬到 shell**（`crate::actions`，第 28 轮）：Stop 会替换当前文档，属于提交边界。
    // 面板只发 `EditorCommand::StopPlay`（docs/55 §4.1 规则 1：View 只发 typed action）。

    pub(crate) fn draw_game_view(&mut self, ui: &mut egui::Ui) {
        let (response, painter) = ui.allocate_painter(ui.available_size(), egui::Sense::hover());
        painter.rect_filled(response.rect, 0.0, egui::Color32::from_rgb(18, 20, 24));
        let ctx = ui.ctx().clone();
        let ppp = ctx.pixels_per_point();
        let panel = response.rect;
        // 内容比面板大时（1:1 模式常见）允许中键拖动平移。用中键而不是滚轮：
        // 滚轮已经桥接给游戏了。
        let size_at_input = self
            .preview
            .as_ref()
            .map(PreviewSession::size)
            .unwrap_or(self.preview_resolution);
        let overflow = {
            let rect = self.game_view_rect(panel, size_at_input, ppp);
            rect.width() > panel.width() + 0.5 || rect.height() > panel.height() + 0.5
        };
        if overflow {
            let delta = ctx.input(|input| {
                if input.pointer.middle_down() {
                    input.pointer.delta()
                } else {
                    egui::Vec2::ZERO
                }
            });
            if delta != egui::Vec2::ZERO {
                self.game_view_pan += delta;
            }
        }
        self.clamp_game_view_pan(panel, size_at_input, ppp);
        if self.preview.is_some() {
            // 鼠标事件要求指针在 Game 视图内；键盘只要求编辑器窗口持有焦点（M22 修复，
            // 见 `update_preview` 的文档）。
            let pointer_over = ui.rect_contains_pointer(panel);
            let window_focused = ctx.input(|i| i.focused);
            let preview_rect = self.game_view_rect(panel, size_at_input, ppp);
            self.update_preview(&ctx, pointer_over, window_focused, preview_rect);
        } else if !self.is_playing() {
            // 未 Play：编辑预览（不跑脚本）。Scene 页签激活时才有人调游戏画面渲染，
            // Game 页签自己就是唯一入口——这里不烘就只能是空白。
            self.render_edit_game_preview(&ctx);
        }
        if let Some((texture, size)) = self.game_view_frame() {
            // 纹理句柄必须在 `update_preview` **之后**取：降采样切换会换掉句柄。
            let preview_rect = self.game_view_rect(panel, size, ppp);
            // 1:1 模式下画面会超出面板，必须按面板裁剪，否则会盖到工具栏/别的面板上。
            painter.with_clip_rect(panel).image(
                texture,
                preview_rect,
                egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                egui::Color32::WHITE,
            );
            self.paint_game_view_hud(ui, &painter, panel, preview_rect, size);
            // 虚拟摇杆画在预览之上（底座在左下角，杆头跟随拖动）。
            self.paint_virtual_joystick(&painter, preview_rect);
        }
        if let Some(message) = self.preview.as_ref().and_then(PreviewSession::diagnostic) {
            let metrics = self.preview.as_ref().map(PreviewSession::readback_metrics);
            painter.rect_filled(
                egui::Rect::from_min_size(
                    response.rect.left_top() + egui::vec2(8.0, 8.0),
                    egui::vec2(response.rect.width() - 16.0, 46.0),
                ),
                4.0,
                egui::Color32::from_rgba_unmultiplied(100, 30, 30, 220),
            );
            painter.text(
                response.rect.left_top() + egui::vec2(16.0, 14.0),
                egui::Align2::LEFT_TOP,
                message,
                egui::FontId::proportional(13.0),
                egui::Color32::LIGHT_RED,
            );
            if let Some(metrics) = metrics {
                let caption = format!(
                    "回读：{} 槽位 / {} 占用 / {} 丢弃 / {} 重建 / {:.1} KiB CPU",
                    metrics.slot_count,
                    metrics.busy_count,
                    metrics.dropped,
                    metrics.buffer_rebuilds,
                    metrics.cpu_bytes as f32 / 1024.0,
                );
                painter.text(
                    response.rect.left_top() + egui::vec2(16.0, 30.0),
                    egui::Align2::LEFT_TOP,
                    caption,
                    egui::FontId::monospace(11.0),
                    egui::Color32::from_rgb(230, 180, 180),
                );
            }
        }
        let diagnostics: Vec<_> = self
            .preview_diagnostics
            .diagnostics()
            .into_iter()
            .cloned()
            .collect();
        let diagnostic_y = if self
            .preview
            .as_ref()
            .and_then(PreviewSession::diagnostic)
            .is_some()
        {
            54.0
        } else {
            8.0
        };
        let visible_diagnostics = diagnostics.iter().take(4);
        for (index, diagnostic) in visible_diagnostics.enumerate() {
            let y = diagnostic_y + index as f32 * 24.0;
            painter.rect_filled(
                egui::Rect::from_min_size(
                    response.rect.left_top() + egui::vec2(8.0, y),
                    egui::vec2(response.rect.width() - 16.0, 20.0),
                ),
                3.0,
                egui::Color32::from_rgba_unmultiplied(20, 28, 40, 210),
            );
            let message = format!(
                "{} (x{})",
                diagnostic.summary(),
                self.preview_diagnostics.occurrences(diagnostic)
            );
            painter.text(
                response.rect.left_top() + egui::vec2(14.0, y + 3.0),
                egui::Align2::LEFT_TOP,
                message,
                egui::FontId::monospace(11.0),
                preview_diagnostic_color(diagnostic.kind),
            );
        }
    }

    /// Game 视图当前该显示的那一帧：Play 期间是预览会话的纹理；未 Play 是编辑预览
    /// 烘出来的那格游戏画面（游戏相机 + UI 叠层，2D/3D 同源）。
    fn game_view_frame(&self) -> Option<(egui::TextureId, (u32, u32))> {
        if let Some(preview) = &self.preview {
            return preview.texture_id().map(|id| (id, preview.size()));
        }
        self.game_screen_texture_id()
            .map(|id| (id, self.preview_resolution))
    }

    /// 未 Play 时 Game 视图的编辑预览：用编辑运行时按游戏相机（3D 走场景相机）重画
    /// 当前场景，**不跑脚本**——画面里只有场景已摆好的内容，没有 Lua 生成的界面与状态。
    ///
    /// 与 Scene 2D 设计分辨率框里那格游戏画面同源（同一份运行时、同一张纹理、同一套
    /// revision 缓存键）：两个页签同时可见时第二个调用命中缓存，不会重复渲染。
    fn render_edit_game_preview(&mut self, ctx: &egui::Context) {
        if self.preview_resolution.0 == 0 || self.preview_resolution.1 == 0 {
            return;
        }
        self.ensure_scene_runtime();
        if self.scene_runtime.is_none() {
            return;
        }
        // 只要渲染器实例：画面渲进设计分辨率纹理，用不到面板尺寸的 `scene_texture`。
        self.ensure_scene_renderer_instance();
        if self.scene_renderer.is_none() {
            return;
        }
        self.render_scene_screen(ctx);
    }

    /// Game 视图左上角徽标：设计分辨率 + 显示缩放（Unity Game 视图风格）。
    /// 面板小于原生分辨率时按比例等比缩小适配，徽标实时反映该缩放比；
    /// 绘制虚拟摇杆（仅设备模拟选中机型且摇杆开关开启时）：半透明底座 + 跟随杆头。
    /// 底座固定预览区左下角（真机拇指位）；杆头位移来自本帧轮询写入的
    /// `stick_visual_offset`（全行程 = `VIRTUAL_STICK_RADIUS`）。
    fn paint_virtual_joystick(&self, painter: &egui::Painter, preview_rect: egui::Rect) {
        if !self.device_sim.virtual_stick_visible() || self.preview.is_none() {
            return;
        }
        let base = virtual_stick_base(preview_rect);
        let center = base.center();
        let faint = egui::Color32::from_rgba_unmultiplied(255, 255, 255, 22);
        let rim = egui::Color32::from_rgba_unmultiplied(255, 255, 255, 60);
        painter.circle_filled(center, VIRTUAL_STICK_BASE_RADIUS, faint);
        painter.circle_stroke(
            center,
            VIRTUAL_STICK_BASE_RADIUS,
            egui::Stroke::new(1.5_f32, rim),
        );
        let knob = center + self.stick_visual_offset;
        painter.circle_filled(
            knob,
            16.0,
            egui::Color32::from_rgba_unmultiplied(255, 255, 255, 70),
        );
        painter.circle_stroke(
            knob,
            16.0,
            egui::Stroke::new(
                1.5_f32,
                egui::Color32::from_rgba_unmultiplied(255, 255, 255, 120),
            ),
        );
    }

    /// 预览/显示/裁剪/安全区等体检读数收进悬停提示，不再常驻三行。
    fn paint_game_view_hud(
        &self,
        ui: &mut egui::Ui,
        painter: &egui::Painter,
        panel: egui::Rect,
        preview_rect: egui::Rect,
        size: (u32, u32),
    ) {
        let (width, height) = size;
        let ppp = painter.ctx().pixels_per_point();
        let fit = preview_fit_scale(preview_rect, ppp, width);
        // E18：设计/预览/缩放/裁剪/Safe Area 同屏读数。Game 视图等比
        // letterbox 整张预览，设计框始终完整可见，故裁剪恒为 0。
        let hud = crate::ui_editor::CanvasHud {
            design: (width, height),
            display: (
                (preview_rect.width() * ppp).round().max(0.0) as u32,
                (preview_rect.height() * ppp).round().max(0.0) as u32,
            ),
            scale: fit,
            crop: [0.0; 4],
            safe: self.display_canvas_config().safe_area,
        };
        let line = match self.game_view_zoom {
            GameViewZoom::Fit => hud.compact_line(),
            GameViewZoom::Actual => format!("{} · 1:1", hud.compact_line()),
        };
        // 设备模拟读数：显示缩放档（设备像素 / 设计像素）。HUD 常驻，随机型切换一起变。
        let line = match self.device_sim.active() {
            Some(_) => format!("{line} · {:.0}% DPI", self.device_sim.dpi() * 100.0),
            None => line,
        };
        let color = egui::Color32::from_rgb(205, 218, 232);
        let galley = painter.layout_no_wrap(line, egui::FontId::proportional(11.5), color);
        let pad = egui::vec2(7.0, 3.0);
        let badge = egui::Rect::from_min_size(
            panel.left_top() + egui::vec2(8.0, 8.0),
            galley.size() + pad * 2.0,
        );
        painter.rect_filled(
            badge,
            4.0,
            egui::Color32::from_rgba_unmultiplied(16, 21, 30, 165),
        );
        painter.rect_stroke(
            badge,
            4.0,
            egui::Stroke::new(
                1.0_f32,
                egui::Color32::from_rgba_unmultiplied(130, 170, 220, 70),
            ),
            egui::StrokeKind::Inside,
        );
        painter.galley(badge.left_top() + pad, galley, color);
        ui.interact(badge, ui.id().with("game_view_hud"), egui::Sense::hover())
            .on_hover_text(hud.details());
    }

    fn create_preview(&self, scene: &Scene) -> Result<PreviewSession, String> {
        let Some((device, queue)) = &self.gpu else {
            return Err("编辑器缺少 wgpu 上下文，无法内嵌游戏预览".to_owned());
        };
        // Windows 逐字前缀 `\\?\` 会破坏 Lua require 的 searchpath 解析，去除后再传运行时。
        let root = strip_verbatim_prefix(&self.project.root);
        // P3-R05-4：Play 与 Scene View 读同一份 shader 源（目录口径由 `shader_override_dir` 给）。
        let shader_dir = self.shader_override_dir();
        PreviewSession::create(
            device,
            queue,
            self.render_state.clone(),
            &root,
            scene,
            self.preview_resolution,
            self.scene_font_atlas.clone(),
            self.custom_font_atlases.clone(),
            self.scene_vector_atlas.clone(),
            self.custom_vector_atlases.clone(),
            Some(shader_dir.as_path()),
        )
    }

    /// 驱动预览会话：分辨率选择在 Play 期间变更时实时重建离屏纹理，
    /// 并把 egui 输入桥接为游戏输入后交给会话步进（节流/回读/上传在会话内部）。
    /// 步进 Play 预览并桥接本帧输入。
    ///
    /// * `pointer_over`：鼠标是否在 Game 视图内 —— 只影响**鼠标**事件（按钮/光标/滚轮），
    ///   否则点击编辑器其它面板会穿透到游戏；
    /// * `window_focused`：编辑器原生窗口是否持有键盘焦点（`egui::InputState::focused`）。
    ///
    /// **M22 修复**：此前两者都按「鼠标悬停在 Game 视图上」判定，于是按下 Play 后只要鼠标不在
    /// Game 视图上（很常见：用工具栏按钮进 Play 后鼠标还停在工具栏），**键盘输入会被整帧丢弃**；
    /// 手柄不受影响（它由运行时在步进时轮询合并，与快照无关），因此表现为「键盘没反应、手柄
    /// 也要把鼠标移进去才像能用」的错觉。现在键盘只要窗口有焦点就桥接；窗口失焦时用
    /// `set_focused(false)` 清空按键/鼠标/手柄的 held 状态（防卡键）。
    fn update_preview(
        &mut self,
        ctx: &egui::Context,
        pointer_over: bool,
        window_focused: bool,
        preview_rect: egui::Rect,
    ) {
        // 记一笔"本帧 Game 视图已经步进过预览"：切到 Scene 页签就没有这次调用，帧末由
        // `keep_preview_running_without_game_view` 补一步，游戏不随页签停摆（Unity 语义）。
        self.preview_stepped_this_frame = true;
        // 碰撞调试绘制跟随「覆盖层 ▸ 碰撞区域」开关：活体碰撞体 + tilemap solid 格
        // 由运行时按活相机烘进预览纹理。放在所有早退路径之前，暂停/单步/失焦也保持一致。
        if let Some(preview) = &mut self.preview {
            preview.set_collider_debug_draw(self.show_collision_overlay);
        }
        // 分辨率实时变更：会话尺寸与工具栏选择不一致时原子重建离屏纹理。
        if self
            .preview
            .as_ref()
            .is_some_and(|preview| preview.size() != self.preview_resolution)
            && let Some((device, _)) = &self.gpu
        {
            let (width, height) = self.preview_resolution;
            if let Some(preview) = &mut self.preview {
                preview.resize(device, width, height);
                // UI 参考分辨率（设计分辨率）随分辨率变更同步更新，保证 Canvas 适配一致。
                preview.set_ui_reference([width as f32, height as f32]);
            }
        }
        // 把预览最终占用的物理像素尺寸告诉会话：小于设计分辨率时它会先做面积
        // 降采样再上屏（NEAREST 直接缩小会整列吃掉字形笔画）。
        let ppp = ctx.pixels_per_point();
        let display_size = (
            (preview_rect.width() * ppp).round().max(1.0) as u32,
            (preview_rect.height() * ppp).round().max(1.0) as u32,
        );
        let device = self.gpu.as_ref().map(|(device, _)| device);
        if let Some(preview) = &mut self.preview {
            preview.set_display_size(device, display_size);
        }
        if window_focused {
            let (width, height) = self
                .preview
                .as_ref()
                .map(PreviewSession::size)
                .unwrap_or((640, 360));
            // 复用跨帧输入状态（M11-02）：held 按键/鼠标跨帧保留，`just_pressed`/
            // `just_released` 边沿只在本次模拟帧的 update 消费一次，随后在帧边界清空，
            // 避免按住的键在下一个 tick 重复触发一次性动作。
            let mut input = std::mem::take(&mut self.preview_input_state);
            input.set_focused(true);
            // 虚拟摇杆优先消费主指针：摇杆拖动不算点击游戏（返回 true 时左键桥接被抑制）。
            let stick_grabs_primary =
                self.poll_virtual_joystick(ctx, &mut input, preview_rect, pointer_over);
            self.bridge_preview_input(
                &mut input,
                ctx,
                preview_rect,
                (width, height),
                pointer_over,
                stick_grabs_primary,
            );
            // 本帧的固定步计划来自 Play 状态机（docs/55 ER-10）：
            // 暂停时 0 步（画面冻结，一次性边沿留在缓冲里等下一步），单帧步进跑恰好请求的步数。
            let elapsed = ctx.input(|i| i.stable_dt.max(0.0));
            let plan = self.play.plan_frame(elapsed);
            if plan.paused && !plan.runs_logic() {
                // 暂停：不推进预览、也不消费边沿，保留输入状态供恢复/步进使用。
                if let Some(preview) = &self.preview {
                    preview.pause_music();
                }
                ctx.request_repaint_after(std::time::Duration::from_millis(100));
                self.preview_input_state = input;
                return;
            }
            if plan.paused {
                // 单帧步进：`request_single_step(一个固定步)` 让**每次** update 恰好执行
                // 一个逻辑步；请求 N 帧就跑 N 次，然后回到冻结。
                let mut consumed = false;
                for _ in 0..plan.steps {
                    let Some(preview) = self.preview.as_mut() else {
                        break;
                    };
                    preview.request_single_step(std::time::Duration::from_secs_f32(
                        plan.delta_seconds,
                    ));
                    consumed |= consumes_input_edges(preview.update(ctx, &input));
                }
                if consumed {
                    input.finish_frame();
                }
                self.preview_input_state = input;
                return;
            }
            if let Some(preview) = &self.preview {
                preview.resume_music();
            }
            let stepped = self
                .preview
                .as_mut()
                .map(|preview| preview.update(ctx, &input))
                .is_some_and(consumes_input_edges);
            // **只有真的跑过逻辑步的帧才消费一次性边沿**（M22/W4 的编辑器侧补漏）。
            // `PreviewSession::update` 按 ~60fps 节流：未到 16ms 周期的帧返回
            // `PreviewTick::Idle`，**不跑固定步**（Lua 一次都没看到本帧输入）。此前这里
            // 无条件 `finish_frame()`，于是落在被节流帧里的按键/点击边沿被清掉而 Lua 从
            // 未见过它；而 `key_event` 只在「松开 → 按下」的跳变上产生边沿，仍按住的键
            // **不会补发**，所以那一下是**永久丢失**的——表现为「方向键切换按钮有时响应、
            // 有时完全没反应」（键按得久也没用，必须松开再按一次）。编辑器渲染帧率越高
            // （鼠标在动、面板动画等），被节流跳过的帧占比越大 → 丢失概率越高。
            // 独立 game 宿主早已有同样的守卫（`game_app.rs`：`steps > 0` 才 `finish_frame`）。
            if stepped {
                input.finish_frame();
            }
            self.preview_input_state = input;
        } else {
            // 窗口失焦（Alt-Tab 等）：清空 held 防止卡键（M11-02，含手柄按住状态与轴数字态）。
            self.preview_input_state.set_focused(false);
            // 失焦期间不再桥接输入，本帧的瞬态边沿也不该留到重新获得焦点之后——
            // 否则「在被节流帧按下 → 还没轮到逻辑步就失焦」的那一下会在回来时补触发
            // 一次幽灵按键（`set_focused(false)` 只清 held，不清 pressed/released）。
            self.preview_input_state.finish_frame();
            // 失焦 = 摇杆脱手：方向全部释放，别让摇杆键在窗口切走之后继续按住。
            self.stick_active = false;
            self.stick_visual_offset = egui::Vec2::ZERO;
            let stick_steps = self.stick.release_all();
            if let Some(preview) = &mut self.preview {
                if stick_steps.is_empty() {
                    preview.update(ctx, &InputSnapshot::default());
                } else {
                    let mut released = InputSnapshot::default();
                    crate::device_sim::apply_stick_steps(&mut released, &stick_steps);
                    preview.update(ctx, &released);
                }
            }
        }
    }

    /// 轮询编辑器侧虚拟摇杆并把它这帧的写入注入输入快照（镜像真机 `virtual_pad.lua`）：
    ///
    /// * 未模拟机型或摇杆开关关闭 → 不接管指针，并释放可能按住的方向；
    /// * 指针在底座内按下 → 抓取（`stick_grab_pos` 记录按下点，真机"抓取用按下位置"）；
    /// * 抓取中 → 杆头位移 = (实时光标 − 按下点) / 全行程，逐轴钳制到 [-1,1]，
    ///   交给 [`crate::device_sim::StickState::update`] 只在方向变化时产出
    ///   `Press/Release` 写入（按住态由引擎跨帧沿用）；
    /// * 抬手 → 释放全部方向。
    ///
    /// 返回 `true` = 本帧主指针被摇杆占用（鼠标/触摸左键桥接应被抑制，拖动摇杆不算点击游戏）。
    fn poll_virtual_joystick(
        &mut self,
        ctx: &egui::Context,
        input: &mut InputSnapshot,
        preview_rect: egui::Rect,
        pointer_over: bool,
    ) -> bool {
        let steps = if !self.device_sim.virtual_stick_visible() {
            // 未模拟机型 / 开关关闭：脱手 + 释放全部（若之前正抓着）。
            self.stick_active = false;
            self.stick_visual_offset = egui::Vec2::ZERO;
            self.stick.release_all()
        } else {
            let pointer = ctx.input(|i| i.pointer.hover_pos());
            let down = ctx.input(|i| i.pointer.primary_down());
            let base = virtual_stick_base(preview_rect);
            if self.stick_active {
                if !down {
                    // 抬手：释放全部方向并结束抓取。
                    self.stick_active = false;
                    self.stick_visual_offset = egui::Vec2::ZERO;
                    self.stick.update(false, 0.0, 0.0, VIRTUAL_STICK_DEADZONE)
                } else {
                    // 抓取中：跟随实时光标（可拖出底座，杆头按半径钳制）。
                    let offset = pointer.map_or(egui::Vec2::ZERO, |pos| pos - self.stick_grab_pos);
                    self.stick_visual_offset = clamp_vec2_len_max(offset, VIRTUAL_STICK_RADIUS);
                    let nx = (offset.x / VIRTUAL_STICK_RADIUS).clamp(-1.0, 1.0);
                    let ny = (offset.y / VIRTUAL_STICK_RADIUS).clamp(-1.0, 1.0);
                    self.stick.update(true, nx, ny, VIRTUAL_STICK_DEADZONE)
                }
            } else if down && pointer_over && pointer.is_some_and(|pos| base.contains(pos)) {
                // 新抓取：起点 = 按下位置（真机同语义）。
                self.stick_active = true;
                self.stick_grab_pos = pointer.expect("已判 Some");
                self.stick_visual_offset = egui::Vec2::ZERO;
                self.stick.update(true, 0.0, 0.0, VIRTUAL_STICK_DEADZONE)
            } else {
                Vec::new()
            }
        };
        let grabbed = self.stick_active;
        crate::device_sim::apply_stick_steps(input, &steps);
        grabbed
    }

    /// 从 egui 输入构建游戏输入快照（M20-08：**全键位**键盘 + 鼠标 + 滚轮）。
    /// 复用跨帧 held 状态；M11-02）。
    ///
    /// M22/W1：键盘仍按**全键位**桥接，但键集合不再手写——它等于引擎键表
    /// [`KeyCode::ALL`] 在 egui 上的像（`panels::keymap::preview_keys()`），
    /// 因此「引擎支持哪些键」与「预览桥接哪些键」不会再各写一份而漂移。
    /// 列表是固定的：每帧对每个键都调 `key_event`，才能同时送出按下与松开边沿
    /// （只遍历 `keys_down` 会漏掉松开 → 卡键）。
    fn bridge_preview_input(
        &self,
        input: &mut InputSnapshot,
        ctx: &egui::Context,
        preview_rect: egui::Rect,
        size: (u32, u32),
        pointer_over: bool,
        stick_grabs_primary: bool,
    ) {
        let (width, height) = size;
        ctx.input(|i| {
            // 键盘：**只要窗口有键盘焦点**就桥接（M22 修复：不再要求鼠标悬停在 Game 视图上，
            // 否则「按下 Play 后鼠标停在工具栏」会完全收不到按键）。
            let keys = crate::panels::keymap::preview_keys();
            for &egui_key in &keys {
                if let Some(game_key) = crate::panels::keymap::egui_input_key(egui_key) {
                    // 按住判定要带上**别称**：egui 报的是逻辑键，`Shift+``=` 报 `Plus`
                    // 而不是规范的 `Equals`，只看规范名会把「按住的物理键」判成松开，
                    // 进而送回一条虚假的释放边沿（见 `keymap::egui_key_aliases`）。
                    let down = i.key_down(egui_key)
                        || crate::panels::keymap::egui_key_aliases()
                            .iter()
                            .any(|(alias, code)| *code == game_key && i.key_down(*alias));
                    // egui 的 `key_down` 是**帧末按住状态**：一次「按下 + 松开」若都落在同一帧内
                    // （编辑器卡顿/长帧时常见），帧末已是松开 → 按键对预览**完全不可见**，
                    // 这跟「被节流跳过的帧吞掉边沿」是同一类丢失。用本帧的**首次按下事件**补一条
                    // down + up 边沿（egui 已把 OS 连发事件标成 `repeat = true`，这里只认
                    // 首次按下，保持「一次按下 = 一步」），松开边沿一并送出，按住状态不变。
                    if !down && preview_key_first_pressed(i, egui_key) {
                        input.key_event(game_key, true);
                        input.key_event(game_key, false);
                    } else {
                        input.key_event(game_key, down);
                    }
                }
            }
            // 鼠标：只有指针在预览矩形内才桥接（否则点击编辑器其它面板会穿透到游戏）；
            // 指针离开时送松开边沿，避免「按住左键把鼠标移出」留下卡住的点击。
            // 摇杆占用主指针时左键整体抑制（拖动摇杆不算点击游戏）。
            let left_down = pointer_over && i.pointer.primary_down() && !stick_grabs_primary;
            // 触摸模拟：左键按下 = 一根手指，写进多指槽（Lua `press_position`/
            // `pointer_count` 走真机语义）；UI 点击仍走左键通道（真机 tap = 点击）。
            if self.device_sim.touch_sim {
                let touching = left_down;
                if pointer_over && let Some(pos) = i.pointer.hover_pos() {
                    let px = (pos.x - preview_rect.min.x) / preview_rect.width().max(1.0)
                        * width.max(1) as f32;
                    let py = (pos.y - preview_rect.min.y) / preview_rect.height().max(1.0)
                        * height.max(1) as f32;
                    crate::device_sim::bridge_touch(input, touching, px as f64, py as f64);
                } else {
                    crate::device_sim::bridge_touch(input, false, 0.0, 0.0);
                }
            }
            input.mouse_event(MouseButton::Left, left_down);
            input.mouse_event(
                MouseButton::Right,
                pointer_over && i.pointer.secondary_down(),
            );
            input.mouse_event(MouseButton::Middle, pointer_over && i.pointer.middle_down());
            if pointer_over && let Some(pos) = i.pointer.hover_pos() {
                // 把 egui 屏幕坐标映射到预览像素坐标，供 Button 命中测试使用。
                let px = (pos.x - preview_rect.min.x) / preview_rect.width().max(1.0)
                    * width.max(1) as f32;
                let py = (pos.y - preview_rect.min.y) / preview_rect.height().max(1.0)
                    * height.max(1) as f32;
                input.cursor_moved(px as f64, py as f64);
            }
            if pointer_over {
                let scroll = i.smooth_scroll_delta;
                if scroll.x != 0.0 || scroll.y != 0.0 {
                    input.scroll_event(scroll.x, scroll.y);
                }
            }
        });
    }
}

/// 在面板内按 `size` 的纵横比居中（等比 letterbox，不放大到超出面板）。
fn fit_rect_to_aspect(rect: egui::Rect, size: (u32, u32)) -> egui::Rect {
    let (width, height) = size;
    let aspect = width as f32 / height.max(1) as f32;
    let mut rect = rect;
    let avail = rect.width() / rect.height().max(1.0);
    if avail > aspect {
        let width = rect.height() * aspect;
        let extra = (rect.width() - width) / 2.0;
        rect.min.x += extra;
        rect.max.x -= extra;
    } else {
        let height = rect.width() / aspect;
        let extra = (rect.height() - height) / 2.0;
        rect.min.y += extra;
        rect.max.y -= extra;
    }
    rect
}

/// Game 视图显示缩放比：预览纹理像素宽以物理像素显示时的放大/缩小比例
/// （面板逻辑宽 × pixels_per_point ÷ 原生宽）。面板小于原生分辨率时 < 1，
/// 表示按比例等比缩小适配（Unity Game 视图的 Scale 指示）。
fn preview_fit_scale(preview_rect: egui::Rect, ppp: f32, native_w: u32) -> f32 {
    if native_w == 0 {
        return 1.0;
    }
    (preview_rect.width() * ppp) / native_w as f32
}

/// 虚拟摇杆方向阈值：死区 × 全行程（与真机 `virtual_pad.lua` 的 `STICK_DEADZONE`
/// 同口径；`device_sim::StickState` 的 golden 测试就用这个值锁行为）。
const VIRTUAL_STICK_DEADZONE: f32 = 0.25;
/// 摇杆杆头全行程半径（egui 逻辑像素）。
const VIRTUAL_STICK_RADIUS: f32 = 44.0;
/// 摇杆底座（绘制 + 抓取命中）半径（egui 逻辑像素）。
const VIRTUAL_STICK_BASE_RADIUS: f32 = 40.0;

/// 摇杆底座命中矩形：预览区左下角（真机拇指位）。
fn virtual_stick_base(preview_rect: egui::Rect) -> egui::Rect {
    let center = preview_rect.left_bottom() + egui::vec2(64.0, -64.0);
    egui::Rect::from_center_size(
        center,
        egui::vec2(
            VIRTUAL_STICK_BASE_RADIUS * 2.0,
            VIRTUAL_STICK_BASE_RADIUS * 2.0,
        ),
    )
}

/// 把向量钳到最大长度（egui 版本间 `Vec2::clamp_length_max` 名字不稳定，手写一处）。
fn clamp_vec2_len_max(v: egui::Vec2, max: f32) -> egui::Vec2 {
    let len = v.length();
    if len > max && len > 0.0 {
        v * (max / len)
    } else {
        v
    }
}

/// 这一 tick 是否真的跑过固定步 —— 也就是**是否允许消费本帧的一次性输入边沿**。
///
/// [`PreviewTick::Idle`] 表示「未到 16ms 节流周期，本帧只排空在途回读、不跑逻辑步」：
/// 此时 Lua 一次都没看到本帧输入，边沿必须**保留**给下一个有效帧（`update_preview`
/// 据此决定是否 `finish_frame`）。独立 game 宿主用等价的守卫（`steps > 0` 才清边沿），
/// 编辑器 Play 预览此前漏了这一步，导致被节流帧里的按键/点击被整帧吞掉。
fn consumes_input_edges(tick: PreviewTick) -> bool {
    tick != PreviewTick::Idle
}

/// 本帧是否收到了该键的**首次按下**事件（不含 OS 连发）。
///
/// egui 在 `begin_pass` 里把「已按住时再次收到的按下事件」标成 `repeat = true`
/// （见 egui `InputState::begin_pass`），因此 `repeat == false` 就是真实按下。
/// 只用于「按下 + 松开落在同一帧」的补齐路径（见 `bridge_preview_input`）：
/// 此时 `key_down` 已是 false，只看按住状态会漏掉这一下。
fn preview_key_first_pressed(input: &egui::InputState, egui_key: egui::Key) -> bool {
    input.events.iter().any(|event| {
        matches!(
            event,
            egui::Event::Key {
                key,
                pressed: true,
                repeat: false,
                ..
            } if *key == egui_key
        )
    })
}

fn preview_diagnostic_color(kind: PreviewErrorKind) -> egui::Color32 {
    match kind {
        PreviewErrorKind::SceneLoad | PreviewErrorKind::Layout => egui::Color32::YELLOW,
        PreviewErrorKind::AssetMissing | PreviewErrorKind::ScriptRuntime => {
            egui::Color32::LIGHT_RED
        }
        PreviewErrorKind::Render | PreviewErrorKind::Input => egui::Color32::LIGHT_BLUE,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SceneTool;
    use crate::WorkspaceTab;
    use editor::PlayState;
    use editor::ProjectInfo;
    use editor::open_project;
    use eframe::egui::{self, Event, Key, Modifiers, MouseWheelUnit, PointerButton, RawInput};
    use rustlua_infra::logging::LogSink;
    use rustlua_input::input::{KeyCode, MouseButton};
    use rustlua_scene::scene::SceneEntityId;
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::time::{SystemTime, UNIX_EPOCH};

    /// 无 GPU 上下文 + 含一个实体的编辑器应用（用于失败路径测试）。
    fn app_with_scene() -> EditorApp {
        let root = PathBuf::from(std::env::var("TEMP").unwrap_or_else(|_| ".".into()))
            .join(format!("rustlua-m11-01-{}", std::process::id()));
        let project = ProjectInfo {
            root,
            version: "test".into(),
            directories: Vec::new(),
        };
        let mut app = EditorApp::new(project, None, LogSink::new(64));
        app.document.new_scene("main");
        app.document
            .current_scene
            .as_mut()
            .unwrap()
            .scene
            .add_entity(SceneEntityId(1), "Root", None)
            .unwrap();
        app
    }

    fn unique_token() -> u128 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock should be valid")
            .as_nanos()
    }

    fn temp_root(label: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "rustlua-m14-01-game-view-{label}-{}",
            unique_token()
        ))
    }

    fn sample_project_root() -> PathBuf {
        rustlua_infra::games_dir().join("examples").join("game_api")
    }

    fn copy_dir(source: &Path, destination: &Path) {
        if !source.is_dir() {
            return;
        }
        for entry in fs::read_dir(source).unwrap() {
            let entry = entry.unwrap();
            let source_path = entry.path();
            let target_path = destination.join(entry.file_name());
            if entry.file_type().unwrap().is_dir() {
                fs::create_dir_all(&target_path).unwrap();
                copy_dir(&source_path, &target_path);
            } else {
                if let Some(parent) = target_path.parent() {
                    fs::create_dir_all(parent).unwrap();
                }
                fs::copy(&source_path, &target_path).unwrap();
            }
        }
    }

    fn copy_sample_project(label: &str) -> PathBuf {
        let source = sample_project_root();
        assert!(
            source.join("project.toml").is_file(),
            "sample project missing: {}",
            source.display()
        );
        let root = temp_root(label);
        fs::create_dir_all(&root).unwrap();
        fs::copy(source.join("project.toml"), root.join("project.toml")).unwrap();
        copy_dir(&source.join("scripts"), &root.join("scripts"));
        copy_dir(&source.join("scenes"), &root.join("scenes"));
        copy_dir(&source.join("assets"), &root.join("assets"));
        root
    }

    fn test_device() -> Option<(wgpu::Device, wgpu::Queue)> {
        let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor::default());
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::LowPower,
            compatible_surface: None,
            force_fallback_adapter: true,
        }))
        .ok()?;
        pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("rustlua-game-view-test"),
            required_features: wgpu::Features::empty(),
            experimental_features: wgpu::ExperimentalFeatures::disabled(),
            required_limits: wgpu::Limits::default(),
            memory_hints: wgpu::MemoryHints::Performance,
            trace: wgpu::Trace::Off,
        }))
        .ok()
    }

    /// R-01：无 GPU 时 Play 初始化失败，绝不进入 Playing，也不设置 play_session。
    #[test]
    fn play_failed_without_gpu_never_enters_playing() {
        let mut app = app_with_scene();
        app.play();
        assert_eq!(app.play_state(), PlayState::StartFailed);
        assert!(
            app.play_session.is_none(),
            "初始化失败不得持有 play_session"
        );
        assert!(!app.is_playing(), "StartFailed 不是运行态");
        assert!(app.preview.is_none());
        assert!(app.status.contains("游戏预览启动失败"), "需给用户可读错误");
        assert_eq!(app.play.failures(), 1, "失败必须被控制器记录");
    }

    /// M11-01：is_playing 反映状态机而非仅 play_session 是否被设置。
    #[test]
    fn is_playing_reflects_state_machine() {
        let mut app = app_with_scene();
        assert_eq!(app.play_state(), PlayState::Editing);
        assert!(!app.is_playing());
        app.play.set_state_for_test(PlayState::Starting);
        assert!(app.is_playing());
        app.play.set_state_for_test(PlayState::Playing);
        assert!(app.is_playing());
        app.play.set_state_for_test(PlayState::StartFailed);
        assert!(!app.is_playing(), "StartFailed 必须保持编辑态");
        app.play.set_state_for_test(PlayState::Stopping);
        assert!(app.is_playing());
        app.play.set_state_for_test(PlayState::Editing);
        assert!(!app.is_playing());
    }

    /// M11-01：未进入 Play 时 Stop 是安全 no-op，状态保持 Editing。
    #[test]
    fn stop_without_play_is_noop() {
        let mut app = app_with_scene();
        app.stop();
        assert_eq!(app.play_state(), PlayState::Editing);
        assert!(app.play_session.is_none());
    }

    /// M11-02：跨帧复用同一 InputSnapshot 的 held 状态 + 帧边界 finish_frame 后，
    /// 按住的键只在按下那一帧触发 just_pressed，后续 tick 不重复触发一次性动作。
    #[test]
    fn held_key_reuse_does_not_repeat_just_pressed_across_ticks() {
        let mut state = InputSnapshot::default();
        // 第 1 tick：按下 W。
        state.key_event(KeyCode::KeyW, true);
        assert!(state.just_pressed(KeyCode::KeyW));
        state.finish_frame();
        // 第 2 tick：继续按住 W（模拟 bridge_preview_input 再次写入 true）。
        state.key_event(KeyCode::KeyW, true);
        assert!(
            !state.just_pressed(KeyCode::KeyW),
            "按住期间不得重复触发一次性动作"
        );
        assert!(state.is_down(KeyCode::KeyW));
        state.finish_frame();
        // 松开 W：产生 just_released 且不再 held。
        state.key_event(KeyCode::KeyW, false);
        assert!(state.just_released(KeyCode::KeyW));
        state.finish_frame();
        assert!(!state.is_down(KeyCode::KeyW));
    }

    /// M11-02：失焦清空 held 状态防止卡键。
    #[test]
    fn focus_loss_clears_held_state_prevents_stuck_input() {
        let mut state = InputSnapshot::default();
        state.key_event(KeyCode::KeyW, true);
        state.mouse_event(MouseButton::Left, true);
        state.clear_all();
        assert!(!state.is_down(KeyCode::KeyW));
        assert!(!state.mouse_is_down(MouseButton::Left));
    }

    /// M22/W4：失焦期间不桥接输入，本帧残留的按下边沿也不得留到重新聚焦之后——
    /// 否则「在被节流帧按下 → 还没轮到逻辑步就 Alt-Tab」的那一下会在回来时补触发一次
    /// 幽灵按键（`set_focused(false)` 只清 held，不清 pressed/released）。
    #[test]
    fn focus_loss_drops_pending_press_edges() {
        let mut state = InputSnapshot::default();
        // 被节流帧里按下：边沿已记、held 也在，但还没有逻辑步来消费它。
        state.key_event(KeyCode::ArrowDown, true);
        assert!(state.just_pressed(KeyCode::ArrowDown));
        // 与 `update_preview` 的失焦分支同序。
        state.set_focused(false);
        state.finish_frame();
        state.set_focused(true);
        assert!(!state.is_down(KeyCode::ArrowDown), "失焦必须清 held");
        assert!(
            !state.just_pressed(KeyCode::ArrowDown),
            "重新聚焦后不得补触发失焦前的按下"
        );
    }

    #[test]
    fn sample_project_stop_restores_editor_context_and_clears_preview_input() {
        let root = copy_sample_project("stop");
        let project = open_project(&root).unwrap();
        let mut app = EditorApp::new(project, None, LogSink::new(64));
        app.refresh_resources();
        app.open_scene_resource(PathBuf::from("scenes/api_gameplay.scene"));
        let original = app.document.current_scene.as_ref().unwrap().clone();
        let original_selection = Some(SceneEntityId(2));
        let original_zoom = app.scene_zoom;
        let original_pan = app.scene_state.pan;
        let original_tool = app.scene_tool();
        let original_tab = app.workspace_tab;

        app.selection
            .set_single(SceneEntityId(2), editor::SelectionSource::Hierarchy);
        app.editor_context_snapshot = Some(app.capture_editor_context());
        app.play_session = Some(PlaySession::start(&original));
        app.play.set_state_for_test(PlayState::Playing);
        app.workspace_tab = WorkspaceTab::Game;
        app.set_scene_tool(SceneTool::Move);
        app.scene_zoom = 1.6;
        app.scene_state.pan = egui::vec2(42.0, -17.0);
        app.preview_input_state.key_event(KeyCode::KeyW, true);
        app.preview_input_state.mouse_event(MouseButton::Left, true);
        app.play_session
            .as_mut()
            .unwrap()
            .runtime_document_mut()
            .scene
            .entities
            .get_mut(&SceneEntityId(2))
            .unwrap()
            .name = "RuntimePlayer".to_owned();

        app.stop();

        assert_eq!(app.play_state(), PlayState::Editing);
        assert_eq!(app.workspace_tab, original_tab);
        assert!(app.play_session.is_none());
        assert!(!app.preview_input_state.is_down(KeyCode::KeyW));
        assert!(!app.preview_input_state.mouse_is_down(MouseButton::Left));
        assert_eq!(app.selection.primary(), original_selection);
        assert_eq!(app.selection.source(), editor::SelectionSource::Hierarchy);
        assert_eq!(app.scene_tool(), original_tool);
        assert_eq!(app.scene_zoom, original_zoom);
        assert_eq!(app.scene_state.pan, original_pan);
        assert_eq!(app.document.current_scene.as_ref().unwrap(), &original);
        assert_eq!(app.status, "运行已停止，运行期改动已丢弃");
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn sample_project_play_starts_preview_and_switches_to_game_tab() {
        let Some((device, queue)) = test_device() else {
            return;
        };
        let root = copy_sample_project("play-start");
        let project = open_project(&root).unwrap();
        let mut app = EditorApp::new(project, Some((device, queue)), LogSink::new(64));
        app.refresh_resources();
        app.open_scene_resource(PathBuf::from("scenes/ui_test.scene"));

        app.play();

        assert_eq!(app.play_state(), PlayState::Playing);
        assert!(
            app.play_session.is_some(),
            "play should create play_session"
        );
        assert!(app.preview.is_some(), "play should create preview session");
        assert_eq!(app.workspace_tab, WorkspaceTab::Game);
        assert_eq!(app.status, "已开始运行，运行期改动与编辑数据隔离");
        assert_eq!(
            app.preview.as_ref().map(PreviewSession::size),
            Some(app.preview_resolution)
        );
        let _ = fs::remove_dir_all(root);
    }

    /// M22/W4（编辑器侧）端到端回归：**Play 预览被节流跳过的帧不得吞掉按键边沿**。
    ///
    /// 预览按 ~60fps 节流：未到周期的帧只排空回读、**不跑固定步**（`PreviewTick::Idle`）。
    /// 此前 `update_preview` 无条件 `finish_frame()`，于是落在这种帧里的按下被清掉而 Lua
    /// 从未见过它；`key_event` 只在「松开 → 按下」跳变上产生边沿，仍按住的键不会补发 →
    /// 那一下**永久丢失**（用户实测：「键盘按上下键切换按钮，有时响应，有时不响应」）。
    /// 这里用 `force_throttled()` 确定性地制造一个 Idle 帧：边沿必须活到下一个有效帧。
    #[test]
    fn play_preview_throttled_frame_preserves_key_edges() {
        let Some((device, queue)) = test_device() else {
            return;
        };
        let root = copy_sample_project("preview-idle-edge");
        let project = open_project(&root).unwrap();
        let mut app = EditorApp::new(project, Some((device, queue)), LogSink::new(64));
        app.refresh_resources();
        app.open_scene_resource(PathBuf::from("scenes/ui_test.scene"));
        app.play();
        assert!(
            app.preview.is_some(),
            "Play should create a preview session"
        );

        let ctx = egui::Context::default();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(640.0, 360.0));
        let pass = |events: Vec<Event>| RawInput {
            screen_rect: Some(screen),
            events,
            ..Default::default()
        };
        let arrow_down = Event::Key {
            key: Key::ArrowDown,
            physical_key: Some(Key::ArrowDown),
            pressed: true,
            repeat: false,
            modifiers: Modifiers::default(),
        };

        // 第 1 帧：到期 → 步进（本帧无按键），建立 last_tick。
        ctx.begin_pass(pass(Vec::new()));
        app.update_preview(&ctx, true, true, screen);
        let _ = ctx.end_pass();
        assert!(app.preview.is_some());

        // 第 2 帧：强制落在节流周期内（Idle，不跑固定步）→ 此时按下方向键。
        if let Some(preview) = app.preview.as_mut() {
            preview.force_throttled();
        }
        ctx.begin_pass(pass(vec![arrow_down]));
        app.update_preview(&ctx, true, true, screen);
        let _ = ctx.end_pass();
        assert!(
            app.preview_input_state.just_pressed(KeyCode::ArrowDown),
            "被节流跳过的帧（没跑固定步）不得消费按键边沿"
        );

        // 第 3 帧：**到期** → 步进 → 边沿被正常消费，不重复触发。
        // 注意：被节流的那一帧不推进 `last_tick`，所以紧接的下一帧仍在周期内——
        // 这里显式 `force_tick()` 才能确定性地拿到一个有效帧。
        if let Some(preview) = app.preview.as_mut() {
            preview.force_tick();
        }
        ctx.begin_pass(pass(Vec::new()));
        app.update_preview(&ctx, true, true, screen);
        let _ = ctx.end_pass();
        assert!(
            !app.preview_input_state.just_pressed(KeyCode::ArrowDown),
            "有效帧消费边沿后不得重复触发"
        );
        let _ = fs::remove_dir_all(root);
    }

    /// 显示缩放比 = 面板逻辑宽 × pixels_per_point ÷ 原生宽：
    /// 面板小于原生分辨率时 < 1（等比缩小适配），面板更大或高 DPI 时放大。
    /// 1:1 模式：1 设计像素 = 1 物理像素（150% DPI 下 1280×720 占 853⅓×480 逻辑点）。
    #[test]
    fn actual_zoom_maps_one_design_pixel_to_one_physical_pixel() {
        let panel = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(500.0, 280.0));
        let rect = game_view_rect_for(
            GameViewZoom::Actual,
            panel,
            (1280, 720),
            1.5,
            egui::Vec2::ZERO,
        );
        assert!((rect.width() - 1280.0 / 1.5).abs() < 1e-3);
        assert!((rect.height() - 720.0 / 1.5).abs() < 1e-3);
        // 物理像素数就是设计分辨率 → 会话不必降采样，NEAREST 1:1 锐利。
        assert!((rect.width() * 1.5 - 1280.0).abs() < 1e-2);
        // 居中：中心与面板一致。
        assert!((rect.center().x - panel.center().x).abs() < 1e-3);
        assert!((rect.center().y - panel.center().y).abs() < 1e-3);
    }

    /// 适应模式沿用等比 letterbox（页面内完整可见，可能 < 1 倍）。
    #[test]
    fn fit_zoom_letterboxes_the_whole_frame() {
        let panel = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(500.0, 280.0));
        let rect = game_view_rect_for(GameViewZoom::Fit, panel, (1280, 720), 1.5, egui::Vec2::ZERO);
        assert!(rect.width() <= panel.width() + 0.5);
        assert!(rect.height() <= panel.height() + 0.5);
        assert!((rect.width() / rect.height() - 16.0 / 9.0).abs() < 1e-3);
        // 平移量在适应模式下不参与计算。
        let shifted = game_view_rect_for(
            GameViewZoom::Fit,
            panel,
            (1280, 720),
            1.5,
            egui::vec2(40.0, 0.0),
        );
        assert_eq!(rect, shifted);
    }

    /// 1:1 的平移上限：内容超出面板才有可拖的余量，且两轴独立。
    #[test]
    fn actual_zoom_pan_limit_only_covers_overflow() {
        // 面板 500×400 逻辑，内容 853⅓×480 逻辑 → x 余量 (853.3-500)/2，y 余量 (480-400)/2。
        let panel = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(500.0, 400.0));
        let limit = game_view_pan_limit(GameViewZoom::Actual, panel, (1280, 720), 1.5);
        assert!((limit.x - (1280.0 / 1.5 - 500.0) * 0.5).abs() < 1e-3);
        assert!((limit.y - (720.0 / 1.5 - 400.0) * 0.5).abs() < 1e-3);
        // 面板比内容还大 → 不许拖（余量为 0），否则会把画面拖离面板中心。
        let big = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1200.0, 800.0));
        let none = game_view_pan_limit(GameViewZoom::Actual, big, (1280, 720), 1.5);
        assert_eq!(none, egui::Vec2::ZERO);
        // 适应模式恒无可拖余量。
        assert_eq!(
            game_view_pan_limit(GameViewZoom::Fit, panel, (1280, 720), 1.5),
            egui::Vec2::ZERO
        );
    }

    /// 缩放模式字符串要能往返，未知值由 `parse` 拒绝（布局层回落 `fit`）。
    #[test]
    fn game_view_zoom_parses_its_persisted_names() {
        for zoom in GameViewZoom::ALL {
            assert_eq!(GameViewZoom::parse(zoom.as_str()), Some(zoom));
        }
        assert_eq!(GameViewZoom::parse("100%"), None);
        assert_eq!(GameViewZoom::default(), GameViewZoom::Fit);
    }

    #[test]
    fn preview_fit_scale_measures_display_scale() {
        // 原生 1280，显示宽 640 逻辑像素、ppp 1 → 等比缩小到一半。
        let preview_rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(640.0, 360.0));
        assert!((preview_fit_scale(preview_rect, 1.0, 1280) - 0.5).abs() < 1e-6);
        // 面板逻辑宽不变但 ppp 翻倍（150% DPI 物理像素更多）→ 物理显示 2 倍。
        assert!((preview_fit_scale(preview_rect, 2.0, 640) - 2.0).abs() < 1e-6);
        // 原生宽为 0 的退化输入：返回 1.0，避免除零。
        assert_eq!(preview_fit_scale(preview_rect, 1.0, 0), 1.0);
    }

    /// M22/W4（编辑器侧）：被节流跳过的帧（`PreviewTick::Idle`，没跑固定步）
    /// **不得**消费一次性输入边沿。
    #[test]
    fn idle_preview_frame_must_not_consume_input_edges() {
        assert!(
            !consumes_input_edges(PreviewTick::Idle),
            "Idle = 未到节流周期、没跑固定步 → 边沿必须留到下一有效帧"
        );
        // 真正跑过（或尝试跑过）固定步的 tick 才允许清边沿。
        assert!(consumes_input_edges(PreviewTick::Rendered));
        assert!(consumes_input_edges(PreviewTick::Pending));
        assert!(consumes_input_edges(PreviewTick::Failed));
    }

    /// M22/W4（编辑器侧）：同一帧内「按下 + 松开」也必须产生按下边沿。
    ///
    /// `bridge_preview_input` 轮询的是 egui 的 `key_down`（**帧末**按住状态）：一次极短的
    /// 点按若整个落在同一帧里（编辑器长帧/卡顿时常见），帧末已是松开态 —— 只按轮询结果
    /// 桥接就会**整帧漏掉**这一次按下（与「被节流帧吞边沿」同类）。这里锁住补齐路径。
    #[test]
    fn bridge_preview_input_keeps_same_frame_tap() {
        let app = app_with_scene();
        let ctx = egui::Context::default();
        let preview_rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(200.0, 100.0));
        let key_event = |pressed: bool| Event::Key {
            key: Key::ArrowDown,
            physical_key: Some(Key::ArrowDown),
            pressed,
            repeat: false,
            modifiers: Modifiers::default(),
        };
        let raw = RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(320.0, 240.0),
            )),
            // 按下与松开都在同一帧内 → `key_down(ArrowDown) == false`。
            events: vec![key_event(true), key_event(false)],
            ..Default::default()
        };
        ctx.begin_pass(raw);
        let mut input = InputSnapshot::default();
        app.bridge_preview_input(&mut input, &ctx, preview_rect, (200, 100), true, false);
        let _ = ctx.end_pass();

        assert!(
            !input.is_down(KeyCode::ArrowDown),
            "帧末已经是松开态（按住状态不应残留）"
        );
        assert!(
            input.just_pressed(KeyCode::ArrowDown),
            "同一帧内的快速点按必须保留按下边沿（否则方向键会偶发无反应）"
        );
        assert!(
            input.just_released(KeyCode::ArrowDown),
            "补齐路径同时要送出松开边沿"
        );
    }

    /// 复现「方向键有时没反应」的机制：在没跑固定步的帧里清边沿，这一下按下就
    /// **永久**丢了——`key_event` 只在「松开 → 按下」跳变上产生边沿，仍按住的键
    /// 不会补发（时长再长也没用，必须松开重按）。
    #[test]
    fn clearing_edges_in_idle_frame_loses_a_press_forever() {
        // 旧行为（无条件 `finish_frame`）：边沿被吃掉，下一帧只剩 held。
        let mut old = InputSnapshot::default();
        old.key_event(KeyCode::ArrowDown, true);
        assert!(old.just_pressed(KeyCode::ArrowDown));
        old.finish_frame();
        old.key_event(KeyCode::ArrowDown, true); // 每帧重喂「仍然按住」
        assert!(old.is_down(KeyCode::ArrowDown));
        assert!(
            !old.just_pressed(KeyCode::ArrowDown),
            "机制复现：Idle 帧清边沿后，按住不放也再没有 just_pressed"
        );

        // 修复后（Idle 帧保留边沿）：下一个有效帧照样把 `just_pressed` 交给 Lua。
        let mut fixed = InputSnapshot::default();
        fixed.key_event(KeyCode::ArrowDown, true);
        if consumes_input_edges(PreviewTick::Idle) {
            fixed.finish_frame();
        }
        fixed.key_event(KeyCode::ArrowDown, true);
        assert!(
            fixed.just_pressed(KeyCode::ArrowDown),
            "Idle 帧必须把按下边沿留到下一有效帧（否则方向键会随机失效）"
        );
    }

    #[test]
    fn bridge_preview_input_maps_keys_cursor_and_scroll() {
        let app = app_with_scene();
        let ctx = egui::Context::default();
        let preview_rect =
            egui::Rect::from_min_max(egui::pos2(10.0, 20.0), egui::pos2(210.0, 120.0));
        let raw = RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(320.0, 240.0),
            )),
            events: vec![
                Event::Key {
                    key: Key::W,
                    physical_key: Some(Key::W),
                    pressed: true,
                    repeat: false,
                    modifiers: Modifiers::default(),
                },
                Event::PointerMoved(egui::pos2(60.0, 70.0)),
                Event::PointerButton {
                    pos: egui::pos2(60.0, 70.0),
                    button: PointerButton::Primary,
                    pressed: true,
                    modifiers: Modifiers::default(),
                },
                Event::MouseWheel {
                    unit: MouseWheelUnit::Point,
                    delta: egui::vec2(0.0, 24.0),
                    modifiers: Modifiers::default(),
                },
            ],
            ..Default::default()
        };
        ctx.begin_pass(raw);
        let mut input = InputSnapshot::default();
        app.bridge_preview_input(&mut input, &ctx, preview_rect, (200, 100), true, false);
        let _ = ctx.end_pass();

        assert!(input.is_down(KeyCode::KeyW));
        assert!(input.mouse_is_down(MouseButton::Left));
        assert_eq!(input.cursor_position(), (50.0, 50.0));
        assert_eq!(input.scroll_delta().0, 0.0);
        assert!(
            input.scroll_delta().1 > 0.0,
            "mouse wheel should produce positive smooth scroll delta"
        );
    }

    /// M22/W1：Play 预览键盘桥接为**全键位**，且键集合不再手写——它就是引擎键表
    /// [`KeyCode::ALL`] 在 egui 上的像（`panels::keymap::preview_keys()`）。
    ///
    /// 因此这里直接对**整张预览键集合**断言（旧版本只列出动作表默认绑定用到的
    /// 20 来个键，与手写的 `PREVIEW_KEYS` 常量为同一份清单，漏项时两边一起错、
    /// 断言却照样通过）：「引擎支持哪些键 → 预览就桥接哪些键」现在由测试锁住。
    #[test]
    fn bridge_preview_input_covers_full_keyboard() {
        let app = app_with_scene();
        let ctx = egui::Context::default();
        let preview_rect = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(200.0, 100.0));
        // 动作表默认绑定用到的键 + 会暴露身份换算问题的符号/功能键。
        let pressed = [
            Key::J,
            Key::K,
            Key::G,
            Key::T,
            Key::Q,
            Key::I,
            Key::P,
            Key::B,
            Key::F,
            Key::X,
            Key::U,
            Key::L,
            Key::R,
            Key::C,
            Key::Num1,
            Key::Num9,
            Key::Minus,
            Key::Plus,
            Key::Comma,
            Key::Backslash,
            Key::Quote,
            Key::F4,
        ];
        let raw = RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(320.0, 240.0),
            )),
            events: pressed
                .iter()
                .map(|key| Event::Key {
                    key: *key,
                    physical_key: Some(*key),
                    pressed: true,
                    repeat: false,
                    modifiers: Modifiers::default(),
                })
                .collect(),
            ..Default::default()
        };
        ctx.begin_pass(raw);
        let mut input = InputSnapshot::default();
        app.bridge_preview_input(&mut input, &ctx, preview_rect, (200, 100), true, false);
        let _ = ctx.end_pass();

        // 期望值取自**唯一**的转换表（`keymap::egui_input_key`），而不是测试里
        // 再写一份字符表：预览桥接与重绑定捕获因此共用同一套键身份。
        //
        // 注意这里断言的是**物理键集合**而不是「逐字符一一对应」：`pressed` 里的
        // `Plus` 与 `Equals` 是同一个物理键 `Equal` 的两种逻辑写法（见下方断言），
        // egui 的 `keys_down` 只保留其中一种，所以期望值按映射后的 `KeyCode` 去重。
        let mut expected: Vec<KeyCode> = Vec::new();
        for egui_key in [
            Key::J,
            Key::K,
            Key::G,
            Key::T,
            Key::Q,
            Key::I,
            Key::P,
            Key::B,
            Key::F,
            Key::X,
            Key::U,
            Key::L,
            Key::R,
            Key::C,
            Key::Num1,
            Key::Num9,
            // `=` 是桥接迭代的**规范形式**（`egui_key(KeyCode::Equal) == Equals`）：
            // 按住它必须落成 `Equal`。`+`（Shift 下的 logical key）是同一个物理键的
            // 别名，两者都映射到 `key:equal` —— 见下方 `egui_input_key` 的断言。
            Key::Equals,
            Key::Plus,
            Key::Minus,
            Key::Comma,
            Key::Backslash,
            Key::Quote,
            Key::F4,
        ] {
            let code = crate::panels::keymap::egui_input_key(egui_key)
                .unwrap_or_else(|| panic!("{egui_key:?} 必须在引擎键域内"));
            if !expected.contains(&code) {
                expected.push(code);
            }
        }
        for code in expected {
            assert!(
                input.is_down(code),
                "{code:?} 未桥接（Play 预览键位不完整）"
            );
        }
        // F4：引擎键身份与独立窗口一致（同一个键在四处宿主里都是 `KeyCode::F4`）。
        assert!(input.is_down(KeyCode::F4));
        // `+` 与 `=` 是**同一个物理键**：egui-winit 报的是 logical key（未按 Shift 的 `=`
        // 是 `Equals`，Shift 下是 `Plus`），两种写法都必须落到 `key:equal`，否则玩家按住
        // Shift 就会得到第二个「新键」（v1 的字符身份正是这么丢信息的）。
        assert_eq!(
            crate::panels::keymap::egui_input_key(Key::Plus),
            Some(KeyCode::Equal)
        );
        assert_eq!(
            crate::panels::keymap::egui_input_key(Key::Equals),
            Some(KeyCode::Equal)
        );
        assert!(
            input.is_down(KeyCode::Equal),
            "Shift+`=` 必须落到 Equal 物理键"
        );

        // 松开边沿必须送到：egui 的 held 集合只在收到释放事件时变化，因此这里显式
        // 送一帧「全部释放」事件（模拟按键抬起），桥接必须把它翻成 released。
        input.finish_frame();
        ctx.begin_pass(RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(320.0, 240.0),
            )),
            events: pressed
                .iter()
                .map(|key| Event::Key {
                    key: *key,
                    physical_key: Some(*key),
                    pressed: false,
                    repeat: false,
                    modifiers: Modifiers::default(),
                })
                .collect(),
            ..Default::default()
        });
        app.bridge_preview_input(&mut input, &ctx, preview_rect, (200, 100), true, false);
        let _ = ctx.end_pass();
        assert!(!input.is_down(KeyCode::KeyJ));
        assert!(
            input.just_released(KeyCode::KeyJ),
            "松开边沿必须桥接（否则 Play 里会卡键）"
        );
        assert!(!input.is_down(KeyCode::Equal), "`+` 键松开后不得残留 held");
    }

    /// M22 回归：**Play 预览的键盘不依赖鼠标悬停**。
    ///
    /// 之前 `draw_game_view` 用「鼠标是否在 Game 视图内」当作「是否桥接输入」，于是按下 Play 后
    /// 鼠标停在工具栏/面板上时键盘完全没有反应（用户实测：Play 里标题界面键盘与手柄都「选不动」，
    /// 其中键盘就是这个门控造成的）。现在键盘只看窗口焦点；鼠标仍要求指针在预览矩形内，
    /// 并且指针移出时送松开边沿（不留下卡住的点击）。
    #[test]
    fn preview_keyboard_does_not_require_pointer_hover() {
        let app = app_with_scene();
        let ctx = egui::Context::default();
        let preview_rect =
            egui::Rect::from_min_max(egui::pos2(10.0, 20.0), egui::pos2(210.0, 120.0));
        let raw = RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(320.0, 240.0),
            )),
            events: vec![
                Event::Key {
                    key: Key::ArrowDown,
                    physical_key: Some(Key::ArrowDown),
                    pressed: true,
                    repeat: false,
                    modifiers: Modifiers::default(),
                },
                Event::PointerButton {
                    pos: egui::pos2(60.0, 70.0),
                    button: PointerButton::Primary,
                    pressed: true,
                    modifiers: Modifiers::default(),
                },
            ],
            ..Default::default()
        };
        ctx.begin_pass(raw);
        let mut input = InputSnapshot::default();
        // `pointer_over = false`：鼠标不在 Game 视图内（指针事件也落在别处）。
        app.bridge_preview_input(&mut input, &ctx, preview_rect, (200, 100), false, false);
        let _ = ctx.end_pass();

        assert!(
            input.is_down(KeyCode::ArrowDown),
            "鼠标不在 Game 视图内时按键仍必须桥接"
        );
        assert!(
            !input.mouse_is_down(MouseButton::Left),
            "指针不在预览内时鼠标按下不得进入游戏"
        );
        assert_eq!(
            input.cursor_position(),
            (0.0, 0.0),
            "指针在预览外不更新光标"
        );
    }

    /// E18：切换预览分辨率只 resize **现有** `PreviewSession`（保留运行时与渲染器），
    /// 同尺寸重复帧不重建目标；分辨率变化时尺寸立即生效。
    #[test]
    fn preview_resolution_switch_reuses_the_same_session() {
        let Some((device, queue)) = test_device() else {
            return;
        };
        let root = copy_sample_project("preview-resize-reuse");
        let project = open_project(&root).unwrap();
        let mut app = EditorApp::new(project, Some((device, queue)), LogSink::new(64));
        app.refresh_resources();
        app.open_scene_resource(PathBuf::from("scenes/ui_test.scene"));
        app.play();
        assert!(app.preview.is_some(), "play 应创建预览会话");
        let session_before = app.preview.as_ref().unwrap() as *const PreviewSession;
        let size_before = app.preview.as_ref().unwrap().size();

        let ctx = egui::Context::default();
        let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(320.0, 180.0));
        ctx.begin_pass(RawInput::default());
        app.update_preview(&ctx, false, true, rect);
        let _ = ctx.end_pass();
        assert_eq!(
            app.preview.as_ref().unwrap().size(),
            size_before,
            "同尺寸不应重建渲染目标"
        );

        app.preview_resolution = (640, 360);
        ctx.begin_pass(RawInput::default());
        app.update_preview(&ctx, false, true, rect);
        let _ = ctx.end_pass();
        assert_eq!(app.preview.as_ref().unwrap().size(), (640, 360));
        assert_eq!(
            app.preview.as_ref().unwrap() as *const PreviewSession,
            session_before,
            "切分辨率应复用同一 PreviewSession（不重建运行时/渲染器）"
        );
        let _ = fs::remove_dir_all(root);
    }

    /// 未 Play 时 Game 视图显示当前场景（编辑预览，不跑脚本）：没有 `PreviewSession`
    /// 也要把游戏画面烘出来，且不得因此进入 Play。
    #[test]
    fn edit_game_view_renders_scene_without_play() {
        let Some((device, queue)) = test_device() else {
            return;
        };
        let root = copy_sample_project("edit-game-view");
        let project = open_project(&root).unwrap();
        let mut app = EditorApp::new(project, Some((device, queue)), LogSink::new(64));
        app.refresh_resources();
        app.open_scene_resource(PathBuf::from("scenes/ui_test.scene"));

        let ctx = egui::Context::default();
        ctx.begin_pass(RawInput::default());
        app.render_edit_game_preview(&ctx);
        let _ = ctx.end_pass();

        assert!(!app.is_playing(), "编辑预览不得进入 Play");
        assert!(app.preview.is_none(), "编辑预览不创建 Play 预览会话");
        assert!(
            app.scene_screen_texture.is_some(),
            "未 Play 也要烘出游戏画面纹理"
        );
        assert!(
            app.scene_screen_cache_key.is_some(),
            "渲染路径应真的跑过（不是提前返回）"
        );
        let _ = fs::remove_dir_all(root);
    }

    /// 端到端：未捕获错误 → 现场落盘 + 致命弹窗 + 冻结 Play；一键复现 → 重跑并在出错行前停住。
    ///
    /// 这条走的是真实链路：脚本 `update()` 里抛错 → `xpcall` 守卫抓栈/局部变量 → 容错档
    /// 计数到上限判致命 → `PreviewSession` 落盘 → 面板弹窗并暂停 Play → 复现重跑挂断点。
    #[test]
    fn uncaught_script_error_reports_fatal_snapshot_and_replays_to_the_error_line() {
        let Some((device, queue)) = test_device() else {
            return;
        };
        let root = temp_root("crash-e2e");
        fs::create_dir_all(root.join("scripts")).unwrap();
        // `EditorApp::new` 以 project.toml 是否存在判定 project_loaded；复现要求工程已打开。
        fs::write(
            root.join("project.toml"),
            "[project]\nname = \"crash-e2e\"\nversion = \"0.1.0\"\n",
        )
        .unwrap();
        fs::write(
            root.join("scripts").join("main.lua"),
            "local function boom()\n\
             \tlocal marker = 'e2e'\n\
             \terror('e2e-' .. marker)\n\
             end\n\
             \n\
             function update()\n\
             \tboom()\n\
             end\n",
        )
        .unwrap();
        let project = ProjectInfo {
            root: root.clone(),
            version: "test".into(),
            directories: Vec::new(),
        };
        let mut app = EditorApp::new(project, Some((device, queue)), LogSink::new(64));
        app.document.new_scene("main");
        app.play();
        assert!(app.preview.is_some(), "play 应创建预览会话");
        // 默认容错上限 60；调到 1 让首次未捕获错误就是"停用回调"的那一次（致命）。
        app.preview
            .as_mut()
            .unwrap()
            .with_script(|runtime| runtime.set_callback_error_limit(1));

        let ctx = egui::Context::default();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(640.0, 360.0));
        let step = |app: &mut EditorApp| {
            if let Some(preview) = app.preview.as_mut() {
                preview.force_tick();
            }
            ctx.begin_pass(RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            });
            app.update_preview(&ctx, true, true, screen);
            let _ = ctx.end_pass();
            app.poll_crash_events(&ctx);
        };
        step(&mut app);

        assert_eq!(app.crash_panel.records.len(), 1, "每个未捕获错误一条现场");
        let record = app.crash_panel.records[0].clone();
        assert!(
            record.snapshot.fatal,
            "上限 1 的首个错误会停用回调，因此致命"
        );
        assert!(record.snapshot.message.contains("e2e-e2e"));
        assert_eq!(
            record
                .snapshot
                .location
                .as_ref()
                .map(|location| location.line),
            Some(3),
            "出错行是 error 那一行"
        );
        assert_eq!(app.crash_panel.fatal_modal, Some(record.snapshot.sequence));
        assert_eq!(app.play_state(), PlayState::Paused, "致命错误要冻结 Play");
        let file = record.file.as_ref().expect("现场必须落盘");
        assert!(file.starts_with(root.join(".cache").join("crash")));
        let text = fs::read_to_string(file).unwrap();
        assert!(text.contains("\"fatal\": true"));
        assert!(text.contains("\"marker\""), "现场要带局部变量");

        // 一键复现：重跑并在出错行之前停住。
        app.crash_panel.fatal_modal = None;
        let target = crate::panels::crash_report::ReplayTarget::from_report(&record).unwrap();
        app.replay_crash(target);
        assert_eq!(
            app.play_state(),
            PlayState::Playing,
            "复现会重新开始运行（status: {}）",
            app.status
        );
        step(&mut app);
        assert_eq!(app.play_state(), PlayState::Paused, "命中断点后 Play 停住");
        let pause = app.crash_panel.pause.as_ref().expect("断点现场");
        assert_eq!(pause.location.line, 3, "停在出错行之前");
        assert_eq!(
            pause.reason,
            rustlua_scripting::script::PauseReason::Breakpoint
        );
        assert!(
            pause.locals.iter().any(|local| local.name == "marker"),
            "断点现场要带那一刻的局部变量：{:?}",
            pause.locals
        );
        let _ = fs::remove_dir_all(root);
    }
}
