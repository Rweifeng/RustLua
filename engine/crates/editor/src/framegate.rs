//! docs/55 阶段 0「GUI smoke 清单落地」的自动化闸门。
//!
//! 计划里阶段 0 的验收要求"固定小/中/大工程可重复测量（报告）"与"真实 GUI 的点击/拖放/弹窗
//! 操作脚本 + 证据目录约定"。这份模块负责**第二半**里可以完全自动化的那部分：
//!
//! * 用**真实 `egui::Context`** 跑**整帧**（`EditorApp::draw_frame`，所有面板都真的画一遍），
//!   输入是合成的 `RawInput.events`（指针按下/抬起/移动、键盘、文本），因此走的是与真人操作
//!   完全相同的 `Response` → 面板处理器路径，而不是直接调面板的内部方法；
//! * 用例自带不变量断言（选中集合、历史条数、文档内容、行高门槛、画布矩形），失败会**报出
//!   具体数字**并让命令以非零退出码结束，可以直接在 `verify.ps1` 里当质量门；
//! * 报告可落盘归档（`--gui-smoke --gui-report <路径>`），与 ER-01 的性能基线同一套约定。
//!
//! ## 与真实窗口证据的分工（刻意写清楚，避免把两者混为一谈）
//!
//! | 覆盖面 | 谁负责 |
//! |---|---|
//! | 整帧布局/交互逻辑、跨面板状态、DPI 与 resize 下的**点空间**几何 | 本模块（无窗口、可重复、进 CI） |
//! | 真实窗口的 GPU 画面、100/150/200% DPI 截图、30 分钟 Play/Stop、长会话内存 | `RUSTLUA_EDITOR_*` 真实运行（`--gui-evidence`，产物归档到 `artifacts/acceptance/`） |
//!
//! 本模块**不**声称覆盖后者：合成帧没有 GPU 后备缓冲，也没有真实窗口的重绘节奏。
//! 这一点在 `docs/58` 里逐条登记。

use crate::{EditorApp, SceneTool};
use editor::{ProjectInfo, SceneDocument};
use eframe::egui;
use rustlua_ecs::transform::Vec2 as CoreVec2;
use rustlua_infra::logging::LogSink;
use rustlua_render::sprite::{SpriteComponent, SpriteSorting};
use rustlua_scene::scene::SceneEntityId;
use std::{
    fs,
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

/// 一个 smoke 用例的判定结果。
#[derive(Clone, Debug)]
pub(crate) struct Check {
    pub name: String,
    pub ok: bool,
    pub detail: String,
}

impl Check {
    fn new(name: impl Into<String>, ok: bool, detail: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            ok,
            detail: detail.into(),
        }
    }
}

/// GUI smoke 报告（`--gui-smoke` 打印并可选落盘）。
#[derive(Clone, Debug, Default)]
pub(crate) struct SmokeReport {
    pub checks: Vec<Check>,
}

impl SmokeReport {
    pub fn ok(&self) -> bool {
        self.checks.iter().all(|check| check.ok)
    }

    pub fn failed(&self) -> usize {
        self.checks.iter().filter(|check| !check.ok).count()
    }

    pub fn to_text(&self) -> String {
        let mut out = String::new();
        out.push_str("=== RustLua editor GUI smoke (docs/55 阶段 0) ===\n");
        out.push_str(&format!(
            "profile={} os={}\n",
            if cfg!(debug_assertions) {
                "debug"
            } else {
                "release"
            },
            std::env::consts::OS
        ));
        out.push_str(
            "note: 合成 egui 帧（无窗口、无 GPU）；真实窗口证据见 artifacts/acceptance/\n\n",
        );
        for check in &self.checks {
            out.push_str(&format!(
                "{:<52} {}\n",
                check.name,
                if check.ok { "ok" } else { "FAILED" }
            ));
            if !check.detail.is_empty() {
                for line in check.detail.lines() {
                    out.push_str("    - ");
                    out.push_str(line);
                    out.push('\n');
                }
            }
        }
        out.push_str(&format!(
            "\ncases={} failed={} result={}\n",
            self.checks.len(),
            self.failed(),
            if self.ok() { "ok" } else { "FAILED" }
        ));
        out
    }
}

/// 合成输入驱动的**整帧**编辑器（所有面板都按生产路径绘制）。
pub(crate) struct GuiSmoke {
    pub(crate) app: EditorApp,
    pub(crate) ctx: egui::Context,
    pub(crate) size: egui::Vec2,
    pub(crate) pixels_per_point: f32,
    time: f64,
    root: PathBuf,
}

impl GuiSmoke {
    /// 建一个临时工程 + 一个确定性场景，并把 `project_loaded` 置真
    /// （快捷键、命令分发、布局持久化都依赖它）。
    pub(crate) fn new(label: &str, size: egui::Vec2, pixels_per_point: f32) -> Self {
        let root = temp_root(label);
        let mut app = EditorApp::new(
            ProjectInfo {
                root: root.clone(),
                version: "gui-smoke".to_owned(),
                directories: Vec::new(),
            },
            None,
            LogSink::new(64),
        );
        app.project_loaded = true;
        app.document.current_scene = Some(smoke_document());
        app.selection.clear(editor::SelectionSource::Hierarchy);
        app.show_domain_overlay = false;
        app.show_performance_panel = false;
        let ctx = egui::Context::default();
        ctx.set_theme(egui::Theme::Dark);
        ctx.set_pixels_per_point(pixels_per_point);
        Self {
            app,
            ctx,
            size,
            pixels_per_point,
            time: 0.0,
            root,
        }
    }

    /// 推进一帧（无输入事件）。
    pub(crate) fn frame(&mut self) {
        self.frame_with(Vec::new(), egui::Modifiers::default());
    }

    /// 空闲若干帧：让首帧字体图集、面板尺寸、交互状态收敛。
    pub(crate) fn idle(&mut self, frames: usize) {
        for _ in 0..frames {
            self.frame();
        }
    }

    /// 等一个**后台任务**（导入工程 / 资源扫描）落地。
    ///
    /// 合成帧不消耗墙钟时间：`idle(240)` 在纯 CPU 下几十毫秒就跑完，而 worker 线程要
    /// `open_project` + `ResourceBrowserState::refresh` 才写回 `Finished`。固定帧数循环会在
    /// 结果到达之前就用完帧数，让"重开工程"这类用例假红（首次导入还会被 `GuiSmoke::new`
    /// 初始的 `project_loaded=true` 掩盖，只有关闭工程后重开才暴露）。
    /// 真实 60fps 下 240 帧约 4 秒，这里按墙钟时间推进、每帧让出 1ms，恢复原本想模拟的
    /// 条件。**不放宽任何断言**：超时后调用方仍按当前状态判定，该红还是红。
    pub(crate) fn idle_until(&mut self, timeout: Duration, done: impl Fn(&Self) -> bool) {
        let start = Instant::now();
        while start.elapsed() < timeout {
            self.frame();
            if done(self) {
                return;
            }
            thread::sleep(Duration::from_millis(1));
        }
    }

    /// 推进一帧并注入合成事件。
    pub(crate) fn frame_with(&mut self, events: Vec<egui::Event>, modifiers: egui::Modifiers) {
        self.time += 1.0 / 60.0;
        let raw = egui::RawInput {
            time: Some(self.time),
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, self.size)),
            events,
            modifiers,
            focused: true,
            ..Default::default()
        };
        let app = &mut self.app;
        let _ = self.ctx.run(raw, |ctx| app.draw_frame(ctx));
    }

    /// 合成一次点击：悬停一帧 → 按下 → 抬起。
    ///
    /// 分开三帧是必要的：`egui` 的交互解析用"按下那一帧命中的控件"决定 press origin，
    /// 而 `Response::clicked()` 在抬起那一帧才算出来；把三者塞进一帧会让命中测试拿不到
    /// 上一帧的控件矩形。
    pub(crate) fn click_at(&mut self, pos: egui::Pos2, modifiers: egui::Modifiers) {
        self.frame_with(vec![egui::Event::PointerMoved(pos)], modifiers);
        self.frame_with(
            vec![egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers,
            }],
            modifiers,
        );
        self.frame_with(
            vec![egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers,
            }],
            modifiers,
        );
        // 抬起之后再走一帧：面板的"帧末提交边界"（`flush_frame_edit_boundary`）在这一帧生效。
        self.frame_with(Vec::new(), modifiers);
    }

    /// 合成一次**释放**（拖放的松手帧）：落区在"指针在内 + 本帧抬起"时才结算。
    pub(crate) fn release_at(&mut self, pos: egui::Pos2) {
        self.frame_with(
            vec![egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::default(),
            }],
            egui::Modifiers::default(),
        );
    }

    /// 合成一次键盘按键（按下 + 抬起，分两帧）。
    pub(crate) fn press_key(&mut self, key: egui::Key, modifiers: egui::Modifiers) {
        self.frame_with(
            vec![egui::Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers,
            }],
            modifiers,
        );
        self.frame_with(
            vec![egui::Event::Key {
                key,
                physical_key: None,
                pressed: false,
                repeat: false,
                modifiers,
            }],
            modifiers,
        );
    }

    /// 层级面板某一行**本帧**的屏幕矩形（行控件本身用稳定 id 注册）。
    pub(crate) fn row_rect(&self, id: SceneEntityId) -> Option<egui::Rect> {
        self.ctx
            .read_response(egui::Id::new(("hierarchy_entry", id.0)))
            .map(|response| response.rect)
    }

    /// 合成一段文本输入（逐帧推进：与真实键入的节奏一致，过滤器逐字符重算）。
    pub(crate) fn type_text(&mut self, text: &str) {
        for ch in text.chars() {
            self.frame_with(
                vec![egui::Event::Text(ch.to_string())],
                egui::Modifiers::default(),
            );
        }
    }

    /// 推进一帧并**注入一次拖放载荷**（docs/55 §8 质量门枚举的"拖放"项）。
    ///
    /// `egui` 的控件间拖放是"载荷 + 落区"两半：这里模拟的是**载荷已经挂在指针上**的那一帧，
    /// 随后由调用方在落区上释放指针。这样不必知道拖动源控件的矩形，而落区那一半
    /// （`dnd_drop_zone`、payload 类型判定、释放判定、生成实体）走的是完整生产路径。
    pub(crate) fn frame_with_payload(&mut self, payload: crate::dnd::DropPayload) {
        self.time += 1.0 / 60.0;
        let raw = egui::RawInput {
            time: Some(self.time),
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, self.size)),
            focused: true,
            ..Default::default()
        };
        let app = &mut self.app;
        let _ = self.ctx.run(raw, |ctx| {
            egui::DragAndDrop::set_payload(ctx, payload.clone());
            app.draw_frame(ctx);
        });
    }

    /// 推进一帧并**注入一次系统拖放**（外部文件 + 松手处的指针位置）。
    ///
    /// 真实后端就是这么报的：winit 只给路径不给坐标（`DroppedFile` 在 0.33 里没有 `pos`），
    /// 编辑器在事件到达那一帧取 `pointer.hover_pos()` 当落点。把两者塞进同一帧，
    /// 走的仍是 `dnd::take_external_drop` → 面板认领 → 提交层的完整生产路径。
    pub(crate) fn frame_with_dropped_files(&mut self, files: &[PathBuf], position: egui::Pos2) {
        self.time += 1.0 / 60.0;
        let raw = egui::RawInput {
            time: Some(self.time),
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, self.size)),
            events: vec![egui::Event::PointerMoved(position)],
            dropped_files: files
                .iter()
                .map(|path| egui::DroppedFile {
                    path: Some(path.clone()),
                    ..Default::default()
                })
                .collect(),
            focused: true,
            ..Default::default()
        };
        let app = &mut self.app;
        let _ = self.ctx.run(raw, |ctx| app.draw_frame(ctx));
    }

    /// 层级里某实体的父节点（`None` = 场景根）。
    pub(crate) fn parent_of(&self, id: SceneEntityId) -> Option<SceneEntityId> {
        self.app
            .document
            .current_scene
            .as_ref()
            .and_then(|document| document.scene.entities.get(&id))
            .and_then(|entity| entity.parent)
    }

    /// 层级面板搜索框的屏幕矩形（本帧没画时为 `None`）。
    pub(crate) fn filter_rect(&self) -> Option<egui::Rect> {
        let rect = self.app.hierarchy_filter_rect;
        (rect.width() > 1.0 && rect.height() > 1.0).then_some(rect)
    }

    /// 当前过滤词匹配到的实体数（与面板上的「匹配 N 项」同源）。
    pub(crate) fn matched_entities(&mut self) -> usize {
        self.app.filtered_match_count()
    }

    /// 当前场景里全部实体的名字（升序），用于断言拖放真的建出了东西。
    pub(crate) fn entity_names(&self) -> Vec<String> {
        self.app
            .document
            .current_scene
            .as_ref()
            .map(|document| {
                let mut names: Vec<String> = document
                    .scene
                    .entities
                    .values()
                    .map(|entity| entity.name.clone())
                    .collect();
                names.sort();
                names
            })
            .unwrap_or_default()
    }

    /// 落在"行名按钮"上的可点坐标（避开行首的展开/显示/锁定三个 18×18 控件）。
    pub(crate) fn row_name_pos(&self, id: SceneEntityId) -> Option<egui::Pos2> {
        let rect = self.row_rect(id)?;
        Some(egui::pos2(rect.left() + 80.0, rect.center().y))
    }

    pub(crate) fn selection_ids(&self) -> Vec<SceneEntityId> {
        let mut ids = self.app.selection.ids();
        ids.sort_unstable();
        ids
    }

    pub(crate) fn entity_count(&self) -> usize {
        self.app
            .document
            .current_scene
            .as_ref()
            .map_or(0, |document| document.scene.entities.len())
    }

    pub(crate) fn scene_document(&self) -> &SceneDocument {
        self.app
            .document
            .current_scene
            .as_ref()
            .expect("smoke 场景必须存在")
    }

    pub(crate) fn cleanup(&self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

/// 递归数一个目录里的文件个数（外部拖放用它断言"拒绝不落盘"）。
fn count_files_under(dir: &Path) -> usize {
    let Ok(entries) = fs::read_dir(dir) else {
        return 0;
    };
    entries.flatten().fold(0, |count, entry| {
        let path = entry.path();
        if path.is_dir() {
            count + count_files_under(&path)
        } else {
            count + 1
        }
    })
}

fn temp_root(label: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "rustlua-editor-gui-smoke-{label}-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|elapsed| elapsed.as_nanos())
            .unwrap_or_default()
    ));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).expect("临时工程目录必须可创建");
    root
}

/// 确定性 smoke 场景：4 个 2D 精灵实体（各自带 Transform + Sprite），没有父子关系，
/// 因此层级行深度全为 0（合成点击的落点与深度无关，用例更稳）。
pub(crate) fn smoke_document() -> SceneDocument {
    let mut document = SceneDocument::new_scene("gui_smoke");
    for index in 0..4_u64 {
        let id = SceneEntityId(index + 1);
        let name = format!("Node{index}");
        document.scene.add_entity(id, name, None).expect("加实体");
        let entity = document.scene.entities.get_mut(&id).expect("实体必须存在");
        entity.components.insert(
            "Transform".to_owned(),
            format!(
                "position={},100,0;rotation=0,0,0,1;scale=1,1,1",
                100.0 + index as f32 * 40.0
            ),
        );
        entity.components.insert(
            "Sprite".to_owned(),
            SpriteComponent {
                texture: "assets/textures/player.png".to_owned(),
                size: CoreVec2::new(32.0, 32.0),
                pivot: CoreVec2::new(0.5, 0.5),
                tint: [1.0; 4],
                sorting: SpriteSorting::default(),
                flip_x: false,
                flip_y: false,
                z: 0.0,
                nine_slice: None,
            }
            .to_component_str(),
        );
    }
    document
}

/// 量一次"当前样式下的层级行高"（与面板绘制时用的是同一个函数）。
fn measured_row_height(ctx: &egui::Context, size: egui::Vec2, console: bool) -> f32 {
    let mut height = 0.0;
    let raw = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
        ..Default::default()
    };
    let _ = ctx.run(raw, |ctx| {
        egui::TopBottomPanel::bottom("smoke_measure")
            .resizable(false)
            .show(ctx, |ui| {
                height = if console {
                    crate::panels::console::console_row_height(ui)
                } else {
                    crate::panels::hierarchy::hierarchy_row_height(ui)
                };
            });
    });
    height
}

// ---------------------------------------------------------------------------
// 用例
// ---------------------------------------------------------------------------

/// 用例 1：层级面板的点击选择性通过**合成指针事件**走完整帧。
fn case_hierarchy_pointer_selection() -> Vec<Check> {
    let mut smoke = GuiSmoke::new("hierarchy-click", egui::vec2(1280.0, 720.0), 1.0);
    smoke.idle(4);
    let mut checks = Vec::new();

    let (first, second, third) = (SceneEntityId(1), SceneEntityId(2), SceneEntityId(3));
    let Some(first_pos) = smoke.row_name_pos(first) else {
        checks.push(Check::new(
            "hierarchy/row_rect_available",
            false,
            "层级行没有注册可读矩形（read_response 拿不到 hierarchy_entry id）",
        ));
        smoke.cleanup();
        return checks;
    };
    let second_pos = smoke.row_name_pos(second).expect("第二行矩形");
    let third_pos = smoke.row_name_pos(third).expect("第三行矩形");

    // ① 普通点击 = 单选。
    smoke.click_at(first_pos, egui::Modifiers::default());
    checks.push(Check::new(
        "hierarchy/click_selects_single",
        smoke.selection_ids() == vec![first],
        format!("selection={:?} 期望 [{:?}]", smoke.selection_ids(), first),
    ));

    // ② Ctrl+点击 = 加选。
    smoke.click_at(
        second_pos,
        egui::Modifiers {
            ctrl: true,
            command: true,
            ..Default::default()
        },
    );
    checks.push(Check::new(
        "hierarchy/ctrl_click_adds_to_selection",
        smoke.selection_ids() == vec![first, second],
        format!(
            "selection={:?} 期望 [{first:?}, {second:?}]",
            smoke.selection_ids()
        ),
    ));

    // ③ 不带修饰键点击另一行 = 替换为单选。
    smoke.click_at(third_pos, egui::Modifiers::default());
    checks.push(Check::new(
        "hierarchy/plain_click_replaces_selection",
        smoke.selection_ids() == vec![third],
        format!("selection={:?} 期望 [{third:?}]", smoke.selection_ids()),
    ));

    // ④ Shift+点击 = 以锚点为端点的范围选择（锚点在 ③ 里落在第三行）。
    smoke.click_at(
        first_pos,
        egui::Modifiers {
            shift: true,
            ..Default::default()
        },
    );
    checks.push(Check::new(
        "hierarchy/shift_click_selects_range",
        smoke.selection_ids() == vec![first, second, third],
        format!(
            "selection={:?} 期望 [{first:?}, {second:?}, {third:?}]",
            smoke.selection_ids()
        ),
    ));

    // ⑤ 在画布**空白处**拖一小段 = 框选，起点为空 → 清空选择（H07 语义）。
    let canvas = smoke.app.scene_canvas_rect;
    let empty = egui::pos2(canvas.left() + 12.0, canvas.bottom() - 12.0);
    smoke.frame_with(
        vec![egui::Event::PointerMoved(empty)],
        egui::Modifiers::default(),
    );
    smoke.frame_with(
        vec![egui::Event::PointerButton {
            pos: empty,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::default(),
        }],
        egui::Modifiers::default(),
    );
    smoke.frame_with(
        vec![egui::Event::PointerMoved(empty + egui::vec2(20.0, -20.0))],
        egui::Modifiers::default(),
    );
    smoke.frame_with(
        vec![egui::Event::PointerButton {
            pos: empty + egui::vec2(20.0, -20.0),
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::default(),
        }],
        egui::Modifiers::default(),
    );
    smoke.frame();
    checks.push(Check::new(
        "hierarchy/empty_canvas_drag_clears_selection",
        smoke.selection_ids().is_empty(),
        format!("selection={:?} 期望 []", smoke.selection_ids()),
    ));

    smoke.cleanup();
    checks
}

/// 用例 2：键盘路径（工具切换 / 删除 / 撤销 / 复制）通过**合成按键事件**生效。
fn case_keyboard_shortcuts() -> Vec<Check> {
    let mut smoke = GuiSmoke::new("keyboard", egui::vec2(1280.0, 720.0), 1.0);
    smoke.idle(4);
    let mut checks = Vec::new();
    let id = SceneEntityId(1);

    // 选中一个实体（走真实点击，保证后续命令有目标）。
    let pos = smoke.row_name_pos(id).expect("行矩形");
    smoke.click_at(pos, egui::Modifiers::default());

    // ① Q/W/E/R 走状态机（docs/55 ER-07：工具的唯一事实源）。
    let mut tools = Vec::new();
    for (key, expected) in [
        (egui::Key::W, SceneTool::Move),
        (egui::Key::E, SceneTool::Rotate),
        (egui::Key::R, SceneTool::Scale),
        (egui::Key::Q, SceneTool::Select),
    ] {
        smoke.press_key(key, egui::Modifiers::default());
        tools.push((format!("{expected}"), smoke.app.scene_tool() == expected));
    }
    checks.push(Check::new(
        "keyboard/qwer_switches_scene_tool",
        tools.iter().all(|(_, ok)| *ok),
        format!("{:?}", smoke.app.scene_tool()),
    ));

    // ② Ctrl+D 原地复制：实体数 +1，且恰好一条 Undo。
    let before = smoke.entity_count();
    smoke.press_key(
        egui::Key::D,
        egui::Modifiers {
            ctrl: true,
            command: true,
            ..Default::default()
        },
    );
    checks.push(Check::new(
        "keyboard/ctrl_d_duplicates_selection",
        smoke.entity_count() == before + 1 && smoke.app.history.undo_len() == 1,
        format!(
            "entities={} 期望 {}；undo={}",
            smoke.entity_count(),
            before + 1,
            smoke.app.history.undo_len()
        ),
    ));

    // ③ Delete 删除当前**选中集合**（Ctrl+D 之后原件与副本都在选中里，因此删掉 2 个）。
    let selected_before_delete = smoke.selection_ids().len();
    smoke.press_key(egui::Key::Delete, egui::Modifiers::default());
    checks.push(Check::new(
        "keyboard/delete_removes_selection",
        smoke.entity_count() == before + 1 - selected_before_delete,
        format!(
            "entities={} 期望 {}（删除前选中 {selected_before_delete} 个）",
            smoke.entity_count(),
            before + 1 - selected_before_delete
        ),
    ));

    // ④ Ctrl+Z 撤销删除（回到复制后的状态）。
    smoke.press_key(
        egui::Key::Z,
        egui::Modifiers {
            ctrl: true,
            command: true,
            ..Default::default()
        },
    );
    checks.push(Check::new(
        "keyboard/ctrl_z_undoes_delete",
        smoke.entity_count() == before + 1,
        format!("entities={} 期望 {}", smoke.entity_count(), before + 1),
    ));
    smoke.cleanup();
    checks
}

/// 用例 3：Scene View 的**真实指针事件**拖动 = 恰好一条 Undo（docs/55 阶段 2 验收）。
fn case_scene_view_pointer_drag() -> Vec<Check> {
    let mut smoke = GuiSmoke::new("scene-drag", egui::vec2(1280.0, 720.0), 1.0);
    smoke.idle(4);
    let mut checks = Vec::new();
    let id = SceneEntityId(1);

    smoke.app.set_scene_tool(SceneTool::Move);
    smoke.app.snap_enabled = false;
    smoke.frame();
    let before_transform =
        smoke.scene_document().scene.entities[&id].components["Transform"].clone();
    let Some((start, box_size)) = smoke.app.scene_2d_entity_box(id, smoke.pixels_per_point) else {
        checks.push(Check::new(
            "scene_view/canvas_and_entity_visible",
            false,
            format!(
                "2D 画布矩形={:?}（NOTHING 表示本帧没画 2D 视图）",
                smoke.app.scene_canvas_rect
            ),
        ));
        smoke.cleanup();
        return checks;
    };
    checks.push(Check::new(
        "scene_view/canvas_and_entity_visible",
        true,
        format!(
            "画布={:?} 实体中心={start:?} 包围框={box_size:?}",
            smoke.app.scene_canvas_rect
        ),
    ));

    let end = start + egui::vec2(24.0, 12.0);
    // ① 悬停 → ② 按下 → ③④ 越过拖动阈值 → ⑤ 抬起。
    smoke.frame_with(
        vec![egui::Event::PointerMoved(start)],
        egui::Modifiers::default(),
    );
    smoke.frame_with(
        vec![egui::Event::PointerButton {
            pos: start,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::default(),
        }],
        egui::Modifiers::default(),
    );
    for step in [egui::vec2(12.0, 6.0), egui::vec2(24.0, 12.0)] {
        smoke.frame_with(
            vec![egui::Event::PointerMoved(start + step)],
            egui::Modifiers::default(),
        );
    }
    let mid_undo = smoke.app.history.undo_len();
    let mid_phase = smoke.app.interaction.phase();
    let mid_drag = smoke.app.scene_state.drag.is_some();
    let mid_preview = smoke.app.scene_state.preview.len();
    smoke.frame_with(
        vec![egui::Event::PointerButton {
            pos: end,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::default(),
        }],
        egui::Modifiers::default(),
    );
    smoke.frame();

    let after_transform =
        smoke.scene_document().scene.entities[&id].components["Transform"].clone();
    checks.push(Check::new(
        "scene_view/drag_commits_exactly_one_undo",
        smoke.app.history.undo_len() == 1 && after_transform != before_transform,
        format!(
            "undo={}（松手前 {mid_undo}）；前={before_transform} 后={after_transform}",
            smoke.app.history.undo_len()
        ),
    ));
    checks.push(Check::new(
        "scene_view/drag_has_no_history_before_release",
        mid_undo == 0,
        format!(
            "拖动过程中 undo={mid_undo} 期望 0；phase={mid_phase:?} drag={mid_drag} preview={mid_preview}"
        ),
    ));
    checks.push(Check::new(
        "scene_view/drag_leaves_interaction_idle",
        smoke.app.interaction.phase() == crate::scene_interaction::ToolPhase::Idle
            && smoke.app.scene_state.drag.is_none()
            && smoke.app.scene_state.preview.is_empty(),
        format!(
            "phase={:?} drag={} preview={}",
            smoke.app.interaction.phase(),
            smoke.app.scene_state.drag.is_some(),
            smoke.app.scene_state.preview.len()
        ),
    ));

    // 撤销回到原文。
    smoke.press_key(
        egui::Key::Z,
        egui::Modifiers {
            ctrl: true,
            command: true,
            ..Default::default()
        },
    );
    let undone = smoke.scene_document().scene.entities[&id].components["Transform"].clone();
    checks.push(Check::new(
        "scene_view/undo_restores_original_transform",
        undone == before_transform,
        format!("undo 后={undone} 期望={before_transform}"),
    ));

    smoke.cleanup();
    checks
}

/// 用例 3b：**角度吸附**在真实帧里落进文档（M27-02 缺项 3）。
///
/// 这条同时钉住两层：① 画面拖到 45°，文档里就必须是 45°（曾经把"度"当"弧度"写进四元数，
/// 松手后包围框跳回约 1°）；② 一条撤销把旋转整体回退。
fn case_scene_view_rotation_snap() -> Vec<Check> {
    let mut smoke = GuiSmoke::new("scene-rotate", egui::vec2(1280.0, 720.0), 1.0);
    smoke.idle(4);
    let mut checks = Vec::new();
    let id = SceneEntityId(1);

    smoke.app.set_scene_tool(SceneTool::Rotate);
    smoke.app.snap_enabled = true;
    smoke.app.snap_angle_step = 15.0;
    smoke.frame();
    let before_transform =
        smoke.scene_document().scene.entities[&id].components["Transform"].clone();
    let Some((start, _)) = smoke.app.scene_2d_entity_box(id, smoke.pixels_per_point) else {
        checks.push(Check::new(
            "scene_view/rotation_ring_needs_the_canvas",
            false,
            format!("2D 画布矩形={:?}", smoke.app.scene_canvas_rect),
        ));
        smoke.cleanup();
        return checks;
    };

    let end = start + egui::vec2(100.0, 0.0);
    smoke.frame_with(
        vec![egui::Event::PointerMoved(start)],
        egui::Modifiers::default(),
    );
    smoke.frame_with(
        vec![egui::Event::PointerButton {
            pos: start,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::default(),
        }],
        egui::Modifiers::default(),
    );
    // 横向 100 点：原始转角 50°，15° 步长应跳到 45°。
    for step in [egui::vec2(60.0, 0.0), egui::vec2(100.0, 0.0)] {
        smoke.frame_with(
            vec![egui::Event::PointerMoved(start + step)],
            egui::Modifiers::default(),
        );
    }
    smoke.frame_with(
        vec![egui::Event::PointerButton {
            pos: end,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::default(),
        }],
        egui::Modifiers::default(),
    );
    smoke.frame();

    let after_transform =
        smoke.scene_document().scene.entities[&id].components["Transform"].clone();
    let stored = crate::geometry::parse_transform(&after_transform);
    let degrees = stored.map(|fields| fields.rotation).unwrap_or_default();
    checks.push(Check::new(
        "scene_view/rotation_drag_snaps_to_the_angle_step",
        (degrees - 45.0).abs() < 0.5,
        format!("文档里的旋转={degrees}° 期望 45°（原始转角 50°、步长 15°）"),
    ));
    checks.push(Check::new(
        "scene_view/rotation_drag_commits_exactly_one_undo",
        smoke.app.history.undo_len() == 1 && after_transform != before_transform,
        format!(
            "undo={}；前={before_transform} 后={after_transform}",
            smoke.app.history.undo_len()
        ),
    ));

    smoke.press_key(
        egui::Key::Z,
        egui::Modifiers {
            ctrl: true,
            command: true,
            ..Default::default()
        },
    );
    let undone = smoke.scene_document().scene.entities[&id].components["Transform"].clone();
    checks.push(Check::new(
        "scene_view/undo_restores_the_rotation",
        undone == before_transform,
        format!("undo 后={undone} 期望={before_transform}"),
    ));

    smoke.app.snap_enabled = false;
    smoke.cleanup();
    checks
}

/// 用例 4：未保存保护 —— 弹窗在整帧里出现、期间不执行离开动作、取消后文档原样。
fn case_unsaved_change_modal() -> Vec<Check> {
    let mut smoke = GuiSmoke::new("unsaved-modal", egui::vec2(1280.0, 720.0), 1.0);
    smoke.idle(4);
    let mut checks = Vec::new();

    smoke
        .app
        .document
        .current_scene
        .as_mut()
        .expect("场景")
        .mark_dirty();
    let original_name = smoke.scene_document().scene.name.clone();
    smoke
        .app
        .request_document_change(crate::actions::PendingChange::CreateScene {
            name: "another".to_owned(),
        });
    smoke.idle(3);

    checks.push(Check::new(
        "modal/pending_change_is_blocked_not_executed",
        smoke.app.pending_document_change.is_some()
            && smoke.scene_document().scene.name == original_name,
        format!(
            "pending={} 当前文档={}",
            smoke.app.pending_document_change.is_some(),
            smoke.scene_document().scene.name
        ),
    ));

    // 弹窗是模态窗口：多帧之后文档仍然没被替换。
    smoke.idle(5);
    checks.push(Check::new(
        "modal/stays_open_across_frames",
        smoke.app.pending_document_change.is_some()
            && smoke.scene_document().scene.name == original_name,
        format!(
            "pending={} 当前文档={}",
            smoke.app.pending_document_change.is_some(),
            smoke.scene_document().scene.name
        ),
    ));

    // 「取消」按钮的处理器与这里走同一入口（`resolve_pending_change`）。
    let node_count = smoke.entity_count();
    smoke
        .app
        .resolve_pending_change(&smoke.ctx, crate::actions::PendingDecision::Cancel);
    smoke.idle(2);
    checks.push(Check::new(
        "modal/cancel_keeps_document_and_selection",
        smoke.app.pending_document_change.is_none()
            && smoke.scene_document().scene.name == original_name
            && smoke.entity_count() == node_count,
        format!(
            "pending={} 文档={} 实体={}",
            smoke.app.pending_document_change.is_some(),
            smoke.scene_document().scene.name,
            smoke.entity_count()
        ),
    ));

    smoke.cleanup();
    checks
}

/// 用例 5：DPI × 密度 × resize 组合下**整帧**仍满足几何门槛。
///
/// 与 ER-01 基线里的 `layout_row_height_gate` 的区别：那边只画面板自身，这里跑的是
/// `draw_frame`（标题栏 + 菜单 + 两个左面板 + 场景/游戏工作台 + 右属性面板 + 底部控制台
/// + 弹窗），因此它验证的是**组合之后**的布局；行高门槛仍然复用同一对测量函数。
fn case_dpi_and_resize_matrix() -> Vec<Check> {
    let mut checks = Vec::new();
    let sizes = [
        egui::vec2(1280.0, 720.0),
        egui::vec2(1024.0, 720.0),
        egui::vec2(900.0, 760.0),
        egui::vec2(1600.0, 900.0),
    ];
    let mut combinations = 0_usize;
    let mut violations: Vec<String> = Vec::new();
    let mut canvas_failures: Vec<String> = Vec::new();

    for pixels_per_point in [1.0_f32, 1.5, 2.0] {
        for size in sizes {
            combinations += 1;
            let label = format!("ppi={pixels_per_point} size={:.0}x{:.0}", size.x, size.y);
            let mut smoke = GuiSmoke::new("dpi-matrix", size, pixels_per_point);
            smoke.idle(4);

            // ① 画布矩形必须真实存在，并且落在屏幕内。
            let canvas = smoke.app.scene_canvas_rect;
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, size);
            if !(canvas.width() > 1.0 && canvas.height() > 1.0) {
                canvas_failures.push(format!("{label}: 画布为空 {canvas:?}"));
            } else if !screen.contains_rect(canvas) {
                canvas_failures.push(format!("{label}: 画布 {canvas:?} 超出屏幕 {screen:?}"));
            }

            // ② 行内容不得高于行高（虚拟化的前提）。
            let hierarchy_row = measured_row_height(&smoke.ctx, size, false);
            let content = smoke.app.hierarchy_row_probe.max_content_height();
            if content > hierarchy_row + 0.01 {
                violations.push(format!(
                    "{label}: hierarchy 内容 {content:.2} > 行高 {hierarchy_row:.2}"
                ));
            }
            let console_row = measured_row_height(&smoke.ctx, size, true);
            let console_content = smoke.app.console_row_probe.max_content_height();
            if console_content > console_row + 0.01 {
                violations.push(format!(
                    "{label}: console 内容 {console_content:.2} > 行高 {console_row:.2}"
                ));
            }

            // ③ 层级虚拟化仍然生效（只画视口内的行）。
            let rows = smoke.app.hierarchy_row_probe.rows();
            if rows == 0 || rows > smoke.entity_count() {
                violations.push(format!(
                    "{label}: 层级绘制行数 {rows} 不合理（实体 {}）",
                    smoke.entity_count()
                ));
            }
            smoke.cleanup();
        }
    }

    checks.push(Check::new(
        "dpi/canvas_rect_present_at_every_dpi_and_size",
        canvas_failures.is_empty(),
        if canvas_failures.is_empty() {
            format!("{combinations} 组组合全部有真实画布矩形")
        } else {
            canvas_failures.join("\n")
        },
    ));
    checks.push(Check::new(
        "dpi/row_content_never_exceeds_row_height",
        violations.is_empty(),
        if violations.is_empty() {
            format!("{combinations} 组组合实测内容 ≤ 行高")
        } else {
            violations.join("\n")
        },
    ));
    checks
}

/// 用例 6：面板宽度改动 + 窗口 resize 之后，选中状态与 Scene 画布保持一致。
fn case_resize_keeps_state_consistent() -> Vec<Check> {
    let mut smoke = GuiSmoke::new("resize-state", egui::vec2(1280.0, 720.0), 1.0);
    smoke.idle(4);
    let mut checks = Vec::new();
    let id = SceneEntityId(2);
    let pos = smoke.row_name_pos(id).expect("行矩形");
    smoke.click_at(pos, egui::Modifiers::default());
    let selected = smoke.selection_ids();

    let mut sizes = Vec::new();
    for size in [
        egui::vec2(1024.0, 700.0),
        egui::vec2(1600.0, 900.0),
        egui::vec2(900.0, 680.0),
        egui::vec2(1280.0, 720.0),
    ] {
        smoke.size = size;
        smoke.idle(3);
        sizes.push(format!(
            "{:.0}x{:.0}→selection={:?}",
            size.x,
            size.y,
            smoke.selection_ids()
        ));
    }
    checks.push(Check::new(
        "resize/selection_survives_window_resizes",
        smoke.selection_ids() == selected && !selected.is_empty(),
        sizes.join("; "),
    ));
    checks.push(Check::new(
        "resize/canvas_tracks_the_new_window_size",
        smoke.app.scene_canvas_rect.width() > 1.0
            && smoke.app.scene_canvas_rect.right() <= smoke.size.x + 0.5,
        format!(
            "canvas={:?} window={:.0}x{:.0}",
            smoke.app.scene_canvas_rect, smoke.size.x, smoke.size.y
        ),
    ));

    smoke.cleanup();
    checks
}

/// 用例 5：**输入焦点**（docs/55 §8 质量门枚举项）。
///
/// 这条守的是一类很容易回归的缺陷：文本输入框有焦点时，Q/W/E/R 这类单键快捷键
/// **不得**抢键（否则用户在搜索框里打 "w" 就切到移动工具）。断言分三段：
/// 点进搜索框 → 键盘焦点真的在 egui 里；此时按 Q/W/E/R → 工具不变；
/// 输入过滤词 → 过滤真的生效（说明按键/文本被输入框消费了）。
fn case_input_focus_consumes_shortcuts() -> Vec<Check> {
    let mut smoke = GuiSmoke::new("input-focus", egui::vec2(1280.0, 720.0), 1.0);
    smoke.idle(4);
    let mut checks = Vec::new();

    let Some(filter_rect) = smoke.filter_rect() else {
        checks.push(Check::new(
            "focus/filter_rect_available",
            false,
            "层级搜索框没有记录矩形（探针未生效）",
        ));
        smoke.cleanup();
        return checks;
    };
    let tool_before = smoke.app.scene_tool();
    smoke.click_at(filter_rect.center(), egui::Modifiers::default());
    let wants_keyboard = smoke.ctx.wants_keyboard_input();
    checks.push(Check::new(
        "focus/click_gives_the_text_field_keyboard_focus",
        wants_keyboard,
        format!(
            "点击 ({:.0},{:.0}) 之后 wants_keyboard_input={wants_keyboard}",
            filter_rect.center().x,
            filter_rect.center().y
        ),
    ));

    // 焦点在文本框里时，单键快捷键必须不生效。
    for key in [egui::Key::W, egui::Key::E, egui::Key::R, egui::Key::Q] {
        smoke.press_key(key, egui::Modifiers::default());
    }
    checks.push(Check::new(
        "focus/single_key_shortcuts_do_not_fire_while_typing",
        smoke.app.scene_tool() == tool_before,
        format!(
            "键入 Q/W/E/R 之后工具={:?}（期望保持 {:?}）",
            smoke.app.scene_tool(),
            tool_before
        ),
    ));

    // 文本真的进了过滤器（并且过滤在帧级生效：匹配数骤降）。
    smoke.type_text("Node1");
    smoke.idle(2);
    let filter = smoke.app.hierarchy_filter.clone();
    let matched = smoke.matched_entities();
    checks.push(Check::new(
        "focus/typed_text_reaches_the_filter_and_narrows_the_tree",
        filter == "Node1" && matched == 1,
        format!(
            "filter={filter:?} 匹配={matched}（期望 1 / 共 {}）",
            smoke.entity_count()
        ),
    ));

    smoke.cleanup();
    checks
}

/// 用例 6：**内部拖放到 2D 画布**（docs/55 §8 质量门枚举项）。
///
/// 落区一侧走完整生产路径：注入 `DropPayload::Asset` → 在画布上释放指针 → 断言语义
/// （新增实体 + 恰好一条 Undo + 名字可辨）。同一帧链上还要断言**非法落点**：矩阵判出来的
/// 拒绝必须零副作用，而且要把原因写进状态栏。
fn case_drop_payload_on_scene_view() -> Vec<Check> {
    let mut smoke = GuiSmoke::new("drop-payload", egui::vec2(1280.0, 720.0), 1.0);
    smoke.idle(4);
    let mut checks = Vec::new();
    let canvas = smoke.app.scene_canvas_rect;
    if canvas.width() <= 1.0 {
        checks.push(Check::new(
            "dnd/canvas_available",
            false,
            format!("2D 画布矩形不可用：{canvas:?}"),
        ));
        smoke.cleanup();
        return checks;
    }
    let target = canvas.center();
    let before_entities = smoke.entity_count();
    let before_undo = smoke.app.history.undo_len();

    // 悬停 → 挂上载荷 → 释放。
    smoke.frame_with(
        vec![egui::Event::PointerMoved(target)],
        egui::Modifiers::default(),
    );
    smoke.frame_with_payload(crate::dnd::DropPayload::Asset(
        "assets/textures/player.png".to_owned(),
    ));
    smoke.release_at(target);
    smoke.frame();

    let after_entities = smoke.entity_count();
    let undo_delta = smoke.app.history.undo_len() - before_undo;
    checks.push(Check::new(
        "dnd/dropping_a_texture_creates_one_entity_with_one_undo",
        after_entities == before_entities + 1 && undo_delta == 1,
        format!(
            "实体 {before_entities}→{after_entities}；undo +{undo_delta}；名字={:?}",
            smoke.entity_names()
        ),
    ));
    checks.push(Check::new(
        "dnd/dropped_entity_is_named_and_selected",
        smoke
            .entity_names()
            .iter()
            .any(|name| name.to_lowercase().contains("sprite") || name.contains("player"))
            && smoke.selection_ids().len() == 1,
        format!(
            "selection={:?}；状态={}",
            smoke.selection_ids(),
            smoke.app.status
        ),
    ));

    // 非法落点：把实体拖到画布上（改父子关系只在层级里认）。
    let entities_before_reject = smoke.entity_count();
    let undo_before_reject = smoke.app.history.undo_len();
    smoke.frame_with_payload(crate::dnd::DropPayload::Entity(SceneEntityId(1)));
    smoke.release_at(target);
    smoke.frame();
    checks.push(Check::new(
        "dnd/an_entity_on_the_canvas_changes_nothing_and_says_why",
        smoke.entity_count() == entities_before_reject
            && smoke.app.history.undo_len() == undo_before_reject
            && smoke.app.status.contains("层级"),
        format!(
            "实体={}；undo {undo_before_reject}→{}；状态={:?}",
            smoke.entity_count(),
            smoke.app.history.undo_len(),
            smoke.app.status
        ),
    ));

    smoke.cleanup();
    checks
}

/// 用例 6b：**资产拖到层级行**——同一份资产、另一个落点，语义变成"作为子节点"。
///
/// 这条是 M27-01 类型收口的存在理由：迁移前层级只认 `SceneEntityId` 载荷，
/// 资产的 `String` 载荷在协议上就进不了层级行。
fn case_drop_asset_on_hierarchy_row() -> Vec<Check> {
    let mut smoke = GuiSmoke::new("drop-hierarchy", egui::vec2(1280.0, 720.0), 1.0);
    smoke.idle(4);
    let mut checks = Vec::new();
    let parent = SceneEntityId(2);
    let before_entities = smoke.entity_count();
    let before_undo = smoke.app.history.undo_len();
    let ids_before: Vec<SceneEntityId> = smoke
        .scene_document()
        .scene
        .entities
        .keys()
        .copied()
        .collect();
    let Some(row) = smoke.row_rect(parent) else {
        checks.push(Check::new(
            "dnd/hierarchy_row_available",
            false,
            format!("层级第 {parent:?} 行没有矩形"),
        ));
        smoke.cleanup();
        return checks;
    };
    let target = row.center();
    smoke.frame_with(
        vec![egui::Event::PointerMoved(target)],
        egui::Modifiers::default(),
    );
    smoke.frame_with_payload(crate::dnd::DropPayload::Asset(
        "assets/textures/slime_green.png".to_owned(),
    ));
    smoke.release_at(target);
    smoke.frame();

    let created: Vec<SceneEntityId> = smoke
        .scene_document()
        .scene
        .entities
        .keys()
        .copied()
        .filter(|id| !ids_before.contains(id))
        .collect();
    checks.push(Check::new(
        "dnd/an_asset_on_a_row_becomes_a_child_with_one_undo",
        smoke.entity_count() == before_entities + 1
            && smoke.app.history.undo_len() == before_undo + 1
            && created.len() == 1
            && created
                .iter()
                .all(|id| smoke.parent_of(*id) == Some(parent)),
        format!(
            "实体 {before_entities}→{}；undo +{}；子节点={created:?}；状态={:?}",
            smoke.entity_count(),
            smoke.app.history.undo_len() - before_undo,
            smoke.app.status
        ),
    ));
    // 资源浏览器收到自家资产：按矩阵是拒绝，但松手那一帧必须**说明原因**，
    // 并且磁盘与文档都不能有任何改动。
    let browser = smoke.app.resource_browser_rect;
    let files_before = count_files_under(&smoke.root);
    smoke.frame_with(
        vec![egui::Event::PointerMoved(browser.center())],
        egui::Modifiers::default(),
    );
    smoke.frame_with_payload(crate::dnd::DropPayload::Asset(
        "assets/textures/player.png".to_owned(),
    ));
    smoke.release_at(browser.center());
    smoke.frame();
    checks.push(Check::new(
        "dnd/an_asset_back_onto_the_browser_is_a_silent_reject",
        browser.is_positive()
            && smoke.entity_count() == before_entities + 1
            && count_files_under(&smoke.root) == files_before
            && smoke.app.status.contains("资源库"),
        format!(
            "落区={browser:?}；实体={}；文件={files_before}→{}；状态={:?}",
            smoke.entity_count(),
            count_files_under(&smoke.root),
            smoke.app.status
        ),
    ));
    smoke.cleanup();
    checks
}

/// 用例 6c：**实体拖到另一行 = 重挂载**（落点矩阵里唯一会改父子关系的一格）。
///
/// 为什么单独一条：资产落点是"加一个实体"，错了最多是多余实体；重挂载错了是把整棵子树
/// 搬走。矩阵里它是合法格，所以真正要验的是**层级行自己的那三带判定 + 环校验**：
/// ① 指针落在行中部 → 成为该行的子节点，且只付一次 Undo；
/// ② 把父节点往它自己的后代上放 → 整笔事务取消（父级不变、Undo 不加），并把原因写进状态栏。
/// ②若只靠 `dnd::plan` 的单测是测不到的——plan 只管"这类载荷能不能进这一格"，环校验在层级行的
/// `validate_reparent_target` 里，必须走真实帧才连得起来。
fn case_reparent_entity_on_hierarchy_row() -> Vec<Check> {
    let mut smoke = GuiSmoke::new("drop-reparent", egui::vec2(1280.0, 720.0), 1.0);
    smoke.idle(4);
    let mut checks = Vec::new();
    let moving = SceneEntityId(1);
    let target = SceneEntityId(2);
    let undo_before = smoke.app.history.undo_len();
    let Some(row) = smoke.row_rect(target) else {
        checks.push(Check::new(
            "dnd/hierarchy_row_for_reparent_available",
            false,
            format!("层级第 {target:?} 行没有矩形"),
        ));
        smoke.cleanup();
        return checks;
    };
    let point = row.center();
    smoke.frame_with(
        vec![egui::Event::PointerMoved(point)],
        egui::Modifiers::default(),
    );
    smoke.frame_with_payload(crate::dnd::DropPayload::Entity(moving));
    smoke.release_at(point);
    smoke.frame();
    checks.push(Check::new(
        "dnd/an_entity_on_a_row_reparents_with_one_undo",
        smoke.parent_of(moving) == Some(target)
            && smoke.app.history.undo_len() == undo_before + 1
            && smoke.entity_count() == 4,
        format!(
            "{moving:?} 的父级={:?}；undo {undo_before}→{}；实体数={}",
            smoke.parent_of(moving),
            smoke.app.history.undo_len(),
            smoke.entity_count()
        ),
    ));

    // 环校验：`moving` 现在是 `target` 的后代，反向往回放必须整笔取消。
    // 先空走两帧再取矩形：重挂载把 `moving` 那一行搬到了 `target` 之后，只走一帧时
    // `read_response` 读到的还是**上一帧**的行位，往那儿放会落到别的行上（测的就是假阴性）。
    smoke.idle(2);
    let Some(back) = smoke.row_rect(moving) else {
        checks.push(Check::new(
            "dnd/reparented_row_still_visible",
            false,
            format!("重挂载后第 {moving:?} 行没有矩形"),
        ));
        smoke.cleanup();
        return checks;
    };
    let point = back.center();
    smoke.frame_with(
        vec![egui::Event::PointerMoved(point)],
        egui::Modifiers::default(),
    );
    smoke.frame_with_payload(crate::dnd::DropPayload::Entity(target));
    smoke.release_at(point);
    smoke.frame();
    checks.push(Check::new(
        "dnd/a_cycle_is_refused_and_says_why",
        smoke.parent_of(moving) == Some(target)
            && smoke.parent_of(target).is_none()
            && smoke.app.history.undo_len() == undo_before + 1
            && smoke.app.status.contains("后代"),
        format!(
            "{moving:?} 的父级={:?}；{target:?} 的父级={:?}；undo={}；状态={:?}",
            smoke.parent_of(moving),
            smoke.parent_of(target),
            smoke.app.history.undo_len(),
            smoke.app.status
        ),
    ));
    smoke.cleanup();
    checks
}

/// 用例 6d：**系统拖放**（从资源管理器拖文件进窗口）。
///
/// 四件事都要成立：① 文件真的复制进 `assets/<家族目录>`（不改名、不覆盖）；
/// ② 落到画布的混合批次 = 导入全部 + 只给可生成的建实体 + **恰好一条** Undo；
/// ③ 落到层级行 = 同一批文件、另一个落点，建出来的实体挂在那一行下面；
/// ④ 落在所有放置区之外时由帧末扫尾说明，磁盘与文档零改动。
fn case_external_dropped_files() -> Vec<Check> {
    let mut smoke = GuiSmoke::new("drop-external", egui::vec2(1280.0, 720.0), 1.0);
    smoke.idle(4);
    let mut checks = Vec::new();
    let staging = std::env::temp_dir().join(format!(
        "rustlua-dnd-external-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|elapsed| elapsed.as_nanos())
            .unwrap_or_default()
    ));
    let _ = fs::remove_dir_all(&staging);
    fs::create_dir_all(&staging).expect("临时拖放目录");
    let png = staging.join("hero.png");
    let audio = staging.join("theme.mp3");
    fs::write(&png, b"png").expect("写 hero.png");
    fs::write(&audio, b"mp3").expect("写 theme.mp3");

    // ① 资源浏览器：只入库，不建实体。
    let browser = smoke.app.resource_browser_rect;
    let entities_before = smoke.entity_count();
    smoke.frame_with_dropped_files(std::slice::from_ref(&png), browser.center());
    smoke.frame();
    let imported = smoke.app.project.root.join("assets/textures/hero.png");
    checks.push(Check::new(
        "dnd/an_external_texture_lands_in_its_family_folder",
        browser.is_positive() && imported.is_file() && smoke.entity_count() == entities_before,
        format!(
            "落区={browser:?}；落点={}；实体={}",
            imported.display(),
            smoke.entity_count()
        ),
    ));

    // ② 画布：混合批次（图 + 音频）→ 导入两个、建一个实体、一条 Undo。
    //    同一个 `hero.png` 第二次进来必须**让路**（`hero-1.png`），不能覆盖第一次的入库结果。
    let canvas = smoke.app.scene_canvas_rect;
    let undo_before_batch = smoke.app.history.undo_len();
    smoke.frame_with_dropped_files(&[png.clone(), audio.clone()], canvas.center());
    smoke.frame();
    let audio_in = smoke.app.project.root.join("assets/audio/theme.mp3");
    let renamed_in = smoke.app.project.root.join("assets/textures/hero-1.png");
    checks.push(Check::new(
        "dnd/an_external_batch_imports_all_and_spawns_one_undo",
        smoke.entity_count() == entities_before + 1
            && smoke.app.history.undo_len() == undo_before_batch + 1
            && audio_in.is_file()
            && renamed_in.is_file(),
        format!(
            "实体 {entities_before}→{}；undo {undo_before_batch}→{}；音频={} 让路={}",
            smoke.entity_count(),
            smoke.app.history.undo_len(),
            audio_in.is_file(),
            renamed_in.is_file()
        ),
    ));

    // ③ 层级的一行：同一批文件换落点，语义变成"导入全部 + 只把可生成的建成**这一行的子节点**"。
    //    矩阵里外部文件 × Hierarchy 是合法格，而它走的不是画布那条 `commit_spawn_drop(None)`
    //    分支，父级参数错了不会有任何别的测试发现。
    let parent_row = SceneEntityId(2);
    let Some(row) = smoke.row_rect(parent_row) else {
        checks.push(Check::new(
            "dnd/hierarchy_row_for_external_batch_available",
            false,
            format!("层级第 {parent_row:?} 行没有矩形"),
        ));
        let _ = fs::remove_dir_all(staging);
        smoke.cleanup();
        return checks;
    };
    let entities_before_row = smoke.entity_count();
    let undo_before_row = smoke.app.history.undo_len();
    let ids_before_row: Vec<SceneEntityId> = smoke
        .scene_document()
        .scene
        .entities
        .keys()
        .copied()
        .collect();
    smoke.frame_with(
        vec![egui::Event::PointerMoved(row.center())],
        egui::Modifiers::default(),
    );
    smoke.frame_with_dropped_files(&[png.clone(), audio.clone()], row.center());
    smoke.frame();
    let created_as_child: Vec<SceneEntityId> = smoke
        .scene_document()
        .scene
        .entities
        .keys()
        .copied()
        .filter(|id| !ids_before_row.contains(id))
        .collect();
    checks.push(Check::new(
        "dnd/an_external_batch_on_a_row_spawns_children",
        smoke.entity_count() == entities_before_row + 1
            && smoke.app.history.undo_len() == undo_before_row + 1
            && created_as_child.len() == 1
            && created_as_child
                .iter()
                .all(|id| smoke.parent_of(*id) == Some(parent_row)),
        format!(
            "实体 {entities_before_row}→{}；undo {undo_before_row}→{}；子节点={created_as_child:?}",
            smoke.entity_count(),
            smoke.app.history.undo_len(),
        ),
    ));

    // ④ 没有落点：帧末扫尾要**说明**，磁盘与文档零改动（同一个文件不能因为一次失败的
    //    松手就被再复制一份）。
    let assets = smoke.app.project.root.join("assets");
    let files_before_sweep = count_files_under(&assets);
    let entities_after_row = smoke.entity_count();
    let undo_after_row = smoke.app.history.undo_len();
    let dropped_at = egui::pos2(1.0, 1.0);
    smoke.frame_with_dropped_files(std::slice::from_ref(&png), dropped_at);
    // 状态必须在这一帧就读走：下一帧的后台资源刷新完成消息会把它盖掉。
    let swept = std::mem::take(&mut smoke.app.status);
    smoke.frame();
    checks.push(Check::new(
        "dnd/a_drop_outside_every_zone_is_explained_not_silently_dropped",
        smoke.entity_count() == entities_after_row
            && smoke.app.history.undo_len() == undo_after_row
            && count_files_under(&assets) == files_before_sweep
            && swept.contains("未做任何改动"),
        format!(
            "实体={}；undo {undo_after_row}→{}；文件={files_before_sweep}→{}；扫尾={swept:?}",
            smoke.entity_count(),
            smoke.app.history.undo_len(),
            count_files_under(&assets)
        ),
    ));

    let _ = fs::remove_dir_all(staging);
    smoke.cleanup();
    checks
}

/// 用例 7：**停靠/面板可见性与布局持久化**（docs/55 §8 质量门枚举项）。
///
/// 断言三件事：① 收起底部控制台与时间线后画布**真的变大**（不是只改了个标志位）；
/// ② `Ctrl+Shift+L` 把当前布局写进 `<项目>/.cache/editor/layout.json`；
/// ③ 重新读取的布局与内存中的一致（保存/恢复闭环）。
fn case_dock_panel_visibility_and_layout_persistence() -> Vec<Check> {
    let mut smoke = GuiSmoke::new("dock-layout", egui::vec2(1280.0, 720.0), 1.0);
    smoke.idle(4);
    let mut checks = Vec::new();

    let canvas_with_console = smoke.app.scene_canvas_rect;
    // 控制台与时间线共用一个底部标签组；只收起其中一个，标签组仍在，画布不会变高。
    smoke.app.show_lua_console = false;
    smoke.app.show_timeline_panel = false;
    smoke.idle(3);
    let canvas_without_console = smoke.app.scene_canvas_rect;
    checks.push(Check::new(
        "dock/hiding_the_bottom_tabs_gives_the_canvas_more_room",
        canvas_without_console.height() > canvas_with_console.height() + 1.0,
        format!(
            "画布高度 {:.1} → {:.1}",
            canvas_with_console.height(),
            canvas_without_console.height()
        ),
    ));

    // Ctrl+Shift+L 保存布局（键盘路径）。
    smoke.press_key(
        egui::Key::L,
        egui::Modifiers {
            ctrl: true,
            command: true,
            shift: true,
            ..Default::default()
        },
    );
    smoke.idle(2);
    let root = smoke.app.project.root.clone();
    let layout = editor::load_layout(&root);
    let saved = layout.layout();
    checks.push(Check::new(
        "dock/ctrl_shift_l_persists_the_layout",
        !saved.panel_is_visible(editor::PANEL_CONSOLE),
        format!(
            "console_visible={} 文件={}",
            saved.panel_is_visible(editor::PANEL_CONSOLE),
            editor::layout_path(&root).display()
        ),
    ));

    // 恢复显示 → 画布回到原来的量级（可见性不是单向的）。
    smoke.app.show_lua_console = true;
    smoke.app.show_timeline_panel = true;
    smoke.idle(3);
    checks.push(Check::new(
        "dock/showing_the_bottom_tabs_again_restores_the_canvas",
        (smoke.app.scene_canvas_rect.height() - canvas_with_console.height()).abs() < 2.0,
        format!(
            "画布高度 {:.1}（原始 {:.1}）",
            smoke.app.scene_canvas_rect.height(),
            canvas_with_console.height()
        ),
    ));

    smoke.cleanup();
    checks
}

/// 用例：属性面板「定位」请求在**真实帧**里落到资源面板那一行。
///
/// 这条交互是跨面板两段接线（Inspector 只登记 `pending_resource_locate`，展开目录/选中/滚动
/// 由资源面板那趟绘制消费），拆开各测一半都测不到"失联"。目标刻意放在第三层目录
/// （默认只展开顶层），于是"那一行被选中"本身就证明祖先目录被强制展开过、叶子真被画出来了。
fn case_locate_resource_in_browser() -> Vec<Check> {
    let mut smoke = GuiSmoke::new("locate-resource", egui::vec2(1280.0, 720.0), 1.0);
    let target = "assets/ui/portrait/slime.png";
    fs::create_dir_all(smoke.root.join("assets/ui/portrait")).expect("建目标目录");
    fs::write(smoke.root.join(target), b"png").expect("写目标图");
    let mut browser = editor::ResourceBrowserState::new();
    browser
        .refresh(&smoke.root)
        .expect("同步建好资源索引（后台刷新会把用例拖成时序题）");
    let mut checks = Vec::new();
    smoke.idle(4);
    smoke.app.resources = browser;

    smoke.app.pending_resource_locate = Some(PathBuf::from(target));
    smoke.frame();
    checks.push(Check::new(
        "inspector/locating_a_reference_selects_its_row_in_the_browser",
        smoke.app.selected_resource == Some(PathBuf::from(target))
            && smoke.app.pending_resource_locate.is_none(),
        format!(
            "选中={:?}；未消费的请求={:?}；状态={:?}",
            smoke.app.selected_resource, smoke.app.pending_resource_locate, smoke.app.status
        ),
    ));

    // 请求没命中任何条目（引用指向已删除的文件）：同一帧也必须把它吃掉，
    // 否则下次打开资源面板会莫名跳到别的行上。
    smoke.app.selected_resource = None;
    smoke.app.pending_resource_locate = Some(PathBuf::from("assets/ui/portrait/ghost.png"));
    smoke.frame();
    checks.push(Check::new(
        "inspector/an_unmatched_locate_request_does_not_linger",
        smoke.app.pending_resource_locate.is_none() && smoke.app.selected_resource.is_none(),
        format!(
            "选中={:?}；未消费的请求={:?}",
            smoke.app.selected_resource, smoke.app.pending_resource_locate
        ),
    ));

    smoke.cleanup();
    checks
}

/// 用例 15：场景生命周期的"新建 → 保存 → 外部改动 → 拒绝覆盖 → 覆盖 → 重新打开"。
///
/// 阶段 1 的验收要求 GUI smoke 覆盖新建/保存/外部改动/重开；这一条把四件事串成一条
/// 真实的菜单/命令路径（`run_menu_action` 与 `dispatch`，不是直调内部函数）。
fn case_scene_lifecycle() -> Vec<Check> {
    let mut smoke = GuiSmoke::new("scene-lifecycle", egui::vec2(1280.0, 720.0), 1.0);
    smoke.idle(2);
    let mut checks = Vec::new();

    // ① 新建场景：菜单入口，未命名（尚未落盘）。
    smoke.app.run_menu_action(crate::menu::MenuAction::NewScene);
    smoke.idle(1);
    let created = smoke
        .app
        .document
        .current_scene
        .as_ref()
        .map(|document| (document.scene.name.clone(), document.path.clone()));
    checks.push(Check::new(
        "lifecycle/new_scene_created",
        created.as_ref().is_some_and(|(name, _)| !name.is_empty()),
        format!("新建结果={created:?}"),
    ));
    checks.push(Check::new(
        "lifecycle/new_scene_starts_unsaved",
        created.as_ref().is_some_and(|(_, path)| path.is_none()),
        format!("新场景不应带磁盘路径：{created:?}"),
    ));

    // ② 保存：拿到路径且不再是待保存态。
    smoke
        .app
        .run_menu_action(crate::menu::MenuAction::SaveScene);
    smoke.idle(1);
    let saved_path = smoke.scene_document().path.clone();
    checks.push(Check::new(
        "lifecycle/save_assigns_a_path",
        saved_path.is_some(),
        format!("保存后路径={saved_path:?}，status={}", smoke.app.status),
    ));
    checks.push(Check::new(
        "lifecycle/save_clears_dirty",
        !smoke.scene_document().is_dirty(),
        format!("保存后仍 dirty：{}", smoke.app.status),
    ));

    // ③ 外部改动之后普通保存必须被拒绝，且磁盘内容原样保留。
    if let Some(path) = saved_path.clone() {
        let external = "scene_version=2\nname=external\n";
        let _ = fs::write(&path, external);
        if let Some(document) = smoke.app.document.current_scene.as_mut() {
            document.mark_dirty();
        }
        smoke
            .app
            .run_menu_action(crate::menu::MenuAction::SaveScene);
        smoke.idle(1);
        let disk = fs::read_to_string(&path).unwrap_or_default();
        checks.push(Check::new(
            "lifecycle/external_change_blocks_save",
            smoke.app.status.contains("已阻止保存"),
            format!("status={}", smoke.app.status),
        ));
        checks.push(Check::new(
            "lifecycle/external_change_keeps_disk",
            disk == external,
            format!("磁盘内容被改动：{disk:?}"),
        ));

        // ④ 显式覆盖（保存策略开关）→ 干净；再从磁盘重新打开同一份场景。
        let overwritten = smoke.app.save_scene_with_policy(true);
        checks.push(Check::new(
            "lifecycle/force_save_overwrites",
            overwritten && !smoke.scene_document().is_dirty(),
            format!("覆盖保存失败：{}", smoke.app.status),
        ));
        if let Some(relative) = path
            .strip_prefix(&smoke.root)
            .ok()
            .map(|relative| relative.to_path_buf())
        {
            smoke.app.open_scene_resource(relative);
            smoke.idle(1);
            let reopened = smoke
                .app
                .document
                .current_scene
                .as_ref()
                .map(|document| document.scene.name.clone());
            checks.push(Check::new(
                "lifecycle/reopen_from_disk",
                reopened.is_some() && !smoke.scene_document().is_dirty(),
                format!("重新打开结果={reopened:?}，status={}", smoke.app.status),
            ));
        }
    }

    smoke.cleanup();
    checks
}

/// 用例 16：关闭工程与未保存退出的确认流（阶段 1：不保存改动的退出确认 + 关闭工程）。
fn case_close_project_and_quit_gate() -> Vec<Check> {
    let mut smoke = GuiSmoke::new("close-project", egui::vec2(1280.0, 720.0), 1.0);
    smoke.idle(2);
    let mut checks = Vec::new();

    // ① 脏文档关工程：必须挂起确认，而不是直接关掉。
    if let Some(document) = smoke.app.document.current_scene.as_mut() {
        document.mark_dirty();
    }
    smoke
        .app
        .run_menu_action(crate::menu::MenuAction::CloseProject);
    smoke.idle(1);
    checks.push(Check::new(
        "lifecycle/close_dirty_waits_for_confirmation",
        matches!(
            smoke.app.pending_document_change,
            Some(crate::actions::PendingChange::CloseProject)
        ) && smoke.app.project_loaded,
        format!(
            "pending={:?} project_loaded={}",
            smoke.app.pending_document_change, smoke.app.project_loaded
        ),
    ));

    // ② 取消：文档、工程、pending 全部原样。
    let cancelled = smoke
        .app
        .resolve_pending_change(&smoke.ctx, crate::actions::PendingDecision::Cancel);
    checks.push(Check::new(
        "lifecycle/close_cancel_keeps_editing",
        cancelled
            && smoke.app.pending_document_change.is_none()
            && smoke.app.project_loaded
            && smoke.app.document.current_scene.is_some(),
        format!("status={}", smoke.app.status),
    ));

    // ③ 放弃：真的回到"没有工程"的启动态。
    smoke
        .app
        .run_menu_action(crate::menu::MenuAction::CloseProject);
    let closed = smoke
        .app
        .resolve_pending_change(&smoke.ctx, crate::actions::PendingDecision::Discard);
    smoke.idle(1);
    checks.push(Check::new(
        "lifecycle/close_discard_returns_to_startup",
        closed && !smoke.app.project_loaded && smoke.app.document.current_scene.is_none(),
        format!(
            "closed={closed} project_loaded={} document={}",
            smoke.app.project_loaded,
            smoke.app.document.current_scene.is_some()
        ),
    ));

    // ④ 未保存退出：脏文档 → 弹确认；取消后编辑器仍在编辑。
    smoke.app.project_loaded = true;
    smoke.app.document.current_scene = Some(smoke_document());
    if let Some(document) = smoke.app.document.current_scene.as_mut() {
        document.mark_dirty();
    }
    smoke.app.run_menu_action(crate::menu::MenuAction::Quit);
    checks.push(Check::new(
        "lifecycle/quit_dirty_asks_for_confirmation",
        matches!(
            smoke.app.pending_document_change,
            Some(crate::actions::PendingChange::QuitEditor)
        ),
        format!("pending={:?}", smoke.app.pending_document_change),
    ));
    let quit_cancelled = smoke
        .app
        .resolve_pending_change(&smoke.ctx, crate::actions::PendingDecision::Cancel);
    checks.push(Check::new(
        "lifecycle/quit_cancel_keeps_editing",
        quit_cancelled
            && smoke.app.pending_document_change.is_none()
            && smoke.app.document.current_scene.is_some(),
        format!("status={}", smoke.app.status),
    ));

    smoke.cleanup();
    checks
}

/// 用例 17：**重开工程**——关闭当前工程后，从磁盘重新导入同一份工程。
///
/// 阶段 1 的"重开"如果是项目级，就必须走真实的异步导入（`start_import` + 每帧
/// `poll_progress`），而不是把 `project` 字段直接塞回去。这里在一个最小工程上跑一遍。
fn case_reopen_project() -> Vec<Check> {
    let mut smoke = GuiSmoke::new("reopen-project", egui::vec2(1280.0, 720.0), 1.0);
    smoke.idle(2);
    let mut checks = Vec::new();

    // 最小工程：`scripts/` 是必需目录，`project.toml` 提供名称与版本。
    let root = smoke.root.clone();
    let _ = fs::create_dir_all(root.join("scripts"));
    let _ = fs::write(
        root.join("project.toml"),
        "[project]\nname = \"smoke\"\nversion = \"0.1.0\"\n",
    );

    let import = |smoke: &mut GuiSmoke| {
        smoke.app.import_path = smoke.root.to_string_lossy().into_owned();
        smoke.app.start_import();
        smoke.idle_until(Duration::from_secs(5), |s| s.app.project_loaded);
        // 导入完成可能带出"尚未创建场景"之类的后续状态；工程开没开以 `project.root` 为准。
        let loaded_root = smoke.app.project.root.clone();
        let canonical = |path: &std::path::Path| {
            std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
        };
        smoke.app.project_loaded && canonical(&loaded_root) == canonical(&smoke.root)
    };

    // ① 首次导入：工程被真实打开（根就是沙箱根）。
    let opened = import(&mut smoke);
    checks.push(Check::new(
        "lifecycle/project_imports",
        opened,
        format!(
            "project_loaded={} root={} status={}",
            smoke.app.project_loaded,
            smoke.app.project.root.display(),
            smoke.app.status
        ),
    ));

    // ② 关闭工程：可能因为"导入后自动建了空场景/未保存"而先要确认；这里按放弃推进，
    //    断言的是**最终回到启动态**，而不是"第一次点就一定立刻关"。
    smoke
        .app
        .run_menu_action(crate::menu::MenuAction::CloseProject);
    smoke.idle(1);
    if smoke.app.pending_document_change.is_some() {
        let _ = smoke
            .app
            .resolve_pending_change(&smoke.ctx, crate::actions::PendingDecision::Discard);
        smoke.idle(1);
    }
    checks.push(Check::new(
        "lifecycle/project_closes",
        !smoke.app.project_loaded && smoke.app.document.current_scene.is_none(),
        format!(
            "project_loaded={} document={} pending={:?} status={}",
            smoke.app.project_loaded,
            smoke.app.document.current_scene.is_some(),
            smoke.app.pending_document_change,
            smoke.app.status
        ),
    ));

    // ③ 重开同一工程：再次走异步导入并成功。
    let reopened = import(&mut smoke);
    checks.push(Check::new(
        "lifecycle/project_reopens",
        reopened,
        format!(
            "project_loaded={} root={} status={}",
            smoke.app.project_loaded,
            smoke.app.project.root.display(),
            smoke.app.status
        ),
    ));

    smoke.cleanup();
    checks
}
/// 用例 18：最近工程列表——导入后落盘、点"最近工程"能真正切回去。
///
/// 阶段 1 的清单里有"最近工程"；恢复提示由 `panels::header` 的
/// `app_startup_scans_recovery_and_recover_candidate_restores_scene` 覆盖（同一套
/// `RecoveryManager` + `recover_candidate` 路径），这里补的是另一半。
fn case_recent_projects() -> Vec<Check> {
    let mut smoke = GuiSmoke::new("recent-projects", egui::vec2(1280.0, 720.0), 1.0);
    smoke.idle(2);
    let mut checks = Vec::new();

    // 用 sandbox 下的**另一个**目录当工程根：导入自己当前的根会被"同一个工程"短路，
    // 那样既测不到 `record_recent_project`，也测不到"切回去"。
    let project_root = smoke.root.join("smoke-project");
    let _ = fs::create_dir_all(project_root.join("scripts"));
    let _ = fs::write(
        project_root.join("project.toml"),
        "[project]\nname = \"smoke\"\nversion = \"0.1.0\"\n",
    );
    smoke.app.import_path = project_root.to_string_lossy().into_owned();
    smoke.app.start_import();
    smoke.idle_until(Duration::from_secs(5), |s| {
        s.app.project_loaded
            && std::fs::canonicalize(&s.app.project.root).ok()
                == std::fs::canonicalize(&project_root).ok()
    });

    let canonical =
        |path: &std::path::Path| std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let entry = smoke
        .app
        .recent_projects
        .iter()
        .find(|entry| canonical(std::path::Path::new(entry)) == canonical(&project_root))
        .cloned();
    checks.push(Check::new(
        "lifecycle/recent_project_recorded",
        entry.is_some(),
        format!(
            "recent={:?} want={}",
            smoke.app.recent_projects,
            project_root.display()
        ),
    ));

    // 点"最近工程"= 走 `SwitchProject` 网关重新导入同一个根。
    if let Some(entry) = entry {
        smoke.app.open_recent_project(entry);
        smoke.idle(1);
        if smoke.app.pending_document_change.is_some() {
            let _ = smoke
                .app
                .resolve_pending_change(&smoke.ctx, crate::actions::PendingDecision::Discard);
            smoke.idle(1);
        }
        smoke.idle_until(Duration::from_secs(5), |s| {
            s.app.project_loaded && canonical(&s.app.project.root) == canonical(&project_root)
        });
        checks.push(Check::new(
            "lifecycle/recent_project_reopens",
            smoke.app.project_loaded
                && canonical(&smoke.app.project.root) == canonical(&project_root),
            format!(
                "project_loaded={} root={} status={}",
                smoke.app.project_loaded,
                smoke.app.project.root.display(),
                smoke.app.status
            ),
        ));
    } else {
        checks.push(Check::new(
            "lifecycle/recent_project_reopens",
            false,
            "最近工程列表里没有本次导入的工程，无法验证重开".to_owned(),
        ));
    }

    smoke.cleanup();
    checks
}
/// 跑完整套 GUI smoke（`--gui-smoke` 与单元测试共用同一条路径）。
/// 用例：Lua 调试面板（M92-03 阶段 4）——菜单开关、断点输入、随布局持久化。
///
/// 不建 `PreviewSession`（GUI smoke 无 GPU）：这条覆盖的是**面板与持久化**这一段真实帧接线，
/// "真 Lua 命中并冻结"仍需 GPU 会话的 Play（见 docs/20 的边界）。
fn case_lua_debugger_panel() -> Vec<Check> {
    let mut smoke = GuiSmoke::new("lua-debugger", egui::vec2(1280.0, 720.0), 1.0);
    smoke.idle(3);
    let mut checks = Vec::new();

    smoke
        .app
        .run_menu_action(crate::menu::MenuAction::ToggleLuaDebugger);
    smoke.idle(2);
    checks.push(Check::new(
        "lua_debugger/menu_opens_the_panel",
        smoke.app.lua_debug.open,
        format!("open={}", smoke.app.lua_debug.open),
    ));

    // 输入框路径加断点（与面板按钮同一条解析/落库路径）。
    smoke.app.lua_debug.input = "scripts/main.lua:12".to_owned();
    smoke.app.add_lua_breakpoint_from_input();
    smoke.idle(1);
    checks.push(Check::new(
        "lua_debugger/breakpoint_input_adds_a_breakpoint",
        smoke
            .app
            .lua_debug
            .breakpoints
            .iter()
            .any(|point| point.path.ends_with("main.lua") && point.line == 12),
        format!("breakpoints={:?}", smoke.app.lua_debug.breakpoints),
    ));

    // 真实键盘路径保存布局 → 断点必须进工程布局文件。
    smoke.press_key(
        egui::Key::L,
        egui::Modifiers {
            ctrl: true,
            command: true,
            shift: true,
            ..Default::default()
        },
    );
    smoke.idle(2);
    let saved = editor::load_layout(&smoke.root);
    let persisted = saved.layout().breakpoints.clone();
    checks.push(Check::new(
        "lua_debugger/breakpoints_persist_in_the_layout",
        persisted
            .iter()
            .any(|point| point.path.ends_with("main.lua") && point.line == 12),
        format!(
            "persisted={persisted:?} 文件={}",
            editor::layout_path(&smoke.root).display()
        ),
    ));

    // 清空后再保存：持久化内容必须真的变空（不是只改内存）。
    smoke.app.lua_debug.breakpoints.clear();
    smoke.press_key(
        egui::Key::L,
        egui::Modifiers {
            ctrl: true,
            command: true,
            shift: true,
            ..Default::default()
        },
    );
    smoke.idle(2);
    let cleared = editor::load_layout(&smoke.root);
    checks.push(Check::new(
        "lua_debugger/clearing_breakpoints_persists_an_empty_list",
        cleared.layout().breakpoints.is_empty(),
        format!("persisted={:?}", cleared.layout().breakpoints),
    ));

    smoke.cleanup();
    checks
}
pub(crate) fn run_all() -> SmokeReport {
    let mut checks = Vec::new();
    checks.extend(case_hierarchy_pointer_selection());
    checks.extend(case_keyboard_shortcuts());
    checks.extend(case_scene_view_pointer_drag());
    checks.extend(case_scene_view_rotation_snap());
    checks.extend(case_unsaved_change_modal());
    checks.extend(case_input_focus_consumes_shortcuts());
    checks.extend(case_drop_payload_on_scene_view());
    checks.extend(case_drop_asset_on_hierarchy_row());
    checks.extend(case_reparent_entity_on_hierarchy_row());
    checks.extend(case_external_dropped_files());
    checks.extend(case_locate_resource_in_browser());
    checks.extend(case_dock_panel_visibility_and_layout_persistence());
    checks.extend(case_dpi_and_resize_matrix());
    checks.extend(case_resize_keeps_state_consistent());
    // 阶段 1：场景生命周期（新建/保存/外部改动/重开）与关闭工程/未保存退出确认。
    checks.extend(case_scene_lifecycle());
    checks.extend(case_close_project_and_quit_gate());
    checks.extend(case_reopen_project());
    checks.extend(case_recent_projects());
    // 阶段 4：Lua 调试面板（无 GPU：只覆盖面板/断点/持久化接线）。
    checks.extend(case_lua_debugger_panel());
    SmokeReport { checks }
}

/// `--gui-smoke [--gui-report <路径>]` 的入口；返回"是否全部通过"。
pub(crate) fn run_and_write_report(report_path: Option<&Path>) -> Result<bool, String> {
    let report = run_all();
    let text = report.to_text();
    print!("{text}");
    if let Some(path) = report_path {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .map_err(|error| format!("创建报告目录失败 {}: {error}", parent.display()))?;
        }
        fs::write(path, &text)
            .map_err(|error| format!("写入 GUI smoke 报告失败 {}: {error}", path.display()))?;
    }
    Ok(report.ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `--gui-smoke` 的全部用例同时是一条集成测试：CI 里 `cargo test` 就会判红。
    #[test]
    fn gui_smoke_cases_all_pass() {
        let report = run_all();
        assert!(
            report.ok(),
            "GUI smoke 用例失败：\n{}",
            report
                .checks
                .iter()
                .filter(|check| !check.ok)
                .map(|check| format!("{} → {}", check.name, check.detail))
                .collect::<Vec<_>>()
                .join("\n")
        );
    }

    /// 报告文本必须自证"这不是真实窗口证据"，避免被当成 GPU/截图验收。
    #[test]
    fn report_text_states_its_own_boundary() {
        let report = SmokeReport {
            checks: vec![Check::new("x", true, "detail")],
        };
        let text = report.to_text();
        assert!(text.contains("docs/55 阶段 0"), "{text}");
        assert!(text.contains("无窗口、无 GPU"), "{text}");
        assert!(text.contains("cases=1 failed=0 result=ok"), "{text}");
    }

    #[test]
    fn failed_checks_make_the_report_not_ok() {
        let report = SmokeReport {
            checks: vec![
                Check::new("good", true, ""),
                Check::new("bad", false, "boom"),
            ],
        };
        assert!(!report.ok());
        assert_eq!(report.failed(), 1);
        assert!(report.to_text().contains("result=FAILED"));
    }
}
