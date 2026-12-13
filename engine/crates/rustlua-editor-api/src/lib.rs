//! M92-08：编辑器插件 API（manifest、能力注册表、生命周期、权限与提案、版本与信任）。
//!
//! 这是**静态编译插件**的唯一契约层：叶子 crate（不依赖任何 workspace crate），
//! 编辑器依赖它，它不知道编辑器、场景或渲染的存在。v1 不承诺 Rust 动态 ABI；
//! 进程内 Rust 插件是受信代码，[`Permission`] 只约束**经插件通道**的读写，不是沙箱。
//!
//! 契约分五层，逐层都有机器判据（见 `docs/73-plugin-api.md`）：
//!
//! 1. **能力注册表**（[`Capability`] / [`PluginContext`]）：面板、菜单、命令、检查器段、
//!    导入器、工具面、Gizmo、发布步骤、Lua 模块、诊断窗口、可视化脚本节点、设置页；
//! 2. **生命周期**（[`PluginRegistry`]）：注册/加载/卸载/启停/事务式重载、依赖版本、
//!    资源锁、panic 隔离；
//! 3. **权限与提案**（[`Permission`] / [`FileProposal`] / [`ProposalQueue`] /
//!    [`commit_proposal`]）：写入项目只能"提案 → 校验 → 确认 → 原子提交"；
//! 4. **版本兼容**：ABI 版本、引擎版本范围、废弃窗口、摘要/签名、黑名单
//!    （[`PLUGIN_ABI_VERSION`] / [`TrustStore`] / [`TrustPolicy`]）；
//! 5. **可审计**：[`CapabilitySnapshot`]（确定性 JSON + 摘要）与 [`PluginEvent`]
//!    事件日志（可重放）。
//!
//! 面板/检查器/诊断窗口的回调只拿到 `&mut dyn PluginHost`（读宿主快照 + 提交
//! [`PluginAction`]），插件永远拿不到 `&mut EditorApp`。

mod digest;
mod proposal;
mod snapshot;
mod trust;
mod version;

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::panic::AssertUnwindSafe;

pub use digest::{
    Digest, digest_package, from_hex, hmac_sha256, hmac_sha256_hex, sha256, sha256_hex,
    signature_payload, to_hex,
};
pub use proposal::{
    CommitReport, FileProposal, MAX_PROPOSAL_BYTES, PathScope, PendingProposal, Permission,
    ProposalError, ProposalKind, ProposalQueue, ProposalState, ValidatedProposal, commit_proposal,
    normalize_proposal_path, read_scope_file, validate_proposal,
};
pub use snapshot::{
    CAPABILITY_SCHEMA_VERSION, CapabilitySnapshot, JOURNAL_FILE_NAME, PluginCapabilityEntry,
    PluginEvent, ReplayError, ReplayReport, SNAPSHOT_FILE_NAME, SnapshotError,
};
pub use trust::{
    DenyEntry, PluginSignature, TRUST_SCHEMA_VERSION, TrustError, TrustPolicy, TrustRequest,
    TrustStore, TrustVerdict, TrustedPlugin,
};
pub use version::{DependencySpec, Version, VersionReq};

/// 插件 ABI 版本。**v2（M92-08）** 在 v1 上加了：资源锁、依赖版本要求、工具面/Gizmo/
/// 发布步骤/Lua 模块/诊断窗口描述符、权限范围与提案、诊断窗口绘制回调、快照/事件。
/// 全部是**增量**：v1 插件迁移只需把 `api_version` 改成 2；不迁移的 v1 插件会被拒绝，
/// 诊断里写明迁移动作（见 [`PluginError::IncompatibleVersion`]）。
pub const PLUGIN_ABI_VERSION: u32 = 2;

/// v1 的旧名字。语义就是 ABI 版本；新代码用 [`PLUGIN_ABI_VERSION`]。
pub const PLUGIN_API_VERSION: u32 = PLUGIN_ABI_VERSION;

/// 本契约层对应的引擎版本（workspace 版本）。插件 manifest 的引擎范围按它比较。
pub const ENGINE_VERSION: &str = env!("CARGO_PKG_VERSION");

/// 插件声明要注册的能力。注册表只校验扩展点与声明的一一对应关系由宿主决定；
/// 声明本身用于诊断页、能力快照和"禁用后哪些入口应消失"。
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Capability {
    /// 工具面（外部工具/服务入口；v1 声明式，进快照与诊断）。
    Tool,
    Panel,
    MenuItem,
    Command,
    InspectorSection,
    AssetImporter,
    VisualScriptNode,
    SettingsPage,
    /// 场景视图 Gizmo（v1 声明式）。
    Gizmo,
    /// 发布流水线步骤（v1 声明式；真正执行要 `Publish` 权限，见 docs/73）。
    PublishStep,
    /// 注册到玩法 VM 的 Lua 模块（v1 声明式）。
    LuaModule,
    /// 插件诊断窗口（可挂绘制回调，宿主在插件诊断页里画）。
    DiagnosticsWindow,
}

impl Capability {
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Tool => "tool",
            Self::Panel => "panel",
            Self::MenuItem => "menu-item",
            Self::Command => "command",
            Self::InspectorSection => "inspector-section",
            Self::AssetImporter => "asset-importer",
            Self::VisualScriptNode => "visual-script-node",
            Self::SettingsPage => "settings-page",
            Self::Gizmo => "gizmo",
            Self::PublishStep => "publish-step",
            Self::LuaModule => "lua-module",
            Self::DiagnosticsWindow => "diagnostics-window",
        }
    }
}

/// 宿主给插件看的只读快照。插件不持有 `&mut EditorApp`，也不读文档内部结构。
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct HostSnapshot {
    pub project_root: Option<String>,
    pub scene_name: Option<String>,
    pub selected_entity: Option<u64>,
    pub entity_count: usize,
    pub resource_count: usize,
    pub playing: bool,
    /// 当前可见的插件面板 id（菜单/面板绘制据此显示开/关）。
    pub visible_panels: BTreeSet<String>,
}

/// 插件对编辑器的写入通道：宿主收集后在本帧末统一应用。
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PluginAction {
    SetStatus(String),
    SetPanelVisible {
        panel: String,
        visible: bool,
    },
    TogglePanel {
        panel: String,
    },
    /// 写项目**只能**走提案：宿主入队、用户确认后原子提交（见 [`ProposalQueue`]）。
    ProposeFile(FileProposal),
}

/// 插件宿主接口。只读状态走 [`PluginHost::snapshot`]，写操作一律 [`PluginHost::submit`]。
pub trait PluginHost {
    fn snapshot(&self) -> &HostSnapshot;
    fn submit(&mut self, action: PluginAction);

    /// 读取项目内文件（编辑器实现会按 `ProjectRead` + 路径范围校验）。
    ///
    /// 默认实现拒绝：第三方宿主不该因为"没实现"而意外给出任意读能力。
    fn read_project_file(&self, path: &str) -> Result<String, String> {
        Err(format!(
            "this host does not expose project reads (requested {path:?})"
        ))
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PluginManifest {
    pub id: String,
    pub name: String,
    /// semver 字符串（解析失败在注册期拒绝）。
    pub version: String,
    /// 作者自管的内容修订号；签名载荷包含它，改内容必须进位。
    pub revision: u32,
    pub api_version: u32,
    pub capabilities: BTreeSet<Capability>,
    pub permissions: BTreeSet<Permission>,
    /// 允许写入的项目内路径范围；为空 = 任何写入提案都会被拒。
    pub file_scopes: Vec<PathScope>,
    /// 必须先加载的插件及其版本要求（缺省 `*`）。
    pub dependencies: Vec<DependencySpec>,
    /// 允许运行的引擎版本范围。
    pub engine_requirement: VersionReq,
    /// 废弃窗口：`remove_after_engine` 之后拒绝加载（给出迁移诊断）。
    pub deprecation: Option<Deprecation>,
    /// 签名声明（外部插件用；见 [`TrustStore`]）。
    pub signature: Option<PluginSignature>,
    /// manifest 自报的包摘要；外部插件以宿主**计算**的摘要为准。
    pub digest: Option<Digest>,
}

/// 废弃窗口：说什么、从哪个引擎版本起彻底拒绝。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Deprecation {
    pub message: String,
    pub remove_after_engine: Option<Version>,
}

impl PluginManifest {
    #[must_use]
    pub fn new(id: impl Into<String>, name: impl Into<String>, version: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            version: version.into(),
            revision: 0,
            api_version: PLUGIN_ABI_VERSION,
            capabilities: BTreeSet::new(),
            permissions: BTreeSet::new(),
            file_scopes: Vec::new(),
            dependencies: Vec::new(),
            engine_requirement: VersionReq::parse(">=0.1.0").unwrap_or_else(VersionReq::any),
            deprecation: None,
            signature: None,
            digest: None,
        }
    }

    #[must_use]
    pub fn with_api_version(mut self, api_version: u32) -> Self {
        self.api_version = api_version;
        self
    }

    #[must_use]
    pub fn with_revision(mut self, revision: u32) -> Self {
        self.revision = revision;
        self
    }

    #[must_use]
    pub fn with_capability(mut self, capability: Capability) -> Self {
        self.capabilities.insert(capability);
        self
    }

    #[must_use]
    pub fn with_permission(mut self, permission: Permission) -> Self {
        self.permissions.insert(permission);
        self
    }

    #[must_use]
    pub fn with_path_scope(mut self, scope: PathScope) -> Self {
        self.file_scopes.push(scope);
        self
    }

    #[must_use]
    pub fn with_dependency(mut self, id: impl Into<String>) -> Self {
        self.dependencies.push(DependencySpec::new(id));
        self
    }

    #[must_use]
    pub fn with_dependency_spec(mut self, dependency: DependencySpec) -> Self {
        self.dependencies.push(dependency);
        self
    }

    #[must_use]
    pub fn with_engine_requirement(mut self, requirement: VersionReq) -> Self {
        self.engine_requirement = requirement;
        self
    }

    #[must_use]
    pub fn with_deprecation(mut self, deprecation: Deprecation) -> Self {
        self.deprecation = Some(deprecation);
        self
    }

    #[must_use]
    pub fn with_signature(mut self, signature: PluginSignature) -> Self {
        self.signature = Some(signature);
        self
    }

    #[must_use]
    pub fn with_digest(mut self, digest: Digest) -> Self {
        self.digest = Some(digest);
        self
    }

    /// 解析版本字段；注册期已经校验过，这里只给内部使用。
    fn parsed_version(&self) -> Option<Version> {
        Version::parse(&self.version)
    }
}

/// 面板描述。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PanelDescriptor {
    pub id: String,
    pub title: String,
    pub default_dock: Option<String>,
}

impl PanelDescriptor {
    #[must_use]
    pub fn new(id: impl Into<String>, title: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            default_dock: None,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MenuItemDescriptor {
    pub menu: String,
    pub id: String,
    pub title: String,
    pub command: Option<String>,
}

impl MenuItemDescriptor {
    #[must_use]
    pub fn new(menu: impl Into<String>, id: impl Into<String>, title: impl Into<String>) -> Self {
        Self {
            menu: menu.into(),
            id: id.into(),
            title: title.into(),
            command: None,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CommandDescriptor {
    pub id: String,
    pub title: String,
    pub shortcut: Option<String>,
}

impl CommandDescriptor {
    #[must_use]
    pub fn new(id: impl Into<String>, title: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            shortcut: None,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct InspectorSectionDescriptor {
    pub id: String,
    pub title: String,
}

impl InspectorSectionDescriptor {
    #[must_use]
    pub fn new(id: impl Into<String>, title: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ImporterDescriptor {
    pub id: String,
    /// 小写扩展名，不含点（`png`、`anim`）。
    pub extensions: Vec<String>,
}

impl ImporterDescriptor {
    #[must_use]
    pub fn new(id: impl Into<String>, extensions: Vec<String>) -> Self {
        Self {
            id: id.into(),
            extensions,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct VisualScriptNodeDescriptor {
    pub kind: String,
    pub title: String,
}

impl VisualScriptNodeDescriptor {
    #[must_use]
    pub fn new(kind: impl Into<String>, title: impl Into<String>) -> Self {
        Self {
            kind: kind.into(),
            title: title.into(),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SettingsPageDescriptor {
    pub id: String,
    pub title: String,
}

impl SettingsPageDescriptor {
    #[must_use]
    pub fn new(id: impl Into<String>, title: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
        }
    }
}

/// 工具面条目（v1 声明式：进快照/诊断，AI/MCP 工具面按它登记外部工具）。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ToolDescriptor {
    pub id: String,
    pub title: String,
    pub description: String,
    /// `true` = 只读工具（不写项目）；写工具需要 `ProjectSuggest`/`ProjectWrite`。
    pub read_only: bool,
}

impl ToolDescriptor {
    #[must_use]
    pub fn new(id: impl Into<String>, title: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            description: String::new(),
            read_only: true,
        }
    }

    #[must_use]
    pub fn with_description(mut self, description: impl Into<String>) -> Self {
        self.description = description.into();
        self
    }

    #[must_use]
    pub fn write(mut self) -> Self {
        self.read_only = false;
        self
    }
}

/// 场景视图 Gizmo（v1 声明式：快照/诊断里列出，宿主按 id 决定是否启用绘制）。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GizmoDescriptor {
    pub id: String,
    pub title: String,
    /// 只在该场景生效；`None` = 所有场景。
    pub scene: Option<String>,
}

impl GizmoDescriptor {
    #[must_use]
    pub fn new(id: impl Into<String>, title: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            scene: None,
        }
    }
}

/// 发布步骤（v1 声明式）。`order` 相同时按 id 排序，保证快照稳定。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PublishStepDescriptor {
    pub id: String,
    pub title: String,
    pub order: u32,
}

impl PublishStepDescriptor {
    #[must_use]
    pub fn new(id: impl Into<String>, title: impl Into<String>, order: u32) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            order,
        }
    }
}

/// Lua 模块声明（v1 声明式）：模块名 + 函数名清单。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LuaModuleDescriptor {
    pub name: String,
    pub functions: Vec<String>,
}

impl LuaModuleDescriptor {
    #[must_use]
    pub fn new(name: impl Into<String>, functions: Vec<String>) -> Self {
        Self {
            name: name.into(),
            functions,
        }
    }
}

/// 插件诊断窗口。可挂绘制回调；宿主在「插件诊断」页里画（与面板一样只拿 `PluginHost`）。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DiagnosticsWindowDescriptor {
    pub id: String,
    pub title: String,
}

impl DiagnosticsWindowDescriptor {
    #[must_use]
    pub fn new(id: impl Into<String>, title: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
        }
    }
}

/// 资源锁模式。共享锁之间兼容；独占锁与任何同资源锁冲突。
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum LockMode {
    Shared,
    Exclusive,
}

impl LockMode {
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Shared => "shared",
            Self::Exclusive => "exclusive",
        }
    }
}

/// 插件在加载期声明的资源锁（`scene:main`、`file:data/items.lua`、`importer:rlstats`…）。
/// 锁随上下文卸载而释放；冲突在加载期拒绝，不做运行期抢占。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ResourceLock {
    pub resource: String,
    pub mode: LockMode,
}

impl ResourceLock {
    #[must_use]
    pub fn new(resource: impl Into<String>, mode: LockMode) -> Self {
        Self {
            resource: resource.into(),
            mode,
        }
    }

    #[must_use]
    pub fn label(&self) -> String {
        format!("{}:{}", self.mode.label(), self.resource)
    }
}

/// 一次 `register` 期间插件登记的扩展点。卸载时整份替换，宿主据此移除入口。
///
/// 回调不能 `Clone`/`Debug`，因此上下文只实现 `Default`；描述符本身仍是可比较的纯数据。
#[derive(Default)]
pub struct PluginContext {
    panels: Vec<PanelDescriptor>,
    menu_items: Vec<MenuItemDescriptor>,
    commands: Vec<CommandDescriptor>,
    inspector_sections: Vec<InspectorSectionDescriptor>,
    asset_importers: Vec<ImporterDescriptor>,
    visual_script_nodes: Vec<VisualScriptNodeDescriptor>,
    settings_pages: Vec<SettingsPageDescriptor>,
    tools: Vec<ToolDescriptor>,
    gizmos: Vec<GizmoDescriptor>,
    publish_steps: Vec<PublishStepDescriptor>,
    lua_modules: Vec<LuaModuleDescriptor>,
    diagnostics_windows: Vec<DiagnosticsWindowDescriptor>,
    locks: Vec<ResourceLock>,
    panel_draws: BTreeMap<String, PanelDraw>,
    command_handlers: BTreeMap<String, CommandHandler>,
    inspector_draws: BTreeMap<String, PanelDraw>,
    diagnostics_draws: BTreeMap<String, PanelDraw>,
}

type PanelDraw = Box<dyn FnMut(&mut egui::Ui, &mut dyn PluginHost)>;
type CommandHandler = Box<dyn FnMut(&mut dyn PluginHost)>;
type PanelDrawRef<'a> = &'a mut (dyn FnMut(&mut egui::Ui, &mut dyn PluginHost) + 'static);
type CommandHandlerRef<'a> = &'a mut (dyn FnMut(&mut dyn PluginHost) + 'static);

impl PluginContext {
    pub fn panel(&mut self, descriptor: PanelDescriptor) {
        self.panels.push(descriptor);
    }

    pub fn menu_item(&mut self, descriptor: MenuItemDescriptor) {
        self.menu_items.push(descriptor);
    }

    pub fn command(&mut self, descriptor: CommandDescriptor) {
        self.commands.push(descriptor);
    }

    pub fn inspector_section(&mut self, descriptor: InspectorSectionDescriptor) {
        self.inspector_sections.push(descriptor);
    }

    pub fn asset_importer(&mut self, descriptor: ImporterDescriptor) {
        self.asset_importers.push(descriptor);
    }

    pub fn visual_script_node(&mut self, descriptor: VisualScriptNodeDescriptor) {
        self.visual_script_nodes.push(descriptor);
    }

    pub fn settings_page(&mut self, descriptor: SettingsPageDescriptor) {
        self.settings_pages.push(descriptor);
    }

    pub fn tool(&mut self, descriptor: ToolDescriptor) {
        self.tools.push(descriptor);
    }

    pub fn gizmo(&mut self, descriptor: GizmoDescriptor) {
        self.gizmos.push(descriptor);
    }

    pub fn publish_step(&mut self, descriptor: PublishStepDescriptor) {
        self.publish_steps.push(descriptor);
    }

    pub fn lua_module(&mut self, descriptor: LuaModuleDescriptor) {
        self.lua_modules.push(descriptor);
    }

    pub fn diagnostics_window(&mut self, descriptor: DiagnosticsWindowDescriptor) {
        self.diagnostics_windows.push(descriptor);
    }

    /// 声明资源锁。加载期由注册表检查冲突；卸载时随上下文一起释放。
    pub fn lock(&mut self, resource: impl Into<String>, mode: LockMode) {
        self.locks.push(ResourceLock::new(resource, mode));
    }

    /// 为已声明的面板挂绘制回调。`panel_id` 必须在同一上下文里 `panel()` 过。
    pub fn panel_draw(
        &mut self,
        panel_id: impl Into<String>,
        draw: impl FnMut(&mut egui::Ui, &mut dyn PluginHost) + 'static,
    ) {
        self.panel_draws.insert(panel_id.into(), Box::new(draw));
    }

    /// 为已声明的检查器段挂绘制回调（只在有选中实体时由 Inspector 调用）。
    pub fn inspector_section_draw(
        &mut self,
        section_id: impl Into<String>,
        draw: impl FnMut(&mut egui::Ui, &mut dyn PluginHost) + 'static,
    ) {
        self.inspector_draws
            .insert(section_id.into(), Box::new(draw));
    }

    /// 为已声明的诊断窗口挂绘制回调（由插件诊断页调用）。
    pub fn diagnostics_window_draw(
        &mut self,
        window_id: impl Into<String>,
        draw: impl FnMut(&mut egui::Ui, &mut dyn PluginHost) + 'static,
    ) {
        self.diagnostics_draws
            .insert(window_id.into(), Box::new(draw));
    }

    /// 为已声明的命令挂执行回调。菜单条目点击、命令面板与诊断页“运行”都走这里。
    pub fn command_handler(
        &mut self,
        command_id: impl Into<String>,
        handler: impl FnMut(&mut dyn PluginHost) + 'static,
    ) {
        self.command_handlers
            .insert(command_id.into(), Box::new(handler));
    }

    pub(crate) fn panel_draw_for(&mut self, id: &str) -> Option<PanelDrawRef<'_>> {
        self.panel_draws.get_mut(id).map(Box::as_mut)
    }

    pub(crate) fn command_handler_for(&mut self, id: &str) -> Option<CommandHandlerRef<'_>> {
        self.command_handlers.get_mut(id).map(Box::as_mut)
    }

    pub(crate) fn inspector_draw_for(&mut self, id: &str) -> Option<PanelDrawRef<'_>> {
        self.inspector_draws.get_mut(id).map(Box::as_mut)
    }

    pub(crate) fn diagnostics_draw_for(&mut self, id: &str) -> Option<PanelDrawRef<'_>> {
        self.diagnostics_draws.get_mut(id).map(Box::as_mut)
    }

    pub(crate) fn panel_draw_ids(&self) -> impl Iterator<Item = &str> {
        self.panel_draws.keys().map(String::as_str)
    }

    pub(crate) fn command_handler_ids(&self) -> impl Iterator<Item = &str> {
        self.command_handlers.keys().map(String::as_str)
    }

    pub(crate) fn inspector_draw_ids(&self) -> impl Iterator<Item = &str> {
        self.inspector_draws.keys().map(String::as_str)
    }

    pub(crate) fn diagnostics_draw_ids(&self) -> impl Iterator<Item = &str> {
        self.diagnostics_draws.keys().map(String::as_str)
    }

    #[must_use]
    pub fn panels(&self) -> &[PanelDescriptor] {
        &self.panels
    }

    #[must_use]
    pub fn menu_items(&self) -> &[MenuItemDescriptor] {
        &self.menu_items
    }

    #[must_use]
    pub fn commands(&self) -> &[CommandDescriptor] {
        &self.commands
    }

    #[must_use]
    pub fn inspector_sections(&self) -> &[InspectorSectionDescriptor] {
        &self.inspector_sections
    }

    #[must_use]
    pub fn asset_importers(&self) -> &[ImporterDescriptor] {
        &self.asset_importers
    }

    #[must_use]
    pub fn visual_script_nodes(&self) -> &[VisualScriptNodeDescriptor] {
        &self.visual_script_nodes
    }

    #[must_use]
    pub fn settings_pages(&self) -> &[SettingsPageDescriptor] {
        &self.settings_pages
    }

    #[must_use]
    pub fn tools(&self) -> &[ToolDescriptor] {
        &self.tools
    }

    #[must_use]
    pub fn gizmos(&self) -> &[GizmoDescriptor] {
        &self.gizmos
    }

    #[must_use]
    pub fn publish_steps(&self) -> &[PublishStepDescriptor] {
        &self.publish_steps
    }

    #[must_use]
    pub fn lua_modules(&self) -> &[LuaModuleDescriptor] {
        &self.lua_modules
    }

    #[must_use]
    pub fn diagnostics_windows(&self) -> &[DiagnosticsWindowDescriptor] {
        &self.diagnostics_windows
    }

    #[must_use]
    pub fn locks(&self) -> &[ResourceLock] {
        &self.locks
    }

    pub(crate) fn clear(&mut self) {
        *self = Self::default();
    }
}

/// 静态编译插件。`manifest` 只应描述元数据；扩展点必须在 `register` 里登记，
/// 这样禁用/重新加载时上下文可以整份重建。
pub trait EditorPlugin {
    fn manifest(&self) -> PluginManifest;
    fn register(&mut self, _context: &mut PluginContext) {}
    fn on_load(&mut self) -> Result<(), PluginError> {
        Ok(())
    }
    fn on_unload(&mut self) -> Result<(), PluginError> {
        Ok(())
    }
}

/// 插件来源：编译进编辑器的插件不需要包摘要；外部包必须经信任库判定。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PluginOrigin {
    Builtin,
    External,
}

impl PluginOrigin {
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Builtin => "builtin",
            Self::External => "external",
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PluginError {
    Duplicate(String),
    Missing(String),
    InvalidManifest {
        plugin: String,
        reason: String,
    },
    /// `register` 登记的扩展点冲突或自相矛盾（空 id/跨插件重名/回调无声明/锁冲突）。
    Context {
        plugin: String,
        reason: String,
    },
    IncompatibleVersion {
        plugin: String,
        found: u32,
    },
    IncompatibleEngine {
        plugin: String,
        required: String,
        actual: String,
    },
    Removed {
        plugin: String,
        message: String,
    },
    MissingDependency {
        plugin: String,
        dependency: String,
    },
    DependencyVersionMismatch {
        plugin: String,
        dependency: String,
        required: String,
        found: String,
    },
    DependencyCycle {
        plugin: String,
    },
    HasDependents {
        plugin: String,
        dependents: Vec<String>,
    },
    /// 信任库判定失败（黑名单、缺摘要、未信任、签名不符）——`reason` 带可操作细节。
    Trust {
        plugin: String,
        reason: String,
    },
    Disabled(String),
    Load(String),
    Unload(String),
    Panicked(String),
}

impl fmt::Display for PluginError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Duplicate(id) => write!(formatter, "plugin {id:?} is already registered"),
            Self::Missing(id) => write!(formatter, "plugin {id:?} is not registered"),
            Self::InvalidManifest { plugin, reason } => {
                write!(
                    formatter,
                    "plugin {plugin:?} has an invalid manifest: {reason}"
                )
            }
            Self::Context { plugin, reason } => {
                write!(
                    formatter,
                    "plugin {plugin:?} registered conflicting extensions: {reason}"
                )
            }
            Self::IncompatibleVersion { plugin, found } if *found < PLUGIN_ABI_VERSION => write!(
                formatter,
                "plugin {plugin:?} uses API v{found}; editor requires v{PLUGIN_ABI_VERSION}. \
                 Migrate: set api_version = {PLUGIN_ABI_VERSION} (v2 only adds fields; v1 plugins \
                 keep compiling)"
            ),
            Self::IncompatibleVersion { plugin, found } => write!(
                formatter,
                "plugin {plugin:?} uses API v{found}, newer than editor v{PLUGIN_ABI_VERSION}; \
                 upgrade the editor or pin the plugin to ABI v{PLUGIN_ABI_VERSION}"
            ),
            Self::IncompatibleEngine {
                plugin,
                required,
                actual,
            } => write!(
                formatter,
                "plugin {plugin:?} requires engine {required} but this editor is {actual}"
            ),
            Self::Removed { plugin, message } => {
                write!(formatter, "plugin {plugin:?} was removed: {message}")
            }
            Self::MissingDependency { plugin, dependency } => {
                write!(
                    formatter,
                    "plugin {plugin:?} depends on missing plugin {dependency:?}"
                )
            }
            Self::DependencyVersionMismatch {
                plugin,
                dependency,
                required,
                found,
            } => write!(
                formatter,
                "plugin {plugin:?} requires {dependency} {required}, but v{found} is registered"
            ),
            Self::DependencyCycle { plugin } => {
                write!(formatter, "plugin dependency cycle at {plugin:?}")
            }
            Self::HasDependents { plugin, dependents } => write!(
                formatter,
                "plugin {plugin:?} is required by loaded plugins {dependents:?}"
            ),
            Self::Trust { plugin, reason } => {
                write!(
                    formatter,
                    "plugin {plugin:?} failed the trust check: {reason}"
                )
            }
            Self::Disabled(id) => write!(formatter, "plugin {id:?} is disabled"),
            Self::Load(id) => write!(formatter, "plugin {id:?} failed to load"),
            Self::Unload(id) => write!(formatter, "plugin {id:?} failed to unload"),
            Self::Panicked(id) => write!(formatter, "plugin {id:?} panicked"),
        }
    }
}

impl std::error::Error for PluginError {}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PluginStatus {
    pub id: String,
    pub name: String,
    pub version: String,
    pub revision: u32,
    pub api_version: u32,
    pub capabilities: Vec<Capability>,
    pub permissions: Vec<Permission>,
    pub file_scopes: Vec<String>,
    pub enabled: bool,
    pub loaded: bool,
    pub origin: PluginOrigin,
    pub digest: Option<Digest>,
    pub signed: bool,
    pub trusted: bool,
    pub resource_locks: Vec<ResourceLock>,
    pub deprecation: Option<String>,
    pub error: Option<String>,
}

impl PluginStatus {
    /// 诊断页要显示的"来源"标签：内置 / 外部+摘要 / 未签名。
    #[must_use]
    pub fn trust_label(&self) -> String {
        match (self.origin, self.digest) {
            (PluginOrigin::Builtin, _) => "内置".to_owned(),
            (PluginOrigin::External, Some(digest)) if self.signed && self.trusted => {
                format!("外部·已签名·已信任（{}）", digest.short())
            }
            (PluginOrigin::External, Some(digest)) if self.signed => {
                format!("外部·已签名·未信任（{}）", digest.short())
            }
            (PluginOrigin::External, Some(digest)) => {
                format!("外部·未签名（{}）", digest.short())
            }
            (PluginOrigin::External, None) => "外部·无摘要".to_owned(),
        }
    }
}

struct RegisteredPlugin {
    plugin: Box<dyn EditorPlugin>,
    manifest: PluginManifest,
    context: PluginContext,
    enabled: bool,
    loaded: bool,
    origin: PluginOrigin,
    digest: Option<Digest>,
    signed: bool,
    trusted: bool,
    error: Option<String>,
}

#[derive(Default)]
struct TakenExtensions {
    panels: BTreeSet<String>,
    commands: BTreeSet<String>,
    inspector_sections: BTreeSet<String>,
    importer_extensions: BTreeSet<String>,
    node_kinds: BTreeSet<String>,
    tools: BTreeSet<String>,
    gizmos: BTreeSet<String>,
    publish_steps: BTreeSet<String>,
    lua_modules: BTreeSet<String>,
    diagnostics_windows: BTreeSet<String>,
    settings_pages: BTreeSet<String>,
    /// resource → (mode, owner plugin)。
    locks: BTreeMap<String, (LockMode, String)>,
}

/// 插件注册表：manifest 校验、依赖顺序与版本、信任判定、启用/禁用、资源锁、
/// 事务式重载、panic 隔离、能力快照与事件日志。
pub struct PluginRegistry {
    plugins: BTreeMap<String, RegisteredPlugin>,
    events: Vec<PluginEvent>,
    engine_version: Version,
    trust: TrustStore,
    policy: TrustPolicy,
}

impl Default for PluginRegistry {
    fn default() -> Self {
        Self {
            plugins: BTreeMap::new(),
            events: Vec::new(),
            engine_version: Version::parse(ENGINE_VERSION).unwrap_or_else(|| Version::new(0, 1, 0)),
            trust: TrustStore::empty(),
            policy: TrustPolicy::AllowUnsigned,
        }
    }
}

impl PluginRegistry {
    /// 引擎版本（默认取本 crate 的 workspace 版本；测试可覆写）。
    #[must_use]
    pub fn with_engine_version(mut self, version: Version) -> Self {
        self.engine_version = version;
        self
    }

    #[must_use]
    pub fn with_trust_store(mut self, trust: TrustStore) -> Self {
        self.trust = trust;
        self
    }

    /// 运行期替换信任库（编辑器启动时读 `plugins/registry` 用）。
    pub fn set_trust_store(&mut self, trust: TrustStore) {
        self.trust = trust;
    }

    /// 外部插件的信任策略（内置插件始终走 [`TrustPolicy::AllowUnsigned`]）。
    #[must_use]
    pub fn with_trust_policy(mut self, policy: TrustPolicy) -> Self {
        self.policy = policy;
        self
    }

    /// 运行期设置外部插件信任策略。
    pub fn set_trust_policy(&mut self, policy: TrustPolicy) {
        self.policy = policy;
    }

    #[must_use]
    pub fn engine_version(&self) -> Version {
        self.engine_version
    }

    #[must_use]
    pub fn trust_store(&self) -> &TrustStore {
        &self.trust
    }

    /// 注册内置插件（编译进二进制，不受摘要要求约束；黑名单仍生效）。
    pub fn register(&mut self, plugin: Box<dyn EditorPlugin>) -> Result<String, PluginError> {
        self.register_with(plugin, PluginOrigin::Builtin, None)
    }

    /// 注册外部插件包：`package_digest` 由宿主对包目录计算（不要信 manifest 自报的摘要）。
    pub fn register_external(
        &mut self,
        plugin: Box<dyn EditorPlugin>,
        package_digest: Digest,
    ) -> Result<String, PluginError> {
        self.register_with(plugin, PluginOrigin::External, Some(package_digest))
    }

    fn register_with(
        &mut self,
        plugin: Box<dyn EditorPlugin>,
        origin: PluginOrigin,
        package_digest: Option<Digest>,
    ) -> Result<String, PluginError> {
        let manifest = plugin.manifest();
        validate_manifest(&manifest, self.engine_version)?;
        if self.plugins.contains_key(&manifest.id) {
            return Err(PluginError::Duplicate(manifest.id));
        }

        let version = manifest
            .parsed_version()
            .ok_or_else(|| PluginError::InvalidManifest {
                plugin: manifest.id.clone(),
                reason: format!("version {:?} is not semver", manifest.version),
            })?;
        let digest = package_digest.or(manifest.digest);
        let request = TrustRequest {
            id: &manifest.id,
            version,
            abi_version: manifest.api_version,
            revision: manifest.revision,
            digest,
            signature: manifest.signature.as_ref(),
        };
        let policy = match origin {
            PluginOrigin::Builtin => TrustPolicy::AllowUnsigned,
            PluginOrigin::External => self.policy,
        };
        let verdict = self
            .trust
            .verify(&request, policy)
            .map_err(|error| PluginError::Trust {
                plugin: manifest.id.clone(),
                reason: error.to_string(),
            })?;

        let id = manifest.id.clone();
        self.events.push(PluginEvent::Registered {
            id: id.clone(),
            version: manifest.version.clone(),
            revision: manifest.revision,
            origin: origin.label().to_owned(),
        });
        self.plugins.insert(
            id.clone(),
            RegisteredPlugin {
                plugin,
                manifest,
                context: PluginContext::default(),
                enabled: true,
                loaded: false,
                origin,
                digest: verdict.digest,
                signed: verdict.signed,
                trusted: verdict.trusted,
                error: None,
            },
        );
        Ok(id)
    }

    /// 按依赖顺序加载；依赖缺失、版本不满足或成环都会拒绝，且不改变任何插件状态。
    pub fn load(&mut self, id: &str) -> Result<(), PluginError> {
        self.load_with_dependencies(id, &mut Vec::new())
    }

    fn load_with_dependencies(
        &mut self,
        id: &str,
        stack: &mut Vec<String>,
    ) -> Result<(), PluginError> {
        if stack.iter().any(|active| active == id) {
            return Err(PluginError::DependencyCycle {
                plugin: id.to_owned(),
            });
        }
        let (enabled, loaded, dependencies) = {
            let entry = self
                .plugins
                .get(id)
                .ok_or_else(|| PluginError::Missing(id.to_owned()))?;
            (
                entry.enabled,
                entry.loaded,
                entry.manifest.dependencies.clone(),
            )
        };
        if !enabled {
            return Err(PluginError::Disabled(id.to_owned()));
        }
        if loaded {
            return Ok(());
        }
        stack.push(id.to_owned());
        let dependencies_result = (|| {
            for dependency in dependencies {
                let found = self.plugins.get(&dependency.id).ok_or_else(|| {
                    PluginError::MissingDependency {
                        plugin: id.to_owned(),
                        dependency: dependency.id.clone(),
                    }
                })?;
                let found_version = found.manifest.parsed_version().ok_or_else(|| {
                    PluginError::InvalidManifest {
                        plugin: dependency.id.clone(),
                        reason: "version is not semver".to_owned(),
                    }
                })?;
                if !dependency.requirement.matches(found_version) {
                    return Err(PluginError::DependencyVersionMismatch {
                        plugin: id.to_owned(),
                        dependency: dependency.id.clone(),
                        required: dependency.requirement.to_string(),
                        found: found_version.to_string(),
                    });
                }
                self.load_with_dependencies(&dependency.id, stack)?;
            }
            Ok(())
        })();
        stack.pop();
        dependencies_result?;

        let taken = self.taken_extensions(id);
        // 借用在块内结束：失败事件要在 release 之后才能 push，否则与 `entry` 的可变借用冲突。
        let outcome: Result<(), (PluginError, String)> = {
            let entry = self.plugins.get_mut(id).expect("加载前已确认插件存在");
            entry.context.clear();
            entry.error = None;
            if std::panic::catch_unwind(AssertUnwindSafe(|| {
                entry.plugin.register(&mut entry.context);
            }))
            .is_err()
            {
                entry.error = Some("panicked during register".to_owned());
                entry.context.clear();
                Err((
                    PluginError::Panicked(id.to_owned()),
                    "panicked during register".to_owned(),
                ))
            } else if let Err(reason) = validate_context(&entry.context, &taken) {
                entry.error = Some(reason.clone());
                entry.context.clear();
                Err((
                    PluginError::Context {
                        plugin: id.to_owned(),
                        reason: reason.clone(),
                    },
                    reason,
                ))
            } else {
                match std::panic::catch_unwind(AssertUnwindSafe(|| entry.plugin.on_load())) {
                    Ok(Ok(())) => {
                        entry.loaded = true;
                        Ok(())
                    }
                    Ok(Err(error)) => {
                        entry.error = Some(error.to_string());
                        entry.context.clear();
                        Err((PluginError::Load(id.to_owned()), error.to_string()))
                    }
                    Err(_) => {
                        entry.error = Some("panicked during load".to_owned());
                        entry.context.clear();
                        Err((
                            PluginError::Panicked(id.to_owned()),
                            "panicked during load".to_owned(),
                        ))
                    }
                }
            }
        };
        match outcome {
            Ok(()) => {
                self.events.push(PluginEvent::Loaded { id: id.to_owned() });
                Ok(())
            }
            Err((error, message)) => {
                self.record_failed(id, &message);
                Err(error)
            }
        }
    }

    fn record_failed(&mut self, id: &str, error: &str) {
        self.events.push(PluginEvent::LoadFailed {
            id: id.to_owned(),
            error: error.to_owned(),
        });
    }

    /// 已加载插件占用的扩展点 id（跨插件冲突检测用；`exclude` 是当前插件自己）。
    fn taken_extensions(&self, exclude: &str) -> TakenExtensions {
        let mut taken = TakenExtensions::default();
        for (id, entry) in &self.plugins {
            if id == exclude || !entry.loaded {
                continue;
            }
            let context = &entry.context;
            taken
                .panels
                .extend(context.panels().iter().map(|panel| panel.id.clone()));
            taken
                .commands
                .extend(context.commands().iter().map(|command| command.id.clone()));
            taken.inspector_sections.extend(
                context
                    .inspector_sections()
                    .iter()
                    .map(|section| section.id.clone()),
            );
            for importer in context.asset_importers() {
                taken
                    .importer_extensions
                    .extend(importer.extensions.iter().cloned());
            }
            taken.node_kinds.extend(
                context
                    .visual_script_nodes()
                    .iter()
                    .map(|node| node.kind.clone()),
            );
            taken
                .tools
                .extend(context.tools().iter().map(|tool| tool.id.clone()));
            taken
                .gizmos
                .extend(context.gizmos().iter().map(|gizmo| gizmo.id.clone()));
            taken
                .publish_steps
                .extend(context.publish_steps().iter().map(|step| step.id.clone()));
            taken.lua_modules.extend(
                context
                    .lua_modules()
                    .iter()
                    .map(|module| module.name.clone()),
            );
            taken.diagnostics_windows.extend(
                context
                    .diagnostics_windows()
                    .iter()
                    .map(|window| window.id.clone()),
            );
            taken
                .settings_pages
                .extend(context.settings_pages().iter().map(|page| page.id.clone()));
            for lock in context.locks() {
                taken
                    .locks
                    .entry(lock.resource.clone())
                    .or_insert((lock.mode, id.clone()));
            }
        }
        taken
    }

    /// 卸载成功后清空上下文（面板/菜单/命令/锁随之消失）。仍有已加载插件依赖它时拒绝。
    pub fn unload(&mut self, id: &str) -> Result<(), PluginError> {
        let dependents: Vec<String> = self
            .plugins
            .iter()
            .filter(|(candidate, entry)| {
                entry.loaded
                    && *candidate != id
                    && entry.manifest.dependencies.iter().any(|dep| dep.id == id)
            })
            .map(|(candidate, _)| candidate.clone())
            .collect();
        if !dependents.is_empty() {
            return Err(PluginError::HasDependents {
                plugin: id.to_owned(),
                dependents,
            });
        }
        let outcome = {
            let Some(entry) = self.plugins.get_mut(id) else {
                return Err(PluginError::Missing(id.to_owned()));
            };
            if !entry.loaded {
                entry.context.clear();
                entry.error = None;
                Ok(())
            } else {
                match std::panic::catch_unwind(AssertUnwindSafe(|| entry.plugin.on_unload())) {
                    Ok(Ok(())) => {
                        entry.loaded = false;
                        entry.context.clear();
                        Ok(())
                    }
                    Ok(Err(error)) => {
                        entry.error = Some(error.to_string());
                        Err(PluginError::Unload(id.to_owned()))
                    }
                    Err(_) => {
                        entry.error = Some("panicked during unload".to_owned());
                        Err(PluginError::Panicked(id.to_owned()))
                    }
                }
            }
        };
        if outcome.is_ok() {
            self.events
                .push(PluginEvent::Unloaded { id: id.to_owned() });
        }
        outcome
    }

    /// 禁用先卸载；启用会立即加载（依赖未满足时返回错误，但保持启用状态）。
    pub fn set_enabled(&mut self, id: &str, enabled: bool) -> Result<(), PluginError> {
        let current = self
            .plugins
            .get(id)
            .ok_or_else(|| PluginError::Missing(id.to_owned()))?
            .enabled;
        if current == enabled {
            return if enabled { self.load(id) } else { Ok(()) };
        }
        if !enabled {
            self.unload(id)?;
            self.plugins
                .get_mut(id)
                .expect("卸载前已确认插件存在")
                .enabled = false;
            self.events
                .push(PluginEvent::Disabled { id: id.to_owned() });
            return Ok(());
        }
        self.plugins
            .get_mut(id)
            .expect("设置前已确认插件存在")
            .enabled = true;
        self.events.push(PluginEvent::Enabled { id: id.to_owned() });
        self.load(id)
    }

    /// **事务式**重载：先在临时上下文里跑一遍 `register` 并校验冲突，全部通过才卸载旧
    /// 上下文。新版本 register panic / 扩展点冲突时，旧上下文原地保留（插件继续可用）。
    ///
    /// `on_load` 的副作用（例如往全局可视化脚本表注册节点）**不能回滚**；若它失败/panic，
    /// 插件进入未加载状态并记录错误——这一点与 [`Self::load`] 一致，文档里写明。
    pub fn reload(&mut self, id: &str) -> Result<(), PluginError> {
        if !self.is_loaded(id) {
            return self.load(id);
        }
        let taken = self.taken_extensions(id);
        let outcome: Result<(), (PluginError, String)> = {
            let entry = self
                .plugins
                .get_mut(id)
                .ok_or_else(|| PluginError::Missing(id.to_owned()))?;
            let mut staged = PluginContext::default();
            let stage_result = std::panic::catch_unwind(AssertUnwindSafe(|| {
                entry.plugin.register(&mut staged);
            }));
            if stage_result.is_err() {
                entry.error = Some("panicked during reload register".to_owned());
                Err((
                    PluginError::Panicked(id.to_owned()),
                    "panicked during reload register".to_owned(),
                ))
            } else if let Err(reason) = validate_context(&staged, &taken) {
                entry.error = Some(format!("reload rejected: {reason}"));
                Err((
                    PluginError::Context {
                        plugin: id.to_owned(),
                        reason: reason.clone(),
                    },
                    reason,
                ))
            } else {
                let unload_result =
                    std::panic::catch_unwind(AssertUnwindSafe(|| entry.plugin.on_unload()));
                match unload_result {
                    Ok(Ok(())) => {
                        entry.context = staged;
                        entry.error = None;
                        match std::panic::catch_unwind(AssertUnwindSafe(|| entry.plugin.on_load()))
                        {
                            Ok(Ok(())) => {
                                entry.loaded = true;
                                Ok(())
                            }
                            Ok(Err(error)) => {
                                entry.error = Some(error.to_string());
                                entry.context.clear();
                                entry.loaded = false;
                                Err((PluginError::Load(id.to_owned()), error.to_string()))
                            }
                            Err(_) => {
                                entry.error = Some("panicked during reload load".to_owned());
                                entry.context.clear();
                                entry.loaded = false;
                                Err((
                                    PluginError::Panicked(id.to_owned()),
                                    "panicked during reload load".to_owned(),
                                ))
                            }
                        }
                    }
                    Ok(Err(error)) => {
                        entry.error = Some(error.to_string());
                        Err((PluginError::Unload(id.to_owned()), error.to_string()))
                    }
                    Err(_) => {
                        entry.error = Some("panicked during reload unload".to_owned());
                        Err((
                            PluginError::Panicked(id.to_owned()),
                            "panicked during reload unload".to_owned(),
                        ))
                    }
                }
            }
        };
        match outcome {
            Ok(()) => {
                self.events
                    .push(PluginEvent::Unloaded { id: id.to_owned() });
                self.events.push(PluginEvent::Loaded { id: id.to_owned() });
                Ok(())
            }
            Err((error, message)) => {
                self.record_failed(id, &message);
                Err(error)
            }
        }
    }

    #[must_use]
    pub fn is_loaded(&self, id: &str) -> bool {
        self.plugins.get(id).is_some_and(|entry| entry.loaded)
    }

    #[must_use]
    pub fn is_enabled(&self, id: &str) -> bool {
        self.plugins.get(id).is_some_and(|entry| entry.enabled)
    }

    #[must_use]
    pub fn context(&self, id: &str) -> Option<&PluginContext> {
        self.plugins.get(id).map(|entry| &entry.context)
    }

    #[must_use]
    pub fn manifest_of(&self, id: &str) -> Option<&PluginManifest> {
        self.plugins.get(id).map(|entry| &entry.manifest)
    }

    /// 某个扩展点属于哪个插件（宿主据此给 `PluginHost` 标归属，提案才不会被冒名）。
    #[must_use]
    pub fn owner_of_panel(&self, panel_id: &str) -> Option<&str> {
        self.owner_where(|context| {
            context
                .panels()
                .iter()
                .any(|descriptor| descriptor.id == panel_id)
        })
    }

    #[must_use]
    pub fn owner_of_inspector_section(&self, section_id: &str) -> Option<&str> {
        self.owner_where(|context| {
            context
                .inspector_sections()
                .iter()
                .any(|descriptor| descriptor.id == section_id)
        })
    }

    #[must_use]
    pub fn owner_of_diagnostics_window(&self, window_id: &str) -> Option<&str> {
        self.owner_where(|context| {
            context
                .diagnostics_windows()
                .iter()
                .any(|descriptor| descriptor.id == window_id)
        })
    }

    #[must_use]
    pub fn owner_of_command(&self, command_id: &str) -> Option<&str> {
        self.owner_where(|context| {
            context
                .commands()
                .iter()
                .any(|descriptor| descriptor.id == command_id)
        })
    }

    fn owner_where(&self, predicate: impl Fn(&PluginContext) -> bool) -> Option<&str> {
        self.plugins
            .iter()
            .find(|(_, entry)| entry.loaded && predicate(&entry.context))
            .map(|(id, _)| id.as_str())
    }

    /// 宿主记录一条插件错误（提案提交失败等运行时失败也进同一张诊断表）。
    pub fn record_error(&mut self, id: &str, message: impl Into<String>) {
        if let Some(entry) = self.plugins.get_mut(id) {
            entry.error = Some(message.into());
        }
    }

    /// 已加载插件声明的面板（插件 id, 描述符）。禁用/卸载后立即消失。
    #[must_use]
    pub fn panels(&self) -> Vec<(&str, &PanelDescriptor)> {
        self.collect_loaded(|context| context.panels())
    }

    /// 已加载插件的菜单条目。宿主把它们追加到自带菜单之后。
    #[must_use]
    pub fn menu_items(&self) -> Vec<(&str, &MenuItemDescriptor)> {
        self.collect_loaded(|context| context.menu_items())
    }

    /// 已加载插件的命令。
    #[must_use]
    pub fn commands(&self) -> Vec<(&str, &CommandDescriptor)> {
        self.collect_loaded(|context| context.commands())
    }

    /// 已加载插件的检查器段。
    #[must_use]
    pub fn inspector_sections(&self) -> Vec<(&str, &InspectorSectionDescriptor)> {
        self.collect_loaded(|context| context.inspector_sections())
    }

    /// 已加载插件声明的资源导入器（声明式：v1 不执行自定义导入逻辑）。
    #[must_use]
    pub fn asset_importers(&self) -> Vec<(&str, &ImporterDescriptor)> {
        self.collect_loaded(|context| context.asset_importers())
    }

    /// 已加载插件声明的可视化脚本节点（真实 NodeSpec 由插件在 on_load 注册）。
    #[must_use]
    pub fn visual_script_nodes(&self) -> Vec<(&str, &VisualScriptNodeDescriptor)> {
        self.collect_loaded(|context| context.visual_script_nodes())
    }

    /// 已加载插件声明的工具面条目。
    #[must_use]
    pub fn tools(&self) -> Vec<(&str, &ToolDescriptor)> {
        self.collect_loaded(|context| context.tools())
    }

    /// 已加载插件声明的 Gizmo。
    #[must_use]
    pub fn gizmos(&self) -> Vec<(&str, &GizmoDescriptor)> {
        self.collect_loaded(|context| context.gizmos())
    }

    /// 已加载插件声明的发布步骤（按 `order`、再按 id 排序）。
    #[must_use]
    pub fn publish_steps(&self) -> Vec<(&str, &PublishStepDescriptor)> {
        let mut steps = self.collect_loaded(|context| context.publish_steps());
        steps.sort_by(|left, right| {
            left.1
                .order
                .cmp(&right.1.order)
                .then_with(|| left.1.id.cmp(&right.1.id))
        });
        steps
    }

    /// 已加载插件声明的 Lua 模块。
    #[must_use]
    pub fn lua_modules(&self) -> Vec<(&str, &LuaModuleDescriptor)> {
        self.collect_loaded(|context| context.lua_modules())
    }

    /// 已加载插件声明的诊断窗口。
    #[must_use]
    pub fn diagnostics_windows(&self) -> Vec<(&str, &DiagnosticsWindowDescriptor)> {
        self.collect_loaded(|context| context.diagnostics_windows())
    }

    /// 已加载插件声明的设置页。
    #[must_use]
    pub fn settings_pages(&self) -> Vec<(&str, &SettingsPageDescriptor)> {
        self.collect_loaded(|context| context.settings_pages())
    }

    fn collect_loaded<'a, T>(
        &'a self,
        select: impl Fn(&'a PluginContext) -> &'a [T],
    ) -> Vec<(&'a str, &'a T)> {
        self.plugins
            .iter()
            .filter(|(_, entry)| entry.loaded)
            .flat_map(|(id, entry)| {
                select(&entry.context)
                    .iter()
                    .map(move |descriptor| (id.as_str(), descriptor))
            })
            .collect()
    }

    /// 已加载插件持有的资源锁（插件 id, 锁）。
    #[must_use]
    pub fn resource_locks(&self) -> Vec<(&str, &ResourceLock)> {
        self.plugins
            .iter()
            .filter(|(_, entry)| entry.loaded)
            .flat_map(|(id, entry)| {
                entry
                    .context
                    .locks()
                    .iter()
                    .map(move |lock| (id.as_str(), lock))
            })
            .collect()
    }

    #[must_use]
    pub fn has_command(&self, command_id: &str) -> bool {
        self.plugins.values().any(|entry| {
            entry.loaded
                && entry
                    .context
                    .commands()
                    .iter()
                    .any(|command| command.id == command_id)
        })
    }

    /// 绘制一个已加载插件的面板。panic 被隔离并记进该插件状态，调用方只需显示错误。
    pub fn draw_panel(
        &mut self,
        panel_id: &str,
        ui: &mut egui::Ui,
        host: &mut dyn PluginHost,
    ) -> Result<(), PluginError> {
        let Some(plugin_id) = self.owner_of_panel(panel_id).map(str::to_owned) else {
            return Err(PluginError::Missing(panel_id.to_owned()));
        };
        let entry = self.plugins.get_mut(&plugin_id).expect("面板所属插件");
        let Some(draw) = entry.context.panel_draw_for(panel_id) else {
            entry.error = Some(format!("panel {panel_id:?} has no draw callback"));
            return Err(PluginError::Missing(panel_id.to_owned()));
        };
        if std::panic::catch_unwind(AssertUnwindSafe(|| draw(ui, host))).is_err() {
            entry.error = Some(format!("panicked while drawing panel {panel_id:?}"));
            return Err(PluginError::Panicked(plugin_id));
        }
        Ok(())
    }

    /// 绘制一个已加载插件的检查器段（调用方负责分隔线与标题）。
    pub fn draw_inspector_section(
        &mut self,
        section_id: &str,
        ui: &mut egui::Ui,
        host: &mut dyn PluginHost,
    ) -> Result<(), PluginError> {
        let Some(plugin_id) = self
            .owner_of_inspector_section(section_id)
            .map(str::to_owned)
        else {
            return Err(PluginError::Missing(section_id.to_owned()));
        };
        let entry = self.plugins.get_mut(&plugin_id).expect("检查器段所属插件");
        let Some(draw) = entry.context.inspector_draw_for(section_id) else {
            entry.error = Some(format!(
                "inspector section {section_id:?} has no draw callback"
            ));
            return Err(PluginError::Missing(section_id.to_owned()));
        };
        if std::panic::catch_unwind(AssertUnwindSafe(|| draw(ui, host))).is_err() {
            entry.error = Some(format!(
                "panicked while drawing inspector section {section_id:?}"
            ));
            return Err(PluginError::Panicked(plugin_id));
        }
        Ok(())
    }

    /// 绘制一个已加载插件的诊断窗口（宿主在插件诊断页里调用）。
    pub fn draw_diagnostics_window(
        &mut self,
        window_id: &str,
        ui: &mut egui::Ui,
        host: &mut dyn PluginHost,
    ) -> Result<(), PluginError> {
        let Some(plugin_id) = self
            .owner_of_diagnostics_window(window_id)
            .map(str::to_owned)
        else {
            return Err(PluginError::Missing(window_id.to_owned()));
        };
        let entry = self.plugins.get_mut(&plugin_id).expect("诊断窗口所属插件");
        let Some(draw) = entry.context.diagnostics_draw_for(window_id) else {
            entry.error = Some(format!(
                "diagnostics window {window_id:?} has no draw callback"
            ));
            return Err(PluginError::Missing(window_id.to_owned()));
        };
        if std::panic::catch_unwind(AssertUnwindSafe(|| draw(ui, host))).is_err() {
            entry.error = Some(format!(
                "panicked while drawing diagnostics window {window_id:?}"
            ));
            return Err(PluginError::Panicked(plugin_id));
        }
        Ok(())
    }

    /// 执行一个已加载插件的命令。插件只能经 `host.submit` 影响编辑器。
    pub fn run_command(
        &mut self,
        command_id: &str,
        host: &mut dyn PluginHost,
    ) -> Result<(), PluginError> {
        let Some(plugin_id) = self.owner_of_command(command_id).map(str::to_owned) else {
            return Err(PluginError::Missing(command_id.to_owned()));
        };
        let entry = self.plugins.get_mut(&plugin_id).expect("命令所属插件");
        let Some(handler) = entry.context.command_handler_for(command_id) else {
            entry.error = Some(format!("command {command_id:?} has no handler"));
            return Err(PluginError::Missing(command_id.to_owned()));
        };
        if std::panic::catch_unwind(AssertUnwindSafe(|| handler(host))).is_err() {
            entry.error = Some(format!("panicked while running command {command_id:?}"));
            return Err(PluginError::Panicked(plugin_id));
        }
        Ok(())
    }

    #[must_use]
    pub fn names(&self) -> Vec<String> {
        self.plugins.keys().cloned().collect()
    }

    #[must_use]
    pub fn statuses(&self) -> Vec<PluginStatus> {
        self.plugins
            .values()
            .map(|entry| PluginStatus {
                id: entry.manifest.id.clone(),
                name: entry.manifest.name.clone(),
                version: entry.manifest.version.clone(),
                revision: entry.manifest.revision,
                api_version: entry.manifest.api_version,
                capabilities: entry.manifest.capabilities.iter().copied().collect(),
                permissions: entry.manifest.permissions.iter().copied().collect(),
                file_scopes: entry
                    .manifest
                    .file_scopes
                    .iter()
                    .map(|scope| scope.pattern.clone())
                    .collect(),
                enabled: entry.enabled,
                loaded: entry.loaded,
                origin: entry.origin,
                digest: entry.digest,
                signed: entry.signed,
                trusted: entry.trusted,
                resource_locks: entry.context.locks().to_vec(),
                deprecation: entry
                    .manifest
                    .deprecation
                    .as_ref()
                    .map(|deprecation| deprecation.message.clone()),
                error: entry.error.clone(),
            })
            .collect()
    }

    /// 能力快照（确定性 JSON + 自校验摘要）。
    #[must_use]
    pub fn capability_snapshot(&self) -> CapabilitySnapshot {
        let plugins = self
            .plugins
            .values()
            .map(Self::capability_entry)
            .collect::<Vec<_>>();
        CapabilitySnapshot::new(PLUGIN_ABI_VERSION, self.engine_version, plugins)
    }

    fn capability_entry(entry: &RegisteredPlugin) -> PluginCapabilityEntry {
        let context = &entry.context;
        PluginCapabilityEntry {
            id: entry.manifest.id.clone(),
            name: entry.manifest.name.clone(),
            version: entry.manifest.version.clone(),
            revision: entry.manifest.revision,
            abi_version: entry.manifest.api_version,
            enabled: entry.enabled,
            loaded: entry.loaded,
            origin: entry.origin.label().to_owned(),
            permissions: entry
                .manifest
                .permissions
                .iter()
                .map(|permission| permission.label().to_owned())
                .collect(),
            file_scopes: entry
                .manifest
                .file_scopes
                .iter()
                .map(|scope| scope.pattern.clone())
                .collect(),
            capabilities: entry
                .manifest
                .capabilities
                .iter()
                .map(|capability| capability.label().to_owned())
                .collect(),
            panels: context
                .panels()
                .iter()
                .map(|panel| panel.id.clone())
                .collect(),
            menu_items: context
                .menu_items()
                .iter()
                .map(|menu| format!("{}/{}", menu.menu, menu.id))
                .collect(),
            commands: context
                .commands()
                .iter()
                .map(|command| command.id.clone())
                .collect(),
            inspector_sections: context
                .inspector_sections()
                .iter()
                .map(|section| section.id.clone())
                .collect(),
            asset_importers: context
                .asset_importers()
                .iter()
                .map(|importer| format!("{}:{}", importer.id, importer.extensions.join(",")))
                .collect(),
            tools: context.tools().iter().map(|tool| tool.id.clone()).collect(),
            gizmos: context
                .gizmos()
                .iter()
                .map(|gizmo| gizmo.id.clone())
                .collect(),
            publish_steps: context
                .publish_steps()
                .iter()
                .map(|step| format!("{}:{}", step.order, step.id))
                .collect(),
            lua_modules: context
                .lua_modules()
                .iter()
                .map(|module| format!("{}:{}", module.name, module.functions.join(",")))
                .collect(),
            diagnostics_windows: context
                .diagnostics_windows()
                .iter()
                .map(|window| window.id.clone())
                .collect(),
            visual_script_nodes: context
                .visual_script_nodes()
                .iter()
                .map(|node| node.kind.clone())
                .collect(),
            settings_pages: context
                .settings_pages()
                .iter()
                .map(|page| page.id.clone())
                .collect(),
            resource_locks: context.locks().iter().map(ResourceLock::label).collect(),
            deprecation: entry
                .manifest
                .deprecation
                .as_ref()
                .map(|deprecation| deprecation.message.clone()),
            digest: entry.digest.map(|digest| digest.to_hex()),
            signed: entry.signed,
            trusted: entry.trusted,
        }
    }

    /// 事件日志（注册/加载/失败/卸载/启停）。
    #[must_use]
    pub fn events(&self) -> &[PluginEvent] {
        &self.events
    }

    /// 事件日志的 JSONL 形态（追加写、可尾部截断）。
    #[must_use]
    pub fn events_jsonl(&self) -> String {
        PluginEvent::to_jsonl(&self.events)
    }

    /// 在同一组插件上重放事件，返回重放后的快照。
    ///
    /// 判据：重放后的快照摘要/插件表必须与录制时一致；`Registered` 事件只用来核对
    /// 版本，没有注册动作的插件 id 直接报错（不静默跳过）。
    pub fn replay_events(&mut self, events: &[PluginEvent]) -> Result<ReplayReport, ReplayError> {
        let mut replayed = 0;
        for event in events {
            match event {
                PluginEvent::Registered { id, version, .. } => {
                    let entry = self
                        .plugins
                        .get(id)
                        .ok_or_else(|| ReplayError::UnknownPlugin(id.clone()))?;
                    if entry.manifest.version != *version {
                        return Err(ReplayError::VersionMismatch {
                            id: id.clone(),
                            recorded: version.clone(),
                            actual: entry.manifest.version.clone(),
                        });
                    }
                }
                PluginEvent::LoadFailed { .. } => {
                    replayed += 1;
                }
                PluginEvent::Loaded { id } => {
                    self.load(id)
                        .map_err(|error| ReplayError::Apply(error.to_string()))?;
                    replayed += 1;
                }
                PluginEvent::Unloaded { id } => {
                    self.unload(id)
                        .map_err(|error| ReplayError::Apply(error.to_string()))?;
                    replayed += 1;
                }
                PluginEvent::Enabled { id } => {
                    self.set_enabled(id, true)
                        .map_err(|error| ReplayError::Apply(error.to_string()))?;
                    replayed += 1;
                }
                PluginEvent::Disabled { id } => {
                    self.set_enabled(id, false)
                        .map_err(|error| ReplayError::Apply(error.to_string()))?;
                    replayed += 1;
                }
            }
        }
        Ok(ReplayReport {
            replayed,
            snapshot: self.capability_snapshot(),
        })
    }
}

fn validate_manifest(
    manifest: &PluginManifest,
    engine_version: Version,
) -> Result<(), PluginError> {
    if !is_valid_plugin_id(&manifest.id) {
        return Err(PluginError::InvalidManifest {
            plugin: manifest.id.clone(),
            reason: "id must be non-empty ASCII letters/digits/._-".to_owned(),
        });
    }
    if manifest.name.trim().is_empty() {
        return Err(PluginError::InvalidManifest {
            plugin: manifest.id.clone(),
            reason: "name must not be empty".to_owned(),
        });
    }
    if Version::parse(&manifest.version).is_none() {
        return Err(PluginError::InvalidManifest {
            plugin: manifest.id.clone(),
            reason: format!("version {:?} is not semver", manifest.version),
        });
    }
    if manifest.api_version != PLUGIN_ABI_VERSION {
        return Err(PluginError::IncompatibleVersion {
            plugin: manifest.id.clone(),
            found: manifest.api_version,
        });
    }
    if !manifest.engine_requirement.matches(engine_version) {
        return Err(PluginError::IncompatibleEngine {
            plugin: manifest.id.clone(),
            required: manifest.engine_requirement.to_string(),
            actual: engine_version.to_string(),
        });
    }
    if let Some(deprecation) = &manifest.deprecation
        && let Some(remove_after) = deprecation.remove_after_engine
        && engine_version >= remove_after
    {
        return Err(PluginError::Removed {
            plugin: manifest.id.clone(),
            message: format!(
                "{} (removed from engine {remove_after})",
                deprecation.message
            ),
        });
    }
    for scope in &manifest.file_scopes {
        scope
            .validate()
            .map_err(|reason| PluginError::InvalidManifest {
                plugin: manifest.id.clone(),
                reason,
            })?;
    }
    let mut dependency_ids = BTreeSet::new();
    for dependency in &manifest.dependencies {
        if dependency.id.trim().is_empty() {
            return Err(PluginError::InvalidManifest {
                plugin: manifest.id.clone(),
                reason: "dependency id must not be empty".to_owned(),
            });
        }
        if dependency.id == manifest.id {
            return Err(PluginError::DependencyCycle {
                plugin: manifest.id.clone(),
            });
        }
        if !dependency_ids.insert(dependency.id.as_str()) {
            return Err(PluginError::InvalidManifest {
                plugin: manifest.id.clone(),
                reason: format!("dependency {:?} is declared twice", dependency.id),
            });
        }
    }
    Ok(())
}

/// `register` 之后的上下文校验：id/种类不空、同插件内不重复、不与已加载插件撞名、
/// 回调必须挂在已声明的扩展点上、资源锁不与已加载插件冲突。
fn validate_context(context: &PluginContext, taken: &TakenExtensions) -> Result<(), String> {
    let mut panel_ids = BTreeSet::new();
    for panel in context.panels() {
        if panel.id.trim().is_empty() {
            return Err("panel id must not be empty".to_owned());
        }
        if !panel_ids.insert(panel.id.as_str()) {
            return Err(format!("duplicate panel id {:?}", panel.id));
        }
        if taken.panels.contains(&panel.id) {
            return Err(format!(
                "panel id {:?} is already registered by another plugin",
                panel.id
            ));
        }
    }
    let mut command_ids = BTreeSet::new();
    for command in context.commands() {
        if command.id.trim().is_empty() {
            return Err("command id must not be empty".to_owned());
        }
        if !command_ids.insert(command.id.as_str()) {
            return Err(format!("duplicate command id {:?}", command.id));
        }
        if taken.commands.contains(&command.id) {
            return Err(format!(
                "command id {:?} is already registered by another plugin",
                command.id
            ));
        }
    }
    let mut section_ids = BTreeSet::new();
    for section in context.inspector_sections() {
        if section.id.trim().is_empty() {
            return Err("inspector section id must not be empty".to_owned());
        }
        if !section_ids.insert(section.id.as_str()) {
            return Err(format!("duplicate inspector section id {:?}", section.id));
        }
        if taken.inspector_sections.contains(&section.id) {
            return Err(format!(
                "inspector section id {:?} is already registered by another plugin",
                section.id
            ));
        }
    }
    let mut importer_extensions = BTreeSet::new();
    for importer in context.asset_importers() {
        if importer.id.trim().is_empty() {
            return Err("importer id must not be empty".to_owned());
        }
        if importer.extensions.is_empty() {
            return Err(format!("importer {:?} claims no extensions", importer.id));
        }
        for extension in &importer.extensions {
            let valid = !extension.is_empty()
                && !extension.starts_with('.')
                && extension
                    .chars()
                    .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit());
            if !valid {
                return Err(format!(
                    "importer {:?} extension {extension:?} must be lowercase without a dot",
                    importer.id
                ));
            }
            if !importer_extensions.insert(extension.as_str()) {
                return Err(format!("duplicate importer extension {extension:?}"));
            }
            if taken.importer_extensions.contains(extension) {
                return Err(format!(
                    "importer extension {extension:?} is already claimed by another plugin"
                ));
            }
        }
    }
    let mut node_kinds = BTreeSet::new();
    for node in context.visual_script_nodes() {
        if node.kind.trim().is_empty() {
            return Err("visual script node kind must not be empty".to_owned());
        }
        if !node_kinds.insert(node.kind.as_str()) {
            return Err(format!("duplicate visual script node kind {:?}", node.kind));
        }
        if taken.node_kinds.contains(&node.kind) {
            return Err(format!(
                "visual script node kind {:?} is already registered by another plugin",
                node.kind
            ));
        }
    }
    for menu in context.menu_items() {
        if menu.id.trim().is_empty() || menu.menu.trim().is_empty() {
            return Err("menu item id and menu must not be empty".to_owned());
        }
        if let Some(command) = &menu.command
            && !command_ids.contains(command.as_str())
        {
            return Err(format!(
                "menu item {:?} references unknown command {command:?}",
                menu.id
            ));
        }
    }
    validate_global_ids(
        context
            .tools()
            .iter()
            .map(|tool| (tool.id.as_str(), "tool")),
        &taken.tools,
    )?;
    validate_global_ids(
        context
            .gizmos()
            .iter()
            .map(|gizmo| (gizmo.id.as_str(), "gizmo")),
        &taken.gizmos,
    )?;
    validate_global_ids(
        context
            .publish_steps()
            .iter()
            .map(|step| (step.id.as_str(), "publish step")),
        &taken.publish_steps,
    )?;
    validate_global_ids(
        context
            .diagnostics_windows()
            .iter()
            .map(|window| (window.id.as_str(), "diagnostics window")),
        &taken.diagnostics_windows,
    )?;
    validate_global_ids(
        context
            .settings_pages()
            .iter()
            .map(|page| (page.id.as_str(), "settings page")),
        &taken.settings_pages,
    )?;
    let mut lua_modules = BTreeSet::new();
    for module in context.lua_modules() {
        if !is_lua_identifier(&module.name) {
            return Err(format!(
                "lua module name {:?} is not a valid identifier",
                module.name
            ));
        }
        if !lua_modules.insert(module.name.as_str()) {
            return Err(format!("duplicate lua module {:?}", module.name));
        }
        if taken.lua_modules.contains(&module.name) {
            return Err(format!(
                "lua module {:?} is already registered by another plugin",
                module.name
            ));
        }
        if module.functions.is_empty() {
            return Err(format!(
                "lua module {:?} declares no functions",
                module.name
            ));
        }
        let mut functions = BTreeSet::new();
        for function in &module.functions {
            if !is_lua_identifier(function) {
                return Err(format!(
                    "lua module {:?} function {function:?} is not a valid identifier",
                    module.name
                ));
            }
            if !functions.insert(function.as_str()) {
                return Err(format!(
                    "lua module {:?} declares function {function:?} twice",
                    module.name
                ));
            }
        }
    }
    let mut locks = BTreeSet::new();
    for lock in context.locks() {
        if lock.resource.trim().is_empty() {
            return Err("resource lock must name a resource".to_owned());
        }
        if !locks.insert(lock.resource.as_str()) {
            return Err(format!(
                "resource {:?} is locked twice by the same plugin",
                lock.resource
            ));
        }
        if let Some((mode, owner)) = taken.locks.get(&lock.resource) {
            let conflict = lock.mode == LockMode::Exclusive || *mode == LockMode::Exclusive;
            if conflict {
                return Err(format!(
                    "resource {:?} is already locked ({}) by plugin {owner:?}",
                    lock.resource,
                    mode.label()
                ));
            }
        }
    }
    for panel_id in context.panel_draw_ids() {
        if !panel_ids.contains(panel_id) {
            return Err(format!("draw callback for undeclared panel {panel_id:?}"));
        }
    }
    for command_id in context.command_handler_ids() {
        if !command_ids.contains(command_id) {
            return Err(format!("handler for undeclared command {command_id:?}"));
        }
    }
    for section_id in context.inspector_draw_ids() {
        if !section_ids.contains(section_id) {
            return Err(format!(
                "draw callback for undeclared inspector section {section_id:?}"
            ));
        }
    }
    for window_id in context.diagnostics_draw_ids() {
        if !context
            .diagnostics_windows()
            .iter()
            .any(|window| window.id == window_id)
        {
            return Err(format!(
                "draw callback for undeclared diagnostics window {window_id:?}"
            ));
        }
    }
    Ok(())
}

fn validate_global_ids<'a>(
    ids: impl Iterator<Item = (&'a str, &'static str)>,
    taken: &BTreeSet<String>,
) -> Result<(), String> {
    let mut seen = BTreeSet::new();
    for (id, kind) in ids {
        if id.trim().is_empty() {
            return Err(format!("{kind} id must not be empty"));
        }
        if !seen.insert(id) {
            return Err(format!("duplicate {kind} id {id:?}"));
        }
        if taken.contains(id) {
            return Err(format!(
                "{kind} id {id:?} is already registered by another plugin"
            ));
        }
    }
    Ok(())
}

fn is_lua_identifier(text: &str) -> bool {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) if first.is_ascii_alphabetic() || first == '_' => {}
        _ => return false,
    }
    chars.all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
}

fn is_valid_plugin_id(id: &str) -> bool {
    !id.is_empty()
        && id
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '-'))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;

    #[derive(Clone, Copy, Default)]
    struct Behavior {
        fail_load: bool,
        panic_load: bool,
        panic_unload: bool,
    }

    struct TestPlugin {
        manifest: PluginManifest,
        log: Rc<RefCell<Vec<String>>>,
        behavior: Behavior,
        register_panel: bool,
    }

    impl TestPlugin {
        fn new(id: &str, log: &Rc<RefCell<Vec<String>>>) -> Self {
            Self {
                manifest: PluginManifest::new(id, id, "1.0.0"),
                log: Rc::clone(log),
                behavior: Behavior::default(),
                register_panel: false,
            }
        }

        fn with_manifest(manifest: PluginManifest, log: &Rc<RefCell<Vec<String>>>) -> Self {
            Self {
                manifest,
                log: Rc::clone(log),
                behavior: Behavior::default(),
                register_panel: false,
            }
        }

        fn dependency(mut self, id: &str) -> Self {
            self.manifest.dependencies.push(DependencySpec::new(id));
            self
        }

        fn behavior(mut self, behavior: Behavior) -> Self {
            self.behavior = behavior;
            self
        }

        fn panel(mut self) -> Self {
            self.register_panel = true;
            self.manifest.capabilities.insert(Capability::Panel);
            self
        }
    }

    impl EditorPlugin for TestPlugin {
        fn manifest(&self) -> PluginManifest {
            self.manifest.clone()
        }

        fn register(&mut self, context: &mut PluginContext) {
            self.log
                .borrow_mut()
                .push(format!("register:{}", self.manifest.id));
            if self.register_panel {
                context.panel(PanelDescriptor::new(
                    format!("{}.panel", self.manifest.id),
                    format!("{} 面板", self.manifest.id),
                ));
            }
        }

        fn on_load(&mut self) -> Result<(), PluginError> {
            self.log
                .borrow_mut()
                .push(format!("load:{}", self.manifest.id));
            if self.behavior.panic_load {
                panic!("intentional load panic");
            }
            if self.behavior.fail_load {
                return Err(PluginError::Load("intentional".to_owned()));
            }
            Ok(())
        }

        fn on_unload(&mut self) -> Result<(), PluginError> {
            self.log
                .borrow_mut()
                .push(format!("unload:{}", self.manifest.id));
            if self.behavior.panic_unload {
                panic!("intentional unload panic");
            }
            Ok(())
        }
    }

    fn registry_with(log: &Rc<RefCell<Vec<String>>>, plugins: Vec<TestPlugin>) -> PluginRegistry {
        let mut registry = PluginRegistry::default();
        for plugin in plugins {
            registry.register(Box::new(plugin)).expect("注册");
        }
        let _ = log;
        registry
    }

    #[test]
    fn manifest_rejects_bad_ids_versions_and_self_dependency() {
        let log = Rc::new(RefCell::new(Vec::new()));
        let mut registry = PluginRegistry::default();
        for manifest in [
            PluginManifest::new("bad/id", "bad", "1"),
            PluginManifest::new("", "empty", "1"),
            PluginManifest::new("future", "future", "1").with_api_version(PLUGIN_ABI_VERSION + 1),
            PluginManifest::new("selfish", "self", "1").with_dependency("selfish"),
            PluginManifest::new("badsemver", "bad", "not.a.version"),
            PluginManifest::new("badscope", "bad", "1").with_path_scope(PathScope::new("../out")),
            PluginManifest::new("dupdep", "bad", "1")
                .with_dependency("base")
                .with_dependency("base"),
        ] {
            let plugin = TestPlugin::with_manifest(manifest, &log);
            assert!(registry.register(Box::new(plugin)).is_err());
        }
        assert!(registry.names().is_empty());
    }

    #[test]
    fn v1_plugins_are_rejected_with_a_migration_hint() {
        let log = Rc::new(RefCell::new(Vec::new()));
        let mut registry = PluginRegistry::default();
        let error = registry
            .register(Box::new(TestPlugin::with_manifest(
                PluginManifest::new("legacy", "legacy", "1.0.0").with_api_version(1),
                &log,
            )))
            .unwrap_err();
        assert_eq!(
            error,
            PluginError::IncompatibleVersion {
                plugin: "legacy".to_owned(),
                found: 1,
            }
        );
        let text = error.to_string();
        assert!(text.contains("API v1"), "{text}");
        assert!(text.contains("Migrate"), "{text}");

        let error = registry
            .register(Box::new(TestPlugin::with_manifest(
                PluginManifest::new("future", "future", "1.0.0")
                    .with_api_version(PLUGIN_ABI_VERSION + 1),
                &log,
            )))
            .unwrap_err();
        assert!(error.to_string().contains("newer than editor"), "{error}");
    }

    #[test]
    fn engine_range_and_deprecation_window_are_enforced() {
        let log = Rc::new(RefCell::new(Vec::new()));
        let mut registry = PluginRegistry::default().with_engine_version(Version::new(0, 2, 0));

        let error = registry
            .register(Box::new(TestPlugin::with_manifest(
                PluginManifest::new("old-engine", "old", "1.0.0")
                    .with_engine_requirement(VersionReq::parse(">=0.1.0 <0.2.0").unwrap()),
                &log,
            )))
            .unwrap_err();
        assert!(matches!(error, PluginError::IncompatibleEngine { .. }));

        let error = registry
            .register(Box::new(TestPlugin::with_manifest(
                PluginManifest::new("removed", "removed", "1.0.0").with_deprecation(Deprecation {
                    message: "use the new plugin".to_owned(),
                    remove_after_engine: Some(Version::new(0, 2, 0)),
                }),
                &log,
            )))
            .unwrap_err();
        assert!(matches!(error, PluginError::Removed { .. }));
        assert!(error.to_string().contains("use the new plugin"), "{error}");

        registry
            .register(Box::new(TestPlugin::with_manifest(
                PluginManifest::new("deprecated", "deprecated", "1.0.0").with_deprecation(
                    Deprecation {
                        message: "will be removed in 0.3".to_owned(),
                        remove_after_engine: Some(Version::new(0, 3, 0)),
                    },
                ),
                &log,
            )))
            .expect("废弃窗口内仍可注册");
        let status = registry
            .statuses()
            .into_iter()
            .find(|status| status.id == "deprecated")
            .unwrap();
        assert_eq!(
            status.deprecation.as_deref(),
            Some("will be removed in 0.3")
        );
    }

    #[test]
    fn duplicate_ids_are_rejected_without_replacing_the_first_plugin() {
        let log = Rc::new(RefCell::new(Vec::new()));
        let mut registry = registry_with(&log, vec![TestPlugin::new("a", &log)]);
        let error = registry
            .register(Box::new(TestPlugin::new("a", &log)))
            .expect_err("重复 id");
        assert_eq!(error, PluginError::Duplicate("a".to_owned()));
        assert_eq!(registry.names(), ["a"]);
    }

    #[test]
    fn dependencies_load_first_and_unload_is_blocked_by_dependents() {
        let log = Rc::new(RefCell::new(Vec::new()));
        let mut registry = registry_with(
            &log,
            vec![
                TestPlugin::new("base", &log),
                TestPlugin::new("app", &log).dependency("base"),
            ],
        );
        registry.load("app").expect("按依赖顺序加载");
        assert_eq!(
            log.borrow().as_slice(),
            ["register:base", "load:base", "register:app", "load:app"]
        );
        assert!(registry.is_loaded("base"));
        assert!(registry.is_loaded("app"));
        let error = registry.unload("base").expect_err("有已加载依赖方");
        assert_eq!(
            error,
            PluginError::HasDependents {
                plugin: "base".to_owned(),
                dependents: vec!["app".to_owned()],
            }
        );
        registry.unload("app").expect("先卸依赖方");
        registry.unload("base").expect("再无依赖方");
        assert!(!registry.is_loaded("app"));
        assert!(!registry.is_loaded("base"));
    }

    #[test]
    fn dependency_version_requirements_are_checked_before_loading() {
        let log = Rc::new(RefCell::new(Vec::new()));
        let mut registry = registry_with(
            &log,
            vec![
                TestPlugin::with_manifest(PluginManifest::new("base", "base", "1.5.0"), &log),
                TestPlugin::with_manifest(
                    PluginManifest::new("app", "app", "1.0.0").with_dependency_spec(
                        DependencySpec::new("base")
                            .with_requirement(VersionReq::parse("^2").unwrap()),
                    ),
                    &log,
                ),
            ],
        );
        let error = registry.load("app").expect_err("依赖版本不满足");
        assert_eq!(
            error,
            PluginError::DependencyVersionMismatch {
                plugin: "app".to_owned(),
                dependency: "base".to_owned(),
                required: "^2".to_owned(),
                found: "1.5.0".to_owned(),
            }
        );
        assert!(!registry.is_loaded("app"));
        assert!(!registry.is_loaded("base"), "失败的依赖链不留下半加载状态");

        let mut registry = registry_with(
            &log,
            vec![
                TestPlugin::with_manifest(PluginManifest::new("base", "base", "1.5.0"), &log),
                TestPlugin::with_manifest(
                    PluginManifest::new("app", "app", "1.0.0").with_dependency_spec(
                        DependencySpec::new("base")
                            .with_requirement(VersionReq::parse("^1.2").unwrap()),
                    ),
                    &log,
                ),
            ],
        );
        registry.load("app").expect("版本满足");
        assert!(registry.is_loaded("base"));
    }

    #[test]
    fn missing_dependency_and_cycles_are_rejected() {
        let log = Rc::new(RefCell::new(Vec::new()));
        let mut registry =
            registry_with(&log, vec![TestPlugin::new("app", &log).dependency("nope")]);
        assert_eq!(
            registry.load("app").expect_err("缺依赖"),
            PluginError::MissingDependency {
                plugin: "app".to_owned(),
                dependency: "nope".to_owned(),
            }
        );
        assert!(!registry.is_loaded("app"));

        let mut registry = registry_with(
            &log,
            vec![
                TestPlugin::new("a", &log).dependency("b"),
                TestPlugin::new("b", &log).dependency("a"),
            ],
        );
        let error = registry.load("a").expect_err("成环应拒绝");
        assert!(matches!(error, PluginError::DependencyCycle { .. }));
        assert!(!registry.is_loaded("a"));
        assert!(!registry.is_loaded("b"));
    }

    #[test]
    fn load_errors_and_panics_are_isolated_and_reported_in_statuses() {
        let log = Rc::new(RefCell::new(Vec::new()));
        let mut registry = registry_with(
            &log,
            vec![
                TestPlugin::new("ok", &log),
                TestPlugin::new("fail", &log).behavior(Behavior {
                    fail_load: true,
                    ..Behavior::default()
                }),
                TestPlugin::new("panic", &log).behavior(Behavior {
                    panic_load: true,
                    ..Behavior::default()
                }),
            ],
        );
        registry.load("fail").expect_err("返回错误");
        registry.load("panic").expect_err("panic 被隔离");
        registry.load("ok").expect("其他插件不受影响");
        assert!(!registry.is_loaded("fail"));
        assert!(!registry.is_loaded("panic"));
        let statuses = registry.statuses();
        let status = |id: &str| statuses.iter().find(|status| status.id == id).unwrap();
        assert!(status("fail").error.is_some());
        assert!(
            status("panic")
                .error
                .as_deref()
                .unwrap()
                .contains("panicked")
        );
        assert!(status("ok").error.is_none());
        assert!(
            registry
                .events()
                .iter()
                .any(|event| matches!(event, PluginEvent::LoadFailed { id, .. } if id == "panic"))
        );
    }

    #[test]
    fn disable_unloads_and_enable_rebuilds_context() {
        let log = Rc::new(RefCell::new(Vec::new()));
        let mut registry = registry_with(&log, vec![TestPlugin::new("app", &log).panel()]);
        registry.load("app").expect("加载");
        assert_eq!(
            registry.context("app").expect("上下文").panels()[0].id,
            "app.panel"
        );

        registry.set_enabled("app", false).expect("禁用");
        assert!(!registry.is_enabled("app"));
        assert!(!registry.is_loaded("app"));
        assert!(
            registry
                .context("app")
                .expect("上下文还在")
                .panels()
                .is_empty()
        );
        assert_eq!(
            registry.load("app").expect_err("禁用后不能加载"),
            PluginError::Disabled("app".to_owned())
        );

        registry.set_enabled("app", true).expect("重新启用并加载");
        assert!(registry.is_enabled("app"));
        assert!(registry.is_loaded("app"));
        assert_eq!(registry.context("app").expect("上下文").panels().len(), 1);
        assert_eq!(
            log.borrow().as_slice(),
            [
                "register:app",
                "load:app",
                "unload:app",
                "register:app",
                "load:app"
            ]
        );
    }

    #[test]
    fn unload_panic_keeps_plugin_loaded_and_reports_error() {
        let log = Rc::new(RefCell::new(Vec::new()));
        let mut registry = registry_with(
            &log,
            vec![TestPlugin::new("app", &log).behavior(Behavior {
                panic_unload: true,
                ..Behavior::default()
            })],
        );
        registry.load("app").expect("加载");
        assert_eq!(
            registry.unload("app").expect_err("卸载 panic 被隔离"),
            PluginError::Panicked("app".to_owned())
        );
        assert!(registry.is_loaded("app"), "panic 后不能假装已卸载");
        let status = &registry.statuses()[0];
        assert!(status.error.as_deref().unwrap().contains("panicked"));
    }

    /// 可变面板 + 可注入 register panic 的插件：用来验事务式重载。
    struct SwitchPlugin {
        manifest: PluginManifest,
        panel: Rc<RefCell<Option<String>>>,
        panic_register: Rc<Cell<bool>>,
    }

    impl EditorPlugin for SwitchPlugin {
        fn manifest(&self) -> PluginManifest {
            self.manifest.clone()
        }

        fn register(&mut self, context: &mut PluginContext) {
            if self.panic_register.get() {
                panic!("intentional reload register panic");
            }
            if let Some(panel) = self.panel.borrow().clone() {
                context.panel(PanelDescriptor::new(panel.clone(), panel));
            }
        }
    }

    #[allow(clippy::type_complexity)]
    fn switch_plugin() -> (SwitchPlugin, Rc<RefCell<Option<String>>>, Rc<Cell<bool>>) {
        let panel = Rc::new(RefCell::new(Some("switch.panel".to_owned())));
        let panic_register = Rc::new(Cell::new(false));
        let plugin = SwitchPlugin {
            manifest: PluginManifest::new("switch", "switch", "1.0.0"),
            panel: Rc::clone(&panel),
            panic_register: Rc::clone(&panic_register),
        };
        (plugin, panel, panic_register)
    }

    #[test]
    fn reload_is_transactional_and_keeps_the_working_context_on_failure() {
        let log = Rc::new(RefCell::new(Vec::new()));
        let (plugin, panel, panic_register) = switch_plugin();
        let mut registry = PluginRegistry::default();
        registry.register(Box::new(plugin)).unwrap();
        registry
            .register(Box::new(TestPlugin::new("other", &log).panel()))
            .unwrap();
        registry.load("switch").unwrap();
        registry.load("other").unwrap();
        assert_eq!(registry.panels().len(), 2);

        // 新版本要注册的 panel 与已加载插件撞名 → 拒绝，旧上下文原地保留。
        *panel.borrow_mut() = Some("other.panel".to_owned());
        let error = registry.reload("switch").unwrap_err();
        assert!(matches!(error, PluginError::Context { .. }));
        assert!(registry.is_loaded("switch"));
        assert_eq!(
            registry.context("switch").unwrap().panels()[0].id,
            "switch.panel"
        );
        assert_eq!(registry.panels().len(), 2);

        // 新版本 register panic → 同样保留旧上下文。
        *panel.borrow_mut() = Some("switch.panel".to_owned());
        panic_register.set(true);
        assert_eq!(
            registry.reload("switch").unwrap_err(),
            PluginError::Panicked("switch".to_owned())
        );
        assert!(registry.is_loaded("switch"));
        assert_eq!(registry.panels().len(), 2);

        // 修好之后重载成功，上下文重建。
        panic_register.set(false);
        registry.reload("switch").unwrap();
        assert!(registry.is_loaded("switch"));
        assert_eq!(registry.panels().len(), 2);
    }

    /// 资源锁插件：锁集合在加载期登记。
    struct LockPlugin {
        manifest: PluginManifest,
        locks: Vec<(&'static str, LockMode)>,
    }

    impl EditorPlugin for LockPlugin {
        fn manifest(&self) -> PluginManifest {
            self.manifest.clone()
        }

        fn register(&mut self, context: &mut PluginContext) {
            for (resource, mode) in &self.locks {
                context.lock(*resource, *mode);
            }
        }
    }

    fn lock_plugin(id: &str, locks: Vec<(&'static str, LockMode)>) -> Box<dyn EditorPlugin> {
        Box::new(LockPlugin {
            manifest: PluginManifest::new(id, id, "1.0.0"),
            locks,
        })
    }

    #[test]
    fn resource_locks_conflict_by_mode_and_release_on_unload() {
        let mut registry = PluginRegistry::default();
        registry
            .register(lock_plugin(
                "exclusive",
                vec![("scene:main", LockMode::Exclusive)],
            ))
            .unwrap();
        registry.load("exclusive").unwrap();

        registry
            .register(lock_plugin(
                "shared-a",
                vec![("scene:main", LockMode::Shared)],
            ))
            .unwrap();
        let error = registry.load("shared-a").expect_err("独占锁挡住共享锁");
        assert!(matches!(error, PluginError::Context { .. }));
        assert!(error.to_string().contains("already locked"), "{error}");
        assert!(!registry.is_loaded("shared-a"));

        // 共享锁之间兼容。
        registry.unload("exclusive").unwrap();
        registry.load("shared-a").unwrap();
        registry
            .register(lock_plugin(
                "shared-b",
                vec![("scene:main", LockMode::Shared)],
            ))
            .unwrap();
        registry.load("shared-b").expect("共享锁兼容");

        // 释放之后独占锁可用。
        registry
            .register(lock_plugin(
                "late",
                vec![("scene:main", LockMode::Exclusive)],
            ))
            .unwrap();
        assert!(registry.load("late").is_err());
        registry.unload("shared-a").unwrap();
        registry.unload("shared-b").unwrap();
        registry.load("late").expect("锁已全部释放");

        assert_eq!(registry.resource_locks().len(), 1);
        assert_eq!(
            registry.resource_locks()[0].1.label(),
            "exclusive:scene:main"
        );
    }

    /// 全能力插件：快照/诊断窗口/权限/锁。
    struct FullPlugin;

    impl EditorPlugin for FullPlugin {
        fn manifest(&self) -> PluginManifest {
            PluginManifest::new("full", "完整插件", "1.2.3")
                .with_revision(7)
                .with_capability(Capability::Tool)
                .with_capability(Capability::Panel)
                .with_capability(Capability::MenuItem)
                .with_capability(Capability::Command)
                .with_capability(Capability::InspectorSection)
                .with_capability(Capability::AssetImporter)
                .with_capability(Capability::VisualScriptNode)
                .with_capability(Capability::SettingsPage)
                .with_capability(Capability::Gizmo)
                .with_capability(Capability::PublishStep)
                .with_capability(Capability::LuaModule)
                .with_capability(Capability::DiagnosticsWindow)
                .with_permission(Permission::ProjectRead)
                .with_permission(Permission::ProjectSuggest)
                .with_permission(Permission::Publish)
                .with_path_scope(PathScope::new("scripts/**"))
                .with_dependency("base")
        }

        fn register(&mut self, context: &mut PluginContext) {
            context.tool(ToolDescriptor::new("full.tool", "工具面").with_description("只读"));
            context.panel(PanelDescriptor::new("full.panel", "面板"));
            context.panel_draw("full.panel", |_, _| {});
            context.menu_item(MenuItemDescriptor {
                menu: "插件".to_owned(),
                id: "full.menu".to_owned(),
                title: "菜单".to_owned(),
                command: Some("full.cmd".to_owned()),
            });
            context.command(CommandDescriptor::new("full.cmd", "命令"));
            context.command_handler("full.cmd", |host| {
                host.submit(PluginAction::SetStatus("ran".to_owned()));
            });
            context.inspector_section(InspectorSectionDescriptor::new("full.inspector", "属性"));
            context.inspector_section_draw("full.inspector", |ui, _| {
                ui.label("插件属性");
            });
            context.asset_importer(ImporterDescriptor::new(
                "full.import",
                vec!["rlf".to_owned()],
            ));
            context.visual_script_node(VisualScriptNodeDescriptor::new("plugin.full.node", "节点"));
            context.settings_page(SettingsPageDescriptor::new("full.settings", "设置"));
            context.gizmo(GizmoDescriptor::new("full.gizmo", "移动"));
            context.publish_step(PublishStepDescriptor::new("full.publish", "打包", 10));
            context.lua_module(LuaModuleDescriptor::new("full", vec!["tick".to_owned()]));
            context.diagnostics_window(DiagnosticsWindowDescriptor::new("full.diag", "诊断"));
            context.diagnostics_window_draw("full.diag", |ui, host| {
                ui.label("插件诊断窗口");
                host.submit(PluginAction::SetStatus("diag".to_owned()));
            });
            context.lock("scene:main", LockMode::Shared);
        }
    }

    fn full_registry() -> PluginRegistry {
        let log = Rc::new(RefCell::new(Vec::new()));
        let mut registry = PluginRegistry::default();
        registry
            .register(Box::new(TestPlugin::new("base", &log)))
            .unwrap();
        registry.register(Box::new(FullPlugin)).unwrap();
        registry.load("full").expect("全能力插件加载");
        registry
    }

    #[test]
    fn capability_snapshot_covers_every_extension_point_and_verifies() {
        let registry = full_registry();
        let snapshot = registry.capability_snapshot();
        assert!(snapshot.verify(), "快照摘要必须自洽");
        let entry = snapshot.plugin("full").expect("full 在快照里");
        assert_eq!(entry.version, "1.2.3");
        assert_eq!(entry.revision, 7);
        assert_eq!(entry.abi_version, PLUGIN_ABI_VERSION);
        assert!(entry.loaded && entry.enabled);
        assert_eq!(entry.origin, "builtin");
        assert_eq!(
            entry.permissions,
            ["project-read", "project-suggest", "publish"]
        );
        assert_eq!(entry.file_scopes, ["scripts/**"]);
        assert_eq!(entry.panels, ["full.panel"]);
        assert_eq!(entry.menu_items, ["插件/full.menu"]);
        assert_eq!(entry.commands, ["full.cmd"]);
        assert_eq!(entry.inspector_sections, ["full.inspector"]);
        assert_eq!(entry.asset_importers, ["full.import:rlf"]);
        assert_eq!(entry.tools, ["full.tool"]);
        assert_eq!(entry.gizmos, ["full.gizmo"]);
        assert_eq!(entry.publish_steps, ["10:full.publish"]);
        assert_eq!(entry.lua_modules, ["full:tick"]);
        assert_eq!(entry.diagnostics_windows, ["full.diag"]);
        assert_eq!(entry.visual_script_nodes, ["plugin.full.node"]);
        assert_eq!(entry.settings_pages, ["full.settings"]);
        assert_eq!(entry.resource_locks, ["shared:scene:main"]);
        assert!(!entry.signed && !entry.trusted && entry.digest.is_none());

        let text = snapshot.to_json();
        assert_eq!(CapabilitySnapshot::from_json(&text).unwrap(), snapshot);

        let status = registry
            .statuses()
            .into_iter()
            .find(|status| status.id == "full")
            .unwrap();
        assert_eq!(status.revision, 7);
        assert_eq!(status.permissions.len(), 3);
        assert_eq!(status.file_scopes, ["scripts/**"]);
        assert_eq!(status.trust_label(), "内置");
        assert_eq!(status.resource_locks[0].resource, "scene:main");
    }

    #[test]
    fn diagnostics_window_draws_only_through_its_declared_callback() {
        let mut registry = full_registry();
        let mut host = TestHost::new(4);
        let context = egui::Context::default();
        let mut drawn = Ok(());
        let output = context.run(egui::RawInput::default(), |context| {
            egui::CentralPanel::default().show(context, |ui| {
                drawn = registry.draw_diagnostics_window("full.diag", ui, &mut host);
            });
        });
        drawn.unwrap();
        assert!(!output.shapes.is_empty());
        assert_eq!(host.actions, [PluginAction::SetStatus("diag".to_owned())]);
        assert_eq!(
            registry.owner_of_diagnostics_window("full.diag"),
            Some("full")
        );
        assert_eq!(registry.owner_of_command("full.cmd"), Some("full"));
        assert_eq!(registry.owner_of_panel("full.panel"), Some("full"));
        assert_eq!(
            registry.owner_of_inspector_section("full.inspector"),
            Some("full")
        );

        // 声明之外的绘制回调必须拒绝。
        struct UndeclaredWindow;
        impl EditorPlugin for UndeclaredWindow {
            fn manifest(&self) -> PluginManifest {
                PluginManifest::new("undeclared", "undeclared", "1.0.0")
            }
            fn register(&mut self, context: &mut PluginContext) {
                context.diagnostics_window_draw("ghost", |_, _| {});
            }
        }
        let mut registry = PluginRegistry::default();
        registry.register(Box::new(UndeclaredWindow)).unwrap();
        assert!(matches!(
            registry.load("undeclared").unwrap_err(),
            PluginError::Context { .. }
        ));
    }

    #[test]
    fn lua_module_declarations_are_validated() {
        struct LuaPlugin(LuaModuleDescriptor);
        impl EditorPlugin for LuaPlugin {
            fn manifest(&self) -> PluginManifest {
                PluginManifest::new("lua", "lua", "1.0.0")
            }
            fn register(&mut self, context: &mut PluginContext) {
                context.lua_module(self.0.clone());
            }
        }
        for module in [
            LuaModuleDescriptor::new("bad-name", vec!["tick".to_owned()]),
            LuaModuleDescriptor::new("lua", vec![]),
            LuaModuleDescriptor::new("lua", vec!["1bad".to_owned()]),
            LuaModuleDescriptor::new("lua", vec!["tick".to_owned(), "tick".to_owned()]),
        ] {
            let mut registry = PluginRegistry::default();
            registry.register(Box::new(LuaPlugin(module))).unwrap();
            assert!(
                matches!(
                    registry.load("lua").unwrap_err(),
                    PluginError::Context { .. }
                ),
                "非法 Lua 模块声明必须拒绝"
            );
        }

        let mut registry = PluginRegistry::default();
        registry
            .register(Box::new(LuaPlugin(LuaModuleDescriptor::new(
                "lua",
                vec!["tick".to_owned(), "reset".to_owned()],
            ))))
            .unwrap();
        registry.load("lua").unwrap();
        assert_eq!(registry.lua_modules()[0].1.name, "lua");
    }

    #[test]
    fn external_plugins_need_a_trusted_digest_and_valid_signature() {
        const KEY: &str = "00112233445566778899aabbccddeeff";
        let log = Rc::new(RefCell::new(Vec::new()));
        let package = Digest::of(b"external-package");

        let signing = |digest: Digest| {
            let key = from_hex(KEY).unwrap();
            let payload = signature_payload("ext", "1.0.0", PLUGIN_ABI_VERSION, 0, digest);
            PluginSignature {
                key_id: "dev".to_owned(),
                value: hmac_sha256_hex(&key, payload.as_bytes()),
            }
        };
        let manifest = PluginManifest::new("ext", "外部", "1.0.0")
            .with_digest(package)
            .with_signature(signing(package));

        let mut trust = TrustStore::empty();
        trust.keys.insert("dev".to_owned(), KEY.to_owned());
        trust.trusted.push(TrustedPlugin {
            id: "ext".to_owned(),
            version: Version::new(1, 0, 0),
            digest: package,
        });
        let mut registry = PluginRegistry::default()
            .with_trust_store(trust.clone())
            .with_trust_policy(TrustPolicy::RequireTrusted);
        registry
            .register_external(
                Box::new(TestPlugin::with_manifest(manifest.clone(), &log)),
                package,
            )
            .expect("已签名且在白名单里");
        let status = &registry.statuses()[0];
        assert!(status.signed && status.trusted);
        assert!(
            status.trust_label().contains("已签名·已信任"),
            "{}",
            status.trust_label()
        );

        // 白名单里没有这条摘要 → 拒绝（无签名也逃不过 RequireTrusted）。
        let unsigned = PluginManifest::new("ext", "外部", "1.0.0").with_digest(package);
        let mut unknown = PluginRegistry::default()
            .with_trust_store(trust.clone())
            .with_trust_policy(TrustPolicy::RequireTrusted);
        let error = unknown
            .register_external(
                Box::new(TestPlugin::with_manifest(unsigned, &log)),
                Digest::of(b"other-package"),
            )
            .unwrap_err();
        assert!(matches!(error, PluginError::Trust { .. }), "{error}");
        assert!(
            error.to_string().contains("not in the trust store"),
            "{error}"
        );

        // 签名与摘要不匹配 → 拒绝。
        let mut bad_signature = manifest.clone();
        bad_signature.signature = Some(PluginSignature {
            key_id: "dev".to_owned(),
            value: "00".repeat(32),
        });
        let mut registry = PluginRegistry::default()
            .with_trust_store(trust.clone())
            .with_trust_policy(TrustPolicy::RequireTrusted);
        let error = registry
            .register_external(
                Box::new(TestPlugin::with_manifest(bad_signature, &log)),
                package,
            )
            .unwrap_err();
        assert!(matches!(error, PluginError::Trust { .. }), "{error}");
        assert!(error.to_string().contains("signature"), "{error}");
    }

    #[test]
    fn blacklist_wins_for_builtin_plugins_too() {
        let log = Rc::new(RefCell::new(Vec::new()));
        let mut trust = TrustStore::empty();
        trust.blacklist.push(DenyEntry {
            id: "evil".to_owned(),
            versions: None,
            digest: None,
            reason: "exfiltrates project files".to_owned(),
        });
        let mut registry = PluginRegistry::default().with_trust_store(trust);
        let error = registry
            .register(Box::new(TestPlugin::new("evil", &log)))
            .unwrap_err();
        assert!(matches!(error, PluginError::Trust { .. }));
        assert!(error.to_string().contains("blacklisted"), "{error}");
        assert!(registry.names().is_empty());
    }

    #[test]
    fn event_journal_replays_to_the_same_capability_snapshot() {
        let log = Rc::new(RefCell::new(Vec::new()));
        let mut registry = PluginRegistry::default();
        registry
            .register(Box::new(TestPlugin::new("a", &log).panel()))
            .unwrap();
        registry
            .register(Box::new(TestPlugin::new("b", &log)))
            .unwrap();
        registry.load("a").unwrap();
        registry.set_enabled("b", false).unwrap();
        let recorded = registry.capability_snapshot();
        let events = registry.events().to_vec();
        assert!(events.len() >= 4);

        let mut replay = PluginRegistry::default();
        replay
            .register(Box::new(TestPlugin::new("a", &log).panel()))
            .unwrap();
        replay
            .register(Box::new(TestPlugin::new("b", &log)))
            .unwrap();
        let report = replay.replay_events(&events).unwrap();
        assert!(report.matches(&recorded));
        assert_eq!(report.snapshot.digest, recorded.digest);
        assert!(report.replayed >= 3);

        assert_eq!(
            PluginEvent::parse_jsonl(&PluginEvent::to_jsonl(&events)).unwrap(),
            events
        );
    }

    // E04-2：面板/菜单/命令回调。

    #[derive(Default)]
    struct UiBehavior {
        draw_panics: bool,
        run_panics: bool,
        seen_entity_count: Rc<RefCell<Option<usize>>>,
    }

    struct UiPlugin {
        manifest: PluginManifest,
        behavior: Rc<UiBehavior>,
        register_missing_draw: bool,
        menu_without_command: bool,
    }

    impl UiPlugin {
        fn new(id: &str) -> Self {
            Self {
                manifest: PluginManifest::new(id, id, "1.0.0"),
                behavior: Rc::new(UiBehavior::default()),
                register_missing_draw: false,
                menu_without_command: false,
            }
        }

        fn behavior(behavior: Rc<UiBehavior>) -> Self {
            Self {
                behavior,
                ..Self::new("ui")
            }
        }
    }

    impl EditorPlugin for UiPlugin {
        fn manifest(&self) -> PluginManifest {
            self.manifest.clone()
        }

        fn register(&mut self, context: &mut PluginContext) {
            let behavior = Rc::clone(&self.behavior);
            context.panel(PanelDescriptor::new("ui.panel", "UI 面板"));
            context.panel_draw("ui.panel", move |ui, host| {
                *behavior.seen_entity_count.borrow_mut() = Some(host.snapshot().entity_count);
                ui.label(format!("实体 {}", host.snapshot().entity_count));
                if behavior.draw_panics {
                    panic!("intentional draw panic");
                }
                host.submit(PluginAction::SetStatus("drawn".to_owned()));
            });
            context.menu_item(MenuItemDescriptor {
                menu: "插件".to_owned(),
                id: "ui.show".to_owned(),
                title: "UI".to_owned(),
                command: Some("ui.toggle".to_owned()),
            });
            context.command(CommandDescriptor::new("ui.toggle", "切换面板"));
            context.command_handler("ui.toggle", |host| {
                host.submit(PluginAction::TogglePanel {
                    panel: "ui.panel".to_owned(),
                });
            });
            context.command(CommandDescriptor::new("ui.run", "运行"));
            let behavior = Rc::clone(&self.behavior);
            context.command_handler("ui.run", move |host| {
                if behavior.run_panics {
                    panic!("intentional command panic");
                }
                host.submit(PluginAction::SetStatus("ran".to_owned()));
            });
            if self.register_missing_draw {
                context.panel_draw("ui.missing", |_, _| {});
            }
            if self.menu_without_command {
                context.menu_item(MenuItemDescriptor {
                    menu: "插件".to_owned(),
                    id: "ui.bad".to_owned(),
                    title: "坏条目".to_owned(),
                    command: Some("ui.unknown".to_owned()),
                });
            }
        }
    }

    struct TestHost {
        snapshot: HostSnapshot,
        actions: Vec<PluginAction>,
    }

    impl TestHost {
        fn new(entity_count: usize) -> Self {
            Self {
                snapshot: HostSnapshot {
                    entity_count,
                    ..HostSnapshot::default()
                },
                actions: Vec::new(),
            }
        }
    }

    impl PluginHost for TestHost {
        fn snapshot(&self) -> &HostSnapshot {
            &self.snapshot
        }

        fn submit(&mut self, action: PluginAction) {
            self.actions.push(action);
        }
    }

    fn draw_panel_once(
        registry: &mut PluginRegistry,
        host: &mut TestHost,
    ) -> Result<(), PluginError> {
        let context = egui::Context::default();
        let mut drawn = Ok(());
        let output = context.run(egui::RawInput::default(), |context| {
            egui::CentralPanel::default().show(context, |ui| {
                drawn = registry.draw_panel("ui.panel", ui, host);
            });
        });
        assert!(!output.shapes.is_empty(), "面板应产生绘制输出");
        drawn
    }

    #[test]
    fn extensions_follow_enable_disable_and_reappear_after_reload() {
        let mut registry = PluginRegistry::default();
        registry.register(Box::new(UiPlugin::new("ui"))).unwrap();
        registry.load("ui").unwrap();
        assert_eq!(registry.panels().len(), 1);
        assert_eq!(registry.menu_items().len(), 1);
        assert_eq!(registry.commands().len(), 2);
        assert!(registry.has_command("ui.run"));

        let mut host = TestHost::new(3);
        registry.run_command("ui.run", &mut host).unwrap();
        assert_eq!(host.actions, [PluginAction::SetStatus("ran".to_owned())]);

        registry.set_enabled("ui", false).unwrap();
        assert!(registry.panels().is_empty());
        assert!(registry.menu_items().is_empty());
        assert!(registry.commands().is_empty());
        assert!(!registry.has_command("ui.run"));
        assert_eq!(
            registry
                .run_command("ui.run", &mut host)
                .expect_err("禁用后命令不可用"),
            PluginError::Missing("ui.run".to_owned())
        );

        registry.set_enabled("ui", true).unwrap();
        assert_eq!(registry.panels().len(), 1);
        assert_eq!(registry.commands().len(), 2);
    }

    #[test]
    fn panel_draw_reads_snapshot_and_writes_only_through_actions() {
        let behavior = Rc::new(UiBehavior::default());
        let seen = Rc::clone(&behavior.seen_entity_count);
        let mut registry = PluginRegistry::default();
        registry
            .register(Box::new(UiPlugin::behavior(behavior)))
            .unwrap();
        registry.load("ui").unwrap();
        let mut host = TestHost::new(7);
        draw_panel_once(&mut registry, &mut host).unwrap();
        assert_eq!(*seen.borrow(), Some(7));
        assert_eq!(
            host.actions,
            [PluginAction::SetStatus("drawn".to_owned())],
            "面板只能提交动作"
        );
    }

    #[test]
    fn draw_and_command_panics_are_isolated_and_reported() {
        let behavior = Rc::new(UiBehavior {
            draw_panics: true,
            run_panics: true,
            seen_entity_count: Rc::new(RefCell::new(None)),
        });
        let mut registry = PluginRegistry::default();
        registry
            .register(Box::new(UiPlugin::behavior(Rc::clone(&behavior))))
            .unwrap();
        registry.load("ui").unwrap();
        let mut host = TestHost::new(1);
        assert_eq!(
            draw_panel_once(&mut registry, &mut host).expect_err("绘制 panic 隔离"),
            PluginError::Panicked("ui".to_owned())
        );
        assert_eq!(
            registry
                .run_command("ui.run", &mut host)
                .expect_err("命令 panic 隔离"),
            PluginError::Panicked("ui".to_owned())
        );
        let status = &registry.statuses()[0];
        assert!(status.error.as_deref().unwrap().contains("panicked"));
        // 隔离之后注册表本身仍可用：禁用/重新启用不受影响。
        registry.set_enabled("ui", false).unwrap();
        registry.set_enabled("ui", true).unwrap();
        assert!(registry.is_loaded("ui"));
    }

    struct ExtPlugin {
        manifest: PluginManifest,
        importer_extension: Option<&'static str>,
        node_kind: Option<&'static str>,
    }

    impl ExtPlugin {
        fn new(id: &str) -> Self {
            Self {
                manifest: PluginManifest::new(id, id, "1.0.0"),
                importer_extension: None,
                node_kind: None,
            }
        }
    }

    impl EditorPlugin for ExtPlugin {
        fn manifest(&self) -> PluginManifest {
            self.manifest.clone()
        }

        fn register(&mut self, context: &mut PluginContext) {
            context.inspector_section(InspectorSectionDescriptor::new(
                format!("{}.inspector", self.manifest.id),
                "插件检查器",
            ));
            context.inspector_section_draw(
                format!("{}.inspector", self.manifest.id),
                |ui, host| {
                    ui.label(format!("插件检查器：{:?}", host.snapshot().selected_entity));
                    host.submit(PluginAction::SetStatus("inspector-drawn".to_owned()));
                },
            );
            if let Some(extension) = self.importer_extension {
                context.asset_importer(ImporterDescriptor::new(
                    format!("{}.import", self.manifest.id),
                    vec![extension.to_owned()],
                ));
            }
            if let Some(kind) = self.node_kind {
                context.visual_script_node(VisualScriptNodeDescriptor::new(kind, "插件节点"));
            }
        }
    }

    #[test]
    fn inspector_importer_and_node_extensions_are_aggregated() {
        let mut registry = PluginRegistry::default();
        registry
            .register(Box::new(ExtPlugin {
                importer_extension: Some("rlstats"),
                node_kind: Some("plugin.ext.node"),
                ..ExtPlugin::new("ext")
            }))
            .unwrap();
        registry.load("ext").unwrap();
        assert_eq!(registry.inspector_sections().len(), 1);
        assert_eq!(
            registry.asset_importers()[0].1.extensions,
            ["rlstats".to_owned()]
        );
        assert_eq!(registry.visual_script_nodes()[0].1.kind, "plugin.ext.node");

        let mut host = TestHost::new(1);
        host.snapshot.selected_entity = Some(9);
        let context = egui::Context::default();
        let mut drawn = Ok(());
        let output = context.run(egui::RawInput::default(), |context| {
            egui::CentralPanel::default().show(context, |ui| {
                drawn = registry.draw_inspector_section("ext.inspector", ui, &mut host);
            });
        });
        drawn.unwrap();
        assert!(!output.shapes.is_empty());
        assert_eq!(
            host.actions,
            [PluginAction::SetStatus("inspector-drawn".to_owned())]
        );

        registry.set_enabled("ext", false).unwrap();
        assert!(registry.inspector_sections().is_empty());
        assert!(registry.asset_importers().is_empty());
        assert!(registry.visual_script_nodes().is_empty());
    }

    #[test]
    fn importer_extension_and_node_kind_conflicts_are_rejected() {
        let mut registry = PluginRegistry::default();
        registry
            .register(Box::new(ExtPlugin {
                importer_extension: Some("rlstats"),
                node_kind: Some("plugin.ext.node"),
                ..ExtPlugin::new("first")
            }))
            .unwrap();
        registry.load("first").unwrap();

        let mut duplicate_importer = ExtPlugin::new("second");
        duplicate_importer.importer_extension = Some("rlstats");
        registry.register(Box::new(duplicate_importer)).unwrap();
        assert!(matches!(
            registry.load("second").expect_err("扩展名撞车"),
            PluginError::Context { .. }
        ));

        let mut duplicate_node = ExtPlugin::new("third");
        duplicate_node.importer_extension = Some("other");
        duplicate_node.node_kind = Some("plugin.ext.node");
        registry.register(Box::new(duplicate_node)).unwrap();
        assert!(matches!(
            registry.load("third").expect_err("节点 kind 撞车"),
            PluginError::Context { .. }
        ));

        let mut bad_extension = ExtPlugin::new("fourth");
        bad_extension.importer_extension = Some(".Upper");
        registry.register(Box::new(bad_extension)).unwrap();
        assert!(matches!(
            registry.load("fourth").expect_err("扩展名必须小写无点"),
            PluginError::Context { .. }
        ));
    }

    #[test]
    fn conflicting_or_undeclared_extensions_are_rejected() {
        let mut registry = PluginRegistry::default();
        registry.register(Box::new(UiPlugin::new("ui"))).unwrap();
        registry.load("ui").unwrap();

        // 跨插件重名命令：第二个插件拒绝加载，且不污染状态。
        let mut duplicate = UiPlugin::new("other");
        duplicate.manifest.capabilities.insert(Capability::Command);
        registry.register(Box::new(duplicate)).unwrap();
        assert!(matches!(
            registry.load("other").expect_err("命令重名"),
            PluginError::Context { plugin, .. } if plugin == "other"
        ));
        assert!(!registry.is_loaded("other"));
        assert!(registry.is_loaded("ui"), "已加载插件不受影响");

        let mut missing_draw = UiPlugin::new("missing");
        missing_draw.register_missing_draw = true;
        let mut registry = PluginRegistry::default();
        registry.register(Box::new(missing_draw)).unwrap();
        assert!(matches!(
            registry.load("missing").expect_err("未声明的绘制回调"),
            PluginError::Context { .. }
        ));

        let mut bad_menu = UiPlugin::new("badmenu");
        bad_menu.menu_without_command = true;
        let mut registry = PluginRegistry::default();
        registry.register(Box::new(bad_menu)).unwrap();
        assert!(matches!(
            registry.load("badmenu").expect_err("菜单引用未知命令"),
            PluginError::Context { .. }
        ));
    }
}
