#![cfg_attr(windows, windows_subsystem = "windows")]

mod actions;
#[cfg(feature = "ai-bridge")]
mod ai_host;
mod cli;
mod command_router;
mod device_sim;
mod dnd;
mod dock;
/// 外部代码编辑器：诊断的 `file:line` 与脚本文件交给用户自己的编辑器（不内置文本编辑器）。
mod external_editor;
mod framegate;
mod geometry;
mod gizmo;
mod gui_evidence;
mod hierarchy_ops;
mod import;
mod menu;
mod notifications;
mod panels;
mod perf_baseline;
mod play_sync;
mod plugins;
mod preview_session;
mod publish;
mod runtime_perf;
mod scene_drag;
mod scene_ops;
mod shader_watch;
mod shortcuts;
/// 性能面板的 span 时间线：把 `SpanTrace` 的记录画成"泳道 = 深度、横轴 = 时间"的条形。
mod trace_timeline;
/// UI Studio 画布：按 spec 画真实内容（样式/文字/图片）与坐标、命中测试。
mod ui_canvas;
mod ui_editor;
mod util;

// P1 结构收口：CLI 面搬去 `cli.rs`；根上再导出，`crate::workspace_root` 等既有路径不变。
pub(crate) use cli::{
    default_engine_path, downscale_rgba_benchmark, open_startup_project, parse_arguments,
    run_spatial_migration, workspace_root, write_migration_report,
};

use crate::panels::progress::ProgressPanel;
use crate::panels::scene_view::SceneViewTexture;
use crate::panels::toolbar::ToolbarVisibility;
use crate::preview_session::PreviewSession;
// E11：场景工具枚举只有**一处**定义（交互词汇表里），main.rs 不再自带一份。
use crate::scene_interaction::SceneTool;
use crate::util::{configure_cjk_fallback, format_project_error};

use std::{
    collections::BTreeMap,
    error::Error,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, Instant, SystemTime},
};

// 三个纯领域模块已下沉到 `rustlua-editor-core`；在 bin 根上再导出一次，保留
// `crate::scene_interaction::…` 这类既有路径，避免把拆分变成全仓路径改写。
use editor::{
    AutoSaveController, Collider3dFields, InspectorState, PlaySession, ProjectDocument,
    ProjectInfo, RecoveryManager, RecoveryScan, ResourceBrowserState, SceneTreeState,
    SelectionModel, TransformFields, check_project,
};
use editor::{graph_ops, scene_interaction, scene_tools};
use eframe::egui;
use engine::host::RuntimeScene;
use rustlua_animation::animation::{AnimationClip, AnimationStateMachine};
use rustlua_camera::camera::DEFAULT_2D_CAMERA_CENTER;
use rustlua_ecs::tilemap::Tilemap;
use rustlua_ecs::transform::Transform3D;
use rustlua_ecs::transform::Vec2;
use rustlua_editor_api::{PluginRegistry, ProposalQueue};
use rustlua_gpu::Renderer;
use rustlua_infra::logging::LogSink;
use rustlua_infra::preview_diagnostics::DiagnosticCollector;
use rustlua_input::input::InputSnapshot;
use rustlua_math::math3d::Vec3;
use rustlua_render::font::FontAtlas;
use rustlua_render::texture::{TextureAsset, TextureColorSpace};
use rustlua_scene::scene::SceneEntityId;
use rustlua_ui::ui_animation::{UiAnimationClip, UiAnimationPreview};
use rustlua_ui::ui_binding::BindingSet;
use rustlua_ui::ui_events::UiEvents;
use rustlua_ui::ui_layout::CanvasConfig;
use rustlua_ui::ui_layout_cache::UiLayoutCache;
use rustlua_ui::ui_states::ButtonStateSet;

fn main() -> Result<(), Box<dyn Error>> {
    let arguments = parse_arguments().map_err(|message| format!("参数错误：{message}"))?;
    if arguments.check {
        let project_path = arguments
            .project
            .ok_or("--check requires --project <path>")?;
        print!(
            "{}",
            check_project(&project_path)
                .map_err(|error| format_project_error(&project_path, error))?
        );
        return Ok(());
    }

    if arguments.migrate_spatial || arguments.restore_spatial {
        let project_path = arguments
            .project
            .ok_or("--migrate-spatial requires --project <path>")?;
        let (report, blocked) = run_spatial_migration(
            &project_path,
            arguments.migrate_spatial_write,
            arguments.restore_spatial,
        );
        print!("{report}");
        if let Some(report_path) = &arguments.migrate_report {
            write_migration_report(report_path, &report)?;
        }
        if blocked {
            // 退出码 2 = 有实体无法无损迁移或有权处理失败：脚本可以把它当质量门，
            // 而报告已经打印/落盘，不是静默失败。
            std::process::exit(2);
        }
        return Ok(());
    }

    if arguments.perf_baseline {
        // ER-01：无窗口基线报告；有场景不达标时退出码 2（可当质量门）。
        //
        // 2026-11-25 现场记录：`run_baseline` 在 debug 构建里把多个 `EditorApp`
        // （`size_of` 约 80 KB/个）作为局部变量放在同一个函数帧里，O0 下这些栈槽不会
        // 复用；主线程默认 1 MB 栈在进入函数时就溢出（0xC00000FD，连第一条场景都跑不到）。
        // 换一条显式大栈线程跑同一套场景：场景语义/读数不变，只是不让栈大小成为门槛。
        // release 构建的帧会小得多，但这条线程化对两者都成立、也不依赖平台链接参数。
        let report_path = arguments.perf_report.clone();
        let trace_path = arguments.perf_trace.clone();
        let handle = std::thread::Builder::new()
            .name("editor-perf-baseline".to_owned())
            .stack_size(64 * 1024 * 1024)
            .spawn(move || {
                perf_baseline::run_and_write_report(report_path.as_deref(), trace_path.as_deref())
            })?;
        let ok = handle
            .join()
            .map_err(|_| "性能基线线程异常退出（panic）".to_owned())??;
        if !ok {
            std::process::exit(2);
        }
        return Ok(());
    }

    if arguments.gui_smoke {
        // docs/55 阶段 0：无窗口的合成输入整帧 GUI 用例；有用例失败时退出码 2。
        let ok = framegate::run_and_write_report(arguments.gui_report.as_deref())
            .map_err(|error| -> Box<dyn Error> { error.into() })?;
        if !ok {
            std::process::exit(2);
        }
        return Ok(());
    }

    let project = arguments
        .project
        .as_ref()
        .map(|path| {
            // M92-18：只有 `--mcp-stdio` 形态允许以**空目录**作为「未初始化工程」启动
            // （供 AI 经 `create_project` 就地 scaffold）；交互式启动保持 `open_project` 原判。
            #[cfg(feature = "ai-bridge")]
            let allow_uninitialized = arguments.mcp_stdio
                || std::env::var("RUSTLUA_EDITOR_MCP").is_ok_and(|value| value == "1");
            #[cfg(not(feature = "ai-bridge"))]
            let allow_uninitialized = false;
            open_startup_project(path, allow_uninitialized)
                .map_err(|error| format_project_error(path, error))
        })
        .transpose()?;
    // 崩溃日志：写在编辑器可执行文件同目录，便于定位。
    let crash_log_path = std::env::current_exe()
        .ok()
        .and_then(|path| path.parent().map(|dir| dir.join("crash.log")))
        .unwrap_or_else(|| PathBuf::from("crash.log"));
    rustlua_infra::logging::install_crash_handler(crash_log_path);
    // 编辑器日志：写入可执行文件同目录，便于排查内嵌预览等问题。
    let log_path = std::env::current_exe()
        .ok()
        .and_then(|path| path.parent().map(|dir| dir.join("editor.log")))
        .unwrap_or_else(|| PathBuf::from("editor.log"));
    // 实时日志缓冲：控制台面板读取，游戏/引擎日志自动上屏。
    let log_sink = LogSink::new(500);
    // M75：MCP stdio 形态下 stdout 是协议通道，控制台日志必须改走 stderr，
    // 否则一行 `[INFO]` 就会让客户端的 JSON-RPC 解析直接失败。
    #[cfg(feature = "ai-bridge")]
    let mcp_stdio =
        arguments.mcp_stdio || std::env::var("RUSTLUA_EDITOR_MCP").is_ok_and(|value| value == "1");
    #[cfg(feature = "ai-bridge")]
    let _ = rustlua_infra::logging::init_logging_with_options(
        &log_path,
        None,
        Some(log_sink.clone()),
        mcp_stdio,
    );
    #[cfg(not(feature = "ai-bridge"))]
    let _ = rustlua_infra::logging::init_logging_with_sink(&log_path, None, Some(log_sink.clone()));
    // 编辑器主窗口：初始按常规编辑尺寸打开（默认 800x600 过小）。
    // 标题栏/任务栏图标走引擎共用那张 PNG（出图：engine/tools/gen_engine_icon.py，
    // exe 文件图标由 build.rs 从同一张规格表出的 engine_icon.ico 嵌进 PE 资源），
    // 不换掉的话就是 eframe 默认的白底「e」。源图 256² 是刻意的：eframe 在 Windows 上按
    // SM_CXICON/SM_CXSMICON 各做一次 Lanczos3 缩放，源图给小了任务栏图标会糊。
    // 解析失败只可能是入库 PNG 坏了——直接崩，而不是静默退回默认的「e」。
    let window_icon =
        eframe::icon_data::from_png_bytes(include_bytes!("../../../assets/engine_icon.png"))
            .expect("内置图标 engine/assets/engine_icon.png 解析失败，跑 gen_engine_icon.py 重出");
    let options = eframe::NativeOptions {
        renderer: eframe::Renderer::Wgpu,
        viewport: eframe::egui::ViewportBuilder::default()
            .with_inner_size([1280.0, 720.0])
            .with_icon(window_icon),
        ..Default::default()
    };
    // docs/55 阶段 0：真实窗口的证据/soak 运行器跑在 App 里，App 由 eframe 持有并在关窗时
    // 析构，因此结果通过一个共享旗标带回来——失败时进程退出码为 2，脚本才能把它当质量门。
    let evidence_failed = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let evidence_failed_for_app = evidence_failed.clone();
    eframe::run_native(
        "RustLua 编辑器",
        options,
        Box::new(move |creation_context| {
            configure_cjk_fallback(&creation_context.egui_ctx);
            // 首帧前的兜底主题；用户级偏好（窗口 ▸ 主题）在 `draw_frame` 帧首应用。
            creation_context.egui_ctx.set_theme(egui::Theme::Dark);
            let gpu = creation_context
                .wgpu_render_state
                .as_ref()
                .map(|state| (state.device.clone(), state.queue.clone()));
            let mut app = EditorApp::new(
                project.unwrap_or_else(|| ProjectInfo {
                    root: default_engine_path(),
                    version: "engine-only".to_owned(),
                    directories: Vec::new(),
                }),
                gpu,
                log_sink,
            );
            app.evidence_failed_flag = evidence_failed_for_app;
            app.set_render_state(creation_context.wgpu_render_state.clone());
            app.initialize_ui_extensions();
            // 外观偏好与 AI 服务商设置都属于用户：先于工程布局、也先于首帧。
            app.load_user_appearance();
            app.load_user_shortcuts();
            // 用户级设置（`~/.rustlua`）先于工程布局加载：服务商属于用户，工程布局
            // 只作为旧版本的迁移来源。
            #[cfg(feature = "ai-bridge")]
            app.enable_user_config();
            // M92-18：空目录（未初始化工程）启动时 project.toml 还不存在，不能谎报「已加载工程」。
            app.project_loaded =
                arguments.project.is_some() && app.project.root.join("project.toml").is_file();
            // P3-R05-4：`--shader-dir` 只改覆盖目录的位置；不给就是项目 `shaders/`（编辑器默认监听它）。
            app.shader_dir_flag = arguments.shader_dir.clone();
            #[cfg(feature = "ai-bridge")]
            if mcp_stdio && let Err(error) = app.start_ai_bridge(&creation_context.egui_ctx) {
                eprintln!("{error}");
                std::process::exit(2);
            }
            // 资源扫描延后到首帧 update：窗口先绘制，避免启动阻塞。
            app.refresh_pending = true;
            // 启动即把当前项目记入「最近项目」。
            if app.project_loaded {
                let root = app.project.root.clone();
                app.record_recent_project(&root);
                // 读取持久化布局（缺失/损坏回落默认，损坏不覆盖源文件）。
                app.load_layout_for_project();
            }
            Ok(Box::new(app))
        }),
    )?;
    if evidence_failed.load(std::sync::atomic::Ordering::SeqCst) {
        std::process::exit(2);
    }
    Ok(())
}

struct EditorApp {
    project: ProjectInfo,
    /// M27-00 阶段 1：工作区 dock 树（资源/层级/Scene+Game/属性/控制台）。
    /// `None` 只出现在渲染期间：`DockArea` 与 `TabViewer` 都要可变借用 `EditorApp`，
    /// 树被搬到局部变量，帧末放回（见 `dock::show_workspace`）。
    dock_state: Option<egui_dock::DockState<crate::dock::DockTab>>,
    /// dock 树被 `show_workspace` 临时取走时（面板 body 绘制中）发出的聚焦请求，
    /// 帧末放回树时补应用（工具栏 Play → 自动切 Game 就走这条路）。
    pending_workspace_focus: Option<WorkspaceTab>,
    /// 上一次观察到的 dock 结构指纹（M27-00 阶段 2 的变化检测）。
    /// `None` = 还没登记基线（刚装完一棵树）：下一帧只登记、不算"用户改了布局"，
    /// 于是打开项目本身不会写盘。
    dock_signature: Option<u64>,
    /// 结构指纹最近一次变化的时刻，`None` = 没有待落盘的布局变化（见 `dock_tree_change`）。
    dock_dirty_since: Option<Instant>,
    /// 用户级配置目录（`<用户主目录>/.rustlua`）。`None` = 没拿到主目录或当前流程
    /// 未启用持久化（单测不落真实用户目录）。
    #[cfg(feature = "ai-bridge")]
    user_config: Option<editor::UserConfigStore>,
    /// 上一次落盘（或启动时观察到的）助手设置 + Key：变化检测与基线。
    #[cfg(feature = "ai-bridge")]
    user_config_saved: Option<(editor::AssistantLayout, String)>,
    /// 用户配置文件里已经提供 `assistant` 段：是则不再套用旧工程布局里的值。
    #[cfg(feature = "ai-bridge")]
    user_config_loaded: bool,
    /// 助手设置（服务商/地址/模型/Key）最近一次变化的时刻。
    /// 文本框每击键都会改设置，等到输入停顿再落盘，避免每帧一次加密与原子写。
    #[cfg(feature = "ai-bridge")]
    assistant_config_dirty_since: Option<Instant>,
    document: ProjectDocument,
    tree: SceneTreeState,
    resources: ResourceBrowserState,
    selected_resource: Option<PathBuf>,
    /// A4：资源面板的多选集合（工程内相对路径）。`selected_resource` 仍是**主选中**
    /// （Inspector/预览/右键菜单读它），这里是"这一批一起操作"的集合。
    resource_selection: std::collections::BTreeSet<PathBuf>,
    /// Shift 范围选的锚点（上一次点选的路径）。
    resource_selection_anchor: Option<PathBuf>,
    /// 属性面板「定位」按钮发出的一次性请求（目标 = 资源索引里的条目路径）：
    /// 资源面板下一趟绘制里展开祖先目录、选中并滚到那一行。
    /// 只登记不立刻执行，是因为两个面板的绘制先后顺序不固定。
    pending_resource_locate: Option<PathBuf>,
    /// 资源右键"重命名…"的进行中状态：`(原路径, 输入缓冲)`（第 44 轮 P1）。
    resource_rename: Option<(PathBuf, String)>,
    /// 资源面板「新建文件夹」的进行中状态：`(父目录, 输入缓冲)`。
    resource_new_folder: Option<(PathBuf, String)>,
    /// 资源依赖查看结果（只读）：右键「查看依赖…」时算一次，面板呈现。
    resource_dependency: Option<crate::actions::ResourceDependencyReport>,
    /// P2 命令面板：开关、查询词与高亮项（条目来自菜单树）。
    command_palette_open: bool,
    command_palette_query: String,
    command_palette_index: usize,
    resources_filter: String,
    /// 编辑器侧提示（如 Scene View 回读状态），显示在“编辑器日志”分类。
    console_notices: Vec<String>,
    /// 控制台行索引缓存（按分类/过滤/级别/来源代数失效），配合固定行高虚拟滚动。
    console_rows_cache: crate::panels::console::ConsoleRowCache,
    console_filter: String,
    /// 外部编辑器试运行：`true` 时只算命令行、不 spawn 进程（`RUSTLUA_EDITOR_DRY_RUN=1`）。
    ///
    /// 做成实例字段而不是在读处查环境变量，是因为验收门要在**不弹窗**的前提下断言跳转
    /// 行为；edition 2024 里测试改全局环境是 `unsafe` 且并发不安全。
    external_editor_dry_run: bool,
    console_log_level_filter: ConsoleLogLevelFilter,
    /// 折叠连续重复日志（Unity 的 Collapse 开关）。默认开：重复刷屏是最常见的噪声。
    console_collapse: bool,
    /// 控制台左侧分类导航当前选中的日志来源。
    console_tab: ConsoleTab,
    inspector: InspectorState,
    mesh_renderer: String,
    collider3d: Collider3dFields,
    container: editor::ContainerFields,
    layout_item: editor::LayoutItemFields,
    tilemap: TilemapEditorState,
    animation: AnimationEditorState,
    lua_script: String,
    inspector_collider3d_open: bool,
    inspector_tilemap_open: bool,
    inspector_animation_open: bool,
    inspector_add_component: String,
    entity_name: String,
    status: String,
    /// Play 生命周期状态机（M11-01）；`play_session` 只在实际运行/开始切换时存在。
    /// Play 模式状态机（Pause/Step/Restart + 固定步计划，docs/55 ER-10）。
    play: editor::PlayController,
    play_session: Option<PlaySession>,
    /// 上一次把预览世界回灌进运行态镜像文档的时刻（30Hz 节流；非 Play 时为 `None`）。
    play_sync_at: Option<Instant>,
    /// 最近一次回灌得到的「文档行 → 活局部变换」表：Scene 视图绘制前用它把编辑运行时
    /// 推到当前姿态（结构没变时修订号不动，运行时不会自己重建）。
    play_scene_transforms: Vec<(
        SceneEntityId,
        rustlua_ecs::spatial_transform::LocalTransform,
    )>,
    /// Game 视图本帧是否已经步进过预览：帧末据此决定要不要补一次空输入步进
    /// （切到 Scene 页签时游戏不该停摆）。每帧在 `update` 开头复位。
    preview_stepped_this_frame: bool,
    history: editor::CommandService,
    recovery: RecoveryManager,
    autosave: AutoSaveController,
    recovery_scan: RecoveryScan,
    /// Inspector Override 摘要的源预制体 缓存（按文件 (长度, mtime) 失效）。
    /// 之前每帧都 `Prefab::load`：读文件 + 解析 + 建 BTreeMap。
    pub(crate) prefab_source_cache:
        std::collections::HashMap<std::path::PathBuf, crate::panels::inspector::CachedPrefabSource>,
    /// `prefab_source_cache` 的**重载次数**：每次真的重新读盘都 +1。
    /// M79 P2 的整实例覆盖缓存键带着它，所以"文档一个字没改、磁盘上的源被别人存了"也会让列表失效。
    pub(crate) prefab_source_generation: u64,
    /// M79 P2：选中预制体实例时那份**整棵子树**的覆盖列表（缓存键见 actions::prefab_overrides）。
    /// 只在 shell 里读写，面板经 `prefab_instance_overrides` 取。
    pub(crate) prefab_override_cache: Option<crate::actions::prefab_overrides::PrefabOverrideCache>,
    project_loaded: bool,
    import_path: String,
    workspace_tab: WorkspaceTab,
    scene_zoom: f32,
    /// 工具栏可勾选项的运行时状态（`编辑 ▸ 工具栏` 是唯一写入口）。
    toolbar_visibility: ToolbarVisibility,
    /// Scene View 交互状态机（E11）：**工具与交互阶段的唯一事实源**。
    ///
    /// 以前这里是裸的 `scene_tool: SceneTool` 字段 + `scene_state` 里的
    /// `box_select_start`，工具的判断散落在各处；现在工具切换与指针事件都走这里，
    /// 阶段（Idle/Dragging/Marquee/Painting）由状态机推导。
    interaction: crate::scene_interaction::ToolStateMachine,
    scene_view_mode: SceneViewMode,
    /// 本帧 2D Scene 画布的**屏幕矩形**（`egui::Rect::NOTHING` 表示本帧没画 2D 视图）。
    ///
    /// docs/55 阶段 0「GUI smoke」需要一个稳定的落点：合成指针事件必须打在 Scene View
    /// 真正分配的画布上，而不是猜一个坐标。面板每帧分配画布时顺手记下它，于是 smoke 能用
    /// **和面板完全相同的坐标换算**把实体中心换算成屏幕点（`collect_scene_2d_entities`），
    /// 再走真实的 `egui` 事件路径。生产路径的代价是每帧一次 `Rect` 写入。
    pub(crate) scene_canvas_rect: egui::Rect,
    /// 本帧到达、还没有面板认领的**系统拖放**（M27-01）。
    ///
    /// 后端每帧用 `RawInput::take()` 把它搬过来一次，所以这些事件只代表"自上一帧以来
    /// 到达的拖放"：帧首收一次、帧末清扫没落点的，中间的每次绘制都能用
    /// [`EditorApp::claim_external_drop`] 认领它。
    pending_external_drop: Option<crate::dnd::ExternalDrop>,
    /// 拖拽**途中**悬停在窗口上的文件路径（画高亮与提示文案用，松手前就能显示）。
    external_hover: Vec<std::path::PathBuf>,
    /// 本帧资源浏览器**放置区**的屏幕矩形（`NOTHING` = 本帧没画）。
    ///
    /// 与 `scene_canvas_rect` 同一用途：让"外部文件拖进资源浏览器"这条链在 GUI smoke 里
    /// 有真实落点，而不是猜坐标。
    pub(crate) resource_browser_rect: egui::Rect,
    /// 本帧层级面板**搜索框**的屏幕矩形（`NOTHING` = 本帧没画）。
    ///
    /// docs/55 §8 质量门把"输入焦点"列为 GUI smoke 的一项：键入时 Q/W/E/R 这类快捷键
    /// **不得**抢键。要把这条变成可自动化的断言，合成指针事件必须有一个真实的输入框落点。
    pub(crate) hierarchy_filter_rect: egui::Rect,
    /// 本帧中央工作区（`CentralPanel`：工具栏 + Scene/Game 视图）的屏幕矩形。
    ///
    /// 浮层窗口（性能面板）要落在**工作区**右下角，而不是整个视口右下角——
    /// `egui::Context::content_rect` 只排除了操作系统的标题栏/状态栏，**不**排除停靠面板，
    /// 用它定位会让窗口压到右侧属性面板与底部控制台上（第一版就是这样）。
    pub(crate) workspace_rect: egui::Rect,
    /// 本帧性能面板窗口的屏幕矩形（`NOTHING` = 面板关着）。
    ///
    /// 与 `scene_canvas_rect` 同一用途：让"性能面板不压住 Scene 右上角工具条"这条
    /// 用户报过的重叠变成可断言的量，而不是靠看截图（见 `panels/performance` 测试）。
    pub(crate) perf_panel_rect: egui::Rect,
    /// 本帧 Scene 视图右上角工具条（选择/移动/旋转/缩放）的屏幕矩形。
    pub(crate) scene_tools_rect: egui::Rect,
    /// 本帧 Scene 左上角状态胶囊（已开启的吸附/网格 + 世界/轴心）的屏幕矩形；
    /// `NOTHING` = 该帧没有状态内容可显示。用于断言左右两条带子共用同一条水平中线。
    pub(crate) scene_status_rect: egui::Rect,
    /// 上一帧 Scene 左上角状态胶囊行的内容宽度：窄叶子下决定状态行是否下移一行
    /// （首帧为 0，按单行画，下一帧收敛）。
    pub(crate) scene_status_row_width: f32,
    /// 上一帧 Scene 浮层行（状态胶囊 / TilePaint 第二行）相对画布顶的最大底边偏移：
    /// 设计分辨率标注的 y 跟着它走，避免和下沉的状态行叠字。
    pub(crate) scene_overlay_bottom_offset: f32,
    /// docs/55 阶段 0：真实窗口 GUI/GPU 证据运行器（`RUSTLUA_EDITOR_GUI_EVIDENCE=<目录>`）。
    /// 生产运行为 `None`，每帧只多一次 `Option` 判断。
    gui_evidence: Option<crate::gui_evidence::GuiEvidence>,
    /// GUI 证据运行里是否有采集失败的步骤（`main` 据此把退出码置 2）。
    gui_evidence_failed: bool,
    /// docs/55 阶段 0：真实窗口长会话 soak（`RUSTLUA_EDITOR_SOAK=<秒>`）。
    gui_soak: Option<crate::gui_evidence::GuiSoak>,
    /// soak 是否失败（例如没有打开任何文档）。
    gui_soak_failed: bool,
    /// 惰性初始化标记：环境变量只在第一帧读一次。
    evidence_runners_initialized: bool,
    /// 证据/soak 的结果旗标（真实窗口关掉之后由 `main` 读，失败时退出码 2）。
    evidence_failed_flag: Arc<std::sync::atomic::AtomicBool>,
    show_scene_guides: bool,
    show_safe_area: bool,
    show_pixel_grid: bool,
    /// 3D 场景视图的实体标记（投影后的菱形 + 名字）开关。关掉只是不画，
    /// 点选与 Gizmo 仍吃同一份实体列表，所以清场目验/截图不会丢交互。
    show_entity_labels: bool,
    /// 调试覆盖层开关：把当前场景里**所有**碰撞区域（Tilemap solid 格 + 实体 Collider）
    /// 画在 2D Scene 视图上，与选中无关，供跑地图调试用。唯一写入口是 View 菜单。
    show_collision_overlay: bool,
    /// M92-05：3D 导航体积调试覆盖层。由当前场景的静态 `Collider3d` 烘焙，
    /// 在 3D 视图里把阻挡格画成半透明红色方块（只读，不写文档）。
    show_nav_mesh: bool,
    /// 性能面板（独立弹窗）是否打开；数字本身由 `panels::performance` 绘制。
    show_performance_panel: bool,
    snap_enabled: bool,
    snap_step: f32,
    /// 旋转**角度**吸附步长（度，M27-02）：与 `snap_step` 同一个开关，但单位是角度——
    /// 把距离步长当角度用（0.5 ⇒ 0.5°）不叫吸附，叫抖。
    snap_angle_step: f32,
    hierarchy_filter: String,
    /// Inspector 的**字段搜索**（第 42 轮 P1）：只影响 schema 字段行的呈现，不改文档。
    inspector_field_filter: String,
    /// Gizmo 的**变换空间**（第 43 轮 P1：世界/局部）：只影响拖拽语义，不改文档。
    gizmo_space: crate::scene_interaction::GizmoSpace,
    /// Gizmo 的**轴心模式**（第 46 轮 P1：轴心/中心）：只影响手柄原点与 2D 旋转缩放中心。
    gizmo_pivot: crate::scene_interaction::GizmoPivot,
    /// 3D 视图用**场景相机**而不是编辑器轨道相机（阶段 3「相机切换」）。
    ///
    /// 开启后 `build_scene3d` 不传覆盖相机，由宿主按 `enabled`/`camera.set_active`
    /// 选择场景相机——与 Lua 侧看到的画面同一台相机。
    scene_view_use_scene_camera: bool,
    /// 3D 视图里画场景相机的视锥线框（诊断/取景对照）。
    show_camera_frustum: bool,
    /// 3D 视图左上角显示渲染器的剔除读数（候选/视锥剔除/draw）。
    show_cull_metrics: bool,
    scene_state: SceneEditorState,
    inspector_clipboard: Option<ComponentClipboard>,
    progress: ProgressPanel,
    publish: crate::publish::PublishState,
    /// 图集面板（`atlas.json` 配置 + 打页预览）：资源 ▸ 图集 ▸ 配置与预览。
    atlas: crate::panels::atlas::AtlasPanelState,
    /// 分包面板（bundles.json 配置 + 落盘字节预估）：资源 ▸ 分包 ▸ 配置与预览。
    bundles: crate::panels::bundles::BundlePanelState,
    /// 贴图预览窗（资源面板双击贴图）：全尺寸解码 + 逐像素开关，只读、不写盘。
    texture_preview: crate::panels::texture_preview::TexturePreviewState,
    /// M82：程序化素材面板（贴图/文字/合成音效，参数可改、结果可预览）。
    procedural: crate::panels::procedural::ProceduralState,
    /// 只读 Lua 源码查看器（控制台报错行 / 资源面板双击 `.lua`）：只显示与定位，不编辑。
    lua_source_view: crate::panels::lua_source_view::LuaSourceViewState,
    /// 模型预览（选中 `.glb`/`.gltf` 时属性面板里的旋转/缩放）：软光栅，只读、不写盘。
    model_preview: crate::panels::model_preview::ModelPreviewState,
    /// `.sgraph` 资源的就地预览（M99：属性面板里选中 Shader Graph 时直接看到画面）。
    /// `None` = 还没建（没有 GPU 设备或还没选中过）；按路径重定位，延迟到首次绘制时创建。
    shader_asset_preview: Option<crate::panels::shader_graph_preview::AssetShaderPreview>,
    /// 「导入设置」段（属性面板的资源分支）：模型缩放 / 音频音量 / 字体字重，写 `resources.meta`。
    import_settings: crate::panels::import_settings::ImportSettingsState,
    /// 断链检查窗（资源 ▸ 断链检查…）：一次扫描的结果行，改指动作只发命令。
    broken_refs: crate::panels::broken_refs::BrokenRefsPanelState,
    /// 预制体结构差异窗（资源 ▸ 查看结构差异…）：只读比较结果，条目只改选区。
    prefab_structure: crate::panels::prefab_structure_view::PrefabStructureViewState,
    /// 层级行的预制体徽标（嵌套 / 覆盖条数）：按文档修订重建的只读索引，不写文档。
    pub(crate) prefab_badges: crate::panels::hierarchy_badges::BadgeIndex,
    /// 全工程搜索窗（编辑 ▸ 全工程搜索… / `Ctrl+Shift+F`）：一次重建的索引 + 当前命中，
    /// 双击定位只走 shell 的动作（见 `crate::actions::project_search`）。
    project_search: crate::panels::project_search::ProjectSearchState,
    /// 安全删除的待确认态：第一次点「删除」只扫描反向依赖，被引用时把清单放这里，
    /// 用户点「强制删除」才真删（见 `crate::actions::delete_guard`）。
    pending_delete: Option<crate::actions::delete_guard::DeleteGuard>,
    /// 跨面板全局 Undo 的账本：只记"下一个该问哪个面板"，撤的动作仍归各面板自己。
    undo_ledger: crate::actions::undo_ledger::UndoLedger,
    /// 六个工作台面板的显示开关（M27-00 阶段 2 收尾：View 菜单逐项可切）。
    /// 唯一写入口是 [`crate::menu::MenuAction`]，dock 树每帧按这里同步成员关系。
    show_resources_panel: bool,
    show_lua_console: bool,
    show_hierarchy_panel: bool,
    show_inspector_panel: bool,
    /// 中央两个视图标签。**不允许同时为 false**：都关掉工作区就没地方画了，
    /// 见 [`EditorApp::set_central_view_visible`]。
    show_scene_view: bool,
    show_game_view: bool,
    /// M75-03 内置 AI 助手标签的显示开关（与其它常驻面板一样只由 View 菜单写）。
    show_assistant_panel: bool,
    /// P3-E01-3 时间线面板（与控制台同叶）的显示开关。
    show_timeline_panel: bool,
    /// P3-E03-2 可视化脚本画布：默认隐藏，双击 `.vgraph` 资源时打开。
    show_graph_panel: bool,
    /// M76-04 UI Studio 标签：默认隐藏，EditorApp 内由 View 菜单打开。
    show_ui_studio: bool,
    /// M83 Shader Graph：面向非 shader 开发者的节点式特效面板。
    show_shader_graph: bool,
    /// 打开 UI Studio（View 菜单/双击 `.ui.json`/证据步骤）后下一帧把「UI 工作室」
    /// 标签带到前台（它可能刚被补进树），并把「层级」「属性」标签一并带到前台——
    /// 内嵌的 UI 节点树/检查器分别画在这两块面板里，标签被挡住时它们是看不到的。
    pending_ui_studio_focus: bool,
    /// 属性面板里点了「在 Shader Graph 面板中打开」：下一帧把那份 `.sgraph` 载入并聚焦标签。
    pending_open_shader_graph: Option<String>,
    /// UI 工作室标签是否是它所在标签组的**活动**标签（每帧画之前由 `show_workspace`
    /// 写入）。层级/属性面板只在它为真时内嵌 UI 节点树/检查器，切回 Scene/Game 即
    /// 回到场景实体层级与属性。
    pub(crate) ui_studio_active: bool,
    /// M76-04 UI Studio 面板状态（打开文档只在面板内发生，不进场景文档）。
    ui_studio_panel: crate::panels::ui_studio::UiStudioPanel,
    /// P3-E03-2 图文档与画布状态（只活在进程内，不反向写场景文档）。
    graph: crate::panels::graph::GraphPanelState,
    shader_graph: crate::panels::shader_graph::ShaderGraphPanel,
    /// M88：`[render] effect_overlay` 挂载后缓存的参数槽值（每帧写回渲染器）。
    effect_overlay_slots: Option<Vec<[f32; 4]>>,
    /// P3-E01-3 时间线预览状态：播放头、最近事件与装配结果。
    /// 只活在进程内（布局文件不记播放头），也绝不反向写场景文档。
    timeline: crate::panels::timeline::TimelineState,
    /// P3-E02 材质编辑会话（Inspector 的「材质」段）：与被编辑的 `.material` 绑定。
    material: crate::panels::material::MaterialState,
    /// M75-03 助手会话状态：服务商设置（无密钥）、对话、内联确认与在途请求。
    #[cfg(feature = "ai-bridge")]
    assistant: crate::panels::assistant::AssistantState,
    /// M19-03 领域数据面板（Lua 域校验 + 只读视图 + PersistId 注册表）。
    show_domain_data_panel: bool,
    domain_report: Option<crate::panels::domain_data::DomainDataReport>,
    persist_registry: Option<crate::panels::domain_data::PersistRegistry>,
    /// M19-03 Scene 视图的出口/地点只读覆盖层开关。
    show_domain_overlay: bool,
    /// M19-03 运行时调试面板（只读探针）与最近一次读取结果。
    show_runtime_debug_panel: bool,
    runtime_probe_results: Option<Vec<crate::panels::runtime_debug::RuntimeProbeResult>>,
    runtime_probe_error: Option<String>,
    /// 运行期错误现场面板：本进程收到的快照、致命弹窗与待挂的复现断点。
    crash_panel: crate::panels::crash_report::CrashPanelState,
    /// M19-03 Inspector 的 `entity_meta persist_id` 编辑缓冲与目标实体。
    persist_id_buffer: String,
    persist_id_editing: Option<SceneEntityId>,
    /// 实时日志缓冲（tracing 层写入，控制台面板读取显示）。
    log_sink: LogSink,
    /// “版本说明”窗口是否打开。
    show_about: bool,
    /// 「项目设置」窗口缓冲与开关（内容在每次打开时从 project.toml 读取）。
    project_settings: crate::panels::project_settings::ProjectSettingsUi,
    /// 「渲染设置」窗口缓冲与开关（`project.toml` 的 `[render]` 段）。
    render_settings: crate::panels::render_settings::RenderSettingsUi,
    /// 窗口标题（含项目路径）缓存，避免每帧重复发送标题命令。
    last_window_title: Option<String>,
    /// 最近打开的项目路径列表（最新在前，最多 5 个）。
    recent_projects: Vec<String>,
    /// eframe 的 wgpu 设备/队列（单一设备，供内嵌游戏预览使用）。
    gpu: Option<(wgpu::Device, wgpu::Queue)>,
    /// eframe 的 egui_wgpu 渲染状态（用于把离屏纹理直接注册为 egui 原生纹理）。
    render_state: Option<eframe::egui_wgpu::RenderState>,
    /// Play 时的内嵌游戏预览（M10-03；生命周期见 preview_session.rs）。
    preview: Option<PreviewSession>,
    /// 设计分辨率（宽×高）：Game 视图渲染目标 / Scene 视图包围框尺寸（Unity 方式）。
    preview_resolution: (u32, u32),
    /// Game 视图缩放模式（适应窗口 / 1:1），随布局持久化。
    game_view_zoom: crate::panels::game_view::GameViewZoom,
    /// Game 视图在 1:1 模式下的平移量（点）。纯视图态，不持久化。
    game_view_pan: egui::Vec2,
    /// `preview_diagnostics` 的 Layout 诊断按哪个分辨率解算。
    layout_diagnostics_resolution: (u32, u32),
    /// 可用的预览分辨率列表（可增删）。
    preview_resolutions: Vec<(u32, u32)>,
    /// 是否正在输入自定义分辨率。
    adding_preview_resolution: bool,
    /// 自定义分辨率的输入值。
    custom_preview_resolution: (u32, u32),
    /// 进入设备模拟前的自定义分辨率（瞬态，不持久化）：退出模拟时还原，
    /// 保证"自定义（不模拟）"不会把分辨率留在某台机型上。
    device_sim_exit_resolution: Option<(u32, u32)>,
    /// 设备模拟（机型预设/触摸/摇杆/竖屏锁定）：纯数据与映射逻辑在 `device_sim` 模块。
    pub(crate) device_sim: crate::device_sim::DeviceSimState,
    /// 编辑器侧虚拟摇杆的跨帧方向状态（Game 视图左下角；瞬态，不持久化）。
    pub(crate) stick: crate::device_sim::StickState,
    /// 摇杆本帧是否被抓着（瞬态）。
    pub(crate) stick_active: bool,
    /// 摇杆抓取时的起点（egui 屏幕坐标；瞬态）。
    pub(crate) stick_grab_pos: egui::Pos2,
    /// 摇杆杆头偏移（egui 屏幕坐标；绘制用，瞬态）。
    pub(crate) stick_visual_offset: egui::Vec2,
    /// 游戏 2D 相机中心（世界坐标）：设计分辨率包围框的世界中心，使包围框与
    /// 游戏取景范围一致（默认 `DEFAULT_2D_CAMERA_CENTER`；编辑器场景视图运行时
    /// 重建时捕获）。
    game_camera_2d_center: Vec2,
    /// 编辑器轨道相机（3D 透视视口，M10-04）。
    editor_camera: EditorCamera,
    /// 3D 场景视图的离屏渲染器（渲染编辑场景 + 编辑器相机）。
    scene_renderer: Option<Renderer>,
    /// 上一次渲染器创建失败的原因（`None` = 没有待报告的失败）。
    ///
    /// `Renderer::new_offscreen` 会编译整条管线，失败通常是**持久**的（显存不够、驱动拒绝
    /// 建管线、覆盖 shader 坏了）。以前这里 `.ok()` 直接吞掉，于是视图只剩空白、Console 一句
    /// 话没有，而且因为 `scene_renderer` 永远是 `None`，**每一帧都会重跑一次昂贵的失败尝试**。
    scene_renderer_error: Option<String>,
    /// 下一次允许重试创建渲染器的时刻（失败后按 `SCENE_RENDERER_RETRY` 退避）。
    scene_renderer_retry_at: Option<Instant>,
    /// 3D 场景视图的离屏纹理 + 视图。
    scene_texture: Option<(wgpu::Texture, wgpu::TextureView)>,
    /// 3D 场景视图显示用的 egui 纹理（有窗口时为原生 GPU 纹理，否则为回读上传）。
    scene_preview_tex: Option<SceneViewTexture>,
    /// 编辑场景的 2D 运行时（不跑 main.lua，用于 2D 场景视图实时渲染）。
    scene_runtime: Option<RuntimeScene>,
    /// 共享字体图集：运行时随 revision 重建时复用同一实例，避免每帧重新生成
    /// MSDF 字形（拖动 UI/精灵卡顿的根因）。项目切换时重置。
    scene_font_atlas: Option<Arc<Mutex<FontAtlas>>>,
    /// 共享默认矢量轮廓图集：Vector 模式下运行时随 revision 重建时复用，
    /// 避免每次拖动重新解析大字体文件。项目切换时重置。
    scene_vector_atlas: Option<rustlua_render::frame::VectorFontHandle>,
    /// 场景 Text 自定义字体的共享缓存（key = `font://<asset>`）。编辑器注入同一
    /// 实例给场景视图/预览运行时，跨重建复用字形；项目切换/重新收集字符时清空。
    custom_font_atlases: rustlua_render::frame::FontAtlasMap,
    /// 场景 Text 自定义字体的矢量轮廓共享缓存（key = `font://<asset>`）。
    custom_vector_atlases: rustlua_render::frame::VectorAtlasMap,
    /// 2D 场景视图显示用的 egui 纹理（有窗口时为原生 GPU 纹理，否则为回读上传）。
    scene_2d_tex: Option<SceneViewTexture>,
    /// 游戏画面（设计分辨率 + 游戏相机 + UI 覆盖层）离屏纹理 + 视图：在 Scene 视图
    /// 的设计分辨率包围框内显示，UI 随包围框缩放/平移。
    scene_screen_texture: Option<(wgpu::Texture, wgpu::TextureView)>,
    /// 游戏画面的原生 egui 纹理 ID（经 egui_wgpu 注册，免 CPU 回读，避免与
    /// 编辑器视图的回读冲突）。
    scene_screen_tex_id: Option<egui::TextureId>,
    /// 游戏画面渲染缓存 key：(场景修订, 设计分辨率)，变化时重渲染。
    scene_screen_cache_key: Option<(u64, (u32, u32))>,
    /// 资源浏览器纹理缩略图缓存（按资源相对路径）。
    thumbnails: std::collections::HashMap<String, egui::TextureHandle>,
    /// 已提示过软阈值的缓存名（P0-4）：同一条提示只出一次，避免每帧刷屏。
    cache_limit_notices: std::collections::HashSet<String>,
    /// 后台缩略图解码 worker：避免大资源项目在 UI 线程同步解码导致打开卡死。
    thumbnail_worker: crate::panels::resource_browser::ThumbnailWorker,
    /// 资源目录树缓存（按 filter + refresh_count 复用），避免每帧 clone 全部条目重建。
    resource_tree_cache: Option<crate::panels::resource_browser::ResourceTreeCache>,
    /// 首次 update 时执行一次资源刷新：启动先绘制窗口，扫描不阻塞首帧。
    refresh_pending: bool,
    /// 资源刷新任务代际；只允许最新任务提交结果。
    resource_refresh_generation: u64,
    resource_refresh_job: Option<editor::RefreshHandle>,
    /// 文件监听句柄（worker 线程扫描 + 通道回传）：外部改动 2 秒预算内触发后台刷新。
    file_watcher: Option<editor::WatchHandle>,
    /// 文件轮询间隔（默认 500 ms：预算 2 秒，留足余量给后台扫描与提交）。
    file_watch_interval: std::time::Duration,
    /// P3-R05-4：`--shader-dir` 的显式覆盖目录（`None` = 用项目 `shaders/`）。
    shader_dir_flag: Option<PathBuf>,
    /// 下一次检查 shader 覆盖目录的时刻（150 ms 去抖；`None` = 这一轮没排队）。
    shader_watch_due: Option<Instant>,
    /// 生效的覆盖目录在项目**之外**：文件观察器只走项目相对路径，那种目录只能自轮询。
    shader_watch_external: bool,
    /// 已播过的重载失败文本：同一条原因不该每 150ms 刷一行 Console。
    shader_error_shown: Option<String>,
    /// 持久化布局（docs/55 P1）：面板宽度/可见性、工作台标签、视图模式与缩放。
    layout: editor::EditorLayout,
    /// 外观偏好（主题）——**用户级**，与工程布局分开存。
    appearance: editor::AppearanceSettings,
    /// 已经设进 `egui::Context` 的主题名；与 `appearance.theme` 不同才重新 `set_theme`。
    appearance_applied: Option<String>,
    /// 编辑器快捷键改键（**用户级**，`editor.json` 的 `shortcuts` 段）：动作 id → 键位文本。
    /// 缺省的动作用 `shortcuts::EditorShortcut::default_spec`（见 `crate::shortcuts`）。
    shortcuts: editor::ShortcutBindings,
    /// 快捷键窗口是否打开（帮助 ▸ 快捷键…）。
    show_shortcuts: bool,
    /// 正在等待用户按新键的动作（快捷键窗口的捕获态；`None` = 没在捕获）。
    shortcut_capture: Option<crate::shortcuts::EditorShortcut>,
    /// 布局加载结果（缺失/损坏时的原因，用于状态栏提示与"重置布局"）。
    layout_load: editor::LayoutLoad,
    /// Editor Profiler（docs/55 P0）：帧/面板/命令耗时、计数器与 gauge。
    profiler: editor::EditorProfiler,
    /// E06-2：上一次桥接进 trace 的调度报告签名 `(steps, total_ns, timings)`。
    /// 暂停时 `last_schedule_report` 不变，没有这道签名会在每个编辑器帧重复记一遍。
    last_trace_report: Option<(u32, u128, usize)>,
    /// Play 预览的运行时性能快照与趋势窗口（帧率 / draw / setpass / 内存 / 资源缓存）。
    runtime_perf: crate::runtime_perf::RuntimePerfTracker,
    /// E06-4：上一次编辑器采集包（本次采集导出时与它对比）。
    last_capture: Option<engine::host::CaptureBundle>,
    /// E06-4：采集/对比的一行状态（性能面板顶部显示）。
    capture_status: Option<String>,
    hierarchy_visible_cache: crate::panels::hierarchy::HierarchyVisibleCache,
    /// Hierarchy 小写化名称缓存（按文档修订失效）：搜索改词不再重算 10k 个名字。
    hierarchy_lower: crate::panels::hierarchy::HierarchyLowerCache,
    /// Hierarchy 行内容高度探针（docs/55 §8 的"不得重叠/裁字"门槛用测量而非肉眼）。
    hierarchy_row_probe: crate::panels::hierarchy::RowHeightProbe,
    /// H3：下一帧要把哪一行滚进视口（揭示选中）。`None` = 不滚。
    hierarchy_scroll_target: Option<SceneEntityId>,
    /// H3：上一次已经揭示过的主选中。只在**主选中变化**时揭示，
    /// 否则用户手动折叠正在选中的节点会被下一帧自动展开。
    hierarchy_last_revealed: Option<SceneEntityId>,
    /// Console 行内容高度探针（同上）。
    console_row_probe: crate::panels::console::RowHeightProbe,
    /// P4：跨面板的通知（布局/设置写盘失败等），右下角浮层 + 有界队列。
    notifications: crate::notifications::NotificationCenter,
    /// C8：Lua 调试面板状态（断点是编辑器侧事实源，Play 时同步给 VM）。
    lua_debug: crate::panels::lua_debugger::LuaDebuggerState,
    /// 2D Scene 视图渲染缓存（变更检测，避免内容未变化时重复渲染）。
    scene_view_cache_2d: SceneViewCache2d,
    /// 3D Scene 视图渲染缓存（同上）。
    scene_view_cache_3d: SceneViewCache3d,
    /// 3D Scene 视图的 typed 提取缓存（WP1-4）：按文档 revision 失效，避免每帧解析
    /// 组件字符串。
    scene_view_3d_typed: SceneView3dTyped,
    /// 2D 场景视图运行时对应的 SceneDocument revision（用于按需重建 scene_runtime）。
    scene_runtime_revision: Option<u64>,
    /// 场景文件列表缓存（避免每帧 read_dir 扫 scenes 目录）。
    scene_files_cache: Vec<PathBuf>,
    /// 场景文件列表最近一次扫描时间。
    scene_files_cache_time: Option<Instant>,
    /// 上次执行 hierarchy 元数据同步的场景标识。
    last_metadata_key: Option<(Option<PathBuf>, u64)>,
    /// 最近一次 Scene View 的结构化诊断；用于避免重复把同一条提示刷进控制台。
    /// 游戏预览的诊断由 PreviewSession 自己持有（见 preview_session.rs）。
    preview_diagnostic: Option<String>,
    /// 文档切换后请求一次额外重绘，确保 Scene View 立刻消费新的缓存失效状态。
    scene_view_repaint_pending: bool,
    /// 打开场景/切入 2D 视图后，把 2D 视图适配到设计分辨率包围框（完整显示、
    /// 居中，避免大包围框在窄面板下被裁剪到属性面板边缘）。
    scene_view_fit_pending: bool,
    /// Delete 键当前作用的选区来源：资源面板或层级/Scene View。
    delete_target: DeleteTarget,
    /// E03 统一选择模型：Hierarchy / Scene View / Inspector / 命令层共享的单一权威选区。
    /// 原 `SceneTreeState`/`InspectorState`/`SceneEditorState::selected` 三套选择已全部收敛到此。
    selection: SelectionModel,
    /// E07 活动编辑事务：一条连续交互（拖拽等）在释放前只更新 preview，不写
    /// 磁盘、不追加 History；提交/取消在顶层网关统一处理。
    edit_transaction: editor::EditTransactionState,
    /// E08 Inspector 缓冲脏编辑标记 + 已提交基线（见 crate::actions 顶部 EditState/EditSnapshot）。
    /// Inspector 面板改动 buffer 后与基线 diff，不一致才自动开事务直写文档，
    /// 从而一次拖动/输入只对应一条历史、不产生空操作。
    inspector_edit: crate::actions::EditState,
    inspector_baseline: crate::actions::EditSnapshot,
    /// E15/E18: Canvas metadata editing buffer for the selected UI root.
    canvas_config: CanvasConfig,
    /// E22/E23: structured UI editing buffers loaded from the selected entity.
    events_editor: UiEvents,
    bindings_editor: BindingSet,
    /// E20: five-state button texture configuration for the selected UI entity.
    button_states_editor: ButtonStateSet,
    /// E26: animation editing data plus an isolated preview playback state.
    ui_animation_editor: UiAnimationClip,
    ui_animation_preview: Option<UiAnimationPreview>,
    ui_animation_playing: bool,
    /// E24: deduplicated Game View / Console diagnostics.
    preview_diagnostics: DiagnosticCollector,
    /// E25: layout cache statistics exposed through the performance panel.
    ui_layout_cache: UiLayoutCache,
    /// E27/E04: fault-isolated extension container held by the editor app.
    plugin_registry: PluginRegistry,
    plugin_status: Vec<String>,
    /// M92-08：插件写入提案（确认前不落盘）。
    plugin_proposals: ProposalQueue,
    /// E04-2：插件面板的开/关状态；禁用插件时保留，重新启用后恢复。
    plugin_panel_visible: BTreeMap<String, bool>,
    /// E04-4：插件诊断窗口（列表/错误/启停/重载）。
    show_plugin_diagnostics: bool,
    /// E06 未保存切换保护：待确认的文档离开操作。挂起时顶层弹「保存并继续 /
    /// 放弃并继续 / 取消」确认窗，确认前**不**改动文档 / 选择 / 视图 / 历史。
    pending_document_change: Option<crate::actions::PendingChange>,
    /// 确认窗内「保存并继续」保存失败：保留 pending（文档保持 dirty、不切换），
    /// 弹窗内显示失败原因并允许重试或放弃。
    pending_save_failed: bool,
    /// M79 P1-4：预制体 in-context 编辑的口袋。
    ///
    /// `Some` 时**当前编辑文档是源 `.prefab`**，而发起它的那份场景文档（含未保存改动与
    /// 它自己的撤销栈）暂存在这里，退出时原样放回。E06 的脏文档闸门只看当前文档，
    /// 所以换文档保护必须额外读这个字段（见 `actions::document_gate::perform_pending_change`）。
    prefab_stage: Option<crate::actions::PrefabStage>,
    /// E06：用户已在确认窗里批准关闭（「保存并继续」或「放弃并继续」）。
    /// 我们发的 `ViewportCommand::Close` 会再次触发 `CloseRequested`，而"放弃"路径
    /// 文档仍是 dirty——`guard_close_request` 必须凭此标志放行，否则重新弹窗，
    /// 「放弃并继续」永远关不掉（保存路径靠 dirty 被清侥幸走通）。
    quit_approved: bool,
    /// Game View 输入快照的跨帧状态（M11-02）：held 按键/鼠标跨帧保留，
    /// `just_pressed`/`just_released` 边沿只在模拟帧边界消费一次，失焦/Play-Stop 时清空。
    preview_input_state: InputSnapshot,
    /// Hierarchy 实体复制剪贴板，保存源实体及其子树快照。
    hierarchy_clipboard: Option<rustlua_scene::scene::SceneEntity>,
    /// H02 行内重命名会话（目标实体 + 输入缓冲 + 首帧聚焦标记）。
    hierarchy_rename: Option<HierarchyRename>,
    /// H03 Shift 范围选择的锚点：最近一次非 Shift 选择/加选的实体。
    selection_anchor: Option<SceneEntityId>,
    /// Play/Stop 前的编辑器上下文快照：恢复时重建选择、工具、视图和分辨率状态。
    editor_context_snapshot: Option<EditorContextSnapshot>,
    /// 自动缩略图压测钩子是否已执行，避免每帧重复跑。
    thumbnail_benchmark_ran: bool,
    /// 自动 Play/Stop 压测钩子是否已执行，避免每帧重复跑。
    play_stop_benchmark_ran: bool,
    /// 自动缩略图压测期间保留纹理句柄，避免上传后立即释放。
    benchmark_textures: Vec<egui::TextureHandle>,
    /// M75：MCP 能力层（协议线程句柄 + 待确认写动作）。默认 detached：不起线程、不监听。
    #[cfg(feature = "ai-bridge")]
    ai: rustlua_editor_ai::AiBridge,
    /// M75：写动作确认策略。默认 T1 也排队等人在编辑器内放行。
    #[cfg(feature = "ai-bridge")]
    ai_policy: rustlua_editor_ai::GatePolicy,
    /// 无人值守显式授权（工作区级白名单 + 审计日志）。默认 `None`。
    #[cfg(feature = "ai-bridge")]
    ai_grant: Option<rustlua_editor_ai::UnattendedGrant>,
    /// 授权文件存在但校验失败时的原因：MCP stdio 启动前必须显式报错，不得静默退化。
    #[cfg(feature = "ai-bridge")]
    ai_grant_error: Option<String>,
}

#[derive(Clone)]
struct TilemapEditorState {
    map: Tilemap,
    brush: u8,
    paint_collision: bool,
    /// RustLua-②a：碰撞层预览开关（默认开，保持历史行为；关闭时 solid 覆盖不绘制）。
    preview_collision: bool,
    /// Tile 编辑模式：单格画笔 / 图章刷 / 桶填充 / 矩形填充 / 区域复制 / 区域粘贴。
    mode: TileEditMode,
    /// 区域复制剪贴板（tile 值 + solid 位；编辑期状态，与文档无关，不产生历史）。
    clipboard: Option<crate::panels::tilemap_tools::TileRegion>,
    /// Scene View 内嵌 Tileset 选择器的纹理缓存。
    tileset_texture: Option<egui::TextureHandle>,
    tileset_alpha: Vec<u8>,
    tileset_pixel_size: [usize; 2],
    tileset_texture_key: Option<String>,
    tileset_drag_anchor: Option<(usize, usize)>,
    tileset_drag_current: Option<(usize, usize)>,
    /// Scene View 内嵌 Tile 控件区域，避免点击工具/选图误触发画布绘制。
    tools_rect: egui::Rect,
    picker_rect: egui::Rect,
    options_rect: egui::Rect,
}

/// M19-03 Tilemap 生产工具模式。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum TileEditMode {
    /// 原有单格画笔（左键画、右键擦）。
    #[default]
    Point,
    /// 从 Tile 剪贴板连续盖印多格图章（一次拖拽 = 单条 Undo）。
    Stamp,
    /// 单击填充四邻接且与起点同值的区域（单条 Undo）。
    BucketFill,
    /// 拖拽框选 → 一次矩形填充（单条 Undo）。
    RectFill,
    /// 拖拽框选 → 复制区域到剪贴板。
    RegionCopy,
    /// 单击 → 把剪贴板内容粘贴到该格（越界裁剪，单条 Undo）。
    RegionPaste,
}

impl TileEditMode {
    /// 工具与预览文案（场景视图左上角提示 / 工具栏按钮 tooltip）。
    fn label(self) -> &'static str {
        match self {
            Self::Point => "单格画笔",
            Self::Stamp => "图章刷",
            Self::BucketFill => "桶填充",
            Self::RectFill => "矩形填充",
            Self::RegionCopy => "区域复制",
            Self::RegionPaste => "区域粘贴",
        }
    }
}

impl Default for TilemapEditorState {
    fn default() -> Self {
        Self {
            map: Tilemap::new(rustlua_ecs::transform::Vec2::new(32.0, 32.0), 8, 8)
                .expect("default tilemap should be valid"),
            brush: 1,
            paint_collision: false,
            preview_collision: true,
            mode: TileEditMode::default(),
            clipboard: None,
            tileset_texture: None,
            tileset_alpha: Vec::new(),
            tileset_pixel_size: [0, 0],
            tileset_texture_key: None,
            tileset_drag_anchor: None,
            tileset_drag_current: None,
            tools_rect: egui::Rect::NOTHING,
            picker_rect: egui::Rect::NOTHING,
            options_rect: egui::Rect::NOTHING,
        }
    }
}

#[derive(Clone, Debug)]
struct AnimationEditorState {
    machine: AnimationStateMachine,
}

impl Default for AnimationEditorState {
    fn default() -> Self {
        Self {
            machine: AnimationStateMachine::new(
                "idle",
                vec![AnimationClip {
                    name: "idle".to_owned(),
                    sheet: "assets/textures/player.png".to_owned(),
                    cols: 1,
                    frame_rate: 1.0,
                    looped: true,
                    events: Vec::new(),
                }],
            )
            .expect("default animation should be valid"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WorkspaceTab {
    Scene,
    Game,
}

/// 控制台级别过滤：**可多选**（Unity Console 的 Log/Warning/Error 三个开关）。
///
/// 旧实现是四选一的枚举，"只看警告+错误"这种最常见的组合表达不出来，用户只能在两个
/// 单选之间来回切。改成三个布尔位后仍是 `Copy` 的小类型，`matches` 语义不变。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ConsoleLogLevelFilter {
    info: bool,
    warning: bool,
    error: bool,
}

impl ConsoleLogLevelFilter {
    /// 三个级别全开。
    const ALL: Self = Self {
        info: true,
        warning: true,
        error: true,
    };
    /// 只看错误（出厂默认，与旧 `#[default] Error` 一致）。
    const ERRORS_ONLY: Self = Self {
        info: false,
        warning: false,
        error: true,
    };
    /// 警告 + 错误（旧枚举表达不了的那一档）。只在测试里当"两档组合"的样例：
    /// 生产路径由三个开关自由组合，不需要为这一档再造一个按钮。
    #[cfg(test)]
    const WARNINGS_AND_ERRORS: Self = Self {
        info: false,
        warning: true,
        error: true,
    };

    fn is_all(self) -> bool {
        self == Self::ALL
    }

    fn any(self) -> bool {
        self.info || self.warning || self.error
    }

    /// 三档开关按钮（顺序与 Unity 一致：信息 / 警告 / 错误）。
    fn toggles(&mut self) -> [(&'static str, &mut bool); 3] {
        [
            ("信息", &mut self.info),
            ("警告", &mut self.warning),
            ("错误", &mut self.error),
        ]
    }
}

impl Default for ConsoleLogLevelFilter {
    fn default() -> Self {
        Self::ERRORS_ONLY
    }
}

/// 控制台左侧分类导航：切换“编辑器日志”与“游戏逻辑 Lua 日志”。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum ConsoleTab {
    /// 编辑器自身日志（tracing LogSink 缓冲）。
    #[default]
    Editor,
    /// 游戏逻辑 Lua 日志（控制台输出 + 脚本诊断）。
    Lua,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
enum DeleteTarget {
    #[default]
    None,
    Hierarchy,
    Resource(PathBuf),
}

/// H02 行内重命名会话：目标实体 + 输入缓冲。
/// `just_started` 表示刚进入编辑态（或空名被拒后重试），下一帧强制聚焦输入框。
struct HierarchyRename {
    id: SceneEntityId,
    buffer: String,
    just_started: bool,
}

/// Play 运行生命周期状态机（M11-01）：
/// `Editing → Starting → Playing / StartFailed → Stopping → Editing`。
///
/// 关键约束：初始化全部成功（运行时 + 离屏渲染器 + 预览纹理）后才能进入
/// `Playing`；任一初始化失败进入 `StartFailed` 并保持编辑态；`Stopping` 期间
/// 释放临时世界/输入/GPU 纹理/Lua 状态后回到 `Editing`。
/// Play 模式由 `editor::PlayController` 持有状态机（含 Pause/Step/Restart，docs/55 ER-10）；
/// 这里只保留一个转发访问器，避免"状态两处各写一份"。
impl EditorApp {
    fn play_state(&self) -> editor::PlayState {
        self.play.state()
    }

    /// 当前场景工具（E11：由交互状态机持有，不再是一个裸字段）。
    pub(crate) fn scene_tool(&self) -> SceneTool {
        self.interaction.tool()
    }

    /// 切换场景工具：走状态机，因此**切换工具会取消进行中的交互**
    /// （`ToolStateMachine::handle(ToolSelected)` 的既有语义，不再需要调用方自己清场）。
    ///
    /// docs/55 阶段 2：请求先过当前视图模式的**能力表**（[`EditorApp::tool_mode`]）。
    /// 该模式不支持的工具会落到模式的默认工具并在状态栏说明——过去的做法是照单全收，
    /// 于是在 3D 里选中 Tile 画笔会得到一个"点了没反应"的工具。
    pub(crate) fn set_scene_tool(&mut self, tool: SceneTool) {
        let mode = self.tool_mode();
        let (effective, coerced) = mode.resolve(tool);
        if coerced {
            self.status = format!("{}不支持「{tool}」，已切换到「{effective}」", mode.label());
        }
        self.interaction
            .handle(crate::scene_interaction::InteractionEvent::ToolSelected(
                effective,
            ));
    }

    /// 当前视图模式对应的**工具模式**（能力表的输入）。
    pub(crate) fn tool_mode(&self) -> crate::scene_tools::ToolMode {
        match self.scene_view_mode {
            SceneViewMode::View2D => crate::scene_tools::ToolMode::TwoD,
            SceneViewMode::View3D => crate::scene_tools::ToolMode::ThreeD,
            SceneViewMode::Prefab => crate::scene_tools::ToolMode::Prefab,
        }
    }

    /// 切换场景视图模式（2D/3D/预制体）：改模式 + 重新校验工具。
    ///
    /// 单一入口：菜单、工具栏、命令面板与布局恢复都走这里，避免出现"模式变了但工具没收敛"。
    pub(crate) fn set_scene_view_mode(&mut self, mode: SceneViewMode) {
        if self.scene_view_mode == mode {
            return;
        }
        self.scene_view_mode = mode;
        self.revalidate_scene_tool_for_view_mode();
    }

    /// 切换视图模式后**重新校验当前工具**：带着 2D 的 Tile 画笔切到 3D 时必须收敛，
    /// 否则"工具按钮亮着、画布上却什么都不发生"。
    pub(crate) fn revalidate_scene_tool_for_view_mode(&mut self) {
        let mode = self.tool_mode();
        let current = self.scene_tool();
        if !mode.allows(current) {
            self.set_scene_tool(mode.default_tool());
        }
    }
}

/// 场景视图投影模式：2D 画布（俯视 XY）或 3D 画布（俯视 XZ）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum SceneViewMode {
    #[default]
    View2D,
    Prefab,
    View3D,
}

#[derive(Clone, Debug)]
struct EditorContextSnapshot {
    selection: SelectionModel,
    workspace_tab: WorkspaceTab,
    scene_tool: SceneTool,
    /// Gizmo 的变换空间（世界/局部）：编辑器态，随布局持久化。
    gizmo_space: crate::scene_interaction::GizmoSpace,
    /// Gizmo 的轴心模式（轴心/中心）：编辑器态，随布局持久化。
    gizmo_pivot: crate::scene_interaction::GizmoPivot,
    scene_view_mode: SceneViewMode,
    scene_zoom: f32,
    scene_pan: egui::Vec2,
    /// Hierarchy 折叠状态：Play 期间用户仍可折叠/展开行，Stop 后恢复原状。
    hierarchy_collapsed: std::collections::BTreeSet<SceneEntityId>,
    preview_resolution: (u32, u32),
    game_camera_2d_center: Vec2,
}

/// 对齐模式：Grid 吸附网格 / H 对齐 Y / V 对齐 X（对齐到首个选中实体）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AlignMode {
    Grid,
    H,
    V,
}

/// 编辑器轨道相机（ADR-0013）：与游戏相机分离，用于 3D 透视视口导航。
#[derive(Clone, Copy, Debug, PartialEq)]
struct EditorCamera {
    yaw: f32,
    pitch: f32,
    dist: f32,
    target: Vec3,
}

impl Default for EditorCamera {
    fn default() -> Self {
        Self {
            yaw: 0.6,
            pitch: 0.6,
            dist: 10.0,
            target: Vec3::ZERO,
        }
    }
}

/// 2D Scene 视图上次渲染状态快照（变更检测缓存）：内容未变化时跳过重渲染。
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct SceneViewCache2d {
    /// 上次渲染时的 SceneDocument revision；`None` 表示无场景（用 Option 区分
    /// "无场景"与"打开 revision=0 的新场景"，避免后者被缓存命中而不渲染）。
    revision: Option<u64>,
    /// 上次渲染时的视口像素尺寸。
    size: (u32, u32),
    /// (pan, zoom)：上次渲染时的 2D 相机。
    camera: (egui::Vec2, f32),
}

/// 3D Scene 视图上次渲染状态快照（变更检测缓存）。
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct SceneViewCache3d {
    /// 上次渲染时的 SceneDocument revision；`None` 表示无场景。
    revision: Option<u64>,
    /// 上次渲染时的视口像素尺寸。
    size: (u32, u32),
    /// 上次渲染时的编辑器轨道相机。
    camera: EditorCamera,
}

/// 3D Scene 视图的 typed 提取缓存（WP1-4）。
///
/// 取代了每帧对场景字符串调用 `extract_serialized_scene_3d`：组件字符串只在文档
/// revision 变化时解析一次。用宽容编译，坏组件只丢自己而不会让整个视图空白。
#[derive(Clone, Debug, Default)]
pub(crate) struct SceneView3dTyped {
    revision: Option<u64>,
    /// 同时具备 Transform3D 与 MeshRenderer 的实体（与旧 serialized 提取同集合）。
    entities: Vec<SceneView3dTypedEntity>,
    /// 3D 相关组件的编译诊断文案。
    diagnostics: Vec<String>,
}

/// 3D 视图需要的单个实体数据（不含 GPU 资源，纯 CPU 投影用）。
#[derive(Clone, Debug)]
pub(crate) struct SceneView3dTypedEntity {
    id: SceneEntityId,
    /// P2：与 `Scene3dDrawable.name` 同为 `Arc<str>`，缓存与每帧预览之间只做引用计数。
    name: std::sync::Arc<str>,
    transform: Transform3D,
    /// P2：与 `Scene3dDrawable.mesh_path` 同为 `Arc<str>`（同理，避免每帧克隆）。
    mesh_path: std::sync::Arc<str>,
}

#[derive(Default)]
struct SceneEditorState {
    pan: egui::Vec2,
    drag: Option<SceneDrag>,
    preview: std::collections::BTreeMap<SceneEntityId, TransformFields>,
    /// UI 组件拖拽预览（实体 id → UiLayout 四边 offset 预览值）。布局与视觉
    /// 组件分离，拖拽时单独预览，提交时写回 `UiLayout`。
    preview_ui: std::collections::BTreeMap<SceneEntityId, [f32; 4]>,
    /// 3D 实体变换预览（画布俯视 XZ 投影；M9-03/M10-07）。
    preview3d_transform: std::collections::BTreeMap<SceneEntityId, Transform3D>,
    /// 3D 平移/旋转/缩放 Gizmo 拖拽（M9-03/M10-07）。
    gizmo_drag: Option<crate::gizmo::GizmoDrag>,
    collapsed: std::collections::BTreeSet<SceneEntityId>,
    hidden: std::collections::BTreeSet<SceneEntityId>,
    locked: std::collections::BTreeSet<SceneEntityId>,
    tile_paint_active: bool,
    /// 当前笔触是否真正改过地图；图章刷只在松手时据此写一条 Undo。
    tile_paint_changed: bool,
    tile_paint_last_cell: Option<(usize, usize, bool)>,
    /// M19-03 矩形工具拖拽起点/当前格（TilePaint 的矩形填充与区域复制共用）。
    tile_rect_anchor: Option<(usize, usize)>,
    tile_rect_current: Option<(usize, usize)>,
    /// 已经报过"预览写入失败"的实体。
    ///
    /// `apply_drag_preview_to_runtime` 是**每帧鼠标移动**都走的路径：没有这一栏，
    /// 拖动一个已失效的实体会瞬间刷满控制台。同一实体只报一次，下一次拖动开始时清空
    /// （见 `SceneEditorState::begin_drag_preview`），这样用户改了情况还能再看到一次。
    preview_failures_reported: std::collections::BTreeSet<SceneEntityId>,
    /// 本次框选上一帧命中的实体（2D/3D 共用）。
    ///
    /// 每帧只 `add` 会**只增不减**：框子收窄时先前命中的实体会留在选集里。这里记上一帧的
    /// 命中集，`sync_marquee_selection` 据此把"移出框"的实体撤掉。
    marquee_hits: Vec<SceneEntityId>,
    /// 本次框选里**确实由框选加进选集**的实体（用于只撤销自己加的那些）。
    ///
    /// 不能直接用"命中集"做回退：加选（Ctrl）框选时，命中集里可能包含框选前就已经选中的
    /// 实体，把它们撤掉等于把用户原来的选区一起清掉。
    marquee_added: Vec<SceneEntityId>,
}

struct SceneDrag {
    ids: Vec<SceneEntityId>,
    start: egui::Pos2,
    /// 这一趟拖拽的旋转/缩放轴心，**面板坐标**。
    ///
    /// 旋转按"指针绕轴心扫过的角"计算（与画出来的旋转环同心），所以轴心必须和指针在
    /// 同一个坐标空间里。用面板坐标而不是世界坐标：`Pivot` = 主选实体画在面板上的中心，
    /// `Center` = 选中实体面板中心的均值——两者都是绘制时已有的值，不必再反投影一次。
    pivot_panel: egui::Pos2,
    /// 这一趟拖拽约束在哪根轴上（`None` = 自由拖动）。
    ///
    /// 2D 变换手柄按下时带上轴：移动只改那一个分量、缩放只改那一个缩放分量。
    /// 从实体本体起拖（没有按手柄）仍是自由拖动。
    axis: Option<GizmoAxis>,
    initial: std::collections::BTreeMap<SceneEntityId, TransformFields>,
    /// UI 组件拖拽初始 offsets。仅在选中实体带 UiLayout 视觉组件时填充；
    /// 拖拽预览与提交均走该路径。
    ui_initial: std::collections::BTreeMap<SceneEntityId, UiDragInitial>,
}

/// 一个 UI 组件拖拽的初始状态。组件 key 在提交时由实体重新推导
/// （见 `set_ui_component_position`）。
#[derive(Clone, Copy)]
struct UiDragInitial {
    /// `UiLayout` 四边 offset（authored 坐标）。UI 元素绘制在设计分辨率
    /// 包围框内，拖动增量换算为 zoom/ppp（见 draw_scene_view）。
    offsets: [f32; 4],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum GizmoAxis {
    X,
    Z,
    Y,
    Free,
    /// 等比缩放（M27-02 起落在手柄**中心方框**上）。
    Scale,
    /// 单轴缩放把手（M27-02）。
    ScaleX,
    ScaleY,
    ScaleZ,
    /// 双轴（平面）缩放把手（M27-02）。
    ScaleXY,
    ScaleXZ,
    ScaleYZ,
}

#[derive(Clone)]
struct ComponentClipboard {
    components: std::collections::BTreeMap<String, String>,
    resources: std::collections::BTreeMap<String, rustlua_assets::resource_db::AssetId>,
    metadata: std::collections::BTreeMap<String, String>,
}

impl EditorApp {
    /// dock 布局稳定多久才落盘（`dock_tree_change` 的节流窗口，见那里的说明）。
    const DOCK_LAYOUT_SETTLE: std::time::Duration = std::time::Duration::from_millis(300);

    /// 助手设置稳定多久才落盘。比 dock 树长：它来自自由文本输入，
    /// 打字过程中的短暂停顿不应各触发一次写盘。
    #[cfg(feature = "ai-bridge")]
    const ASSISTANT_LAYOUT_SETTLE: std::time::Duration = std::time::Duration::from_millis(500);

    fn new(
        project: ProjectInfo,
        gpu: Option<(wgpu::Device, wgpu::Queue)>,
        log_sink: LogSink,
    ) -> Self {
        let project_loaded = project.root.join("project.toml").is_file();
        let recovery = RecoveryManager::new(project.root.join(".temp"));
        // 启动扫描失败（权限/IO）不能让编辑器假装"没有待恢复内容"：把原因写进状态栏，
        // 而不是用 `unwrap_or_default()` 静默吞掉。
        let (recovery_scan, recovery_scan_error) = match recovery.scan() {
            Ok(scan) => (scan, None),
            Err(error) => (RecoveryScan::default(), Some(error.to_string())),
        };
        let publish = crate::publish::PublishState::new(&project.root);
        #[cfg(feature = "ai-bridge")]
        let assistant = crate::panels::assistant::AssistantState::default();
        #[cfg(feature = "ai-bridge")]
        let (ai_grant, ai_grant_error) =
            match rustlua_editor_ai::UnattendedGrant::load(&project.root) {
                Ok(grant) => (grant, None),
                Err(error) => (None, Some(error)),
            };
        let layout = editor::EditorLayout::default();
        Self {
            document: ProjectDocument::open(project.clone()),
            project,
            dock_state: Some(crate::dock::default_dock_state()),
            pending_workspace_focus: None,
            dock_signature: None,
            dock_dirty_since: None,
            #[cfg(feature = "ai-bridge")]
            user_config: None,
            #[cfg(feature = "ai-bridge")]
            user_config_saved: None,
            #[cfg(feature = "ai-bridge")]
            user_config_loaded: false,
            #[cfg(feature = "ai-bridge")]
            assistant_config_dirty_since: None,
            tree: SceneTreeState::new(),
            resources: ResourceBrowserState::new(),
            selected_resource: None,
            resource_selection: std::collections::BTreeSet::new(),
            resource_selection_anchor: None,
            pending_resource_locate: None,
            resource_rename: None,
            resource_new_folder: None,
            resource_dependency: None,
            command_palette_open: false,
            command_palette_query: String::new(),
            command_palette_index: 0,
            resources_filter: String::new(),
            console_notices: Vec::new(),
            console_rows_cache: Default::default(),
            console_filter: String::new(),
            external_editor_dry_run: std::env::var_os("RUSTLUA_EDITOR_DRY_RUN").is_some(),
            console_log_level_filter: ConsoleLogLevelFilter::ALL,
            console_collapse: true,
            console_tab: ConsoleTab::Editor,
            inspector: InspectorState::new(),
            mesh_renderer: String::new(),
            collider3d: Collider3dFields::default(),
            container: editor::ContainerFields::default(),
            layout_item: editor::LayoutItemFields::default(),
            tilemap: TilemapEditorState::default(),
            animation: AnimationEditorState::default(),
            lua_script: String::new(),
            inspector_collider3d_open: false,
            inspector_tilemap_open: true,
            inspector_animation_open: true,
            inspector_add_component: "Transform".to_owned(),
            entity_name: "实体".to_owned(),
            status: recovery_scan_error.map_or_else(
                || "尚未创建场景".to_owned(),
                |error| format!("恢复快照扫描失败：{error}"),
            ),
            play: editor::PlayController::new(),
            play_session: None,
            play_sync_at: None,
            play_scene_transforms: Vec::new(),
            preview_stepped_this_frame: false,
            history: editor::CommandService::new(editor::CommandService::DEFAULT_MAX_ENTRIES),
            recovery,
            autosave: AutoSaveController::new(Duration::from_secs(10)),
            recovery_scan,
            prefab_source_cache: std::collections::HashMap::new(),
            prefab_source_generation: 0,
            prefab_override_cache: None,
            project_loaded,
            import_path: String::new(),
            workspace_tab: WorkspaceTab::Scene,
            scene_zoom: 1.0,
            toolbar_visibility: ToolbarVisibility::default(),
            interaction: crate::scene_interaction::ToolStateMachine::new(),
            gizmo_space: crate::scene_interaction::GizmoSpace::default(),
            gizmo_pivot: crate::scene_interaction::GizmoPivot::default(),
            scene_view_mode: SceneViewMode::default(),
            scene_canvas_rect: egui::Rect::NOTHING,
            pending_external_drop: None,
            external_hover: Vec::new(),
            resource_browser_rect: egui::Rect::NOTHING,
            hierarchy_filter_rect: egui::Rect::NOTHING,
            perf_panel_rect: egui::Rect::NOTHING,
            scene_tools_rect: egui::Rect::NOTHING,
            scene_status_rect: egui::Rect::NOTHING,
            scene_status_row_width: 0.0,
            scene_overlay_bottom_offset: 30.0,
            workspace_rect: egui::Rect::NOTHING,
            gui_evidence: None,
            gui_evidence_failed: false,
            gui_soak: None,
            gui_soak_failed: false,
            evidence_runners_initialized: false,
            evidence_failed_flag: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            show_scene_guides: false,
            show_safe_area: false,
            show_pixel_grid: false,
            show_entity_labels: true,
            show_collision_overlay: false,
            show_nav_mesh: false,
            show_performance_panel: false,
            snap_enabled: false,
            snap_step: 0.5,
            snap_angle_step: 15.0,
            hierarchy_filter: String::new(),
            inspector_field_filter: String::new(),
            scene_view_use_scene_camera: false,
            show_camera_frustum: false,
            show_cull_metrics: false,
            scene_state: SceneEditorState::default(),
            inspector_clipboard: None,
            progress: ProgressPanel::default(),
            publish,
            atlas: crate::panels::atlas::AtlasPanelState::new(),
            bundles: crate::panels::bundles::BundlePanelState::new(),
            texture_preview: crate::panels::texture_preview::TexturePreviewState::new(),
            procedural: crate::panels::procedural::ProceduralState::default(),
            lua_source_view: crate::panels::lua_source_view::LuaSourceViewState::new(),
            model_preview: crate::panels::model_preview::ModelPreviewState::new(),
            shader_asset_preview: None,
            import_settings: crate::panels::import_settings::ImportSettingsState::new(),
            broken_refs: crate::panels::broken_refs::BrokenRefsPanelState::new(),
            prefab_structure: crate::panels::prefab_structure_view::PrefabStructureViewState::new(),
            prefab_badges: Default::default(),
            project_search: crate::panels::project_search::ProjectSearchState::new(),
            pending_delete: None,
            undo_ledger: crate::actions::undo_ledger::UndoLedger::default(),
            show_resources_panel: true,
            show_lua_console: true,
            show_hierarchy_panel: true,
            show_inspector_panel: true,
            show_scene_view: true,
            show_game_view: true,
            show_assistant_panel: true,
            show_timeline_panel: true,
            show_graph_panel: false,
            show_ui_studio: false,
            show_shader_graph: true,
            pending_ui_studio_focus: false,
            pending_open_shader_graph: None,
            ui_studio_active: false,
            ui_studio_panel: crate::panels::ui_studio::UiStudioPanel::default(),
            graph: crate::panels::graph::GraphPanelState::default(),
            shader_graph: crate::panels::shader_graph::ShaderGraphPanel::default(),
            effect_overlay_slots: None,
            timeline: crate::panels::timeline::TimelineState::default(),
            material: crate::panels::material::MaterialState::default(),
            #[cfg(feature = "ai-bridge")]
            assistant,
            show_domain_data_panel: false,
            domain_report: None,
            persist_registry: None,
            show_domain_overlay: true,
            show_runtime_debug_panel: false,
            runtime_probe_results: None,
            runtime_probe_error: None,
            crash_panel: crate::panels::crash_report::CrashPanelState::new(),
            persist_id_buffer: String::new(),
            persist_id_editing: None,
            log_sink,
            show_about: false,
            project_settings: Default::default(),
            render_settings: Default::default(),
            last_window_title: None,
            recent_projects: crate::util::load_recent_projects(),
            gpu,
            render_state: None,
            preview: None,
            preview_resolution: (1280, 720),
            game_view_zoom: Default::default(),
            game_view_pan: egui::Vec2::ZERO,
            layout_diagnostics_resolution: (0, 0),
            // E18：多分辨率预设（横屏/竖屏/超宽/小屏），覆盖常见设备比例。
            preview_resolutions: vec![
                (800, 600),
                (1280, 720),
                (1920, 1080),
                (2560, 1440),
                (3440, 1440),
                (1080, 1920),
            ],
            adding_preview_resolution: false,
            custom_preview_resolution: (1280, 720),
            device_sim_exit_resolution: None,
            device_sim: Default::default(),
            stick: Default::default(),
            stick_active: false,
            stick_grab_pos: egui::Pos2::ZERO,
            stick_visual_offset: egui::Vec2::ZERO,
            game_camera_2d_center: DEFAULT_2D_CAMERA_CENTER,
            editor_camera: EditorCamera::default(),
            scene_renderer: None,
            scene_renderer_error: None,
            scene_renderer_retry_at: None,
            scene_texture: None,
            scene_preview_tex: None,
            scene_runtime: None,
            scene_font_atlas: None,
            scene_vector_atlas: None,
            custom_font_atlases: rustlua_render::frame::FontAtlasMap::default(),
            custom_vector_atlases: rustlua_render::frame::VectorAtlasMap::default(),
            scene_2d_tex: None,
            scene_screen_texture: None,
            scene_screen_tex_id: None,
            scene_screen_cache_key: None,
            thumbnails: std::collections::HashMap::new(),
            cache_limit_notices: std::collections::HashSet::new(),
            thumbnail_worker: crate::panels::resource_browser::ThumbnailWorker::new(),
            resource_tree_cache: None,
            refresh_pending: false,
            resource_refresh_generation: 0,
            resource_refresh_job: None,
            file_watcher: None,
            file_watch_interval: std::time::Duration::from_millis(500),
            shader_dir_flag: None,
            shader_watch_due: None,
            shader_watch_external: false,
            shader_error_shown: None,
            layout,
            appearance: editor::AppearanceSettings::default(),
            appearance_applied: None,
            shortcuts: editor::ShortcutBindings::new(),
            show_shortcuts: false,
            shortcut_capture: None,
            layout_load: editor::LayoutLoad::Missing,
            profiler: editor::EditorProfiler::new(editor::DEFAULT_FRAME_BUDGET_MS),
            last_trace_report: None,
            runtime_perf: crate::runtime_perf::RuntimePerfTracker::default(),
            last_capture: None,
            capture_status: None,
            hierarchy_visible_cache: Default::default(),
            hierarchy_lower: Default::default(),
            hierarchy_row_probe: Default::default(),
            hierarchy_scroll_target: None,
            hierarchy_last_revealed: None,
            console_row_probe: Default::default(),
            notifications: Default::default(),
            lua_debug: Default::default(),
            scene_view_cache_2d: SceneViewCache2d::default(),
            scene_view_cache_3d: SceneViewCache3d::default(),
            scene_view_3d_typed: SceneView3dTyped::default(),
            scene_runtime_revision: None,
            scene_files_cache: Vec::new(),
            scene_files_cache_time: None,
            preview_diagnostic: None,
            scene_view_repaint_pending: false,
            scene_view_fit_pending: true,
            delete_target: DeleteTarget::None,
            selection: SelectionModel::new(),
            edit_transaction: editor::EditTransactionState::default(),
            inspector_edit: crate::actions::EditState::default(),
            inspector_baseline: crate::actions::EditSnapshot::empty(),
            canvas_config: CanvasConfig::default(),
            events_editor: UiEvents::default(),
            bindings_editor: BindingSet::default(),
            button_states_editor: ButtonStateSet::default(),
            ui_animation_editor: UiAnimationClip::new("preview"),
            ui_animation_preview: None,
            ui_animation_playing: false,
            preview_diagnostics: DiagnosticCollector::default(),
            ui_layout_cache: UiLayoutCache::default(),
            plugin_registry: PluginRegistry::default(),
            plugin_status: Vec::new(),
            plugin_proposals: ProposalQueue::default(),
            plugin_panel_visible: BTreeMap::new(),
            show_plugin_diagnostics: false,
            pending_document_change: None,
            pending_save_failed: false,
            prefab_stage: None,
            quit_approved: false,
            last_metadata_key: None,
            preview_input_state: InputSnapshot::default(),
            hierarchy_clipboard: None,
            hierarchy_rename: None,
            selection_anchor: None,
            editor_context_snapshot: None,
            thumbnail_benchmark_ran: false,
            play_stop_benchmark_ran: false,
            benchmark_textures: Vec::new(),
            #[cfg(feature = "ai-bridge")]
            ai: rustlua_editor_ai::AiBridge::detached(),
            #[cfg(feature = "ai-bridge")]
            ai_policy: rustlua_editor_ai::GatePolicy::interactive(
                std::env::var("RUSTLUA_EDITOR_AI_AUTO_T1").is_ok_and(|value| value == "1"),
            ),
            #[cfg(feature = "ai-bridge")]
            ai_grant,
            #[cfg(feature = "ai-bridge")]
            ai_grant_error,
        }
    }

    /// 编辑器是否处于 Play 模式（含启动中/停止中的过渡态）。
    ///
    /// 工具栏的 Play/Stop 按钮、实体编辑的拒绝判断都走这个口径：`Starting` 期间
    /// 快照已经隔离，必须显示"停止"而不是"开始"，否则双击会重复启动。
    /// 与 `PlayController::is_playing()`（是否真的持有运行时会话）刻意区分开。
    fn is_playing(&self) -> bool {
        self.play.state().is_in_play_mode()
    }

    /// 当前项目可用的字体资源（项目相对正斜杠路径，如 `assets/fonts/x.ttf`），
    /// 供 Text 组件的「字体」下拉使用。空项目/未加载项目 → 空列表。
    pub(crate) fn project_font_paths(&self) -> Vec<String> {
        use std::collections::BTreeSet;
        self.resources
            .entries()
            .iter()
            .filter(|entry| entry.kind == editor::ResourceKind::Font)
            .map(|entry| entry.path_string())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect()
    }

    /// 当前项目里**符合该字段扩展名白名单**的资源路径（供 Inspector 的"引用选择器"下拉）。
    ///
    /// 候选规则本身在 `editor::picker_candidates`（纯函数，可单测）：这里只负责把资源索引
    /// 的路径喂进去。索引为空 → 空列表（此时视图不画选择器，作者仍可手打路径）。
    pub(crate) fn picker_candidates_for(&self, extensions: &[&str], current: &str) -> Vec<String> {
        let paths: Vec<String> = self
            .resources
            .entries()
            .iter()
            .map(editor::ResourceEntry::path_string)
            .collect();
        editor::picker_candidates(&paths, extensions, current)
    }

    fn set_render_state(&mut self, render_state: Option<eframe::egui_wgpu::RenderState>) {
        self.render_state = render_state;
    }

    fn capture_editor_context(&self) -> EditorContextSnapshot {
        EditorContextSnapshot {
            selection: self.selection.clone(),
            workspace_tab: self.workspace_tab,
            scene_tool: self.scene_tool(),
            gizmo_space: self.gizmo_space,
            gizmo_pivot: self.gizmo_pivot,
            scene_view_mode: self.scene_view_mode,
            scene_zoom: self.scene_zoom,
            scene_pan: self.scene_state.pan,
            hierarchy_collapsed: self.scene_state.collapsed.clone(),
            preview_resolution: self.preview_resolution,
            game_camera_2d_center: self.game_camera_2d_center,
        }
    }

    fn restore_editor_context(&mut self, snapshot: EditorContextSnapshot) {
        self.selection = snapshot.selection;
        self.focus_workspace_tab(snapshot.workspace_tab);
        self.set_scene_tool(snapshot.scene_tool);
        self.gizmo_space = snapshot.gizmo_space;
        self.gizmo_pivot = snapshot.gizmo_pivot;
        self.scene_view_mode = snapshot.scene_view_mode;
        self.scene_zoom = snapshot.scene_zoom;
        self.scene_state.pan = snapshot.scene_pan;
        self.scene_state.collapsed = snapshot.hierarchy_collapsed;
        self.preview_resolution = snapshot.preview_resolution;
        self.game_camera_2d_center = snapshot.game_camera_2d_center;
        // 快照里的 zoom/pan 已是权威值：不置 fit_pending，避免下一帧视图适配
        // 把 Play 前的视图状态覆盖回 fit 值。
    }

    fn autoplay_scene_path(&self) -> PathBuf {
        std::env::var("RUSTLUA_EDITOR_AUTOPLAY_SCENE")
            .ok()
            .map(|path| self.project.root.join(path))
            .unwrap_or_else(|| self.project.root.join("scenes/main.scene"))
    }

    fn maybe_run_auto_benchmarks(&mut self, context: &egui::Context) {
        if !self.project_loaded {
            return;
        }
        if self.run_thumbnail_window_benchmark(context) {
            return;
        }
        let _ = self.run_play_stop_window_benchmark(context);
    }

    fn run_thumbnail_window_benchmark(&mut self, context: &egui::Context) -> bool {
        let Some(raw) = std::env::var("RUSTLUA_EDITOR_THUMBNAIL_BENCH").ok() else {
            return false;
        };
        if self.thumbnail_benchmark_ran {
            return true;
        }
        self.thumbnail_benchmark_ran = true;
        let count = raw
            .parse::<usize>()
            .ok()
            .filter(|count| *count > 0)
            .unwrap_or(1000);
        let relative = std::env::var("RUSTLUA_EDITOR_THUMBNAIL_SOURCE")
            .ok()
            .unwrap_or_else(|| "assets/textures/slime.png".to_owned());
        let path = self.project.root.join(&relative);
        let started = Instant::now();
        let mut total_rgba_bytes = 0usize;
        let mut total_thumb_bytes = 0usize;
        let mut total_pixels = 0usize;
        self.benchmark_textures.clear();
        for index in 0..count {
            let Ok(asset) = TextureAsset::load_png(&path, TextureColorSpace::Srgb) else {
                tracing::error!(
                    target: "editor",
                    "[editor-perf] thumbnail window failed: source={} missing_or_invalid",
                    path.display()
                );
                context.send_viewport_cmd(egui::ViewportCommand::Close);
                return true;
            };
            total_rgba_bytes += asset.pixels().len();
            let (pixels, width, height) = downscale_rgba_benchmark(
                asset.pixels(),
                asset.width() as usize,
                asset.height() as usize,
                64,
            );
            total_thumb_bytes += pixels.len();
            total_pixels += width * height;
            let image = egui::ColorImage::from_rgba_unmultiplied([width, height], &pixels);
            let handle = context.load_texture(
                format!("thumb-bench-{index}"),
                image,
                egui::TextureOptions::LINEAR,
            );
            self.benchmark_textures.push(handle);
        }
        let total_ms = started.elapsed().as_secs_f64() * 1000.0;
        tracing::info!(
            target: "editor",
            "[editor-perf] thumbnail window: thumbnails={count} total_ms={total_ms:.3} avg_ms={:.3} rgba_bytes={} thumb_bytes={} thumb_pixels={} source={}",
            total_ms / count as f64,
            total_rgba_bytes,
            total_thumb_bytes,
            total_pixels,
            relative
        );
        context.send_viewport_cmd(egui::ViewportCommand::Close);
        true
    }

    fn run_play_stop_window_benchmark(&mut self, context: &egui::Context) -> bool {
        let Some(raw) = std::env::var("RUSTLUA_EDITOR_PLAYSTOP_BENCH").ok() else {
            return false;
        };
        if self.play_stop_benchmark_ran {
            return true;
        }
        self.play_stop_benchmark_ran = true;
        let iterations = raw
            .parse::<usize>()
            .ok()
            .filter(|count| *count > 0)
            .unwrap_or(100);
        if self.document.current_scene.is_none() {
            let _ = self.open_scene_document(self.autoplay_scene_path());
        }
        let Some(original) = self.document.current_scene.clone() else {
            tracing::error!(target: "editor", "[editor-perf] playstop window failed: no scene");
            context.send_viewport_cmd(egui::ViewportCommand::Close);
            return true;
        };
        let started = Instant::now();
        for iteration in 0..iterations {
            self.play();
            if !self.play_state().is_running() {
                tracing::error!(
                    target: "editor",
                    "[editor-perf] playstop window failed: start failed at iteration={iteration}"
                );
                context.send_viewport_cmd(egui::ViewportCommand::Close);
                return true;
            }
            self.stop();
            if self.document.current_scene.as_ref() != Some(&original) {
                tracing::error!(
                    target: "editor",
                    "[editor-perf] playstop window failed: drift at iteration={iteration}"
                );
                context.send_viewport_cmd(egui::ViewportCommand::Close);
                return true;
            }
        }
        let total_ms = started.elapsed().as_secs_f64() * 1000.0;
        tracing::info!(
            target: "editor",
            "[editor-perf] playstop window: iterations={iterations} total_ms={total_ms:.3} avg_ms={:.3} entities={}",
            total_ms / iterations as f64,
            original.scene.entities.len()
        );
        context.send_viewport_cmd(egui::ViewportCommand::Close);
        true
    }

    fn current_scene(&self) -> Option<&editor::SceneDocument> {
        self.play_session
            .as_ref()
            .map(PlaySession::runtime_document)
            .or(self.document.current_scene.as_ref())
    }

    fn scene_name(&self) -> String {
        self.current_scene()
            .map(|document| document.scene.name.clone())
            .unwrap_or_else(|| "未打开场景".to_owned())
    }

    /// 游戏 2D 相机中心转为 egui 坐标，供设计分辨率包围框 / UI 映射定位。
    fn game_camera_center_egui(&self) -> egui::Vec2 {
        egui::vec2(self.game_camera_2d_center.x, self.game_camera_2d_center.y)
    }

    fn select_resource(&mut self, path: PathBuf) {
        self.selected_resource = Some(path.clone());
        // A4：单选就把多选集合收成这一个，并更新 Shift 锚点。
        self.resource_selection.clear();
        self.resource_selection.insert(path.clone());
        self.resource_selection_anchor = Some(path.clone());
        self.selection.clear(editor::SelectionSource::None);
        self.delete_target = DeleteTarget::Resource(path);
    }

    /// A4：带修饰键的资源点选——Ctrl 加减选、Shift 从锚点范围选、无修饰键单选。
    ///
    /// 范围取**当前可见顺序**（过滤/类型筛选之后的顺序），与 Hierarchy 的 Shift 语义一致。
    pub(crate) fn select_resource_with_modifiers(
        &mut self,
        path: PathBuf,
        additive: bool,
        range: bool,
    ) {
        if range {
            let order: Vec<PathBuf> = self
                .resources
                .visible_entries()
                .iter()
                .map(|entry| entry.path.clone())
                .collect();
            if let Some(anchor) = self.resource_selection_anchor.clone()
                && let (Some(from), Some(to)) = (
                    order.iter().position(|candidate| *candidate == anchor),
                    order.iter().position(|candidate| *candidate == path),
                )
            {
                let (low, high) = if from <= to { (from, to) } else { (to, from) };
                self.resource_selection = order[low..=high].iter().cloned().collect();
                self.selected_resource = Some(path.clone());
                self.selection.clear(editor::SelectionSource::None);
                self.delete_target = DeleteTarget::Resource(path);
                return;
            }
            // 锚点不在可见集合里（换过过滤词/被删）：退化为单选。
        }
        if additive {
            if !self.resource_selection.insert(path.clone()) {
                self.resource_selection.remove(&path);
                if self.selected_resource.as_ref() == Some(&path) {
                    self.selected_resource = self.resource_selection.iter().next_back().cloned();
                }
                return;
            }
            self.selected_resource = Some(path.clone());
            self.selection.clear(editor::SelectionSource::None);
            self.delete_target = DeleteTarget::Resource(path);
        } else {
            self.select_resource(path);
        }
    }

    /// 属性面板「定位」按钮：把字段里的资源引用换成资源索引中的条目，登记一次定位请求。
    ///
    /// 真正让它出现在视口里的是资源面板（`draw_resource_browser_body`）：展开祖先目录、
    /// 选中那一行、滚到可见。选中走 [`EditorApp::select_resource`]，与在面板里点那一行
    /// **同一套语义**——属性面板随即切成该资源的详情（带预览），实体选区清空。
    fn request_resource_locate(&mut self, reference: &str) {
        // 图集引用带 `#区域名`（`hero.atlas#walk`），定位到图集本体那一行。
        let relative = reference
            .split('#')
            .next()
            .unwrap_or_default()
            .trim()
            .replace('\\', "/");
        let Some(entry) = self
            .resources
            .entries()
            .iter()
            .find(|entry| entry.path_string() == relative)
            .cloned()
        else {
            self.status = format!("工程内找不到该资源：{relative}");
            return;
        };
        // 过滤词把这一行挡住了就收窄成文件名：那一行画不出来，展开与滚动都无从谈起。
        let filter = self.resources_filter.trim().to_ascii_lowercase();
        if !filter.is_empty() && !relative.to_ascii_lowercase().contains(&filter) {
            self.resources_filter = entry
                .path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default();
        }
        let located = entry.path_string();
        self.pending_resource_locate = Some(entry.path);
        self.status = format!("已定位资源：{located}");
    }

    fn clear_resource_selection(&mut self) {
        self.selected_resource = None;
        // 待确认的删除跟着选中项一起失效：换资源后上一份的引用清单就不再相关。
        self.pending_delete = None;
        if matches!(self.delete_target, DeleteTarget::Resource(_)) {
            self.delete_target = DeleteTarget::None;
        }
    }

    fn focus_hierarchy_delete_target(&mut self) {
        self.delete_target = DeleteTarget::Hierarchy;
    }

    /// 从项目读取持久化布局并应用到当前会话（docs/55 P1：可保存布局 + 损坏恢复）。
    ///
    /// 缺失/损坏都回落到默认布局；损坏时**不覆盖**源文件，并把原因写进状态栏，
    /// 用户可据此修复或显式「重置布局」。
    pub(crate) fn load_layout_for_project(&mut self) {
        let load = editor::load_layout(&crate::util::strip_verbatim_prefix(&self.project.root));
        if let Some(reason) = load.reason() {
            self.push_console_notice(format!("布局文件损坏，已回落到默认布局：{reason}"));
            self.status = format!("布局文件损坏，已用默认布局：{reason}");
            // P4：状态栏下一帧就会被别的东西覆盖；损坏的布局会在重启后**再次**回落，
            // 所以它必须留在通知中心里，用户才可能去修（或显式重置布局）。
            self.notifications.push_at(
                crate::notifications::NoticeLevel::Warning,
                format!("布局文件损坏，已用默认布局：{reason}"),
                ("layout.json".to_owned(), None),
            );
        }
        self.layout = load.layout();
        self.layout_load = load;
        self.apply_layout();
    }

    /// 切到指定工作台视图：`workspace_tab` 与 dock 的活动标签必须一起动，
    /// 否则工具栏高亮与实际画出的视图会分叉（M27-00 阶段 1）。
    pub(crate) fn focus_workspace_tab(&mut self, tab: WorkspaceTab) {
        // 目标视图被 View 菜单关掉了：聚焦它就先把它显示出来（浮层下一帧由 `sync_visibility`
        // 补回树里）。加载布局时不会走到这条，见 [`EditorApp::visible_central_tab`]。
        match tab {
            WorkspaceTab::Scene => self.show_scene_view = true,
            WorkspaceTab::Game => self.show_game_view = true,
        }
        self.workspace_tab = tab;
        if let Some(dock_state) = self.dock_state.as_mut() {
            crate::dock::focus_workspace_tab(dock_state, tab);
        } else {
            // 面板 body 绘制中（dock 树被 `show_workspace` 取走）：只能挂起，帧末补应用。
            self.pending_workspace_focus = Some(tab);
        }
    }

    /// 把布局字段映射到编辑器状态（面板可见性、dock 树、工作台标签、视图模式/工具/缩放/分辨率）。
    fn apply_layout(&mut self) {
        self.show_resources_panel = self.layout.panel_is_visible(editor::PANEL_RESOURCE);
        self.show_lua_console = self.layout.panel_is_visible(editor::PANEL_CONSOLE);
        self.show_hierarchy_panel = self.layout.panel_is_visible(editor::PANEL_HIERARCHY);
        self.show_inspector_panel = self.layout.panel_is_visible(editor::PANEL_INSPECTOR);
        self.show_assistant_panel = self.layout.panel_is_visible(editor::PANEL_ASSISTANT);
        self.show_timeline_panel = self.layout.panel_is_visible(editor::PANEL_TIMELINE);
        self.show_graph_panel = self.layout.panel_is_visible(editor::PANEL_GRAPH);
        self.show_ui_studio = self.layout.panel_is_visible(editor::PANEL_UI_STUDIO);
        #[cfg(feature = "ai-bridge")]
        {
            // 用户级配置已经给过服务商设置：旧工程布局里的副本不再覆盖它。
            if !self.user_config_loaded {
                self.assistant.apply_layout(self.layout.assistant.as_ref());
            }
        }
        self.apply_central_views_from_layout();
        self.restore_dock_tree();
        let central_tab = self.visible_central_tab();
        self.focus_workspace_tab(central_tab);
        self.scene_view_mode = match self.layout.scene_view_mode.as_str() {
            "3d" => SceneViewMode::View3D,
            "prefab" => SceneViewMode::Prefab,
            _ => SceneViewMode::View2D,
        };
        self.set_scene_tool(match self.layout.scene_tool.as_str() {
            "move" => SceneTool::Move,
            "rotate" => SceneTool::Rotate,
            "scale" => SceneTool::Scale,
            _ => SceneTool::Select,
        });
        self.scene_zoom = self.layout.scene_zoom;
        self.toolbar_visibility = ToolbarVisibility::from_layout(&self.layout.toolbar_visible);
        self.gizmo_space = crate::scene_interaction::GizmoSpace::parse(&self.layout.gizmo_space)
            .unwrap_or_default();
        self.gizmo_pivot = crate::scene_interaction::GizmoPivot::parse(&self.layout.gizmo_pivot)
            .unwrap_or_default();
        self.preview_resolution = self.layout.preview_resolution;
        // 断点从布局回填（只保留工程内相对路径，`clamp` 已清洗过）。
        self.lua_debug.breakpoints = self
            .layout
            .breakpoints
            .iter()
            .map(|point| crate::panels::lua_debugger::LuaBreakpoint {
                path: point.path.clone(),
                line: point.line,
            })
            .collect();
        self.game_view_zoom =
            crate::panels::game_view::GameViewZoom::parse(&self.layout.game_view_zoom)
                .unwrap_or_default();
        // 设备模拟随布局还原。机型生效时设计分辨率**以机型为准**：存盘时
        // `preview_resolution` 本来就是机型分辨率（见 `apply_device_preset`），
        // 但手改布局文件/旧版本可能不一致，加载时强制收敛；未模拟时才做竖屏翻正。
        self.device_sim
            .apply_layout(self.layout.device_sim.as_ref());
        if let Some(preset) = self.device_sim.active() {
            self.preview_resolution = preset.resolution;
        } else {
            self.preview_resolution = self.device_sim.clamp_resolution(self.preview_resolution);
        }
    }

    /// 切换到某台机型预设：设计分辨率 + 显示缩放档 + 安全区（含自动开启竖屏锁定）
    /// 一次性生效。`None` = 退出设备模拟，恢复进入前的自定义分辨率。
    ///
    /// 设计分辨率直接写 `preview_resolution`：HUD 读数（Game 视图左上角）与预览渲染
    /// 都只认这一处，切预设 = 切真机，不需要第二份"设计分辨率"状态。
    pub(crate) fn apply_device_preset(&mut self, preset: Option<usize>) {
        if preset.is_some() && self.device_sim.preset.is_none() {
            // 从"自定义"进入模拟：记住当前分辨率，退出时原样还回去。
            self.device_sim_exit_resolution = Some(self.preview_resolution);
        }
        self.device_sim.preset = preset;
        if let Some(preset) = self.device_sim.active() {
            self.device_sim.lock_portrait = preset.portrait;
            self.preview_resolution = preset.resolution;
        } else {
            // 退出模拟：取消预设带入的方向锁定（竖屏锁定是模拟模式的口径），
            // 并把分辨率还原为进入前那一档（无进入记录时保持现状）。
            self.device_sim.lock_portrait = false;
            if let Some(exit) = self.device_sim_exit_resolution.take() {
                self.preview_resolution = exit;
            }
        }
    }

    /// 竖屏锁定开关（手动在 Game 视图 HUD 里翻）；关闭后分辨率不再被翻回竖屏。
    pub(crate) fn set_lock_portrait(&mut self, locked: bool) {
        self.device_sim.lock_portrait = locked;
        if locked {
            self.preview_resolution = self.device_sim.clamp_resolution(self.preview_resolution);
        }
    }

    /// 手动选设计分辨率（工具栏下拉/比例快捷组/自定义输入）。
    ///
    /// 显式选择 = 退出机型模拟（否则 HUD 会同时声称"iPhone 15"和别的分辨率，
    /// 安全区也还是那台机型的刘海）；随后按竖屏锁定收敛方向——锁定中选横屏会被
    /// 翻回竖屏，与 `apply_device_preset` 退出时取消锁定的口径一致。
    pub(crate) fn set_custom_resolution(&mut self, resolution: (u32, u32)) {
        if self.device_sim.preset.is_some() {
            self.device_sim.preset = None;
            self.device_sim.lock_portrait = false;
            self.device_sim_exit_resolution = None;
        }
        self.preview_resolution = self.device_sim.clamp_resolution(resolution);
    }

    /// 布局里的中央视图可见性可以自相矛盾（两个都存成 `false`）。这里不做修复、也不报
    /// 损坏——按 `workspace_tab` 的口径回落成"只留 Scene"，与其它字段的收敛方式一致。
    fn apply_central_views_from_layout(&mut self) {
        self.show_scene_view = self.layout.panel_is_visible(editor::PANEL_SCENE_VIEW);
        self.show_game_view = self.layout.panel_is_visible(editor::PANEL_GAME_VIEW);
        if !self.show_scene_view && !self.show_game_view {
            self.show_scene_view = true;
        }
    }

    /// 布局里存的 `workspace_tab` 可能指向一个已经关掉的中央视图（手改文件、或旧版本存的）。
    /// 聚焦之前先纠正成"还亮着的那个"：[`Self::focus_workspace_tab`] 会把聚焦的视图打开，
    /// 加载布局不该反过来把用户关掉的视图打开。
    #[must_use]
    fn visible_central_tab(&self) -> WorkspaceTab {
        let wanted = match self.layout.workspace_tab.as_str() {
            "game" => WorkspaceTab::Game,
            _ => WorkspaceTab::Scene,
        };
        let shown = match wanted {
            WorkspaceTab::Scene => self.show_scene_view,
            WorkspaceTab::Game => self.show_game_view,
        };
        if shown {
            return wanted;
        }
        match wanted {
            WorkspaceTab::Scene => WorkspaceTab::Game,
            WorkspaceTab::Game => WorkspaceTab::Scene,
        }
    }

    /// 中央视图开关的唯一写入口（View 菜单）。两个一起关会让工作区没有画面可画，
    /// 所以**最后一个亮着的中央视图不允许关闭**——拒绝时只留状态栏提示，不改状态。
    pub(crate) fn set_central_view_visible(&mut self, tab: WorkspaceTab, visible: bool) {
        let other_visible = match tab {
            WorkspaceTab::Scene => self.show_game_view,
            WorkspaceTab::Game => self.show_scene_view,
        };
        if !visible && !other_visible {
            self.status = "场景与游戏至少要保留一个中央视图".to_owned();
            return;
        }
        match tab {
            WorkspaceTab::Scene => self.show_scene_view = visible,
            WorkspaceTab::Game => self.show_game_view = visible,
        }
        // 关掉的正好是当前聚焦的视图：焦点交给还亮着的那个，否则工具栏高亮会停在一个
        // 已经不再绘制的标签上（`workspace_tab` 由标签绘制时回写，没人再纠正它）。
        if !visible && self.workspace_tab == tab {
            let other = match tab {
                WorkspaceTab::Scene => WorkspaceTab::Game,
                WorkspaceTab::Game => WorkspaceTab::Scene,
            };
            self.focus_workspace_tab(other);
        }
    }

    /// 装上持久化的 dock 树（M27-00 阶段 2）。
    ///
    /// 没存过、或存的不是合法树，都用 [`crate::dock::default_dock_state`]：旧布局只是缺
    /// `dock_tree` 键，不算损坏。后者必须在控制台留一句话——否则用户的体感是"我摆好的
    /// 面板莫名其妙回去了"，而文件里的其它字段全都照常生效。
    fn restore_dock_tree(&mut self) {
        let restored = self
            .layout
            .dock_tree
            .as_deref()
            .and_then(crate::dock::deserialize);
        if restored.is_none() && self.layout.dock_tree.is_some() {
            self.push_console_notice("布局文件里的面板树无法解析，已改用默认面板布局".to_owned());
        }
        self.dock_state = Some(restored.unwrap_or_else(crate::dock::default_dock_state));
        // 刚装的树还没画过（节点矩形是默认值，首帧就会被 `DockArea` 重算），
        // 指纹基线与脏标记一起清空，免得把"加载"当成"用户改了布局"再写一次盘。
        self.dock_signature = None;
        self.dock_dirty_since = None;
    }

    /// dock 树的结构变化检测（阶段 2）：指纹变了就排一次落盘，稳定 300ms 后才真的序列化。
    ///
    /// 为什么要等：egui_dock 每帧都把每个拆分的 `fraction` 重新夹紧到"两侧各留够
    /// `separator.extra`（默认 175px）"的区间（`show_separator` 末尾那行 `clamp`），所以
    /// **拖动窗口边缘本身就会连续改结构指纹**——那是真实的布局变化，指纹里不写掉它就只能
    /// 每帧写一次盘。等到稳定再写，一次拖窗只落一次盘。
    ///
    /// 另外两条刻意的保守：
    /// * 首次观察只登记基线、不算变化 ⇒ 打开项目、加载布局本身不会写 `layout.json`；
    /// * 序列化失败（未渲染过的树带 ±∞ 矩形）不清脏标记 ⇒ 下一帧再试，不会把这轮布局丢掉。
    fn dock_tree_change(&mut self) -> Option<serde_json::Value> {
        let state = self.dock_state.as_ref()?;
        let signature = crate::dock::signature(state);
        if self.dock_signature != Some(signature) {
            let initialized = self.dock_signature.is_some();
            self.dock_signature = Some(signature);
            self.dock_dirty_since = initialized.then(Instant::now);
            return None;
        }
        let dirty_since = self.dock_dirty_since?;
        if Instant::now() - dirty_since < Self::DOCK_LAYOUT_SETTLE {
            return None;
        }
        let value = crate::dock::serialize(state);
        if value.is_some() {
            self.dock_dirty_since = None;
        }
        value
    }

    /// 十个工作台面板的可见性 ↔ `panel_visible` 键（View 菜单是唯一写入口）。
    /// 返回值而不是直接写 `self.layout`：调用点在借用 `self.layout` 的同时还要读 `self`。
    fn panel_visibility(&self) -> [(&'static str, bool); 10] {
        [
            (editor::PANEL_RESOURCE, self.show_resources_panel),
            (editor::PANEL_HIERARCHY, self.show_hierarchy_panel),
            (editor::PANEL_INSPECTOR, self.show_inspector_panel),
            (editor::PANEL_ASSISTANT, self.show_assistant_panel),
            (editor::PANEL_SCENE_VIEW, self.show_scene_view),
            (editor::PANEL_GAME_VIEW, self.show_game_view),
            (editor::PANEL_CONSOLE, self.show_lua_console),
            (editor::PANEL_TIMELINE, self.show_timeline_panel),
            (editor::PANEL_GRAPH, self.show_graph_panel),
            (editor::PANEL_UI_STUDIO, self.show_ui_studio),
        ]
    }

    /// 把当前会话状态写回布局字段（保存前调用）。
    pub(crate) fn capture_layout(&mut self) {
        let visibility = self.panel_visibility();
        for (key, visible) in visibility {
            self.layout.panel_visible.insert(key.to_owned(), visible);
        }
        self.layout.toolbar_visible = self.toolbar_visibility.to_layout();
        self.layout.workspace_tab = match self.workspace_tab {
            WorkspaceTab::Scene => "scene",
            WorkspaceTab::Game => "game",
        }
        .to_owned();
        self.layout.scene_view_mode = match self.scene_view_mode {
            SceneViewMode::View2D => "2d",
            SceneViewMode::View3D => "3d",
            SceneViewMode::Prefab => "prefab",
        }
        .to_owned();
        self.layout.scene_tool = match self.scene_tool() {
            SceneTool::Select => "select",
            SceneTool::Move => "move",
            SceneTool::Rotate => "rotate",
            SceneTool::Scale => "scale",
            // TilePaint 是模式化工具（进入/离开由瓦片地图工具条驱动），不持久化。
            SceneTool::TilePaint => "select",
        }
        .to_owned();
        self.layout.scene_zoom = self.scene_zoom;
        // 断点属于工程：随布局落盘，重开编辑器继续调试（相对路径，见 BreakpointLayout）。
        self.layout.breakpoints = self
            .lua_debug
            .breakpoints
            .iter()
            .map(|point| editor::BreakpointLayout {
                path: point.path.clone(),
                line: point.line,
            })
            .collect();
        self.layout.gizmo_space = self.gizmo_space.as_str().to_owned();
        self.layout.gizmo_pivot = self.gizmo_pivot.as_str().to_owned();
        self.layout.preview_resolution = self.preview_resolution;
        self.layout.game_view_zoom = self.game_view_zoom.as_str().to_owned();
        // 设备模拟随布局保存（preset 下标 / 触摸 / 摇杆 / 竖屏锁定）；与默认态一致时
        // 写 `None`，与自动落盘路径同一口径（空段不占布局文件）。
        {
            let live = rustlua_editor_core::layout::DeviceSimLayout {
                preset: self.device_sim.preset.map(|index| index as u32),
                touch_sim: self.device_sim.touch_sim,
                joystick: self.device_sim.joystick,
                lock_portrait: self.device_sim.lock_portrait,
            };
            self.layout.device_sim =
                (live != rustlua_editor_core::layout::DeviceSimLayout::default()).then_some(live);
        }
        // 助手设置不在这里：它属于用户而不是工程（见 `enable_user_config` 与
        // `maybe_persist_user_config_on_change`）。
        // 显式保存（菜单「保存布局」）：无视节流直接抓当前树，用户按了就要拿到现状。
        if let Some(state) = self.dock_state.as_ref() {
            let signature = crate::dock::signature(state);
            if let Some(tree) = crate::dock::serialize(state) {
                self.layout.dock_tree = Some(Box::new(tree));
                self.dock_signature = Some(signature);
                self.dock_dirty_since = None;
            }
        }
        self.layout.clamp();
    }

    /// 面板可见性/工作台/视图模式/**dock 树结构**变化后自动保存工程布局（无变化时不写盘）。
    ///
    /// 返回一个"还需要等多久"的时长（dock 树节流未到期时）：调用方要据此安排一次
    /// 重绘，否则用户停止拖动后再没有新帧，节流窗口到期了也没人来写盘。
    fn maybe_persist_layout_on_change(&mut self) -> Option<std::time::Duration> {
        if !self.project_loaded {
            return None;
        }
        let mut current = self.layout.clone();
        let saved = current.clone();
        let visibility = self.panel_visibility();
        for (key, visible) in visibility {
            current.panel_visible.insert(key.to_owned(), visible);
        }
        let toolbar_now = self.toolbar_visibility.to_layout();
        // 老布局/首次打开没有工具栏键（空表）：默认值不算用户改动，基线帧不写盘。
        // 一旦用户勾过任何一项，saved 就非空，之后每次改动都能被下面的比较捕获。
        let toolbar_changed = if saved.toolbar_visible.is_empty() {
            toolbar_now != ToolbarVisibility::default().to_layout()
        } else {
            toolbar_now != saved.toolbar_visible
        };
        current.toolbar_visible = toolbar_now;
        let tab = match self.workspace_tab {
            WorkspaceTab::Scene => "scene",
            WorkspaceTab::Game => "game",
        };
        current.workspace_tab = tab.to_owned();
        let view_mode = match self.scene_view_mode {
            SceneViewMode::View2D => "2d",
            SceneViewMode::View3D => "3d",
            SceneViewMode::Prefab => "prefab",
        };
        current.scene_view_mode = view_mode.to_owned();
        current.scene_tool = match self.scene_tool() {
            SceneTool::Select => "select",
            SceneTool::Move => "move",
            SceneTool::Rotate => "rotate",
            SceneTool::Scale => "scale",
            SceneTool::TilePaint => "select",
        }
        .to_owned();
        current.scene_zoom = self.scene_zoom;
        current.gizmo_space = self.gizmo_space.as_str().to_owned();
        current.gizmo_pivot = self.gizmo_pivot.as_str().to_owned();
        current.preview_resolution = self.preview_resolution;
        // 设备模拟随布局自动落盘（机型/触摸/摇杆/竖屏锁定）；与默认态一致时写 `None`
        // （与 `assistant` 的 None 语义一致），避免"打开工程即触发一次写盘"。
        {
            let live = rustlua_editor_core::layout::DeviceSimLayout {
                preset: self.device_sim.preset.map(|index| index as u32),
                touch_sim: self.device_sim.touch_sim,
                joystick: self.device_sim.joystick,
                lock_portrait: self.device_sim.lock_portrait,
            };
            current.device_sim =
                (live != rustlua_editor_core::layout::DeviceSimLayout::default()).then_some(live);
        }
        // dock 树只在结构指纹变化时序列化（每帧算一次哈希，不做 JSON 编码）。
        if let Some(tree) = self.dock_tree_change() {
            current.dock_tree = Some(Box::new(tree));
        }
        current.clamp();
        let changed = visibility
            .iter()
            .any(|(key, visible)| saved.panel_is_visible(key) != *visible)
            || toolbar_changed
            || current.workspace_tab != saved.workspace_tab
            || current.scene_view_mode != saved.scene_view_mode
            || current.scene_tool != saved.scene_tool
            || current.gizmo_space != saved.gizmo_space
            || current.gizmo_pivot != saved.gizmo_pivot
            || (current.scene_zoom - saved.scene_zoom).abs() > f32::EPSILON
            || current.preview_resolution != saved.preview_resolution
            || current.device_sim != saved.device_sim
            || current.dock_tree != saved.dock_tree;
        self.layout = current;
        if !changed {
            return None;
        }
        let root = crate::util::strip_verbatim_prefix(&self.project.root);
        match editor::save_layout(&root, &self.layout) {
            Ok(()) => self.profiler.bump("layout_auto_saved"),
            Err(error) => {
                self.profiler.bump("layout_save_failed");
                // P4：布局保存失败必须**跳出状态栏**——用户此刻正在拖面板，状态栏他看不见，
                // 直到下次启动发现布局没记住。通知中心会一直留到用户点掉。
                self.notifications.push(
                    crate::notifications::NoticeLevel::Error,
                    format!("布局保存失败（本次改动不会记住）：{error}"),
                );
                tracing::warn!(target: "editor", "[layout] auto-save failed: {error}");
            }
        }
        None
    }

    /// 启用用户级设置（`<用户主目录>/.rustlua`）并加载服务商设置与 Key。
    ///
    /// 找不到主目录时如实提示：设置只在本次进程内有效，而不是假装已经保存。
    #[cfg(feature = "ai-bridge")]
    pub(crate) fn enable_user_config(&mut self) {
        let Some(store) = editor::UserConfigStore::default_store() else {
            self.push_console_notice(
                "找不到用户主目录：AI 服务商设置与 Key 只在本次进程内有效".to_owned(),
            );
            return;
        };
        let stored = store.load_assistant();
        if stored.is_some() {
            self.assistant.apply_layout(stored.as_ref());
            self.user_config_loaded = true;
        }
        match store.load_api_key() {
            Ok(Some(key)) => self.assistant.restore_api_key(key),
            Ok(None) => {}
            Err(reason) => self.push_console_notice(reason),
        }
        self.assistant.set_user_config_available(true);
        // 基线由第一帧的 `maybe_persist_user_config_on_change` 建立（见那里），
        // 这样旧工程布局迁移过来的值不会被立刻当成"用户改动"再写一遍。
        self.user_config_saved = None;
        self.user_config = Some(store);
    }

    /// 用户级设置（地址/模型/max_tokens + DPAPI 加密的 Key）变化后落盘。
    ///
    /// 与工程布局不同，这里**不要求** `project_loaded`：不带 `--project` 打开编辑器
    /// 也要能记住服务商。返回值同 [`Self::maybe_persist_layout_on_change`]：
    /// 输入还没稳定时给出到期重绘的等待时长。
    #[cfg(feature = "ai-bridge")]
    fn maybe_persist_user_config_on_change(&mut self) -> Option<std::time::Duration> {
        self.user_config.as_ref()?;
        let current = (
            self.assistant.settings_snapshot(),
            self.assistant.api_key_snapshot(),
        );
        let Some(saved) = self.user_config_saved.as_ref() else {
            // 第一帧只登记基线：启动时加载的值（含旧工程布局迁移）不算用户改动。
            // 进程内之后打开别的工程带来的旧值变化按一次改动落盘（首个工程播种全局设置）。
            self.user_config_saved = Some(current);
            return None;
        };
        if *saved == current {
            self.assistant_config_dirty_since = None;
            return None;
        }
        let since = *self
            .assistant_config_dirty_since
            .get_or_insert_with(Instant::now);
        let elapsed = since.elapsed();
        if elapsed < Self::ASSISTANT_LAYOUT_SETTLE {
            return Some(Self::ASSISTANT_LAYOUT_SETTLE - elapsed);
        }
        self.flush_user_config();
        None
    }

    /// 立即落盘用户级设置（无视输入稳定窗口）：节流到期或关窗时调用。
    #[cfg(feature = "ai-bridge")]
    fn flush_user_config(&mut self) {
        let Some(store) = self.user_config.clone() else {
            return;
        };
        let current = (
            self.assistant.settings_snapshot(),
            self.assistant.api_key_snapshot(),
        );
        if self.user_config_saved.as_ref() == Some(&current) {
            return;
        }
        // Key 为空 = 删除密文文件（用户主动清空）；非密钥设置与 Key 分两个文件写。
        let outcome = store
            .save_assistant(&current.0)
            .and_then(|()| store.save_api_key(&current.1));
        // 本进程已经做出过一次明确选择：此后打开别的工程，旧布局不再覆盖它。
        self.user_config_loaded = true;
        match outcome {
            Ok(()) => self.profiler.bump("user_config_saved"),
            Err(error) => {
                self.profiler.bump("user_config_save_failed");
                // P4：用户设置写盘失败（密钥/服务商地址）比布局更严重——提示必须留在通知中心。
                self.notifications.push(
                    crate::notifications::NoticeLevel::Error,
                    format!("保存用户级编辑器设置失败：{error}"),
                );
                tracing::warn!(target: "editor", "[user-config] save failed: {error}");
                self.push_console_notice(format!(
                    "保存用户级编辑器设置失败（{}）：{error}",
                    store.root().display()
                ));
            }
        }
        // 写失败也登记基线：否则每帧重试会把磁盘打满；下次改动会再试一次。
        self.user_config_saved = Some(current);
        self.assistant_config_dirty_since = None;
    }

    /// 用户级设置的落点：优先用启动时注入的那份（便携版与测试会指到别处），
    /// 否则回到默认用户目录。
    ///
    /// **所有**用户级读写都得走这里：直接调 `UserConfigStore::default_store()` 的地方
    /// 会绕过注入，于是门在测试里写进开发机真实的 `~/.rustlua/editor.json`。
    pub(crate) fn user_config_store(&self) -> Option<editor::UserConfigStore> {
        self.user_config
            .clone()
            .or_else(editor::UserConfigStore::default_store)
    }

    /// 读用户级外观偏好（`~/.rustlua/editor.json`）；读不到就保留默认深色。
    ///
    /// 与布局分开：主题属于这台机器的这个用户，换工程/不带 `--project` 启动都该保留。
    pub(crate) fn load_user_appearance(&mut self) {
        let Some(store) = self.user_config_store() else {
            return;
        };
        if let Some(stored) = store.load_appearance() {
            self.appearance = stored;
        }
    }

    /// 只改内存里的主题偏好（并安排下一帧应用），不碰磁盘——测试与菜单共用。
    pub(crate) fn apply_appearance_theme(&mut self, theme: &str) -> bool {
        if !self.appearance.set_theme(theme) {
            return false;
        }
        self.appearance_applied = None;
        true
    }

    /// 窗口 ▸ 主题：切换用户级主题并立刻落盘。
    pub(crate) fn set_appearance_theme(&mut self, theme: &str) {
        let label = match theme {
            "light" => "浅色",
            "system" => "跟随系统",
            _ => "深色",
        };
        if !self.apply_appearance_theme(theme) {
            self.status = format!("主题已是{label}");
            return;
        }
        match self.user_config_store() {
            Some(store) => match store.save_appearance(&self.appearance) {
                Ok(()) => {
                    self.profiler.bump("appearance_saved");
                    self.status = format!("主题已切换为{label}");
                }
                Err(error) => {
                    self.profiler.bump("appearance_save_failed");
                    self.status = format!("主题已切换为{label}，但保存失败：{error}");
                }
            },
            // 没有主目录时如实说明：本次进程有效，下次启动回到默认。
            None => {
                self.status = format!("主题已切换为{label}（找不到用户主目录，下次启动不保留）");
            }
        }
    }

    /// 把外观偏好设进 egui；只在偏好变化后调用一次，不是每帧重复设置。
    fn apply_appearance(&mut self, context: &egui::Context) {
        let theme = self.appearance.normalized_theme();
        if self.appearance_applied.as_deref() == Some(theme) {
            return;
        }
        context.set_theme(match theme {
            "light" => egui::ThemePreference::Light,
            "system" => egui::ThemePreference::System,
            _ => egui::ThemePreference::Dark,
        });
        self.appearance_applied = Some(theme.to_owned());
    }

    /// 读用户级快捷键改键（`~/.rustlua/editor.json` 的 `shortcuts` 段）；读不到就全用默认键。
    pub(crate) fn load_user_shortcuts(&mut self) {
        let Some(store) = self.user_config_store() else {
            return;
        };
        if let Some(stored) = store.load_shortcuts() {
            self.shortcuts = stored;
        }
    }

    /// 本帧是否按下了某动作的**生效**键位。
    ///
    /// 只看键位，不看焦点/工作台：各调用点保留原本的 `project_loaded` /
    /// `wants_keyboard_input` / 工作台门槛（这些语义不属于键位，不能一起改）。
    pub(crate) fn shortcut_pressed(
        &self,
        context: &egui::Context,
        action: crate::shortcuts::EditorShortcut,
    ) -> bool {
        let spec = crate::shortcuts::binding(&self.shortcuts, action);
        context.input(|input| crate::shortcuts::pressed(input, &spec))
    }

    /// 菜单提示文本：改键后显示生效键位（没有对应动作时 `None`，调用方用静态默认）。
    pub(crate) fn menu_shortcut_label(&self, action: crate::menu::MenuAction) -> Option<String> {
        let shortcut = crate::shortcuts::for_menu_action(action)?;
        Some(crate::shortcuts::binding(&self.shortcuts, shortcut).display())
    }

    /// 快捷键窗口的捕获态：本帧按下的第一个键就是新键位（Esc 取消）。
    ///
    /// 与游戏输入重绑定（`capture_input_binding`）同一纪律——必须在所有编辑器快捷键
    /// 分发**之前**运行，否则捕获会顺手触发被改键的那条命令。
    pub(crate) fn capture_shortcut(&mut self, context: &egui::Context) {
        let Some(action) = self.shortcut_capture else {
            return;
        };
        let Some((key, modifiers)) = context.input(|input| {
            input.events.iter().find_map(|event| match event {
                egui::Event::Key {
                    key,
                    pressed: true,
                    repeat: false,
                    modifiers,
                    ..
                } => Some((*key, *modifiers)),
                _ => None,
            })
        }) else {
            return;
        };
        if key == egui::Key::Escape && !modifiers.any() {
            self.shortcut_capture = None;
            self.status = format!("已取消修改「{}」", action.label());
            return;
        }
        let spec = editor::ShortcutSpec {
            ctrl: modifiers.command,
            shift: modifiers.shift,
            alt: modifiers.alt,
            key: key.name().to_owned(),
        };
        self.shortcut_capture = None;
        self.set_shortcut(action, &spec);
    }

    /// 改一条键位：非法键位、与别的动作冲突都拒绝并说明原因；成功后立刻落盘。
    pub(crate) fn set_shortcut(
        &mut self,
        action: crate::shortcuts::EditorShortcut,
        spec: &editor::ShortcutSpec,
    ) {
        match self.apply_shortcut(action, spec) {
            Ok(true) => {
                self.persist_shortcuts(format!("已把「{}」改为 {}", action.label(), spec.display()))
            }
            Ok(false) => self.status = format!("「{}」已是 {}", action.label(), spec.display()),
            Err(reason) => self.status = format!("未改键：{reason}"),
        }
    }

    /// 校验并写进内存表（不落盘）：`Ok(true)` = 有变化，`Err` = 拒绝原因。
    pub(crate) fn apply_shortcut(
        &mut self,
        action: crate::shortcuts::EditorShortcut,
        spec: &editor::ShortcutSpec,
    ) -> Result<bool, String> {
        if let Some(problem) = crate::shortcuts::binding_problem(spec) {
            return Err(problem.to_owned());
        }
        if let Some(other) = crate::shortcuts::conflicting_action(&self.shortcuts, action, spec) {
            return Err(format!("{} 已被「{}」占用", spec.display(), other.label()));
        }
        self.shortcuts
            .set(action.id(), &spec.display())
            .map_err(|error| error.to_string())
    }

    /// 恢复一条动作的默认键位。
    pub(crate) fn reset_shortcut(&mut self, action: crate::shortcuts::EditorShortcut) {
        if !self.shortcuts.remove(action.id()) {
            self.status = format!("「{}」已是默认键位", action.label());
            return;
        }
        self.persist_shortcuts(format!("「{}」已恢复默认键位", action.label()));
    }

    /// 恢复全部默认键位（用户表清空；文件里未来版本的未知 id 由 `save_section` 保留）。
    pub(crate) fn reset_all_shortcuts(&mut self) {
        if self.shortcuts.is_empty() {
            self.status = "全部快捷键都已是默认键位".to_owned();
            return;
        }
        self.shortcuts.clear();
        self.persist_shortcuts("全部快捷键已恢复默认键位".to_owned());
    }

    /// 落盘改键表（失败只提示，进程内仍然生效）。
    fn persist_shortcuts(&mut self, done: String) {
        match self.user_config_store() {
            Some(store) => match store.save_shortcuts(&self.shortcuts) {
                Ok(()) => {
                    self.profiler.bump("shortcuts_saved");
                    self.status = done;
                }
                Err(error) => {
                    self.profiler.bump("shortcuts_save_failed");
                    self.status = format!("{done}，但保存失败：{error}");
                }
            },
            None => {
                self.status = format!("{done}（找不到用户主目录，下次启动不保留）");
            }
        }
    }

    /// 保存布局（原子写；失败只提示，不中断编辑）。
    pub(crate) fn persist_layout(&mut self) {
        if !self.project_loaded {
            return;
        }
        self.capture_layout();
        let root = crate::util::strip_verbatim_prefix(&self.project.root);
        match editor::save_layout(&root, &self.layout) {
            Ok(()) => {
                self.profiler.bump("layout_saved");
                self.status = "已保存布局".to_owned();
            }
            Err(error) => {
                self.profiler.bump("layout_save_failed");
                self.status = format!("保存布局失败：{error}");
            }
        }
    }

    /// 重置为默认布局并落盘（布局重置）。dock 树一起回到默认形状
    /// （默认布局的 `dock_tree` 是 `None`，[`Self::restore_dock_tree`] 据此重建）。
    pub(crate) fn reset_layout_to_default(&mut self) {
        let root = crate::util::strip_verbatim_prefix(&self.project.root);
        match editor::reset_layout(&root) {
            Ok(layout) => {
                self.layout = layout;
                self.layout_load = editor::LayoutLoad::Loaded(Box::new(self.layout.clone()));
                self.apply_layout();
                self.profiler.bump("layout_reset");
                self.status = "已重置为默认布局".to_owned();
            }
            Err(error) => self.status = format!("重置布局失败：{error}"),
        }
    }

    /// 采样一帧运行时性能（Play 预览）。
    ///
    /// 只在持有 `preview` 时取样：Play 停止后 `sample(None)` 会清空快照与趋势，
    /// 面板因此不会显示上一局的过期数字。进程工作集按 tracker 自己的节流窗口采样，
    /// 不是每个编辑器帧都问一次系统。
    fn sample_runtime_performance(&mut self) {
        let (snapshot, systems) = if let Some(preview) = self.preview.as_ref() {
            let memory_mib = self.runtime_perf.memory_mib_now();
            let systems = preview
                .runtime()
                .last_schedule_report()
                .map(|report| {
                    report
                        .timings
                        .iter()
                        .map(|timing| {
                            (
                                timing.name.clone(),
                                timing.elapsed.as_secs_f64() * 1_000_000.0,
                            )
                        })
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            (Some(preview.perf_snapshot(memory_mib)), systems)
        } else {
            (None, Vec::new())
        };
        if let Some(snapshot) = snapshot {
            // 采集窗口与趋势窗口同帧推进；`capture_frame` 自己按帧号去重。
            self.runtime_perf.capture_frame(&snapshot, &systems);
            self.runtime_perf.sample(Some(snapshot));
        } else {
            if self.runtime_perf.is_capturing() {
                self.capture_status = Some("采集随播放停止而取消（样本来自上一局）".to_owned());
            }
            self.runtime_perf.sample(None);
        }
    }

    /// E06-4：把当前采集窗口导出为 `p3-capture-v1`，并与上一份采集对比。
    ///
    /// 编辑器采集不记录逐帧输入日志（Play 预览的一次性输入边沿由 `game_view` 消费），
    /// 因此它只用于**同机前后对比**；跨进程重放证据由无头 `wp0_capture_replay` 给出。
    fn export_editor_capture(&mut self) {
        let Some(capture) = self.runtime_perf.take_capture() else {
            self.capture_status = Some("没有可导出的采集（先开始采集）".to_owned());
            return;
        };
        let Some(document) = self.current_scene() else {
            self.capture_status = Some("采集导出失败：没有打开场景".to_owned());
            return;
        };
        let scene_hash = engine::host::fingerprint_bytes(document.scene.to_text().as_bytes());
        let scene_path = document
            .path
            .as_ref()
            .map(|path| path.display().to_string());
        let scene_name = document.scene.name.clone();
        let (width, height) = capture.last_snapshot().resolution;
        let scenario = engine::host::CaptureScenario {
            name: format!("editor:{scene_name}"),
            scene_path,
            scene_hash: scene_hash.clone(),
            viewport: [width, height],
            fixed_dt_seconds: 1.0 / 60.0,
            seed: 0,
            warmup_frames: 0,
            frames: capture.len() as u32,
            input_log: Vec::new(),
        };
        let commit = std::env::var("RUSTLUA_GIT_COMMIT").unwrap_or_else(|_| "unknown".to_owned());
        // 编辑器采集只有场景内容指纹：state_hash 与 scene_hash 同源。它能证明"两次采集
        // 是同一场景"，不能替代无头重放的状态指纹。
        let bundle = capture.into_bundle(scenario, commit, scene_hash);
        let dir = self.project.root.join("target").join("reports");
        let path = dir.join("editor-capture.json");
        let written = std::fs::create_dir_all(&dir)
            .and_then(|()| std::fs::write(&path, bundle.to_json_pretty().as_bytes()));
        let mut status = match &written {
            Ok(()) => format!(
                "采集已导出：{}（{} 帧，{} 系统）",
                path.display(),
                bundle.frames.samples,
                bundle.systems.len()
            ),
            Err(error) => format!("采集导出失败：{error}"),
        };
        if written.is_ok() {
            if let Some(previous) = self.last_capture.as_ref() {
                let diff = previous.diff(&bundle, engine::host::DEFAULT_DRIFT_THRESHOLD_PCT);
                let diff_path = dir.join("editor-capture-diff.json");
                let diff_written = serde_json::to_string_pretty(&diff)
                    .map_err(|error| error.to_string())
                    .and_then(|json| {
                        std::fs::write(&diff_path, json.as_bytes())
                            .map_err(|error| error.to_string())
                    });
                status.push_str(&format!(
                    "；对比 {}：p50 {}%，慢 {} / 增 {} / 删 {}",
                    diff.verdict,
                    diff.frames
                        .delta_pct
                        .map_or_else(|| "n/a".to_owned(), |pct| format!("{pct:+.2}")),
                    if diff.slowest.is_empty() {
                        "无".to_owned()
                    } else {
                        diff.slowest.join(",")
                    },
                    diff.added.len(),
                    diff.removed.len()
                ));
                if let Err(error) = diff_written {
                    status.push_str(&format!("；差分写入失败：{error}"));
                } else {
                    status.push_str(&format!("（{}）", diff_path.display()));
                }
            } else {
                status.push_str("；这是第一份采集，下次导出会自动对比");
            }
        }
        self.last_capture = Some(bundle);
        self.capture_status = Some(status);
    }

    /// P1-4：把编辑器持有的**全部可重建 GPU 资源**还给系统。
    ///
    /// 什么时候用：关闭工程、切到大场景前、或长时间空闲。释放的都是派生物
    /// （网格/贴图/字体图集/视图纹理 ID），下次绘制按需重建，**像素不变**，只是首帧变慢。
    ///
    /// 不释放：`Renderer` 的管线缓存与顶点缓冲（重编要几百毫秒、容量复用正是它的价值），
    /// Lua 运行时（那是用户状态，不是缓存）。
    ///
    /// 返回释放掉的估算字节数（供关闭工程那行状态栏读数）。
    pub(crate) fn release_all_resources(&mut self) -> u64 {
        // 先归还 egui 侧的原生纹理 ID：它们是指向 `scene_texture` 绑定组的句柄，
        // 底层资源一旦被回收，旧 ID 就会指向已销毁的纹理。
        self.release_scene_view_textures();
        // 画布纹理缓存当前恒为空（见 `UiStudioPanel::canvas_textures` 的说明），
        // 这里顺手清一次：将来有人把它启用了，释放路径已经是对的。
        self.ui_studio_panel.canvas_textures.clear();
        // 引擎自己的 `Renderer` 是 `scene_renderer`；`render_state.renderer` 是
        // `eframe::egui_wgpu::Renderer`（egui 的绘制器），没有这些缓存可释放。
        match self.scene_renderer.as_mut() {
            Some(renderer) => renderer.release_cached_resources(),
            None => 0,
        }
    }

    /// E06-2：把本帧的调度报告桥接进 trace。
    ///
    /// `FrameScheduleReport` 只有每系统耗时、没有开始时间，因此按报告顺序从
    /// `now - total_elapsed` 铺开（`synthetic=true`）。暂停时报告不变，用签名去重，
    /// 否则同一个报告会在每个编辑器帧被记一遍。
    fn record_schedule_trace(&mut self) {
        if !self.profiler.capture_records_systems() {
            return;
        }
        let Some(report) = self
            .preview
            .as_ref()
            .and_then(|preview| preview.runtime().last_schedule_report())
        else {
            return;
        };
        let signature = (
            report.steps,
            report.total_elapsed.as_nanos(),
            report.timings.len(),
        );
        if self.last_trace_report == Some(signature) {
            return;
        }
        self.last_trace_report = Some(signature);
        let now = Instant::now();
        let start = now.checked_sub(report.total_elapsed).unwrap_or(now);
        let mut offset = Duration::ZERO;
        for timing in &report.timings {
            self.profiler.record_runtime_span(
                &timing.name,
                &timing.stage.to_string(),
                start + offset,
                timing.elapsed,
            );
            offset += timing.elapsed;
        }
    }

    /// 帧末刷新 profiler gauge：历史深度、日志/输出行数、资源条目数与后台队列长度。
    fn update_profiler_gauges(&mut self) {
        if !self.profiler.enabled() {
            return;
        }
        let undo_len = self.history.undo_len() as f64;
        let redo_len = self.history.redo_len() as f64;
        let dropped = self.history.dropped_entries() as f64;
        // `len()` 而不是 `snapshot().len()`：后者每帧把整条日志缓冲（上限 1 万行）clone 一遍，
        // 只为取一个数字——这是帧路径上最贵的一次纯浪费，profiler 默认开启所以每帧都付。
        let log_lines = self.log_sink.len() as f64;
        let notices = self.console_notices.len() as f64;
        let console_rows = self.console_rows_cache.len() as f64;
        let resource_entries = self.resources.entries().len() as f64;
        let pending_imports = self.resources.pending_imports().len() as f64;
        let refresh_in_flight = f64::from(self.resource_refresh_job.is_some());
        let scene_entities = self
            .document
            .current_scene
            .as_ref()
            .map_or(0.0, |document| document.scene.entities.len() as f64);
        let visible_entities = self.hierarchy_visible_cache.len() as f64;
        let profiler = &mut self.profiler;
        profiler.set_gauge("history_undo_len", undo_len);
        profiler.set_gauge("history_redo_len", redo_len);
        profiler.set_gauge("history_dropped_entries", dropped);
        profiler.set_gauge("log_sink_lines", log_lines);
        profiler.set_gauge("console_notice_lines", notices);
        profiler.set_gauge("console_rows_indexed", console_rows);
        profiler.set_gauge("resource_entries", resource_entries);
        profiler.set_gauge("resource_pending_imports", pending_imports);
        profiler.set_gauge("resource_refresh_in_flight", refresh_in_flight);
        profiler.set_gauge("scene_entities", scene_entities);
        profiler.set_gauge("hierarchy_visible_rows", visible_entities);
        profiler.set_gauge(
            "hierarchy_row_content_height",
            f64::from(self.hierarchy_row_probe.max_content_height()),
        );
        profiler.set_gauge(
            "console_row_content_height",
            f64::from(self.console_row_probe.max_content_height()),
        );
        profiler.set_gauge("thumbnail_cache_entries", self.thumbnails.len() as f64);
        // P0-4：把"可能无界"的缓存条目也变成可观测读数。缩略图与 UI Studio 画布纹理是
        // 编辑器里两个按资源/节点数增长的纹理表，长时间会话下若只增不减，这里能看见。
        profiler.set_gauge(
            "ui_studio_canvas_textures",
            self.ui_studio_panel.canvas_textures.len() as f64,
        );
        profiler.set_gauge(
            "prefab_source_cache_entries",
            self.prefab_source_cache.len() as f64,
        );
        // 软阈值：超了就提示一次（不拦操作、不刷屏），把"疑似泄漏"从隐性变显性。
        // 阈值取 2000：正常工程远低于此，触发即为异常增长的信号。
        const CACHE_SOFT_LIMIT: usize = 2000;
        for (label, len) in [
            ("缩略图", self.thumbnails.len()),
            (
                "UI Studio 画布纹理",
                self.ui_studio_panel.canvas_textures.len(),
            ),
            ("预制体源缓存", self.prefab_source_cache.len()),
        ] {
            if len > CACHE_SOFT_LIMIT {
                let key = format!("cache-soft-limit:{label}");
                if !self.cache_limit_notices.contains(&key) {
                    self.cache_limit_notices.insert(key);
                    self.push_console_notice(format!(
                        "[性能] {label}缓存条目 {len} 超过软阈值 {CACHE_SOFT_LIMIT}，疑似只增不减；\
                         性能面板可看 gauge 走势"
                    ));
                }
            }
        }
    }

    fn push_console_notice(&mut self, line: impl Into<String>) {
        // 编辑器侧提示走独立缓冲，避免混进 tracing 日志（“编辑器日志”分类）。
        self.console_notices.push(line.into());
        const MAX_CONSOLE_LINES: usize = 500;
        if self.console_notices.len() > MAX_CONSOLE_LINES {
            let overflow = self.console_notices.len() - MAX_CONSOLE_LINES;
            self.console_notices.drain(0..overflow);
        }
    }

    fn handle_delete_shortcut(&mut self) {
        match self.delete_target.clone() {
            DeleteTarget::Resource(path) => {
                if self.selected_resource.as_ref() == Some(&path) {
                    self.delete_selected_resource();
                }
            }
            DeleteTarget::Hierarchy => self.delete_selected_entity(),
            DeleteTarget::None => {}
        }
    }

    /// E06：关闭编辑器入口（窗口 X / Alt+F4 / 系统退出）。
    ///
    /// - 当前编辑文档 clean → 放行，正常关闭。
    /// - dirty 且没有待确认操作 → `CancelClose` 阻止关闭，挂起 `QuitEditor` 弹确认窗。
    /// - 已有待确认操作（含用户再次按 X）→ 一律先 `CancelClose`，不覆盖现有 pending
    ///   （防重复触发切换请求与重复弹窗）。
    fn guard_close_request(&mut self, context: &egui::Context) {
        let close_requested = context.input(|input| input.viewport().close_requested());
        if !close_requested {
            return;
        }
        if self.quit_approved {
            // 确认窗已裁决放行：这次 CloseRequested 就是我们自己发的 Close 的回声。
            return;
        }
        if self.pending_document_change.is_some() {
            context.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            return;
        }
        let dirty = self
            .document
            .current_scene
            .as_ref()
            .is_some_and(editor::SceneDocument::is_dirty);
        if !dirty {
            // 无未保存更改：允许关闭。
            return;
        }
        context.send_viewport_cmd(egui::ViewportCommand::CancelClose);
        self.pending_document_change = Some(crate::actions::PendingChange::QuitEditor);
        self.pending_save_failed = false;
    }

    /// E06：顶层「未保存的更改」确认窗。三选项：
    /// 「保存并继续」（保存成功才继续，失败保留 pending 并提示）、
    /// 「放弃并继续」、以及「取消」（取消挂起的离开操作，保持文档 / 选择 / 视图 / 历史）。
    /// 关闭编辑器（QuitEditor）在确认后发送真正的 Close。
    pub(crate) fn draw_pending_change_window(&mut self, context: &egui::Context) {
        let Some(change) = self.pending_document_change.clone() else {
            return;
        };
        let scene_name = self
            .document
            .current_scene
            .as_ref()
            .map(|doc| doc.scene.name.clone())
            .unwrap_or_else(|| "当前场景".to_owned());
        let save_failed = self.pending_save_failed;
        let failure_status = if save_failed {
            self.status.clone()
        } else {
            String::new()
        };
        let action = change.action_label();

        let mut decision: Option<crate::actions::PendingDecision> = None;
        egui::Window::new("未保存的更改")
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
            .show(context, |ui| {
                ui.label(format!("场景「{scene_name}」有尚未保存的更改。"));
                ui.label(format!("操作：{action}"));
                if save_failed {
                    ui.colored_label(
                        egui::Color32::from_rgb(230, 90, 90),
                        format!("保存失败：{failure_status}"),
                    );
                    ui.label("未保存的更改已保留，可重试保存或选择放弃。");
                }
                ui.separator();
                ui.horizontal(|ui| {
                    if ui.button("保存并继续").clicked() {
                        decision = Some(crate::actions::PendingDecision::Save);
                    }
                    if ui.button("放弃并继续").clicked() {
                        decision = Some(crate::actions::PendingDecision::Discard);
                    }
                    if ui.button("取消").clicked() {
                        decision = Some(crate::actions::PendingDecision::Cancel);
                    }
                });
            });
        if let Some(decision) = decision {
            self.resolve_pending_change(context, decision);
        }
    }
}

impl eframe::App for EditorApp {
    fn update(&mut self, context: &egui::Context, _frame: &mut eframe::Frame) {
        // M88：`[render] effect_overlay` 挂上的叠加层每帧推进时间与参数（关档时是空操作）。
        let effect_time = context.input(|input| input.time) as f32;
        let params = self.effect_overlay_slots.clone();
        if let Some(renderer) = self.scene_renderer.as_mut() {
            renderer.set_effect_time(effect_time);
            if self.shader_graph.overlay_params().is_none()
                && let Some(slots) = params.as_deref()
            {
                renderer.set_effect_params(slots);
            }
        }
        self.draw_frame(context);
        // C8：调试器每帧轮询命中（窗口关着也要冻结 Play）+ 画面板（打开时）。
        self.poll_lua_debugger();
        self.draw_lua_debugger(context);
        // P4：通知中心画在**所有面板之后**（右下角浮层），点击可跳到相关位置。
        // 借用拆分：跳转要 `&mut self`，所以先由闭包收集目标、出来再执行。
        let mut jump: Option<(String, Option<u32>)> = None;
        crate::notifications::draw_notifications(context, &mut self.notifications, |path, line| {
            jump = Some((path.to_owned(), line))
        });
        if let Some((path, line)) = jump {
            self.jump_to_diagnostic(&editor::DiagnosticLocation {
                path: Some(std::path::PathBuf::from(path)),
                line,
                entity: None,
            });
        }
    }

    /// 关窗时归还 2D/3D Scene 视图注册的原生 egui 纹理 ID。
    ///
    /// `EditorApp` 整体随进程退出、没有 `Drop`，这里是唯一能把 ID 交还给
    /// egui-wgpu 纹理管理器的时机（否则只能等渲染器整体析构）。
    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        // 设置刚改完（稳定窗口未到）就关窗：退出前把最后一笔补上。
        // 布局与用户级设置各自判断有没有变化，没变不会写盘。
        #[cfg(feature = "ai-bridge")]
        self.flush_user_config();
        self.release_scene_view_textures();
    }
}

impl EditorApp {
    /// **一帧的完整绘制 + 输入处理**（docs/55 阶段 2 验收："绘制与交互可独立测试"）。
    ///
    /// 从 `eframe::App::update` 里抽出来的理由：`update` 需要一个真实的
    /// `eframe::Frame`，而它无法在测试里构造，于是"整帧"在自动化里一直是不可达的——
    /// 只能逐个面板调用。抽成 `draw_frame(&egui::Context)` 之后，真实 `egui::Context`
    /// 的合成帧就能把**所有面板**跑一遍（含跨面板的工作流），阶段 0 的 GUI smoke
    /// 与 DPI/resize 门槛都建立在它之上（见 `crate::framegate`）。
    /// 推进 docs/55 阶段 0 的真实窗口运行器（GUI/GPU 证据、长会话 soak）。
    ///
    /// 环境变量在**第一帧**才读：没设置 `RUSTLUA_EDITOR_GUI_EVIDENCE` / `RUSTLUA_EDITOR_SOAK` 时，
    /// 生产路径上只有一次布尔判断，不会因为"带了证据设施"而改变启动行为。
    /// 返回 `true` 表示要求关闭窗口（证据采集完成或 soak 到时）。
    fn tick_evidence_runners(&mut self, context: &egui::Context) -> bool {
        use std::sync::atomic::Ordering;
        if !self.evidence_runners_initialized {
            self.evidence_runners_initialized = true;
            // soak 优先：它也用 `RUSTLUA_EDITOR_GUI_EVIDENCE` 指定产物目录，两个都设时应跑 soak
            // （否则"启动 soak"会静默变成"跑一遍截图"——这正是第一版的行为，已修）。
            match crate::gui_evidence::GuiSoak::from_env() {
                Some(soak) => {
                    tracing::info!(
                        target: "editor",
                        "[soak] 开始长会话采样，产物目录={}",
                        soak.output_dir().display()
                    );
                    self.gui_soak = Some(soak);
                }
                None => {
                    if let Some(evidence) = crate::gui_evidence::GuiEvidence::from_env() {
                        if let Err(error) =
                            crate::gui_evidence::prepare_output_dir(evidence.output_dir())
                        {
                            tracing::error!(
                                target: "editor",
                                "[gui-evidence] 无法准备输出目录 {}: {error}",
                                evidence.output_dir().display()
                            );
                        } else {
                            tracing::info!(
                                target: "editor",
                                "[gui-evidence] 开始采集，产物目录={}",
                                evidence.output_dir().display()
                            );
                        }
                        self.gui_evidence = Some(evidence);
                    }
                }
            }
        }
        let close = if let Some(mut evidence) = self.gui_evidence.take() {
            let close = evidence.tick(self, context);
            self.gui_evidence_failed |= evidence.failed();
            self.gui_evidence = Some(evidence);
            close
        } else if let Some(mut soak) = self.gui_soak.take() {
            let close = soak.tick(self, context);
            self.gui_soak_failed |= soak.failed();
            self.gui_soak = Some(soak);
            close
        } else {
            false
        };
        if close && (self.gui_evidence_failed || self.gui_soak_failed) {
            self.evidence_failed_flag.store(true, Ordering::SeqCst);
        }
        close
    }

    pub(crate) fn draw_frame(&mut self, context: &egui::Context) {
        // 外观偏好（主题）只在本帧偏好变化时设一次；菜单切换后下一帧生效。
        self.apply_appearance(context);
        // M79 P1-2：全局 Undo 的"最近提交在谁那里"每帧刷一次。放在帧首是因为上一帧所有
        // 面板的绘制（含材质/动画/图会话的提交）都已经结束，本帧的 Ctrl+Z 于是能看到
        // 真实的先后；签名没变时这里只做几次整数比较（口径见 `actions/undo_ledger.rs`）。
        self.poll_undo_owners();
        // docs/55 阶段 0：真实窗口证据 / 长会话 soak 的推进点。
        //
        // 放在帧首是刻意的：`set_pixels_per_point` 与 `InnerSize` 都在**下一次 pass** 生效，
        // 先设再画才能让本帧的布局反映新的 DPI/尺寸（配合 warmup 帧收敛）。
        if self.tick_evidence_runners(context) {
            // 证据采集已经写完报告：这一帧照常绘制（保证最后一屏有内容），然后关窗。
            context.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        // Editor Profiler（docs/55 P0）：帧起点 + 本帧各面板/命令耗时。
        let frame_started = Instant::now();
        self.profiler.begin_frame(frame_started);
        // 复位"本帧谁步进过预览"：Game 视图绘制时会调 `update_preview` 置真；到帧末还是假
        // 就说明这帧没画 Game，需要补一步，否则切到 Scene 页签游戏就停了。
        self.preview_stepped_this_frame = false;
        // M75：先处理已到达的 MCP 请求（tool → EditorCommand），再画本帧，
        // 面板看到的就是本帧最新的文档状态。
        #[cfg(feature = "ai-bridge")]
        self.pump_ai(context);
        // E06：用户点窗口 X / Alt+F4 —— 若当前文档 dirty，阻止关闭并弹确认窗
        // （确认「保存并继续 / 放弃并继续」后再真正 Close；「取消」保持原状态）。
        self.guard_close_request(context);
        // 重置缩略图 worker 每帧提交预算。
        self.thumbnail_worker.begin_frame();
        // M27-01：把本帧到达的系统拖放进自己的状态。`raw.dropped_files` 只反映
        // 自上一帧以来到达的事件（后端每帧 `RawInput::take()` 搬走一次），
        // 松手之后的帧里它就是空的——所以到达当帧必须收下。
        self.begin_dnd_frame(context);
        // 启动时把资源扫描延后到首帧：窗口先绘制，扫描不阻塞首帧展示。
        if self.refresh_pending {
            self.refresh_pending = false;
            self.refresh_resources();
        }
        if self.scene_view_repaint_pending {
            context.request_repaint();
            self.scene_view_repaint_pending = false;
        }
        // M19-03：领域数据在首次需要时收集一次（Scene 视图覆盖层默认开启、或打开的
        // 领域数据面板）；之后的刷新走面板「重新校验」按钮（数据文件可能已改）。
        if self.project_loaded
            && self.domain_report.is_none()
            && (self.show_domain_overlay || self.show_domain_data_panel)
        {
            self.refresh_domain_report();
        }
        // E26: advance the isolated animation preview even while the Inspector
        // is visible; playback time never writes back to the scene document.
        let delta_seconds = context.input(|input| input.stable_dt).max(0.0);
        self.advance_ui_animation_preview(delta_seconds);
        // Play：把预览活世界回灌进运行态镜像文档，层级/属性/Scene 视图因此跟着游戏走
        // （脚本 `entity.spawn` 的行会出现、`entity.destroy` 的行会消失、位置是活值）。
        self.sync_runtime_document_from_preview();
        // 回灌得到的活姿态要在本帧落到 Scene 视图的编辑运行时上（修订号没变时它不会重建）。
        self.push_play_transforms_to_scene_runtime();
        if self.project_loaded
            && let Some(doc) = self.document.current_scene.as_ref()
        {
            let _ = self.autosave.tick(&self.recovery, doc, SystemTime::now());
        }
        // 调试钩子：`RUSTLUA_EDITOR_AUTOPLAY=1` 打开指定场景、切 3D 视口并自动 Play。
        // 可通过 `RUSTLUA_EDITOR_AUTOPLAY_SCENE=scenes/foo.scene` 覆盖默认场景。
        if std::env::var("RUSTLUA_EDITOR_AUTOPLAY").is_ok() && !self.is_playing() {
            self.scene_view_mode = SceneViewMode::View3D;
            if self.document.current_scene.is_none() {
                let _ = self.open_scene_document(self.autoplay_scene_path());
            }
            if self.document.current_scene.is_some() {
                self.play();
            }
        }
        self.maybe_run_auto_benchmarks(context);
        // M20-08：输入重绑定捕获。必须在所有编辑器快捷键之前运行——它消费本帧的
        // 键盘事件（见 `EditorApp::capture_input_binding`），使捕获不会顺手触发
        // Ctrl+Z / Ctrl+S / Delete / Q/W/E/R 等命令。
        self.capture_input_binding(context);
        // 快捷键改键捕获：同样必须早于下面的分发（否则捕获会顺手触发被改键的命令）。
        self.capture_shortcut(context);
        // ③：搜索窗里"要先换文档"而挂起的定位，在脏闸门裁决后的下一帧补做。
        // 放在帧入口而不是面板里：窗口被关掉时这条待办也必须落地，否则它会永远悬着。
        self.tick_pending_search_jump();
        // 快捷键统一走 typed 命令入口（docs/55 §4.1 规则 1：视图只发 action，
        // 提交边界由 dispatch 统一编排）。Ctrl+Z 仍先做事务网关。
        // 键位本身来自 `crate::shortcuts`（用户可改，见 帮助 ▸ 快捷键…）。
        if self.project_loaded
            && self.shortcut_pressed(context, crate::shortcuts::EditorShortcut::Undo)
        {
            self.dispatch(editor::EditorCommand::Undo);
        }
        if self.project_loaded
            && self.shortcut_pressed(context, crate::shortcuts::EditorShortcut::Redo)
        {
            self.dispatch(editor::EditorCommand::Redo);
        }
        if self.project_loaded
            && self.shortcut_pressed(context, crate::shortcuts::EditorShortcut::Save)
        {
            self.dispatch(editor::EditorCommand::Save);
        }
        // Ctrl+Shift+L：保存布局（docs/55 P1：可保存布局；重置在菜单里）。
        if self.project_loaded
            && self.shortcut_pressed(context, crate::shortcuts::EditorShortcut::SaveLayout)
        {
            self.persist_layout();
        }
        // P2：命令面板。默认 Ctrl+Shift+P（与 VS Code 同键位）；打开后输入框自己抢焦点，
        // 因此不需要 project_loaded 前置（未开工程时条目按各自的 Gate 灰置并说明原因）。
        if self.shortcut_pressed(context, crate::shortcuts::EditorShortcut::Palette) {
            self.toggle_command_palette();
        }
        // ③：全工程搜索。默认 Ctrl+Shift+F（与 VS Code 的"跨文件查找"同键位）。
        // 与命令面板一样不要求文本焦点：从 Inspector 的过滤框里按也要能开。
        if self.shortcut_pressed(context, crate::shortcuts::EditorShortcut::Search) {
            self.open_project_search();
        }
        // H04：Ctrl+D 原地复制 / Ctrl+C 复制 / Ctrl+V 粘贴为子节点（Unity 语义）。
        // 与 Ctrl+S 同级：仅场景工作台、无文本焦点、无活动事务时生效；Play 锁
        // 由各命令入口自查。
        if self.project_loaded
            && self.workspace_tab == WorkspaceTab::Scene
            && !context.wants_keyboard_input()
            && !self.is_edit_transaction_active()
        {
            if self.shortcut_pressed(context, crate::shortcuts::EditorShortcut::Duplicate) {
                self.dispatch(editor::EditorCommand::DuplicateSelection);
            } else if self.shortcut_pressed(context, crate::shortcuts::EditorShortcut::Copy) {
                self.copy_selected_entity();
            } else if self.shortcut_pressed(context, crate::shortcuts::EditorShortcut::Paste) {
                let parent = self.selection.primary();
                self.paste_entity(parent);
            }
        }
        if self.project_loaded
            && self.workspace_tab == WorkspaceTab::Scene
            && !context.wants_keyboard_input()
            && self.shortcut_pressed(context, crate::shortcuts::EditorShortcut::SelectAll)
        {
            self.select_all_entities();
        }
        if self.project_loaded
            && !context.wants_keyboard_input()
            && self.shortcut_pressed(context, crate::shortcuts::EditorShortcut::Delete)
        {
            self.handle_delete_shortcut();
        }
        if self.workspace_tab == WorkspaceTab::Scene && !context.wants_keyboard_input() {
            let requested = if self
                .shortcut_pressed(context, crate::shortcuts::EditorShortcut::ToolSelect)
            {
                Some(SceneTool::Select)
            } else if self.shortcut_pressed(context, crate::shortcuts::EditorShortcut::ToolMove) {
                Some(SceneTool::Move)
            } else if self.shortcut_pressed(context, crate::shortcuts::EditorShortcut::ToolRotate) {
                Some(SceneTool::Rotate)
            } else if self.shortcut_pressed(context, crate::shortcuts::EditorShortcut::ToolScale) {
                Some(SceneTool::Scale)
            } else {
                None
            };
            // 走状态机：切换工具会自动取消进行中的拖拽/框选（E11 既有语义）。
            if let Some(tool) = requested {
                self.set_scene_tool(tool);
            }
        }
        // docs/73：插件命令声明的 `shortcut` 真绑定。文本焦点门槛与"内置键位优先"
        // 都在方法里判，这里与上面的内置快捷键同级、同样排在改键捕获之后。
        self.run_pressed_plugin_shortcut(context);
        // E08：Escape 取消活动事务（拖动/Inspector 编辑的取消语义，见
        // cancel_edit_on_escape）。置于 Delete 之后，非键入状态生效。确实执行了
        // 取消时，顺带清掉 Scene View 拖拽残留（drag/gizmo_drag/preview），防止
        // 回滚后的 stale preview 在下一帧被重新写回文档。
        if self.cancel_edit_on_escape(context) {
            self.clear_active_scene_drag();
        }
        self.sync_hierarchy_metadata();
        self.poll_progress();
        // 后台任务进行中时持续请求重绘，否则 egui 空闲不重绘，进度条卡住。
        if self.progress.running {
            context.request_repaint();
        }
        self.poll_resource_refresh();
        // 外部文件变化（保存/生成器/其它工具）：轮询监听 → 触发后台资源刷新。
        self.poll_file_watcher();
        // P3-R05-4：shader 覆盖目录的去抖到期检查（命中由上面的观察器排入）。
        self.tick_shader_reload(context);
        // 待导入资源非空且无进行中任务时，启动后台资源导入（不阻塞 UI）。
        self.start_resource_import();
        // 行1 标题栏 + 行2 菜单栏（含崩溃恢复「⚠ 恢复」下拉）。
        self.draw_header_panel(context);
        // Unity 风格上下文状态栏：固定显示当前场景、选区、视图与工具，避免用户
        // 在层级/Scene/Inspector 之间切换后失去操作上下文。
        self.draw_status_bar(context);

        // M27-00 阶段 1：整块工作区（资源/层级/Scene+Game/属性/控制台）交给 dock 树，
        // 取代原先硬编码的 TopBottomPanel + 三个 SidePanel + CentralPanel。
        // 面板计时桶（`record_panel`）搬进 `dock::DockTabViewer::ui`，键名不变。
        crate::dock::show_workspace(context, self);
        // E04-2：插件面板（独立窗口，只发动作；禁用插件的面板不画）。
        self.draw_plugin_panels(context);
        // E04-4：插件诊断窗口。
        self.draw_plugin_diagnostics(context);

        self.progress.window(context);
        self.draw_publish_panel(context);
        self.draw_atlas_panel(context);
        self.draw_bundle_panel(context);
        // P1：贴图预览窗（资源面板双击贴图打开，独立窗口、只读）。
        self.draw_texture_preview(context);
        self.draw_procedural_panel(context);
        // 只读 Lua 源码查看器（控制台报错行 / 资源面板双击 `.lua` 打开）。
        self.draw_lua_source_view(context);
        // P1：断链检查窗（资源 ▸ 断链检查…；扫描与改指都由 shell 执行）。
        self.draw_broken_refs_panel(context);
        // 预制体结构差异窗（资源 ▸ 查看结构差异…；只读比较，条目只改选区）。
        self.draw_prefab_structure_panel(context);
        // ③：全工程搜索窗（编辑 ▸ 全工程搜索… / Ctrl+Shift+F；索引与定位都在 shell）。
        self.draw_project_search_panel(context);
        self.draw_project_settings_panel(context);
        self.draw_render_settings_panel(context);
        // M19-03：领域数据面板（Lua 校验 / PersistId 注册表）与运行时调试面板
        // （只读探针）都是可开关的独立窗口。
        self.draw_domain_data_panel(context);
        self.draw_runtime_debug_panel(context);
        // 性能面板（独立弹窗）：升级后的 Scene 视图不再往画布上叠性能文字。
        self.draw_performance_panel(context);
        self.draw_about_window(context);
        // P2：命令面板。画在普通面板之后、确认窗之前——它只发菜单动作，
        // 有弹窗挡着时不会抢输入。
        self.draw_command_palette(context);
        // 帮助 ▸ 快捷键…：查看/改键。与命令面板同级——只改用户配置，不碰文档。
        self.draw_shortcut_settings(context);
        // 运行期错误现场（列表/详情/一键复现）。致命弹窗是模态，画在常规窗口之后、
        // 未保存确认窗之前——作者仍需先处理致命错误，但离开文档的确认仍有更高优先。
        self.draw_crash_panel(context);
        // E06：最后绘制「未保存的更改」确认窗，置于其余窗口之上；仅在 dirty 且
        // 有挂起的离开操作时显示，此时其它面板保持原样、文档不被改动。
        self.draw_pending_change_window(context);
        // M75：写动作确认窗。放在未保存确认之后画，两个弹窗同在顶层时不会互相遮挡输入。
        #[cfg(feature = "ai-bridge")]
        self.draw_ai_gate_window(context);
        // E08：帧末统一提交边界 —— 本帧任意 release/Enter 时收敛 Inspector 挂起
        // 缓冲为一条历史（Inspector 面板与 Scene View 各自的释放提交已先执行，
        // 这里只兜底「释放发生在面板外 / 文本 Enter」等漏网情形；无挂起即 no-op）。
        self.flush_frame_edit_boundary(context);
        // M27-01：没被任何放置区认领的系统拖放在这里收尾（状态栏说明为什么没动作）。
        if let Some(note) = self.sweep_dnd_frame() {
            self.status = note;
        }
        // Play 且本帧没人步进过预览（Game 页签没显示）：补一次空输入步进，游戏不因切页停摆。
        self.keep_preview_running_without_game_view(context);
        // 运行期错误现场：本帧所有步进都结束之后统一收敛（落盘＋致命弹窗＋复现命中）。
        // 放在这里而不是 Game 视图里，切到 Scene 页签时补步进抓到的错误也不会漏。
        self.poll_crash_events(context);
        // Scene View 渲染器创建失败退避期间：约一次到点重绘，空闲时也能自愈。
        self.schedule_scene_renderer_retry(context);
        // 运行时性能：在预览本帧的步进/渲染都完成后取快照；Play 停止时由 tracker 清空。
        self.sample_runtime_performance();
        // E06-2：trace 捕获中时把本帧调度报告桥接进去（签名去重）。
        self.record_schedule_trace();
        // 面板可见性/工作台/视图变化后自动落盘布局（一次小文件原子写，仅在真正变化时发生）。
        if let Some(after) = self.maybe_persist_layout_on_change() {
            context.request_repaint_after(after);
        }
        // 用户级设置（服务商 + Key）不受 `project_loaded` 限制；输入稳定期内安排到期重绘。
        #[cfg(feature = "ai-bridge")]
        if let Some(after) = self.maybe_persist_user_config_on_change() {
            context.request_repaint_after(after);
        }
        // 帧末汇总：帧耗时 + 会话级 gauge（历史深度/日志行数/资源条目/队列）。
        self.profiler.end_frame(Instant::now());
        self.update_profiler_gauges();
    }
}

#[cfg(test)]
mod layout_tests;

#[cfg(test)]
mod migration_tests;
