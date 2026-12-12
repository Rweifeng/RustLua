//! 菜单栏：**按 Unity 编辑器的顶级菜单结构组织**（文件 / 编辑 / 资源 / 游戏对象 / 组件 / 窗口 / 帮助）。
//!
//! 设计要点：
//!
//! 1. **结构是数据**（[`MENU_BAR`]）：顶级菜单、子菜单、条目、快捷键、可用条件都在一张
//!    声明表里，渲染只负责走这棵树。因此"菜单结构与 Unity 对齐"可以被**单测断言**，
//!    而不是靠肉眼看截图（`menu_bar_follows_unity_structure` 等）。
//! 2. **条目只发动作**（[`EditorApp::run_menu_action`]）：菜单不直接改文档，能走 typed
//!    command 的一律走 `dispatch`（撤销/重做/复制/删除/保存），其余走既有入口方法。
//! 3. **诚实列举**：Unity 有而 RustLua 暂时没有的能力（打开场景的文件选择器、
//!    Build Settings 窗口、Preferences）**不假装存在**——要么指向现有等价入口，
//!    要么标成 `MenuGate` 不可用并在悬停说明原因。
//!
//! 与 Unity 的对应关系（顶级菜单顺序一致）：
//!
//! | Unity | RustLua | 说明 |
//! |---|---|---|
//! | File | 文件 | 新建/打开项目、保存场景、项目设置、发布、退出；"New Scene" 带场景名输入行 |
//! | Edit | 编辑 | 撤销/重做、复制粘贴组件、复制/删除实体、全选/取消选择、重命名 |
//! | Assets | 资源 | 刷新资源、创建预制体、收集字体字符、在资源管理器中打开项目根 |
//! | GameObject | 游戏对象 | 空对象 / 2D 对象 / 3D 对象 / UI 子菜单 + 重命名/复制/删除 |
//! | Component | 组件 | 直接由 `COMPONENT_REGISTRY` 的类别分组生成（新增组件不用改菜单） |
//! | Window | 窗口 | 面板开关、场景视图开关、工作台与视图模式、布局保存/重置 |
//! | Help | 帮助 | 使用手册、版本说明 |
//!
//! RustLua 特有：崩溃恢复（`⚠ 恢复`）作为独立菜单，仅在检测到快照时出现。

use crate::EditorApp;
use crate::WorkspaceTab;
use editor::SelectionSource;
use eframe::egui;

/// 条目的可用条件（渲染成"灰置 + 悬停原因"）。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum MenuGate {
    /// 始终可用。
    Always,
    /// 需要已打开项目（`project_loaded`）。
    ProjectLoaded,
    /// 需要当前选中至少一个实体。
    HasSelection,
    /// 需要当前打开的是 Prefab 变体文档（有 `prefab.variant_base` 谱系）。
    VariantDocument,
    /// 需要当前主选是嵌套预制体实例根（可「从内层同步」）。
    NestedInstance,
    /// 需要当前打开的是有谱系的预制体文档（变体，或直接挂着嵌套实例）。
    PrefabDocument,
}

impl MenuGate {
    const fn reason(self) -> &'static str {
        match self {
            Self::Always => "",
            Self::ProjectLoaded => "需要先打开一个项目",
            Self::HasSelection => "需要先在层级 / 场景视图中选中实体",
            Self::VariantDocument => "需要先打开一个预制体变体文档",
            Self::NestedInstance => "需要先选中一个嵌套预制体实例根",
            Self::PrefabDocument => "需要先打开一个预制体文档（变体或含嵌套实例）",
        }
    }
}

/// 菜单/命令面板共用的"为什么不可用"（面板把同一条原因显示成悬停提示）。
pub(crate) fn gate_reason(gate: MenuGate) -> &'static str {
    gate.reason()
}

/// 一个菜单条目：标签 + 动作 + 快捷键提示 + 可用条件。
///
/// `shortcut` 只用于**显示**（真实快捷键在 main.rs 的输入处理里）；两者的对应关系由
/// `menu_shortcuts_match_the_documented_ones` 盯住，避免菜单写着 Ctrl+S 而实际不生效。
#[derive(Clone, Copy, Debug)]
pub(crate) struct MenuItem {
    pub(crate) label: &'static str,
    pub(crate) action: MenuAction,
    pub(crate) shortcut: Option<&'static str>,
    pub(crate) gate: MenuGate,
}

impl MenuItem {
    const fn new(label: &'static str, action: MenuAction) -> Self {
        Self {
            label,
            action,
            shortcut: None,
            gate: MenuGate::Always,
        }
    }

    const fn shortcut(mut self, shortcut: &'static str) -> Self {
        self.shortcut = Some(shortcut);
        self
    }

    const fn gate(mut self, gate: MenuGate) -> Self {
        self.gate = gate;
        self
    }
}

/// 菜单树的一行：条目 / 分隔线 / 子菜单 / 需要运行时数据的分组。
#[derive(Clone, Copy, Debug)]
pub(crate) enum MenuRow {
    Item(MenuItem),
    Separator,
    SubMenu {
        label: &'static str,
        rows: &'static [MenuRow],
    },
    /// 文件 ▸ 最近项目（运行时列表，最多 5 条）。
    RecentProjects,
    /// 组件：由 `COMPONENT_REGISTRY` 的类别分组生成。
    ComponentRegistry,
    /// 窗口 ▸ 工作台：场景 / 游戏（互斥选择）。
    WorkspaceTabs,
    /// 窗口 ▸ 面板：六个工作台面板逐项开关（复选框，状态来自 `show_*`）。
    PanelToggles,
    /// 编辑 ▸ 工具栏：可勾选的工具栏项（复选框，状态来自 `toolbar_visibility`）。
    ToolbarToggles,
    /// 窗口 ▸ 视图模式：2D / 3D / Prefab（互斥选择）。
    ViewModes,
    /// 窗口 ▸ 布局与面板宽度提示（只读信息行）。
    LayoutInfo,
}

/// 命令面板条目的动作：内置菜单动作，或插件声明的命令 / 面板。
///
/// 插件条目走的是**同一条**执行通道（[`EditorApp::run_plugin_command`] /
/// [`EditorApp::toggle_plugin_panel`]），命令面板不新增第二条命令通道。
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum PaletteAction {
    /// 内置菜单动作。
    Menu(MenuAction),
    /// 插件命令（命令 id 跨插件唯一，宿主注册表拒绝撞名）。
    PluginCommand(String),
    /// 插件面板：菜单条目没挂命令时，直接开关它自己的面板。
    PluginPanel(String),
}

/// 命令面板条目：菜单树的叶子摊平而来（动态分组行不参与——它们的条目由运行时数据决定，
/// 例如"组件"下的条目就是 `COMPONENT_REGISTRY`，面板里另有入口），
/// 再加上**已加载**插件声明的条目（见 [`EditorApp::palette_candidates`]）。
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PaletteItem {
    /// 面包屑，如 `编辑 / 撤消`（搜索与展示都用它）。
    pub(crate) path: String,
    pub(crate) shortcut: Option<String>,
    pub(crate) action: PaletteAction,
    pub(crate) gate: MenuGate,
}

/// 把菜单树摊平成命令面板候选集。
pub(crate) fn palette_items() -> Vec<PaletteItem> {
    fn walk(rows: &'static [MenuRow], trail: &str, out: &mut Vec<PaletteItem>) {
        for row in rows {
            match row {
                MenuRow::Item(item) => out.push(PaletteItem {
                    path: format!("{trail}{}", item.label),
                    shortcut: item.shortcut.map(str::to_owned),
                    action: PaletteAction::Menu(item.action),
                    gate: item.gate,
                }),
                MenuRow::SubMenu { label, rows } => {
                    walk(rows, &format!("{trail}{label} / "), out);
                }
                MenuRow::Separator
                | MenuRow::RecentProjects
                | MenuRow::ComponentRegistry
                | MenuRow::WorkspaceTabs
                | MenuRow::PanelToggles
                | MenuRow::ToolbarToggles
                | MenuRow::ViewModes
                | MenuRow::LayoutInfo => {}
            }
        }
    }
    let mut items = Vec::new();
    for (title, rows) in MENU_BAR {
        walk(rows, &format!("{title} / "), &mut items);
    }
    items
}

/// 命令面板的过滤：多词 AND，大小写不敏感，匹配面包屑（含顶级菜单名）。
pub(crate) fn filter_palette_items<'a>(
    items: &'a [PaletteItem],
    query: &str,
) -> Vec<&'a PaletteItem> {
    let terms: Vec<String> = query
        .split_whitespace()
        .map(|term| term.to_lowercase())
        .collect();
    if terms.is_empty() {
        return items.iter().collect();
    }
    items
        .iter()
        .filter(|item| {
            let haystack = item.path.to_lowercase();
            terms.iter().all(|term| haystack.contains(term))
        })
        .collect()
}

/// 命令面板里"运行时数据"的那批条目：面板开关（`窗口 ▸ 面板` 的十项）。
///
/// 这批条目的标签在菜单里是**勾选框**而不是叶子，因此静态摊平时被跳过；这里把同一批
/// `MenuAction` 直接放进面板——动作通道不变，面板只是多了一条到达同一动作的路。
pub(crate) fn dynamic_palette_items() -> Vec<PaletteItem> {
    let mut items: Vec<PaletteItem> = [
        ("资源浏览器", MenuAction::ToggleResources),
        ("层级", MenuAction::ToggleHierarchy),
        ("场景", MenuAction::ToggleSceneView),
        ("游戏", MenuAction::ToggleGameView),
        ("属性", MenuAction::ToggleInspector),
        ("AI 助手", MenuAction::ToggleAssistant),
        ("控制台", MenuAction::ToggleConsole),
        ("时间线", MenuAction::ToggleTimeline),
        ("可视化脚本", MenuAction::ToggleGraph),
        ("UI 工作室", MenuAction::ToggleUiStudio),
    ]
    .into_iter()
    .map(|(label, action)| dynamic_item(&format!("窗口 / 面板 / {label}"), action))
    .collect();
    // 工作台页签与视图模式：菜单里同样是运行时数据（当前值决定勾选态），静态摊平时被跳过。
    items.push(dynamic_item(
        "窗口 / 工作台 / 场景",
        MenuAction::FocusSceneTab,
    ));
    items.push(dynamic_item(
        "窗口 / 工作台 / 游戏",
        MenuAction::FocusGameTab,
    ));
    items.push(dynamic_item(
        "窗口 / 视图模式 / 2D",
        MenuAction::SetViewMode2D,
    ));
    items.push(dynamic_item(
        "窗口 / 视图模式 / 3D",
        MenuAction::SetViewMode3D,
    ));
    items.push(dynamic_item(
        "窗口 / 视图模式 / 预制体",
        MenuAction::SetViewModePrefab,
    ));
    items
}

/// 动态条目：面包屑 + 动作，没有快捷键、恒可用。
fn dynamic_item(path: &str, action: MenuAction) -> PaletteItem {
    PaletteItem {
        path: path.to_owned(),
        shortcut: None,
        action: PaletteAction::Menu(action),
        gate: MenuGate::Always,
    }
}

/// 菜单条目的动作。渲染层不写文档，只把它交给 [`EditorApp::run_menu_action`]。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum MenuAction {
    // 文件
    NewScene,
    NewProject,
    OpenProject,
    /// 文件 ▸ 关闭项目：回到"没有打开工程"的启动态（走 E06 未保存确认网关）。
    CloseProject,
    SaveScene,
    ProjectSettings,
    /// 文件 ▸ 渲染设置…：项目级生产画质项（`project.toml` 的 `[render]` 段）。
    RenderSettings,
    PublishProject,
    /// M79-03：把内置的 LuaLS 类型定义装进工程（`.cache/rustlua_api.d.lua` + `.luarc.json`）。
    ExportLuaTypeHints,
    Quit,
    // 编辑
    Undo,
    Redo,
    DuplicateSelection,
    DeleteSelection,
    CopyComponents,
    PasteComponents,
    SelectAll,
    DeselectAll,
    RenameEntity,
    /// 编辑 ▸ 全工程搜索…：一次索引覆盖文档字段 / 元数据 / 资源路径 / Lua 文本（`Ctrl+Shift+F`）。
    OpenProjectSearch,
    // 编辑 ▸ 运行控制（与工具栏同一批 typed 命令；Unity 把它们放在 Edit 菜单）
    PlayStart,
    PlayStop,
    PlayTogglePause,
    PlayStep,
    // 资源
    RefreshResources,
    CreatePrefab,
    /// 资源 ▸ 从基础同步变体：把当前变体文档重烘到基础的新快照上（保留字段覆盖）。
    SyncPrefabVariant,
    /// 资源 ▸ 从内层预制体同步：把嵌套实例重烘到内层的新快照上（保留字段覆盖）。
    SyncNestedPrefab,
    /// 资源 ▸ 查看结构差异…：只读列出变体/嵌套的结构差异，不合并、不写盘。
    OpenPrefabStructureDiff,
    CollectFontChars,
    /// 资源 ▸ 图集 ▸ 配置与预览：`atlas.json` 编辑 + 打页预览（不写产物）。
    OpenAtlasPanel,
    /// 资源 ▸ 分包 ▸ 配置与预览：`bundles.json` 编辑 + 落盘字节预估（不产容器）。
    OpenBundlePanel,
    /// 资源 ▸ 断链检查…：审计全工程引用字段里指向不存在资源的那些（扫描才读盘）。
    OpenBrokenRefsPanel,
    RevealProjectRoot,
    // 游戏对象
    CreateEmptyEntity,
    CreateSprite,
    CreateTilemap,
    Create3dEntity,
    CreateUiText,
    CreateUiImage,
    // 窗口
    ToggleResources,
    ToggleHierarchy,
    ToggleInspector,
    /// M75-03：内置 AI 助手标签（与属性同叶）。
    ToggleAssistant,
    ToggleSceneView,
    ToggleGameView,
    ToggleConsole,
    /// P3-E01-3：`.anim` 时间线面板（与控制台同叶）。
    ToggleTimeline,
    /// P3-E03-2：可视化脚本画布（默认隐藏，双击 `.vgraph` 打开）。
    ToggleGraph,
    /// M76-04：UI Studio（默认隐藏）。
    ToggleUiStudio,
    ToggleDomainData,
    TogglePublishPanel,
    TogglePerformancePanel,
    /// P3-E04-4：插件诊断窗口（列表/错误/启停/重载）。
    TogglePluginDiagnostics,
    /// 运行期错误现场（栈 + 局部变量 + 实体摘要，可一键复现）。
    ToggleCrashReport,
    /// C8：Lua 调试面板（断点/继续/单帧步进）。
    ToggleLuaDebugger,
    /// P5：工作台页签（命令面板里的动态行）。
    FocusSceneTab,
    FocusGameTab,
    /// P5：场景视图模式（命令面板里的动态行）。
    SetViewMode2D,
    SetViewMode3D,
    SetViewModePrefab,
    TogglePixelGrid,
    ToggleSceneGuides,
    ToggleSafeArea,
    /// 窗口 ▸ 使用场景相机（3D）：3D 视图改用场景里的相机而不是编辑器轨道相机。
    ToggleSceneCamera,
    /// 窗口 ▸ 显示相机视锥（3D）：在 3D 视图里画场景相机的视锥线框。
    ToggleCameraFrustum,
    /// 窗口 ▸ 显示剔除读数（3D）：左上角显示渲染器的候选/视锥剔除/draw 计数。
    ToggleCullMetrics,
    ToggleCollisionOverlay,
    ToggleSnap,
    /// 窗口 ▸ 设备模拟：循环切到下一台机型（末台后回到"自定义"）。
    CycleDevicePreset,
    ToggleTouchSim,
    ToggleJoystick,
    ToggleLockPortrait,
    /// 窗口 ▸ 主题：深色 / 浅色 / 跟随系统（用户级偏好，存 `~/.rustlua/editor.json`）。
    SetThemeDark,
    SetThemeLight,
    SetThemeSystem,
    SaveLayout,
    ResetLayout,
    // 帮助
    OpenManual,
    /// 帮助 ▸ 快捷键…：编辑器快捷键的查看与改键（用户级，存 `editor.json`）。
    Shortcuts,
    About,
}

const FILE_MENU: &[MenuRow] = &[
    // Unity 的 File ▸ New Scene 是**直接创建**（Untitled），菜单里没有名字输入框；
    // 场景名由 `create_scene` 自动取（`main`，冲突时 `main2`…）。
    MenuRow::Item(MenuItem::new("新建场景", MenuAction::NewScene).gate(MenuGate::ProjectLoaded)),
    MenuRow::Separator,
    MenuRow::Item(MenuItem::new("新建项目…", MenuAction::NewProject)),
    MenuRow::Item(MenuItem::new("打开项目…", MenuAction::OpenProject)),
    MenuRow::RecentProjects,
    MenuRow::Separator,
    MenuRow::Item(
        MenuItem::new("关闭项目", MenuAction::CloseProject).gate(MenuGate::ProjectLoaded),
    ),
    MenuRow::Separator,
    MenuRow::Item(
        MenuItem::new("保存场景", MenuAction::SaveScene)
            .shortcut("Ctrl+S")
            .gate(MenuGate::ProjectLoaded),
    ),
    MenuRow::Separator,
    MenuRow::Item(
        MenuItem::new("项目设置…", MenuAction::ProjectSettings).gate(MenuGate::ProjectLoaded),
    ),
    MenuRow::Item(
        MenuItem::new("渲染设置…", MenuAction::RenderSettings).gate(MenuGate::ProjectLoaded),
    ),
    MenuRow::Item(MenuItem::new("发布项目…", MenuAction::PublishProject)),
    MenuRow::Item(
        MenuItem::new("导出 Lua 类型提示（LuaLS）", MenuAction::ExportLuaTypeHints)
            .gate(MenuGate::ProjectLoaded),
    ),
    MenuRow::Separator,
    MenuRow::Item(MenuItem::new("退出", MenuAction::Quit)),
];

const EDIT_MENU: &[MenuRow] = &[
    MenuRow::Item(
        MenuItem::new("撤销", MenuAction::Undo)
            .shortcut("Ctrl+Z")
            .gate(MenuGate::ProjectLoaded),
    ),
    MenuRow::Item(
        MenuItem::new("重做", MenuAction::Redo)
            .shortcut("Ctrl+Y")
            .gate(MenuGate::ProjectLoaded),
    ),
    MenuRow::Separator,
    MenuRow::Item(
        MenuItem::new("复制组件", MenuAction::CopyComponents).gate(MenuGate::HasSelection),
    ),
    MenuRow::Item(
        MenuItem::new("粘贴组件", MenuAction::PasteComponents).gate(MenuGate::ProjectLoaded),
    ),
    MenuRow::Separator,
    MenuRow::Item(
        MenuItem::new("复制实体", MenuAction::DuplicateSelection)
            .shortcut("Ctrl+D")
            .gate(MenuGate::HasSelection),
    ),
    MenuRow::Item(
        MenuItem::new("删除实体", MenuAction::DeleteSelection)
            .shortcut("Delete")
            .gate(MenuGate::HasSelection),
    ),
    MenuRow::Item(
        MenuItem::new("重命名实体", MenuAction::RenameEntity).gate(MenuGate::HasSelection),
    ),
    MenuRow::Separator,
    MenuRow::Item(
        MenuItem::new("全选", MenuAction::SelectAll)
            .shortcut("Ctrl+A")
            .gate(MenuGate::ProjectLoaded),
    ),
    MenuRow::Item(MenuItem::new("取消选择", MenuAction::DeselectAll).gate(MenuGate::HasSelection)),
    // 「这个音频谁在用」不该靠肉眼翻 30 份文档：搜索窗是工程级的，Inspector 的过滤词只管当前实体。
    MenuRow::Separator,
    MenuRow::Item(
        MenuItem::new("全工程搜索…", MenuAction::OpenProjectSearch)
            .shortcut("Ctrl+Shift+F")
            .gate(MenuGate::ProjectLoaded),
    ),
    // Unity 把 Play / Pause / Step 放在 Edit 菜单里（工具栏只是入口之一）。
    MenuRow::Separator,
    MenuRow::Item(MenuItem::new("播放", MenuAction::PlayStart).gate(MenuGate::ProjectLoaded)),
    MenuRow::Item(MenuItem::new("停止", MenuAction::PlayStop).gate(MenuGate::ProjectLoaded)),
    MenuRow::Item(
        MenuItem::new("暂停 / 继续", MenuAction::PlayTogglePause).gate(MenuGate::ProjectLoaded),
    ),
    MenuRow::Item(MenuItem::new("单帧步进", MenuAction::PlayStep).gate(MenuGate::ProjectLoaded)),
    // 精简后的工具栏把次要控件收在这里：像「窗口 ▸ 面板」一样逐项勾选。
    MenuRow::Separator,
    MenuRow::ToolbarToggles,
];

const ASSETS_MENU: &[MenuRow] = &[
    MenuRow::Item(
        MenuItem::new("刷新资源", MenuAction::RefreshResources).gate(MenuGate::ProjectLoaded),
    ),
    MenuRow::Separator,
    MenuRow::Item(
        MenuItem::new("创建预制体（从选中实体）", MenuAction::CreatePrefab)
            .gate(MenuGate::HasSelection),
    ),
    MenuRow::Item(
        MenuItem::new("从基础同步变体", MenuAction::SyncPrefabVariant)
            .gate(MenuGate::VariantDocument),
    ),
    MenuRow::Item(
        MenuItem::new("从内层预制体同步", MenuAction::SyncNestedPrefab)
            .gate(MenuGate::NestedInstance),
    ),
    MenuRow::Item(
        MenuItem::new("查看结构差异…", MenuAction::OpenPrefabStructureDiff)
            .gate(MenuGate::PrefabDocument),
    ),
    MenuRow::Item(
        MenuItem::new("收集字体字符", MenuAction::CollectFontChars).gate(MenuGate::ProjectLoaded),
    ),
    MenuRow::SubMenu {
        label: "图集",
        rows: &[MenuRow::Item(
            MenuItem::new("配置与预览…", MenuAction::OpenAtlasPanel).gate(MenuGate::ProjectLoaded),
        )],
    },
    MenuRow::SubMenu {
        label: "分包",
        rows: &[MenuRow::Item(
            MenuItem::new("分包配置与预览…", MenuAction::OpenBundlePanel)
                .gate(MenuGate::ProjectLoaded),
        )],
    },
    MenuRow::Item(
        MenuItem::new("断链检查…", MenuAction::OpenBrokenRefsPanel).gate(MenuGate::ProjectLoaded),
    ),
    MenuRow::Separator,
    MenuRow::Item(
        MenuItem::new("在资源管理器中打开项目根", MenuAction::RevealProjectRoot)
            .gate(MenuGate::ProjectLoaded),
    ),
];

const GAMEOBJECT_MENU: &[MenuRow] = &[
    MenuRow::Item(MenuItem::new("创建空对象", MenuAction::CreateEmptyEntity)),
    MenuRow::Separator,
    MenuRow::SubMenu {
        label: "2D 对象",
        rows: &[
            MenuRow::Item(MenuItem::new("精灵", MenuAction::CreateSprite)),
            MenuRow::Item(MenuItem::new("瓦片地图", MenuAction::CreateTilemap)),
        ],
    },
    MenuRow::SubMenu {
        label: "3D 对象",
        rows: &[MenuRow::Item(MenuItem::new(
            "空 3D 实体",
            MenuAction::Create3dEntity,
        ))],
    },
    MenuRow::SubMenu {
        label: "界面",
        rows: &[
            MenuRow::Item(MenuItem::new("文本", MenuAction::CreateUiText)),
            MenuRow::Item(MenuItem::new("图片", MenuAction::CreateUiImage)),
        ],
    },
    MenuRow::Separator,
    MenuRow::Item(
        MenuItem::new("复制实体", MenuAction::DuplicateSelection).gate(MenuGate::HasSelection),
    ),
    MenuRow::Item(
        MenuItem::new("删除实体", MenuAction::DeleteSelection).gate(MenuGate::HasSelection),
    ),
];

const COMPONENT_MENU: &[MenuRow] = &[MenuRow::ComponentRegistry];

const WINDOW_MENU: &[MenuRow] = &[
    MenuRow::PanelToggles,
    MenuRow::Separator,
    MenuRow::Item(MenuItem::new("领域数据", MenuAction::ToggleDomainData)),
    MenuRow::Item(MenuItem::new("发布面板", MenuAction::TogglePublishPanel)),
    MenuRow::Item(MenuItem::new(
        "性能分析面板",
        MenuAction::TogglePerformancePanel,
    )),
    MenuRow::Item(MenuItem::new(
        "插件诊断",
        MenuAction::TogglePluginDiagnostics,
    )),
    MenuRow::Item(MenuItem::new("崩溃现场", MenuAction::ToggleCrashReport)),
    MenuRow::Item(MenuItem::new("Lua 调试", MenuAction::ToggleLuaDebugger)),
    MenuRow::Separator,
    MenuRow::WorkspaceTabs,
    MenuRow::ViewModes,
    MenuRow::Separator,
    MenuRow::Item(MenuItem::new("像素网格", MenuAction::TogglePixelGrid)),
    MenuRow::Item(MenuItem::new("场景参考线", MenuAction::ToggleSceneGuides)),
    MenuRow::Item(MenuItem::new("安全区", MenuAction::ToggleSafeArea)),
    MenuRow::Item(MenuItem::new(
        "使用场景相机（3D）",
        MenuAction::ToggleSceneCamera,
    )),
    MenuRow::Item(MenuItem::new(
        "显示相机视锥（3D）",
        MenuAction::ToggleCameraFrustum,
    )),
    MenuRow::Item(MenuItem::new(
        "显示剔除读数（3D）",
        MenuAction::ToggleCullMetrics,
    )),
    MenuRow::SubMenu {
        label: "设备模拟",
        rows: &[
            MenuRow::Item(MenuItem::new(
                "下一台机型（循环）",
                MenuAction::CycleDevicePreset,
            )),
            MenuRow::Item(MenuItem::new("触摸模拟", MenuAction::ToggleTouchSim)),
            MenuRow::Item(MenuItem::new("虚拟摇杆", MenuAction::ToggleJoystick)),
            MenuRow::Item(MenuItem::new("竖屏锁定", MenuAction::ToggleLockPortrait)),
        ],
    },
    MenuRow::Item(MenuItem::new(
        "碰撞区域(调试)",
        MenuAction::ToggleCollisionOverlay,
    )),
    MenuRow::Item(MenuItem::new("网格吸附", MenuAction::ToggleSnap)),
    MenuRow::Separator,
    MenuRow::SubMenu {
        label: "主题",
        rows: &[
            MenuRow::Item(MenuItem::new("深色", MenuAction::SetThemeDark)),
            MenuRow::Item(MenuItem::new("浅色", MenuAction::SetThemeLight)),
            MenuRow::Item(MenuItem::new("跟随系统", MenuAction::SetThemeSystem)),
        ],
    },
    MenuRow::Separator,
    MenuRow::Item(MenuItem::new("保存布局", MenuAction::SaveLayout).shortcut("Ctrl+Shift+L")),
    MenuRow::Item(MenuItem::new("重置为默认布局", MenuAction::ResetLayout)),
    MenuRow::LayoutInfo,
];

const HELP_MENU: &[MenuRow] = &[
    MenuRow::Item(MenuItem::new("使用手册", MenuAction::OpenManual)),
    MenuRow::Item(MenuItem::new("快捷键…", MenuAction::Shortcuts)),
    MenuRow::Item(MenuItem::new("版本说明", MenuAction::About)),
];

/// 顶级菜单表：顺序与 Unity 一致（文件 / 编辑 / 资源 / 游戏对象 / 组件 / 窗口 / 帮助）。
pub(crate) const MENU_BAR: &[(&str, &[MenuRow])] = &[
    ("文件", FILE_MENU),
    ("编辑", EDIT_MENU),
    ("资源", ASSETS_MENU),
    ("游戏对象", GAMEOBJECT_MENU),
    ("组件", COMPONENT_MENU),
    ("窗口", WINDOW_MENU),
    ("帮助", HELP_MENU),
];

impl EditorApp {
    /// 命令面板的候选集：内置菜单叶子 + **已加载**插件声明的条目。
    ///
    /// 插件条目由 [`EditorApp::plugin_palette_items`] 提供；插件被禁用/卸载后
    /// 注册表不再报它，面板里立刻消失——和菜单栏是同一份运行时事实。
    pub(crate) fn palette_candidates(&self) -> Vec<PaletteItem> {
        let mut items = palette_items();
        // P5：**动态行**也要进面板。面板开关、工作台页签、视图模式在菜单里是运行时数据，
        // `palette_items()` 摊平静态树时按设计跳过它们，于是"命令面板搜不到'控制台'"——
        // 而"打开某个面板"恰好是面板最常用的用途。
        items.extend(dynamic_palette_items());
        items.extend(self.plugin_palette_items());
        items
    }

    /// 渲染整条菜单栏（由 `draw_header_panel` 调用）。
    pub(crate) fn draw_menu_bar(&mut self, ui: &mut egui::Ui) {
        for (title, rows) in MENU_BAR {
            ui.menu_button(*title, |ui| {
                self.draw_menu_rows(ui, rows);
            });
        }
        // E04-2：已加载插件声明的菜单条目（禁用/卸载后立即消失）。
        self.draw_plugin_menu(ui);
        // 崩溃恢复：RustLua 特有，检测到快照时才出现（Unity 没有对应菜单）。
        if !self.recovery_scan.candidates.is_empty() {
            self.draw_recovery_menu(ui);
        }
    }

    fn draw_menu_rows(&mut self, ui: &mut egui::Ui, rows: &[MenuRow]) {
        for row in rows {
            match row {
                MenuRow::Separator => {
                    ui.separator();
                }
                MenuRow::Item(item) => {
                    let enabled = self.menu_gate_open(item.gate);
                    // 快捷键提示取**生效**键位（帮助 ▸ 快捷键… 改过键后菜单跟着变），
                    // 没有动态来源时用静态默认（文档里的同一份）。
                    let label = match item.shortcut {
                        Some(default) => format!(
                            "{}    {}",
                            item.label,
                            self.menu_shortcut_label(item.action)
                                .unwrap_or_else(|| default.to_owned())
                        ),
                        None => item.label.to_owned(),
                    };
                    let response = ui.add_enabled(enabled, egui::Button::new(label));
                    let response = if enabled {
                        response
                    } else {
                        response.on_disabled_hover_text(item.gate.reason())
                    };
                    if response.clicked() {
                        self.run_menu_action(item.action);
                        ui.close();
                    }
                }
                MenuRow::SubMenu { label, rows } => {
                    ui.menu_button(*label, |ui| self.draw_menu_rows(ui, rows));
                }
                MenuRow::RecentProjects => {
                    ui.menu_button("最近项目", |ui| {
                        if self.recent_projects.is_empty() {
                            ui.label("（暂无最近项目）");
                        } else {
                            for path in self.recent_projects.clone() {
                                if ui
                                    .button(crate::util::display_path(std::path::Path::new(&path)))
                                    .clicked()
                                {
                                    self.open_recent_project(path);
                                    ui.close();
                                }
                            }
                        }
                    });
                }
                MenuRow::ComponentRegistry => {
                    for (category, names) in crate::panels::inspector::component_menu_groups() {
                        ui.menu_button(category, |ui| {
                            for name in names {
                                if ui
                                    .button(crate::util::component_display_name(name))
                                    .clicked()
                                {
                                    if let Err(error) = self.add_component(name) {
                                        self.status = error;
                                    }
                                    ui.close();
                                }
                            }
                        });
                    }
                }
                MenuRow::WorkspaceTabs => {
                    ui.label("工作台");
                    for (label, tab) in
                        [("场景", WorkspaceTab::Scene), ("游戏", WorkspaceTab::Game)]
                    {
                        if ui
                            .selectable_label(self.workspace_tab == tab, label)
                            .clicked()
                        {
                            self.focus_workspace_tab(tab);
                            ui.close();
                        }
                    }
                }
                MenuRow::PanelToggles => {
                    ui.label("面板");
                    // 勾选状态只读自 `show_*`，写入一律回到 [`EditorApp::run_menu_action`]：
                    // 菜单不是第二套状态来源。点完**不关菜单**，一次打开可以连勾多个面板。
                    for (label, action) in [
                        ("资源浏览器", MenuAction::ToggleResources),
                        ("层级", MenuAction::ToggleHierarchy),
                        ("场景", MenuAction::ToggleSceneView),
                        ("游戏", MenuAction::ToggleGameView),
                        ("属性", MenuAction::ToggleInspector),
                        ("AI 助手", MenuAction::ToggleAssistant),
                        ("控制台", MenuAction::ToggleConsole),
                        ("时间线", MenuAction::ToggleTimeline),
                        ("可视化脚本", MenuAction::ToggleGraph),
                        ("UI 工作室", MenuAction::ToggleUiStudio),
                    ] {
                        let mut shown = self.panel_is_shown(action);
                        if ui.checkbox(&mut shown, label).clicked() {
                            self.run_menu_action(action);
                        }
                    }
                }
                MenuRow::ToolbarToggles => {
                    use crate::panels::toolbar::ToolbarItem;
                    ui.label("工具栏（播放/停止、3D 常驻）");
                    // 与「窗口 ▸ 面板」同构：勾选只读自 `toolbar_visibility`，
                    // 写入只走 `set_toolbar_item_visible`，点完不关菜单，可一次勾多项。
                    for item in ToolbarItem::ALL {
                        let mut shown = self.toolbar_item_visible(item);
                        if ui.checkbox(&mut shown, item.label()).clicked() {
                            self.set_toolbar_item_visible(item, shown);
                        }
                    }
                    ui.weak("默认只开：暂停/继续 · 设计分辨率 · 场景缩放");
                }
                MenuRow::ViewModes => {
                    ui.label("视图模式");
                    for (label, mode) in [
                        ("2D", crate::SceneViewMode::View2D),
                        ("3D", crate::SceneViewMode::View3D),
                        ("预制体", crate::SceneViewMode::Prefab),
                    ] {
                        if ui
                            .selectable_label(self.scene_view_mode == mode, label)
                            .clicked()
                        {
                            self.set_scene_view_mode(mode);
                            ui.close();
                        }
                    }
                }
                MenuRow::LayoutInfo => {
                    ui.separator();
                    if let Some(reason) = self.layout_load.reason() {
                        ui.colored_label(
                            egui::Color32::from_rgb(220, 140, 80),
                            format!("上次布局加载：{reason}"),
                        );
                    } else {
                        ui.weak("布局随编辑自动保存（面板宽度/可见性/视图状态）");
                    }
                }
            }
        }
    }

    /// 崩溃恢复菜单（原实现不变，只是搬进本模块的渲染流程）。
    fn draw_recovery_menu(&mut self, ui: &mut egui::Ui) {
        ui.menu_button("⚠ 恢复", |ui| {
            ui.label("检测到崩溃恢复快照：");
            ui.separator();
            for candidate in self.recovery_scan.candidates.clone() {
                let label = candidate.original_path.as_ref().map_or_else(
                    || crate::util::display_path(&candidate.path),
                    |path| crate::util::display_path(path),
                );
                ui.horizontal(|ui| {
                    ui.label(&label);
                    if ui.button("恢复").clicked() {
                        self.recover_candidate(candidate.clone());
                        ui.close();
                    }
                    if ui.button("丢弃").clicked() {
                        let _ = self.recovery.discard(&candidate);
                        self.refresh_recovery_scan();
                        ui.close();
                    }
                });
            }
            ui.separator();
            if ui
                .button(format!(
                    "全部丢弃（{} 项）",
                    self.recovery_scan.candidates.len()
                ))
                .clicked()
            {
                match self.recovery.clear_all() {
                    Ok(removed) => self.status = format!("已清理 {removed} 个恢复快照"),
                    Err(error) => self.status = format!("清理恢复快照失败：{error}"),
                }
                self.refresh_recovery_scan();
                ui.close();
            }
        });
    }

    /// 面板开关的当前状态（[`MenuRow::PanelToggles`] 只读这里，写入走 [`Self::run_menu_action`]）。
    /// 只有六个工作台面板有状态；浮层窗口（领域数据、发布、性能）不画成复选框。
    #[must_use]
    pub(crate) fn panel_is_shown(&self, action: MenuAction) -> bool {
        match action {
            MenuAction::ToggleResources => self.show_resources_panel,
            MenuAction::ToggleHierarchy => self.show_hierarchy_panel,
            MenuAction::ToggleInspector => self.show_inspector_panel,
            MenuAction::ToggleAssistant => self.show_assistant_panel,
            MenuAction::ToggleSceneView => self.show_scene_view,
            MenuAction::ToggleGameView => self.show_game_view,
            MenuAction::ToggleConsole => self.show_lua_console,
            MenuAction::ToggleTimeline => self.show_timeline_panel,
            MenuAction::ToggleGraph => self.show_graph_panel,
            MenuAction::ToggleUiStudio => self.show_ui_studio,
            _ => false,
        }
    }

    /// 条目的可用条件（菜单只读状态，不改状态）。
    pub(crate) fn menu_gate_open(&self, gate: MenuGate) -> bool {
        match gate {
            MenuGate::Always => true,
            MenuGate::ProjectLoaded => self.project_loaded,
            MenuGate::HasSelection => self.selection.primary().is_some(),
            MenuGate::VariantDocument => self
                .current_scene()
                .is_some_and(|document| document.is_prefab_variant()),
            MenuGate::NestedInstance => self.nested_sync_available(),
            MenuGate::PrefabDocument => self
                .current_scene()
                .and_then(|document| document.prefab_asset().ok())
                .is_some_and(|prefab| {
                    prefab.variant_base().is_some()
                        || !crate::actions::direct_nested_roots(&prefab).is_empty()
                }),
        }
    }

    /// 执行一个菜单动作。能走 typed command 的一律走 `dispatch`（提交边界在 shell）。
    pub(crate) fn run_menu_action(&mut self, action: MenuAction) {
        match action {
            // ---- 文件 ----
            MenuAction::NewScene => self.create_scene(),
            MenuAction::NewProject => {
                self.create_new_project(crate::panels::header::ProjectTemplate::Blank)
            }
            MenuAction::OpenProject => self.open_project_menu(),
            MenuAction::CloseProject => self.close_project_menu(),
            MenuAction::SaveScene => {
                self.dispatch(editor::EditorCommand::Save);
            }
            MenuAction::ProjectSettings => self.open_project_settings(),
            MenuAction::RenderSettings => self.open_render_settings(),
            MenuAction::PublishProject => self.publish.show_panel = true,
            MenuAction::ExportLuaTypeHints => self.export_lua_type_hints(),
            MenuAction::Quit => {
                self.request_document_change(crate::actions::PendingChange::QuitEditor)
            }
            // ---- 编辑 ----
            MenuAction::Undo => {
                self.dispatch(editor::EditorCommand::Undo);
            }
            MenuAction::Redo => {
                self.dispatch(editor::EditorCommand::Redo);
            }
            MenuAction::DuplicateSelection => {
                self.dispatch(editor::EditorCommand::DuplicateSelection);
            }
            MenuAction::DeleteSelection => {
                self.dispatch(editor::EditorCommand::DeleteSelection);
            }
            MenuAction::CopyComponents => self.copy_selected_components(),
            MenuAction::PasteComponents => self.paste_selected_components(),
            MenuAction::SelectAll => self.select_all_entities(),
            MenuAction::DeselectAll => self.selection.clear(SelectionSource::Command),
            MenuAction::RenameEntity => self.rename_selected(),
            MenuAction::OpenProjectSearch => self.open_project_search(),
            // 运行控制：与工具栏同一批 typed 命令（状态机在 `PlayController` 里）。
            MenuAction::PlayStart => {
                self.dispatch(editor::EditorCommand::StartPlay);
            }
            MenuAction::PlayStop => {
                self.dispatch(editor::EditorCommand::StopPlay);
            }
            MenuAction::PlayTogglePause => {
                if matches!(self.play_state(), editor::PlayState::Paused) {
                    self.dispatch(editor::EditorCommand::ResumePlay);
                } else {
                    self.dispatch(editor::EditorCommand::PausePlay);
                }
            }
            MenuAction::PlayStep => {
                self.dispatch(editor::EditorCommand::StepPlay { frames: 1 });
            }
            // ---- 资源 ----
            MenuAction::RefreshResources => {
                // 菜单刷新是**用户显式**动作：清空"已尝试"记录，允许重新排队导入。
                self.resources.clear_import_attempts();
                self.refresh_resources();
            }
            MenuAction::CreatePrefab => self.create_prefab_from_selected(),
            MenuAction::SyncPrefabVariant => match self.sync_prefab_variant_from_base() {
                Ok(()) => {}
                Err(error) => self.status = error,
            },
            MenuAction::SyncNestedPrefab => {
                let Some(selected) = self.selection.primary() else {
                    self.status = "请先选中一个嵌套预制体实例根".to_owned();
                    return;
                };
                if let Err(error) = self.sync_nested_prefab_from_inner(selected) {
                    self.status = error;
                }
            }
            MenuAction::CollectFontChars => self.collect_font_chars(),
            MenuAction::OpenPrefabStructureDiff => self.open_prefab_structure_diff(),
            MenuAction::OpenAtlasPanel => self.open_atlas_panel(),
            MenuAction::OpenBundlePanel => self.open_bundle_panel(),
            MenuAction::OpenBrokenRefsPanel => self.open_broken_refs_panel(),
            MenuAction::RevealProjectRoot => {
                crate::util::open_in_explorer(&self.project.root);
            }
            // ---- 游戏对象 ----
            // 菜单里没有名字输入框：新建名字取默认值（与层级「+」菜单同口径），
            // 想改名走层级 F2 / Inspector 的名称缓冲。
            MenuAction::CreateEmptyEntity => {
                self.entity_name = "新实体".to_owned();
                self.add_entity(None);
            }
            MenuAction::CreateSprite => self.add_entity_with_component("精灵", "Sprite"),
            MenuAction::CreateTilemap => self.add_entity_with_component("瓦片地图", "Tilemap"),
            MenuAction::Create3dEntity => {
                self.entity_name = "3D 实体".to_owned();
                self.add_3d_entity(None);
            }
            MenuAction::CreateUiText => self.add_entity_with_component("文本", "Text"),
            MenuAction::CreateUiImage => self.add_entity_with_component("图片", "Image"),
            // ---- 窗口（面板开关） ----
            MenuAction::ToggleResources => self.show_resources_panel = !self.show_resources_panel,
            MenuAction::ToggleHierarchy => self.show_hierarchy_panel = !self.show_hierarchy_panel,
            MenuAction::ToggleInspector => self.show_inspector_panel = !self.show_inspector_panel,
            MenuAction::ToggleAssistant => self.show_assistant_panel = !self.show_assistant_panel,
            MenuAction::ToggleConsole => self.show_lua_console = !self.show_lua_console,
            MenuAction::ToggleTimeline => self.show_timeline_panel = !self.show_timeline_panel,
            MenuAction::ToggleGraph => self.show_graph_panel = !self.show_graph_panel,
            MenuAction::ToggleUiStudio => {
                self.show_ui_studio = !self.show_ui_studio;
                // 与双击 `.ui.json` 同一条路径：打开即切到 UI 工作室标签，属性面板
                // 随之切到内嵌的 UI 节点检查器（见 `ui_studio_inspector.rs`）。
                if self.show_ui_studio {
                    self.pending_ui_studio_focus = true;
                }
            }
            // 中央两个视图共用一条守卫（最后一个不许关）。
            MenuAction::ToggleSceneView => {
                let visible = !self.show_scene_view;
                self.set_central_view_visible(WorkspaceTab::Scene, visible);
            }
            MenuAction::ToggleGameView => {
                let visible = !self.show_game_view;
                self.set_central_view_visible(WorkspaceTab::Game, visible);
            }
            MenuAction::ToggleDomainData => {
                self.show_domain_data_panel = !self.show_domain_data_panel;
            }
            MenuAction::TogglePublishPanel => self.publish.show_panel = !self.publish.show_panel,
            MenuAction::TogglePerformancePanel => {
                self.show_performance_panel = !self.show_performance_panel;
            }
            MenuAction::TogglePluginDiagnostics => {
                self.show_plugin_diagnostics = !self.show_plugin_diagnostics;
            }
            MenuAction::ToggleCrashReport => self.crash_panel.show = !self.crash_panel.show,
            MenuAction::ToggleLuaDebugger => self.lua_debug.open = !self.lua_debug.open,
            MenuAction::FocusSceneTab => self.focus_workspace_tab(WorkspaceTab::Scene),
            MenuAction::FocusGameTab => self.focus_workspace_tab(WorkspaceTab::Game),
            MenuAction::SetViewMode2D => self.set_scene_view_mode(crate::SceneViewMode::View2D),
            MenuAction::SetViewMode3D => self.set_scene_view_mode(crate::SceneViewMode::View3D),
            MenuAction::SetViewModePrefab => self.set_scene_view_mode(crate::SceneViewMode::Prefab),
            MenuAction::TogglePixelGrid => self.show_pixel_grid = !self.show_pixel_grid,
            MenuAction::ToggleSceneGuides => self.show_scene_guides = !self.show_scene_guides,
            MenuAction::ToggleSafeArea => self.show_safe_area = !self.show_safe_area,
            MenuAction::ToggleCullMetrics => {
                self.show_cull_metrics = !self.show_cull_metrics;
                self.status = if self.show_cull_metrics {
                    "3D 视图显示剔除读数（候选/视锥剔除/draw）".to_owned()
                } else {
                    "3D 视图隐藏剔除读数".to_owned()
                };
            }
            MenuAction::ToggleCameraFrustum => {
                self.show_camera_frustum = !self.show_camera_frustum;
                self.status = if self.show_camera_frustum {
                    "3D 视图显示场景相机视锥".to_owned()
                } else {
                    "3D 视图隐藏相机视锥".to_owned()
                };
            }
            MenuAction::ToggleSceneCamera => {
                self.scene_view_use_scene_camera = !self.scene_view_use_scene_camera;
                self.status = if self.scene_view_use_scene_camera {
                    "3D 视图改用场景相机（运行时按 enabled / set_active 选帧）".to_owned()
                } else {
                    "3D 视图改用编辑器轨道相机".to_owned()
                };
            }
            MenuAction::CycleDevicePreset => {
                let next = match self.device_sim.preset {
                    Some(index) if index + 1 < crate::device_sim::DEVICE_PRESETS.len() => {
                        Some(index + 1)
                    }
                    _ => None,
                };
                self.apply_device_preset(next);
            }
            MenuAction::ToggleTouchSim => {
                self.device_sim.touch_sim = !self.device_sim.touch_sim;
            }
            MenuAction::ToggleJoystick => {
                self.device_sim.joystick = !self.device_sim.joystick;
            }
            MenuAction::ToggleLockPortrait => {
                self.set_lock_portrait(!self.device_sim.lock_portrait);
            }
            MenuAction::ToggleCollisionOverlay => {
                self.show_collision_overlay = !self.show_collision_overlay;
            }
            MenuAction::ToggleSnap => self.snap_enabled = !self.snap_enabled,
            MenuAction::SetThemeDark => self.set_appearance_theme("dark"),
            MenuAction::SetThemeLight => self.set_appearance_theme("light"),
            MenuAction::SetThemeSystem => self.set_appearance_theme("system"),
            MenuAction::SaveLayout => self.persist_layout(),
            MenuAction::ResetLayout => self.reset_layout_to_default(),
            // ---- 帮助 ----
            MenuAction::OpenManual => self.open_help(),
            MenuAction::Shortcuts => self.show_shortcuts = true,
            MenuAction::About => self.show_about = true,
        }
    }

    /// 把编辑器内置的 LuaLS 类型定义装进当前工程。
    ///
    /// 只做两件事：写出 `.cache/rustlua_api.d.lua`、保证 `.luarc.json` 的
    /// `workspace.library` 挂上了 `.cache`。用户已有的配置键一律原样保留，
    /// 类型定义每次都用同一份产物覆盖，因此重复点击是幂等的。
    fn export_lua_type_hints(&mut self) {
        if !self.project_loaded {
            self.status = "导出 Lua 类型提示需要先打开项目".to_owned();
            return;
        }
        match rustlua_scripting::lua_lsp::install_lua_lsp_meta(&self.project.root) {
            Ok(install) => {
                let config = match install.luarc {
                    rustlua_scripting::lua_lsp::LuarcState::Created => "已生成 .luarc.json",
                    rustlua_scripting::lua_lsp::LuarcState::LibraryAdded => {
                        "已在 .luarc.json 补上 .cache 目录"
                    }
                    rustlua_scripting::lua_lsp::LuarcState::AlreadyConfigured => {
                        ".luarc.json 已配置，未改动"
                    }
                };
                self.status = format!(
                    "已导出 {} 个 Lua 函数声明：{}（{}）",
                    install.functions,
                    install.meta_path.display(),
                    config
                );
            }
            Err(error) => self.status = format!("导出 Lua 类型提示失败：{error}"),
        }
    }

    /// 全选当前场景实体（选择是单一事实源，因此这也是一条命令语义的操作）。
    pub(crate) fn select_all_entities(&mut self) {
        let Some(document) = self.current_scene() else {
            return;
        };
        let ids: Vec<_> = document.scene.entities.keys().copied().collect();
        if ids.is_empty() {
            self.status = "当前场景没有实体".to_owned();
            return;
        }
        let count = ids.len();
        self.selection.set_many(ids, None, SelectionSource::Command);
        self.status = format!("已选中 {count} 个实体");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    fn walk(rows: &[MenuRow], visit: &mut impl FnMut(&MenuRow)) {
        for row in rows {
            visit(row);
            if let MenuRow::SubMenu { rows, .. } = row {
                walk(rows, visit);
            }
        }
    }

    /// 顶级菜单必须与 Unity 一致（顺序也一致）：文件 / 编辑 / 资源 / 游戏对象 / 组件 / 窗口 / 帮助。
    #[test]
    fn menu_bar_follows_unity_structure() {
        let titles: Vec<&str> = MENU_BAR.iter().map(|(title, _)| *title).collect();
        assert_eq!(
            titles,
            vec!["文件", "编辑", "资源", "游戏对象", "组件", "窗口", "帮助"],
            "顶级菜单顺序必须与 Unity 对齐"
        );
    }

    /// 命令面板 = 菜单树的拍平视图：叶子一个不少；**面板开关**（动态行）另由
    /// [`dynamic_palette_items`] 补上（P5），其余动态行仍不出现；
    /// 过滤是多词 AND 且大小写不敏感；Gate 原样带过来。
    #[test]
    fn command_palette_flattens_menu_leaves_and_filters_by_all_terms() {
        let items = palette_items();
        let mut leaf_count = 0;
        for (_, rows) in MENU_BAR {
            walk(rows, &mut |row| {
                if matches!(row, MenuRow::Item(_)) {
                    leaf_count += 1;
                }
            });
        }
        assert_eq!(items.len(), leaf_count, "每个菜单叶子都应出现在命令面板里");
        assert_eq!(filter_palette_items(&items, "").len(), items.len());

        let save: Vec<&str> = filter_palette_items(&items, "文件 保存")
            .iter()
            .map(|item| item.path.as_str())
            .collect();
        assert!(save.contains(&"文件 / 保存场景"), "{save:?}");
        assert!(
            filter_palette_items(&items, "文件 保存")
                .iter()
                .all(|item| item.path.starts_with("文件 / ") && item.path.contains("保存")),
            "多个词必须全部命中同一条目"
        );
        assert!(filter_palette_items(&items, "不存在的命令").is_empty());

        // P5：面板开关进面板，且面包屑与菜单路径同形（从菜单学到的路径能搜到）。
        let dynamic = dynamic_palette_items();
        assert_eq!(
            dynamic.len(),
            15,
            "10 个面板开关 + 2 个工作台页签 + 3 个视图模式"
        );
        let console = filter_palette_items(&dynamic, "面板 控制台");
        assert_eq!(console.len(), 1, "{console:?}");
        assert_eq!(console[0].path, "窗口 / 面板 / 控制台");
        assert_eq!(
            console[0].action,
            PaletteAction::Menu(MenuAction::ToggleConsole),
            "面板只多一条到达同一动作的路，不新增命令通道"
        );
        // 其余动态行（最近工程 / 工具栏勾选）仍然不进面板。
        assert!(
            !palette_items()
                .iter()
                .any(|item| item.path.contains("工具栏 / "))
        );
        let save = filter_palette_items(&items, "保存场景")
            .into_iter()
            .find(|item| item.path == "文件 / 保存场景")
            .expect("保存场景在面板里");
        assert_eq!(save.gate, MenuGate::ProjectLoaded, "可用条件原样带过来");
    }

    /// 「新建场景」必须是**一条菜单项**、不要名字输入框（与 Unity 的 File ▸ New Scene 一致）：
    /// 场景名由 `create_scene` 自动取并在冲突时去重。
    #[test]
    fn new_scene_is_a_plain_menu_item() {
        let (title, rows) = MENU_BAR[0];
        assert_eq!(title, "文件");
        match rows.first() {
            Some(MenuRow::Item(item)) => {
                assert_eq!(item.label, "新建场景");
                assert_eq!(item.action, MenuAction::NewScene);
                assert_eq!(item.gate, MenuGate::ProjectLoaded);
            }
            other => panic!("文件菜单第一项必须是「新建场景」条目，实际 {other:?}"),
        }
        // 整棵菜单树里都不该再有场景名输入行。
        for (_, rows) in MENU_BAR {
            walk(rows, &mut |row| {
                if matches!(row, MenuRow::SubMenu { .. }) {
                    return;
                }
                assert!(
                    !matches!(row, MenuRow::Item(item) if item.label.contains("场景名")),
                    "菜单里不该出现场景名输入行"
                );
            });
        }
    }

    /// 「创建空对象」必须是**一条菜单项**、不要实体名输入行（与层级「+」菜单同口径）：
    /// 名字由创建入口取默认值，改名走层级 F2 / Inspector 的名称缓冲。
    #[test]
    fn create_empty_object_is_a_plain_menu_item() {
        let (title, rows) = MENU_BAR
            .iter()
            .find(|(title, _)| *title == "游戏对象")
            .copied()
            .expect("缺少游戏对象菜单");
        assert_eq!(title, "游戏对象");
        match rows.first() {
            Some(MenuRow::Item(item)) => {
                assert_eq!(item.label, "创建空对象");
                assert_eq!(item.action, MenuAction::CreateEmptyEntity);
            }
            other => panic!("游戏对象菜单第一项必须是「创建空对象」条目，实际 {other:?}"),
        }
        // 整棵菜单树里都不该再有实体名输入行。
        for (_, rows) in MENU_BAR {
            walk(rows, &mut |row| {
                assert!(
                    !matches!(row, MenuRow::Item(item) if item.label.contains("实体名")),
                    "菜单里不该出现实体名输入行"
                );
            });
        }
    }

    /// 结构卫生：每个菜单非空、不以分隔线开头/结尾、没有连续分隔线、标签唯一。
    #[test]
    fn menu_rows_are_well_formed() {
        for (title, rows) in MENU_BAR {
            assert!(!rows.is_empty(), "{title} 菜单不能为空");
            assert!(
                !matches!(rows.first(), Some(MenuRow::Separator)),
                "{title} 菜单不能以分隔线开头"
            );
            assert!(
                !matches!(rows.last(), Some(MenuRow::Separator)),
                "{title} 菜单不能以分隔线结尾"
            );
            let mut previous_separator = false;
            let mut labels = BTreeSet::new();
            walk(rows, &mut |row| match row {
                MenuRow::Separator => {
                    assert!(!previous_separator, "{title} 菜单里出现了连续分隔线");
                    previous_separator = true;
                }
                MenuRow::Item(item) => {
                    previous_separator = false;
                    assert!(!item.label.trim().is_empty(), "{title} 有空白条目");
                    assert!(
                        labels.insert(item.label),
                        "{title} 菜单里标签重复：{}",
                        item.label
                    );
                    if item.gate != MenuGate::Always {
                        assert!(
                            !item.gate.reason().is_empty(),
                            "{} 的不可用条件必须给出原因",
                            item.label
                        );
                    }
                }
                MenuRow::SubMenu { label, rows } => {
                    previous_separator = false;
                    assert!(!label.trim().is_empty(), "{title} 有空子菜单");
                    assert!(!rows.is_empty(), "{title} ▸ {label} 子菜单不能为空");
                }
                _ => previous_separator = false,
            });
        }
    }

    /// 菜单里显示的快捷键必须与文档/实际键位一致（避免"菜单写着 Ctrl+S 但不生效"）。
    #[test]
    fn menu_shortcuts_match_the_documented_ones() {
        let mut shortcuts = Vec::new();
        for (_, rows) in MENU_BAR {
            walk(rows, &mut |row| {
                if let MenuRow::Item(item) = row
                    && let Some(shortcut) = item.shortcut
                {
                    shortcuts.push((item.label, shortcut));
                }
            });
        }
        let expected = [
            ("保存场景", "Ctrl+S"),
            ("撤销", "Ctrl+Z"),
            ("重做", "Ctrl+Y"),
            ("复制实体", "Ctrl+D"),
            ("删除实体", "Delete"),
            ("全选", "Ctrl+A"),
            ("全工程搜索…", "Ctrl+Shift+F"),
            ("保存布局", "Ctrl+Shift+L"),
        ];
        assert_eq!(shortcuts, expected.to_vec());
    }

    /// 菜单提示既不能与文档脱节，也不能与**生效**键位脱节：静态提示就是快捷键表的
    /// 默认键，改键后菜单显示用户的新键位（`menu_shortcut_label`）。
    #[test]
    fn menu_shortcut_hints_track_the_effective_bindings() {
        for (_, rows) in MENU_BAR {
            walk(rows, &mut |row| {
                let MenuRow::Item(item) = row else {
                    return;
                };
                let Some(hint) = item.shortcut else {
                    return;
                };
                let shortcut = crate::shortcuts::for_menu_action(item.action)
                    .unwrap_or_else(|| panic!("「{}」有快捷键提示却没有对应的动作", item.label));
                assert_eq!(
                    hint,
                    shortcut.default_spec(),
                    "「{}」的菜单提示与快捷键表默认键不一致",
                    item.label
                );
            });
        }

        let mut app = menu_test_app();
        assert_eq!(
            app.menu_shortcut_label(MenuAction::SaveScene).as_deref(),
            Some("Ctrl+S")
        );
        app.shortcuts
            .set(crate::shortcuts::EditorShortcut::Save.id(), "Ctrl+Shift+S")
            .unwrap();
        assert_eq!(
            app.menu_shortcut_label(MenuAction::SaveScene).as_deref(),
            Some("Ctrl+Shift+S"),
            "改键后菜单必须显示生效键位"
        );
        assert_eq!(app.menu_shortcut_label(MenuAction::About), None);
    }

    /// 每个动作都必须能被执行到：逐个调用不 panic（用无项目/无选中的 App 跑一遍）。
    ///
    /// 跳过两类**会阻塞或需要真实环境**的动作：
    ///
    /// - **运行控制**（播放/停止/暂停/步进）：会真的尝试创建 GPU 预览会话，无窗口环境下要等到
    ///   初始化超时，单测会从毫秒级变成几十秒；这四条由
    ///   `command_router::play_control_commands_follow_the_state_machine` 等专门测试覆盖；
    /// - **新建/打开项目**（新建 / 打开）：会弹出**原生目录选择对话框**
    ///   （`choose_project_directory`），单元测试不该弹窗。
    ///
    /// 其余条目在这条测试里必须"无项目、无选中"也能安全执行。
    #[test]
    fn every_menu_action_is_executable_without_panicking() {
        let mut app = menu_test_app();
        let mut skipped = 0;
        for (_, rows) in MENU_BAR {
            walk(rows, &mut |row| {
                if let MenuRow::Item(item) = row {
                    if matches!(
                        item.action,
                        MenuAction::PlayStart
                            | MenuAction::PlayStop
                            | MenuAction::PlayTogglePause
                            | MenuAction::PlayStep
                            | MenuAction::NewProject
                            | MenuAction::OpenProject
                    ) {
                        skipped += 1;
                        return;
                    }
                    app.run_menu_action(item.action);
                }
                // 面板开关是复选框行（不是 `Item`），九个动作只在这里可达。
                if matches!(row, MenuRow::PanelToggles) {
                    for action in [
                        MenuAction::ToggleResources,
                        MenuAction::ToggleHierarchy,
                        MenuAction::ToggleSceneView,
                        MenuAction::ToggleGameView,
                        MenuAction::ToggleInspector,
                        MenuAction::ToggleAssistant,
                        MenuAction::ToggleConsole,
                        MenuAction::ToggleTimeline,
                        MenuAction::ToggleGraph,
                        MenuAction::ToggleUiStudio,
                    ] {
                        app.run_menu_action(action);
                    }
                }
            });
        }
        assert_eq!(skipped, 6, "被跳过的动作数量变了，请同步本测试说明");
        // 无项目时"需要项目"的条目全部灰置，但动作本身也必须安全可执行。
        assert!(!app.project_loaded);
    }

    /// 窗口菜单的面板开关是真的切换状态（不是摆设）。
    #[test]
    fn window_menu_toggles_panels() {
        let mut app = menu_test_app();
        for action in [
            MenuAction::ToggleResources,
            MenuAction::ToggleHierarchy,
            MenuAction::ToggleInspector,
            MenuAction::ToggleConsole,
            MenuAction::ToggleAssistant,
            MenuAction::ToggleTimeline,
            MenuAction::ToggleGraph,
            MenuAction::ToggleUiStudio,
        ] {
            let before = app.panel_is_shown(action);
            app.run_menu_action(action);
            assert_ne!(app.panel_is_shown(action), before, "{action:?} 没有生效");
            app.run_menu_action(action);
            assert_eq!(app.panel_is_shown(action), before, "{action:?} 没有还原");
        }

        let grid = app.show_pixel_grid;
        app.run_menu_action(MenuAction::TogglePixelGrid);
        assert_ne!(app.show_pixel_grid, grid);

        let collision = app.show_collision_overlay;
        app.run_menu_action(MenuAction::ToggleCollisionOverlay);
        assert_ne!(app.show_collision_overlay, collision);
    }

    /// 精简后的工具栏把次要控件收进「编辑 ▸ 工具栏」，像面板开关一样逐项勾选。
    #[test]
    fn edit_menu_exposes_toolbar_toggles() {
        use crate::panels::toolbar::ToolbarItem;
        assert!(
            EDIT_MENU
                .iter()
                .any(|row| matches!(row, MenuRow::ToolbarToggles)),
            "编辑菜单必须有工具栏自定义入口"
        );
        // 动态行不进命令面板（和 PanelToggles 同口径）。
        assert!(
            !palette_items()
                .iter()
                .any(|item| item.path.contains("工具栏 / "))
        );
        let mut app = menu_test_app();
        let before = app.toolbar_item_visible(ToolbarItem::Overlays);
        app.set_toolbar_item_visible(ToolbarItem::Overlays, !before);
        assert_ne!(app.toolbar_item_visible(ToolbarItem::Overlays), before);
        app.set_toolbar_item_visible(ToolbarItem::Overlays, before);
        assert_eq!(app.toolbar_item_visible(ToolbarItem::Overlays), before);
    }

    /// 中央视图的守卫：两个不能同时关掉，关到最后一个时只留提示、不改状态。
    #[test]
    fn the_last_central_view_cannot_be_hidden() {
        let mut app = menu_test_app();
        app.run_menu_action(MenuAction::ToggleSceneView);
        assert!(!app.show_scene_view);
        assert!(app.show_game_view, "只关了一个，另一个不受影响");

        app.run_menu_action(MenuAction::ToggleGameView);
        assert!(app.show_game_view, "最后一个中央视图必须拒绝关闭");
        assert!(!app.show_scene_view, "拒绝时不能顺手把另一个打开");
        assert!(
            app.status.contains("中央视图"),
            "拒绝要在状态栏说明：{}",
            app.status
        );

        app.run_menu_action(MenuAction::ToggleSceneView);
        assert!(app.show_scene_view && app.show_game_view);
    }

    /// 关掉当前聚焦的中央视图时，聚焦要跟着搬到还亮着的那个（否则工具栏高亮画在不在的标签上）。
    #[test]
    fn hiding_the_focused_central_view_moves_focus() {
        let mut app = menu_test_app();
        app.focus_workspace_tab(WorkspaceTab::Scene);
        app.run_menu_action(MenuAction::ToggleSceneView);
        assert_eq!(app.workspace_tab, WorkspaceTab::Game);
        // 反过来：Game 聚焦时关 Game。
        app.run_menu_action(MenuAction::ToggleSceneView);
        app.focus_workspace_tab(WorkspaceTab::Game);
        app.run_menu_action(MenuAction::ToggleGameView);
        assert_eq!(app.workspace_tab, WorkspaceTab::Scene);
    }

    /// 需要选中实体的条目在无选中时被拦下（灰置），有选中时放行。
    #[test]
    fn gates_reflect_project_and_selection_state() {
        let app = menu_test_app();
        assert!(app.menu_gate_open(MenuGate::Always));
        assert!(!app.menu_gate_open(MenuGate::ProjectLoaded));
        assert!(!app.menu_gate_open(MenuGate::HasSelection));
        // 无项目时"复制组件"等需要选中的条目也必须灰置。
        assert!(MenuGate::HasSelection.reason().contains("选中"));
    }

    /// 「导出 Lua 类型提示（LuaLS）」把内置的 `.d.lua` 写进工程 `.cache/` 并挂好 `.luarc.json`；
    /// 没有项目时只给状态提示，不创建任何目录。
    #[test]
    fn export_lua_type_hints_installs_meta_into_the_project() {
        let mut app = menu_test_app();
        app.run_menu_action(MenuAction::ExportLuaTypeHints);
        assert!(app.status.contains("需要先打开项目"), "{}", app.status);
        assert!(
            !app.project.root.join(".cache").exists(),
            "无项目时不该写盘"
        );

        let root =
            std::env::temp_dir().join(format!("rustlua-menu-meta-{}", crate::util::test_token()));
        std::fs::create_dir_all(&root).expect("临时工程目录");
        std::fs::write(root.join("project.toml"), b"id = \"game_menu_meta\"\n")
            .expect("project.toml");
        app.project = editor::ProjectInfo {
            root: root.clone(),
            version: "test".to_owned(),
            directories: Vec::new(),
        };
        app.project_loaded = true;
        app.run_menu_action(MenuAction::ExportLuaTypeHints);
        assert!(app.status.contains("个 Lua 函数声明"), "{}", app.status);
        assert!(
            root.join(".cache").join("rustlua_api.d.lua").is_file(),
            "类型定义要落盘"
        );
        assert!(root.join(".luarc.json").is_file(), "LuaLS 配置要落盘");
        // 再点一次：配置保持不动，只刷新类型定义（重复点击是幂等的）。
        app.run_menu_action(MenuAction::ExportLuaTypeHints);
        assert!(app.status.contains("未改动"), "{}", app.status);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// 组件菜单由注册表生成：类别齐全，且每个组件名都能被 `add_component` 认识。
    #[test]
    fn component_menu_comes_from_the_registry() {
        let groups = crate::panels::inspector::component_menu_groups();
        let categories: Vec<&str> = groups.iter().map(|(category, _)| *category).collect();
        for expected in ["变换与相机", "玩法", "渲染", "3D", "UI"] {
            assert!(categories.contains(&expected), "缺少类别 {expected}");
        }
        let names: Vec<&str> = groups
            .iter()
            .flat_map(|(_, names)| names.iter().copied())
            .collect();
        assert!(names.contains(&"Sprite"), "注册表里应有 Sprite");
        assert!(names.contains(&"Light"), "注册表里应有 Light");
        // 运行时切场景不销毁是**组件**（无载荷标记），不再由 Inspector 复选框写 metadata。
        assert!(
            names.contains(&rustlua_scene::scene::PERSISTENT_COMPONENT),
            "注册表里应有 Persistent 标记组件"
        );
        // 第 57 轮：变换与相机各只有**一个**组件，旧名已经从注册表删除，
        // 因此既不会作为可添加项出现，也不会在加载时被认出来。
        assert!(names.contains(&"Transform"), "注册表里应有统一的 Transform");
        assert!(names.contains(&"Camera"), "注册表里应有统一的 Camera");
        for legacy in ["Transform3D", "Camera3D", "Camera2D"] {
            assert!(
                !names.contains(&legacy),
                "旧名 {legacy} 不得作为可添加组件：{names:?}"
            );
        }
        let mut sorted = names.clone();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(sorted.len(), names.len(), "组件菜单不能有重复项");
    }

    /// "窗口 ▸ 主题"必须落盘到**注入的那份**用户设置，而不是真实的主目录。
    ///
    /// 这条要紧在菜单树里有一条"跟随系统"：任何"把所有菜单动作跑一遍"的门都会触发它，
    /// 落盘落错地方就等于把开发机的主题偏好改掉（门之间还会互相串味）。
    #[test]
    fn theme_menu_action_writes_to_the_injected_user_store() {
        let mut app = menu_test_app();
        let store = app.user_config_store().expect("注入的落点");
        let root = store.root().to_path_buf();
        assert!(
            root.starts_with(std::env::temp_dir()),
            "落点必须在临时目录里：{root:?}"
        );

        app.run_menu_action(MenuAction::SetThemeLight);
        let text = std::fs::read_to_string(store.config_path()).expect("主题应写进注入的那份设置");
        let value: serde_json::Value = serde_json::from_str(&text).expect("写出的应是 JSON");
        assert_eq!(value["appearance"]["theme"], "light", "写错了地方：{text}");
    }

    fn menu_test_app() -> EditorApp {
        let project = editor::ProjectInfo {
            root: std::env::temp_dir().join(format!("rustlua-menu-{}", crate::util::test_token())),
            version: "test".to_owned(),
            directories: Vec::new(),
        };
        let mut app = EditorApp::new(project, None, rustlua_infra::logging::LogSink::new(64));
        // 主题与改键是用户级设置，会落盘：门绝不能写真实的 `~/.rustlua/editor.json`
        //（`every_menu_action_is_executable_without_panicking` 会把整棵菜单走一遍，
        // 里面就有"窗口 ▸ 主题 ▸ 跟随系统"）。
        app.user_config = Some(editor::UserConfigStore::at(crate::util::temp_user_home(
            "menu",
        )));
        app
    }
}
