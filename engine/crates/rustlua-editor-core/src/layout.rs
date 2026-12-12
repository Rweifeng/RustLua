//! Persisted editor layout / workspace state (docs/55 P1 + 阶段 3).
//!
//! Requirements from the plan: "可保存的停靠布局、默认布局、布局重置和损坏恢复", with the
//! acceptance "布局 100 次保存/恢复". That is exactly what this module provides:
//!
//! * a small, versioned, human-readable file at `<project>/.cache/editor/layout.json`
//!   (same place and style as `hierarchy-state.json`, and equally outside the scene format);
//! * **tolerant loading**: a missing file, a truncated file, or a value of the wrong type
//!   never panics — it falls back to defaults and reports why;
//! * **forward compatibility**: unknown top-level keys are preserved across a save, so a newer
//!   build's extra settings survive an older build writing the file;
//! * **round-trip stability**: save → load → save is byte-identical (locked by a 100-cycle test).
//!
//! Serialization is written by hand over `serde_json::Value` (matching how `util.rs` persists
//! the Hierarchy collapse state); the one exception is `dock_tree`, which is egui_dock's own
//! serde output stored verbatim as a `Value` — this module never interprets it.

use std::{
    collections::BTreeMap,
    io,
    path::{Path, PathBuf},
};

/// Bumped when the on-disk shape changes in a way that needs migration.
///
/// 2（M27-00 阶段 2）：新增 `dock_tree`。v1 文件只是缺这个键，读回来就是"没有存过布局树"，
/// 于是用默认树——不需要真正的迁移步骤，所以下面 `clamp` 直接把旧版本号升到 2。
pub const LAYOUT_VERSION: u32 = 2;

/// Panel keys used in `panel_widths`. Kept as data so unknown keys are preserved.
pub const PANEL_RESOURCE: &str = "resource";
pub const PANEL_HIERARCHY: &str = "hierarchy";
pub const PANEL_INSPECTOR: &str = "inspector";
pub const PANEL_CONSOLE: &str = "console";
/// P3-E01-3 时间线标签（与控制台同叶，默认可见）。
pub const PANEL_TIMELINE: &str = "timeline";
/// P3-E03-2 可视化脚本画布（默认隐藏，打开 `.vgraph` 时出现）。
pub const PANEL_GRAPH: &str = "graph";
/// M75-03 内置 AI 助手标签（与属性同叶，默认可见）。
pub const PANEL_ASSISTANT: &str = "assistant";
/// M76-04 UI Studio（默认隐藏，同名标签在 View 菜单打开）。
pub const PANEL_UI_STUDIO: &str = "ui_studio";
/// 中央工作区的两个视图标签（M27-00 阶段 2 收尾：View 菜单逐项可切）。
/// 只进 `panel_visible`，不进 `panel_widths`——它们的尺寸由所在叶子的拆分比例决定。
pub const PANEL_SCENE_VIEW: &str = "scene_view";
pub const PANEL_GAME_VIEW: &str = "game_view";

/// 面板宽度的合法范围（点）：过窄会裁字，过宽会挤掉 Scene View。
const PANEL_WIDTH_MIN: f32 = 120.0;
const PANEL_WIDTH_MAX: f32 = 900.0;
const ZOOM_MIN: f32 = 0.1;
const ZOOM_MAX: f32 = 8.0;

/// 工作台标签 / 视图模式 / 工具 / 密度的合法取值。
const KNOWN_TABS: &[&str] = &["scene", "game"];
const KNOWN_VIEW_MODES: &[&str] = &["2d", "3d", "prefab"];
const KNOWN_TOOLS: &[&str] = &["select", "move", "rotate", "scale"];
const KNOWN_DENSITIES: &[&str] = &["compact", "comfortable"];
/// Gizmo 变换空间（docs/55 P1 的 Local/World）。
const KNOWN_GIZMO_SPACES: &[&str] = &["world", "local"];
/// Gizmo 轴心模式（docs/55 P1 的 Pivot/Center）。
const KNOWN_GIZMO_PIVOTS: &[&str] = &["pivot", "center"];
/// Game 视图缩放模式：`fit`（等比适配）/ `actual`（1:1 物理像素）。
const KNOWN_GAME_VIEW_ZOOMS: &[&str] = &["fit", "actual"];
/// M75-03 助手服务商（与 `rustlua_editor_ai::ProviderKind` 的 serde 名一致）。
const KNOWN_ASSISTANT_PROVIDERS: &[&str] = &["openai", "anthropic", "ollama"];

/// 内置 AI 助手的**非密钥**设置（M75-03）。
///
/// 新版本把它写在**用户级** `<用户主目录>/.rustlua/editor.json`（见 [`crate::user_config`]）：
/// 服务商属于这台机器的这个用户，换工程不该重置。本类型仍被布局加载器读取，只为了
/// 迁移旧工程里已经存过的值。
///
/// 密钥永远不在这里：Windows 下它由 DPAPI 加密后单独存 `assistant.key`。
#[derive(Clone, Debug, PartialEq)]
pub struct AssistantLayout {
    /// `openai` / `anthropic` / `ollama`。
    pub provider: String,
    /// 空串 = 用该服务商的默认地址（首次运行可由 `RUSTLUA_AI_*` 环境变量补足）。
    pub base_url: String,
    /// 空串 = 用该服务商的默认模型。
    pub model: String,
    pub max_tokens: u32,
}

impl Default for AssistantLayout {
    fn default() -> Self {
        Self {
            provider: "openai".to_owned(),
            base_url: String::new(),
            model: String::new(),
            max_tokens: 4096,
        }
    }
}

/// 编辑器外观偏好（**用户级**，存 `<用户主目录>/.rustlua/editor.json` 的 `appearance`）。
///
/// 与工程的布局分开：换工程不该把主题重置。未知取值按 `dark` 处理——旧版本/手改
/// 文件给出无法识别的主题名时，宁可回到默认深色，也不要让编辑器看起来"没皮肤"。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppearanceSettings {
    /// `dark` / `light` / `system`。
    pub theme: String,
}

impl Default for AppearanceSettings {
    fn default() -> Self {
        Self {
            theme: "dark".to_owned(),
        }
    }
}

impl AppearanceSettings {
    /// 规范化主题名：只认识三个合法值，其余一律回落到 `dark`。
    #[must_use]
    pub fn normalized_theme(&self) -> &'static str {
        match self.theme.as_str() {
            "light" => "light",
            "system" => "system",
            _ => "dark",
        }
    }

    /// 设置主题（同时规范化非法值），返回是否真的变了。
    pub fn set_theme(&mut self, theme: &str) -> bool {
        let next = match theme {
            "light" => "light",
            "system" => "system",
            _ => "dark",
        };
        if self.theme == next {
            return false;
        }
        self.theme = next.to_owned();
        true
    }
}

/// 一个持久化的 Lua 断点：工程根相对路径 + 1 基行号。
///
/// 只存相对路径（绝对路径换机器就废，且会把用户目录写进工程）；行号 0、重复项、
/// `..` 越界路径在 `clamp` 里被丢弃。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BreakpointLayout {
    pub path: String,
    pub line: u32,
}
/// One persisted layout.
#[derive(Clone, Debug, PartialEq)]
pub struct EditorLayout {
    pub version: u32,
    /// 面板宽度（点），key 见 `PANEL_*`。
    pub panel_widths: BTreeMap<String, f32>,
    /// 面板可见性（资源面板/控制台等）。
    pub panel_visible: BTreeMap<String, bool>,
    /// 工作区工具栏的可勾选项（`编辑 ▸ 工具栏`）。缺键 = 该项用默认精简集。
    pub toolbar_visible: BTreeMap<String, bool>,
    pub workspace_tab: String,
    pub scene_view_mode: String,
    pub scene_tool: String,
    /// Gizmo 变换空间：`world` / `local`。
    pub gizmo_space: String,
    /// Gizmo 轴心模式：`pivot` / `center`。
    pub gizmo_pivot: String,
    pub scene_zoom: f32,
    pub preview_resolution: (u32, u32),
    /// Game 视图缩放模式：`fit` / `actual`。
    pub game_view_zoom: String,
    pub density: String,
    /// dock 树（egui_dock 的 serde 输出，原样存取）。`None` = 没存过 → 用默认布局树。
    ///
    /// 用 `Box` 是为了 `LayoutLoad` 的变体大小（clippy `large_enum_variant`）：这棵树本来
    /// 就只在加载/保存时读一次，多一层间接不影响任何热路径。
    pub dock_tree: Option<Box<serde_json::Value>>,
    /// 内置 AI 助手的非密钥设置（M75-03）。`None` = 没存过。
    ///
    /// 只读：新版本不再把助手设置写进工程布局（它们属于用户，见 [`crate::user_config`]）。
    pub assistant: Option<AssistantLayout>,
    /// 设备模拟设置（机型预设 / 触摸 / 摇杆 / 竖屏锁定）。`None` = 未启用设备模拟。
    pub device_sim: Option<DeviceSimLayout>,
    /// Lua 断点（工程根相对路径 + 行号）。空 = 没有断点。
    ///
    /// 断点属于**工程**而不是编辑器会话：重启编辑器、重开同一工程要能继续调试。
    /// 跨工程由 `reset_project_scoped_state` + 本工程的 layout 回填来隔离。
    pub breakpoints: Vec<BreakpointLayout>,
}

impl Default for EditorLayout {
    fn default() -> Self {
        Self {
            version: LAYOUT_VERSION,
            panel_widths: BTreeMap::from([
                (PANEL_RESOURCE.to_owned(), 200.0),
                (PANEL_HIERARCHY.to_owned(), 240.0),
                (PANEL_INSPECTOR.to_owned(), 320.0),
                (PANEL_CONSOLE.to_owned(), 150.0),
            ]),
            panel_visible: BTreeMap::from([
                (PANEL_RESOURCE.to_owned(), true),
                (PANEL_HIERARCHY.to_owned(), true),
                (PANEL_INSPECTOR.to_owned(), true),
                (PANEL_CONSOLE.to_owned(), true),
                (PANEL_TIMELINE.to_owned(), true),
                (PANEL_GRAPH.to_owned(), false),
                (PANEL_SCENE_VIEW.to_owned(), true),
                (PANEL_GAME_VIEW.to_owned(), true),
                (PANEL_ASSISTANT.to_owned(), true),
                (PANEL_UI_STUDIO.to_owned(), false),
            ]),
            // 空 = 全用编辑器侧的精简默认值（默认只显示高频项）。
            toolbar_visible: BTreeMap::new(),
            workspace_tab: "scene".to_owned(),
            scene_view_mode: "2d".to_owned(),
            scene_tool: "select".to_owned(),
            gizmo_space: "world".to_owned(),
            gizmo_pivot: "pivot".to_owned(),
            scene_zoom: 1.0,
            preview_resolution: (1280, 720),
            game_view_zoom: "fit".to_owned(),
            density: "compact".to_owned(),
            dock_tree: None,
            assistant: None,
            device_sim: None,
            breakpoints: Vec::new(),
        }
    }
}

/// 设备模拟的持久化形状（机型预设 + 三个开关）。`preset` 为下标，
/// `None` 表示自定义（不模拟）；下标越界由加载端钳制（见
/// `editor::device_sim::DeviceSimState::apply_layout`）。
#[derive(Clone, Debug, PartialEq)]
pub struct DeviceSimLayout {
    pub preset: Option<u32>,
    pub touch_sim: bool,
    pub joystick: bool,
    pub lock_portrait: bool,
}

impl Default for DeviceSimLayout {
    fn default() -> Self {
        Self {
            preset: None,
            touch_sim: true,
            joystick: true,
            lock_portrait: false,
        }
    }
}

impl EditorLayout {
    #[must_use]
    pub fn new_default() -> Self {
        Self::default()
    }

    /// 该面板宽度（缺失或非法时回落到默认值）。
    #[must_use]
    pub fn panel_width(&self, panel: &str) -> f32 {
        self.panel_widths
            .get(panel)
            .copied()
            .filter(|width| width.is_finite())
            .unwrap_or_else(|| {
                Self::default()
                    .panel_widths
                    .get(panel)
                    .copied()
                    .unwrap_or(240.0)
            })
    }

    /// 面板是否可见（缺失时默认可见）。
    #[must_use]
    pub fn panel_is_visible(&self, panel: &str) -> bool {
        self.panel_visible.get(panel).copied().unwrap_or(true)
    }

    /// 收敛非法取值（不 panic）：供 `load` 与外部直接构造后调用。
    pub fn clamp(&mut self) {
        // 旧版本文件升级：v2 相对 v1 只多了 `dock_tree`，缺键就是"没存过"，所以直接盖章成
        // 新版本号，下一次保存即为完整的 v2 形状（`version` 为 0 也走这一条）。
        // 比当前构建更新的版本保持原样（未知键已由 `save` 保留）。
        if self.version < LAYOUT_VERSION {
            self.version = LAYOUT_VERSION;
        }
        // 断点：只留工程内相对路径 + 正行号，去重后排序并限量（布局文件是用户可编辑的，
        // 不能信任里面的路径——绝对路径换机器就废，`..` 会指到工程外）。
        let mut seen = std::collections::BTreeSet::new();
        self.breakpoints.retain(|point| {
            let path = point.path.trim();
            !path.is_empty()
                && point.line > 0
                && !Path::new(path).is_absolute()
                && !path.starts_with("..")
                && !path.contains(':')
                && seen.insert((path.to_owned(), point.line))
        });
        for point in &mut self.breakpoints {
            point.path = point.path.trim().replace('\\', "/");
        }
        self.breakpoints
            .sort_by(|a, b| a.path.cmp(&b.path).then(a.line.cmp(&b.line)));
        self.breakpoints.truncate(512);

        for (key, width) in self.panel_widths.iter_mut() {
            let fallback = Self::default().panel_width(key);
            if !width.is_finite() {
                *width = fallback;
            }
            *width = width.clamp(PANEL_WIDTH_MIN, PANEL_WIDTH_MAX);
        }
        if !self.scene_zoom.is_finite() {
            self.scene_zoom = 1.0;
        }
        self.scene_zoom = self.scene_zoom.clamp(ZOOM_MIN, ZOOM_MAX);
        let (width, height) = self.preview_resolution;
        if width == 0 || height == 0 || width > 16_384 || height > 16_384 {
            self.preview_resolution = (1280, 720);
        }
        if !KNOWN_TABS.contains(&self.workspace_tab.as_str()) {
            self.workspace_tab = "scene".to_owned();
        }
        if !KNOWN_VIEW_MODES.contains(&self.scene_view_mode.as_str()) {
            self.scene_view_mode = "2d".to_owned();
        }
        if !KNOWN_TOOLS.contains(&self.scene_tool.as_str()) {
            self.scene_tool = "select".to_owned();
        }
        if !KNOWN_GIZMO_SPACES.contains(&self.gizmo_space.as_str()) {
            self.gizmo_space = "world".to_owned();
        }
        if !KNOWN_GIZMO_PIVOTS.contains(&self.gizmo_pivot.as_str()) {
            self.gizmo_pivot = "pivot".to_owned();
        }
        if !KNOWN_GAME_VIEW_ZOOMS.contains(&self.game_view_zoom.as_str()) {
            self.game_view_zoom = "fit".to_owned();
        }
        if !KNOWN_DENSITIES.contains(&self.density.as_str()) {
            self.density = "compact".to_owned();
        }
        if let Some(assistant) = self.assistant.as_mut() {
            if !KNOWN_ASSISTANT_PROVIDERS.contains(&assistant.provider.as_str()) {
                assistant.provider = "openai".to_owned();
            }
            if assistant.max_tokens == 0 || assistant.max_tokens > 32_768 {
                assistant.max_tokens = 4096;
            }
        }
        if let Some(device_sim) = self.device_sim.as_mut() {
            // 下标钳制到"能存进 u32 的小值"；具体预设表长度由编辑器加载端判断
            // （本 crate 不认识机型表，见 `DeviceSimState::apply_layout`）。
            if device_sim.preset.is_some_and(|index| index > 0xFF) {
                device_sim.preset = None;
            }
        }
    }

    /// 校验（`clamp` 已保证合法，这里给出显式报告供测试/诊断使用）。
    pub fn validate(&self) -> Result<(), String> {
        if self.version == 0 {
            return Err("version 不得为 0".to_owned());
        }
        for (key, width) in &self.panel_widths {
            if !width.is_finite() {
                return Err(format!("面板 {key} 宽度不是有限数"));
            }
            if *width < PANEL_WIDTH_MIN || *width > PANEL_WIDTH_MAX {
                return Err(format!("面板 {key} 宽度越界：{width}"));
            }
        }
        if !self.scene_zoom.is_finite() || self.scene_zoom < ZOOM_MIN || self.scene_zoom > ZOOM_MAX
        {
            return Err(format!("缩放越界：{}", self.scene_zoom));
        }
        Ok(())
    }

    /// 序列化为 JSON（未知键由 `save` 负责合并保留）。
    #[must_use]
    pub fn to_json(&self) -> serde_json::Value {
        serde_json::json!({
            "version": self.version,
            "panel_widths": self.panel_widths,
            "panel_visible": self.panel_visible,
            "toolbar_visible": self.toolbar_visible,
            "workspace_tab": self.workspace_tab,
            "scene_view_mode": self.scene_view_mode,
            "scene_tool": self.scene_tool,
            "gizmo_space": self.gizmo_space,
            "gizmo_pivot": self.gizmo_pivot,
            "scene_zoom": self.scene_zoom,
            "preview_resolution": [self.preview_resolution.0, self.preview_resolution.1],
            "game_view_zoom": self.game_view_zoom,
            "density": self.density,
            "dock_tree": self.dock_tree.as_deref().cloned(),
            "assistant": self.assistant.as_ref().map(|assistant| serde_json::json!({
                "provider": assistant.provider,
                "base_url": assistant.base_url,
                "model": assistant.model,
                "max_tokens": assistant.max_tokens,
            })),
            "device_sim": self.device_sim.as_ref().map(|device_sim| serde_json::json!({
                "preset": device_sim.preset,
                "touch_sim": device_sim.touch_sim,
                "joystick": device_sim.joystick,
                "lock_portrait": device_sim.lock_portrait,
            })),
            "breakpoints": self
                .breakpoints
                .iter()
                .map(|point| serde_json::json!({ "path": point.path, "line": point.line }))
                .collect::<Vec<_>>(),
        })
    }

    /// 从 JSON 宽松解析：缺字段/类型不符回落到默认值，非法值收敛。
    #[must_use]
    pub fn from_json(value: &serde_json::Value) -> Self {
        let mut layout = Self::default();
        if let Some(version) = value.get("version").and_then(serde_json::Value::as_u64) {
            layout.version = version as u32;
        }
        if let Some(widths) = value.get("panel_widths").and_then(|v| v.as_object()) {
            for (key, width) in widths {
                if let Some(width) = width.as_f64() {
                    layout.panel_widths.insert(key.clone(), width as f32);
                }
            }
        }
        if let Some(visible) = value.get("panel_visible").and_then(|v| v.as_object()) {
            for (key, value) in visible {
                if let Some(value) = value.as_bool() {
                    layout.panel_visible.insert(key.clone(), value);
                }
            }
        }
        if let Some(visible) = value.get("toolbar_visible").and_then(|v| v.as_object()) {
            for (key, value) in visible {
                if let Some(value) = value.as_bool() {
                    layout.toolbar_visible.insert(key.clone(), value);
                }
            }
        }
        if let Some(tab) = value.get("workspace_tab").and_then(|v| v.as_str()) {
            layout.workspace_tab = tab.to_owned();
        }
        if let Some(mode) = value.get("scene_view_mode").and_then(|v| v.as_str()) {
            layout.scene_view_mode = mode.to_owned();
        }
        if let Some(tool) = value.get("scene_tool").and_then(|v| v.as_str()) {
            layout.scene_tool = tool.to_owned();
        }
        if let Some(space) = value.get("gizmo_space").and_then(|v| v.as_str()) {
            layout.gizmo_space = space.to_owned();
        }
        if let Some(pivot) = value.get("gizmo_pivot").and_then(|v| v.as_str()) {
            layout.gizmo_pivot = pivot.to_owned();
        }
        if let Some(zoom) = value.get("scene_zoom").and_then(serde_json::Value::as_f64) {
            layout.scene_zoom = zoom as f32;
        }
        if let Some([width, height]) = value
            .get("preview_resolution")
            .and_then(|v| v.as_array())
            .and_then(|values| match values.as_slice() {
                [width, height] => Some([width.as_u64(), height.as_u64()]),
                _ => None,
            })
            .and_then(|[width, height]| Some([width?, height?]))
        {
            layout.preview_resolution = (width as u32, height as u32);
        }
        if let Some(zoom) = value.get("game_view_zoom").and_then(|v| v.as_str()) {
            layout.game_view_zoom = zoom.to_owned();
        }
        if let Some(density) = value.get("density").and_then(|v| v.as_str()) {
            layout.density = density.to_owned();
        }
        // 只认"是个对象"，内容留给 `dock::deserialize` 校验：这一层不负责读懂 dock 树。
        // 类型不符（含 v1 里不该出现的 `null`）就当没存过。
        if let Some(tree) = value.get("dock_tree").filter(|v| v.is_object()) {
            layout.dock_tree = Some(Box::new(tree.clone()));
        }
        if let Some(assistant) = value.get("assistant").and_then(|v| v.as_object()) {
            let mut stored = AssistantLayout::default();
            if let Some(provider) = assistant.get("provider").and_then(|v| v.as_str()) {
                stored.provider = provider.to_owned();
            }
            if let Some(base_url) = assistant.get("base_url").and_then(|v| v.as_str()) {
                stored.base_url = base_url.to_owned();
            }
            if let Some(model) = assistant.get("model").and_then(|v| v.as_str()) {
                stored.model = model.to_owned();
            }
            if let Some(max_tokens) = assistant
                .get("max_tokens")
                .and_then(serde_json::Value::as_u64)
            {
                stored.max_tokens = u32::try_from(max_tokens).unwrap_or(4096);
            }
            layout.assistant = Some(stored);
        }
        if let Some(device_sim) = value.get("device_sim").and_then(|v| v.as_object()) {
            let mut stored = DeviceSimLayout::default();
            if let Some(preset) = device_sim.get("preset").and_then(serde_json::Value::as_u64) {
                stored.preset = Some(u32::try_from(preset).unwrap_or(0));
            }
            if let Some(touch_sim) = device_sim.get("touch_sim").and_then(|v| v.as_bool()) {
                stored.touch_sim = touch_sim;
            }
            if let Some(joystick) = device_sim.get("joystick").and_then(|v| v.as_bool()) {
                stored.joystick = joystick;
            }
            if let Some(lock_portrait) = device_sim.get("lock_portrait").and_then(|v| v.as_bool()) {
                stored.lock_portrait = lock_portrait;
            }
            layout.device_sim = Some(stored);
        }
        if let Some(points) = value.get("breakpoints").and_then(|v| v.as_array()) {
            for point in points {
                let Some(path) = point.get("path").and_then(|v| v.as_str()) else {
                    continue;
                };
                let Some(line) = point.get("line").and_then(serde_json::Value::as_u64) else {
                    continue;
                };
                layout.breakpoints.push(BreakpointLayout {
                    path: path.to_owned(),
                    line: u32::try_from(line).unwrap_or(0),
                });
            }
        }
        layout.clamp();
        layout
    }
}

/// 加载结果：调用方据此决定提示与是否落盘。
#[derive(Clone, Debug, PartialEq)]
pub enum LayoutLoad {
    /// 读到并收敛后的布局。
    ///
    /// 用 `Box` 压住枚举变体大小（clippy `large_enum_variant`）：布局只在加载/保存时搬一次，
    /// 多一层间接不在热路径上。
    Loaded(Box<EditorLayout>),
    /// 文件不存在（首次打开项目）：用默认布局，**不算错误**。
    Missing,
    /// 文件存在但损坏/非法：用默认布局，并给出原因（**不覆盖**源文件）。
    Fallback { reason: String },
}

impl LayoutLoad {
    /// 无论成功与否都拿到一份可用布局。
    #[must_use]
    pub fn layout(&self) -> EditorLayout {
        match self {
            Self::Loaded(layout) => (**layout).clone(),
            Self::Missing | Self::Fallback { .. } => EditorLayout::default(),
        }
    }

    #[must_use]
    pub fn is_fallback(&self) -> bool {
        matches!(self, Self::Fallback { .. })
    }

    #[must_use]
    pub fn reason(&self) -> Option<&str> {
        match self {
            Self::Fallback { reason } => Some(reason),
            _ => None,
        }
    }
}

/// `<project>/.cache/editor/layout.json`（与 hierarchy-state.json 同目录，不进场景格式）。
#[must_use]
pub fn layout_path(project_root: &Path) -> PathBuf {
    project_root
        .join(".cache")
        .join("editor")
        .join("layout.json")
}

/// 读取布局；任何问题都退化为默认布局而不 panic。
#[must_use]
pub fn load_layout(project_root: &Path) -> LayoutLoad {
    let path = layout_path(project_root);
    let Ok(text) = std::fs::read_to_string(&path) else {
        return LayoutLoad::Missing;
    };
    let value = match serde_json::from_str::<serde_json::Value>(&text) {
        Ok(value) => value,
        Err(error) => {
            return LayoutLoad::Fallback {
                reason: format!("布局文件无法解析：{error}"),
            };
        }
    };
    if !value.is_object() {
        return LayoutLoad::Fallback {
            reason: "布局文件顶层不是对象".to_owned(),
        };
    }
    let layout = EditorLayout::from_json(&value);
    match layout.validate() {
        Ok(()) => LayoutLoad::Loaded(Box::new(layout)),
        Err(reason) => LayoutLoad::Fallback { reason },
    }
}

/// 原子落盘（tmp + rename），并**保留**文件里的未知顶层键。
pub fn save_layout(project_root: &Path, layout: &EditorLayout) -> io::Result<()> {
    let path = layout_path(project_root);
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(parent)?;

    // 合并已有未知键：新版本写的设置不会被旧版本抹掉。
    let mut value = std::fs::read_to_string(&path)
        .ok()
        .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
        .filter(serde_json::Value::is_object)
        .unwrap_or_else(|| serde_json::json!({}));
    {
        let object = value
            .as_object_mut()
            .expect("value was normalized to an object");
        for (key, incoming) in layout
            .to_json()
            .as_object()
            .expect("to_json yields an object")
        {
            object.insert(key.clone(), incoming.clone());
        }
    }
    let text = serde_json::to_string_pretty(&value)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    let temporary = path.with_extension("json.tmp");
    std::fs::write(&temporary, text.as_bytes())?;
    std::fs::rename(&temporary, &path)?;
    Ok(())
}

/// 重置为默认布局并落盘。
pub fn reset_layout(project_root: &Path) -> io::Result<EditorLayout> {
    let layout = EditorLayout::default();
    save_layout(project_root, &layout)?;
    Ok(layout)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_root(label: &str) -> PathBuf {
        static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let counter = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let root = std::env::temp_dir().join(format!(
            "rustlua-layout-{label}-{}-{counter}-{nanos}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("temp root");
        root
    }

    #[test]
    fn missing_file_is_not_an_error() {
        let root = temp_root("missing");
        let load = load_layout(&root);
        assert_eq!(load, LayoutLoad::Missing);
        assert!(!load.is_fallback());
        assert_eq!(load.layout(), EditorLayout::default());
        let _ = std::fs::remove_dir_all(root);
    }

    /// Gizmo 变换空间（第 43 轮 P1）随布局持久化；未知/损坏值收敛回 `world`。
    #[test]
    fn gizmo_space_persists_and_converges() {
        let root = temp_root("gizmo-space");
        let layout = EditorLayout {
            gizmo_space: "local".to_owned(),
            gizmo_pivot: "center".to_owned(),
            ..EditorLayout::default()
        };
        save_layout(&root, &layout).expect("save");
        match load_layout(&root) {
            LayoutLoad::Loaded(loaded) => {
                assert_eq!(loaded.gizmo_space, "local", "局部空间必须被记住");
                assert_eq!(loaded.gizmo_pivot, "center", "中心轴心必须被记住");
                assert_eq!(*loaded, layout);
            }
            other => panic!("加载失败：{other:?}"),
        }
        // 损坏值（手改/降级）不得让编辑器进入未知模式。
        let mut broken = layout.clone();
        broken.gizmo_space = "pivot".to_owned();
        broken.gizmo_pivot = "world".to_owned();
        broken.clamp();
        assert_eq!(broken.gizmo_space, "world");
        assert_eq!(broken.gizmo_pivot, "pivot");
        // 缺字段的老布局文件 → 默认值（前向兼容）。
        let mut value = layout.to_json();
        value.as_object_mut().expect("object").remove("gizmo_space");
        value.as_object_mut().expect("object").remove("gizmo_pivot");
        let restored = EditorLayout::from_json(&value);
        assert_eq!(restored.gizmo_space, "world");
        assert_eq!(restored.gizmo_pivot, "pivot");
        let _ = std::fs::remove_dir_all(root);
    }

    /// Game 视图缩放模式随布局往返；未知值收敛回 `fit`，缺字段的老文件也回落默认。
    #[test]
    fn game_view_zoom_persists_and_converges() {
        let root = temp_root("game-view-zoom");
        let layout = EditorLayout {
            game_view_zoom: "actual".to_owned(),
            ..EditorLayout::default()
        };
        save_layout(&root, &layout).expect("save");
        match load_layout(&root) {
            LayoutLoad::Loaded(loaded) => assert_eq!(loaded.game_view_zoom, "actual"),
            other => panic!("加载失败：{other:?}"),
        }
        let mut broken = layout.clone();
        broken.game_view_zoom = "百分之百".to_owned();
        broken.clamp();
        assert_eq!(broken.game_view_zoom, "fit");
        let mut value = layout.to_json();
        value
            .as_object_mut()
            .expect("object")
            .remove("game_view_zoom");
        assert_eq!(EditorLayout::from_json(&value).game_view_zoom, "fit");
        let _ = std::fs::remove_dir_all(root);
    }

    /// 「编辑 ▸ 工具栏」的勾选随工程布局往返；老文件缺键时回落编辑器侧的精简默认（空表）。
    #[test]
    fn toolbar_visibility_persists_and_old_layouts_fall_back_to_default() {
        let root = temp_root("toolbar-visible");
        let mut toolbar_visible = BTreeMap::new();
        toolbar_visible.insert("overlays".to_owned(), true);
        toolbar_visible.insert("resolution".to_owned(), false);
        let layout = EditorLayout {
            toolbar_visible: toolbar_visible.clone(),
            ..EditorLayout::default()
        };
        save_layout(&root, &layout).expect("save");
        match load_layout(&root) {
            LayoutLoad::Loaded(loaded) => assert_eq!(loaded.toolbar_visible, toolbar_visible),
            other => panic!("加载失败：{other:?}"),
        }
        let mut value = layout.to_json();
        value
            .as_object_mut()
            .expect("object")
            .remove("toolbar_visible");
        assert!(
            EditorLayout::from_json(&value).toolbar_visible.is_empty(),
            "老布局缺键时交给编辑器用精简默认"
        );
        // 类型不符的字段不污染状态。
        let mut broken = layout.to_json();
        broken
            .as_object_mut()
            .expect("object")
            .insert("toolbar_visible".to_owned(), serde_json::json!("yes"));
        assert!(EditorLayout::from_json(&broken).toolbar_visible.is_empty());
        let _ = std::fs::remove_dir_all(root);
    }

    /// 设备模拟设置随布局往返；越界机型下标收敛为 None，缺字段的老文件回落默认。
    #[test]
    fn device_sim_persists_and_converges() {
        let root = temp_root("device-sim");
        let device_sim = DeviceSimLayout {
            preset: Some(0),
            touch_sim: false,
            joystick: true,
            lock_portrait: true,
        };
        let layout = EditorLayout {
            device_sim: Some(device_sim.clone()),
            ..EditorLayout::default()
        };
        save_layout(&root, &layout).expect("save");
        match load_layout(&root) {
            LayoutLoad::Loaded(loaded) => assert_eq!(loaded.device_sim, Some(device_sim.clone())),
            other => panic!("加载失败：{other:?}"),
        }
        // 手改/降级值收敛：机型下标超出可存范围回 None（表长度由编辑器端钳制）。
        let mut broken = layout.clone();
        broken.device_sim = Some(DeviceSimLayout {
            preset: Some(u32::MAX),
            ..device_sim
        });
        broken.clamp();
        assert_eq!(
            broken.device_sim,
            Some(DeviceSimLayout {
                preset: None,
                ..device_sim
            })
        );
        // 没有设备模拟段的老文件 → None（未启用）。
        let mut value = layout.to_json();
        value.as_object_mut().expect("object").remove("device_sim");
        assert_eq!(EditorLayout::from_json(&value).device_sim, None);
        let _ = std::fs::remove_dir_all(root);
    }

    /// M75-03：助手的非密钥设置随布局往返；文件里没有密钥字段，越界值收敛。
    #[test]
    fn assistant_settings_round_trip_without_a_key_field() {
        let root = temp_root("assistant");
        let assistant = AssistantLayout {
            provider: "anthropic".to_owned(),
            base_url: "https://api.anthropic.com".to_owned(),
            model: "claude-sonnet-4".to_owned(),
            max_tokens: 8192,
        };
        let layout = EditorLayout {
            assistant: Some(assistant.clone()),
            ..EditorLayout::default()
        };
        save_layout(&root, &layout).expect("save");
        let text = std::fs::read_to_string(layout_path(&root)).expect("read");
        assert!(
            !text.contains("api_key") && !text.contains("sk-"),
            "布局不得出现密钥字段：{text}"
        );
        match load_layout(&root) {
            LayoutLoad::Loaded(loaded) => assert_eq!(loaded.assistant, Some(assistant.clone())),
            other => panic!("加载失败：{other:?}"),
        }
        // 手改/降级值收敛：未知服务商回 openai，0 与超上限的 max_tokens 回默认。
        let mut broken = layout.clone();
        broken.assistant = Some(AssistantLayout {
            provider: "evil".to_owned(),
            max_tokens: 999_999,
            ..assistant
        });
        broken.clamp();
        let repaired = broken.assistant.expect("仍然保留助手段");
        assert_eq!(repaired.provider, "openai");
        assert_eq!(repaired.max_tokens, 4096);
        // 没有助手段的老文件 → None（由编辑器按环境变量初始化）。
        let mut value = layout.to_json();
        value.as_object_mut().expect("object").remove("assistant");
        assert_eq!(EditorLayout::from_json(&value).assistant, None);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn breakpoints_round_trip_and_reject_foreign_paths() {
        let mut layout = EditorLayout {
            breakpoints: vec![
                BreakpointLayout {
                    path: "scripts/main.lua".to_owned(),
                    line: 12,
                },
                BreakpointLayout {
                    path: "scripts/main.lua".to_owned(),
                    line: 12,
                },
                BreakpointLayout {
                    path: "C:\\other\\x.lua".to_owned(),
                    line: 3,
                },
                BreakpointLayout {
                    path: "../outside.lua".to_owned(),
                    line: 4,
                },
                BreakpointLayout {
                    path: "scripts/a.lua".to_owned(),
                    line: 0,
                },
                BreakpointLayout {
                    path: "scripts/b.lua".to_owned(),
                    line: 7,
                },
            ],
            ..EditorLayout::default()
        };
        layout.clamp();
        assert_eq!(
            layout.breakpoints.len(),
            2,
            "重复项/绝对路径/越界路径/0 行必须被丢掉：{:?}",
            layout.breakpoints
        );
        assert_eq!(layout.breakpoints[0].path, "scripts/b.lua");
        assert_eq!(layout.breakpoints[1].path, "scripts/main.lua");

        let json = layout.to_json();
        assert_eq!(json["breakpoints"].as_array().map(Vec::len), Some(2));
        let loaded = EditorLayout::from_json(&json);
        assert_eq!(loaded.breakpoints, layout.breakpoints);
        assert_eq!(
            loaded.to_json(),
            json,
            "save→load→save 的断点部分必须字节稳定"
        );
    }

    #[test]
    fn round_trip_is_stable_for_one_hundred_cycles() {
        // docs/55 阶段 3 验收：布局 100 次保存/恢复。
        let root = temp_root("cycles");
        let mut layout = EditorLayout::default();
        layout
            .panel_widths
            .insert(PANEL_INSPECTOR.to_owned(), 420.0);
        layout.workspace_tab = "game".to_owned();
        layout.scene_zoom = 2.5;
        layout.preview_resolution = (1920, 1080);
        layout.density = "comfortable".to_owned();
        // 阶段 2：dock 树是 egui_dock 自己产出的 JSON，这一层只保证"原样带走、不改写"，
        // 所以测试里填什么都行——真正能不能读回来由 `dock::tests` 负责。
        layout.dock_tree = Some(Box::new(serde_json::json!({
            "surfaces": [{ "Main": { "nodes": [{ "Leaf": { "tabs": ["Scene", "Game"], "active": 1 } }] } }]
        })));
        save_layout(&root, &layout).expect("first save");
        let first_bytes = std::fs::read(layout_path(&root)).expect("read");

        for cycle in 0..100 {
            let loaded = load_layout(&root);
            let loaded = match loaded {
                LayoutLoad::Loaded(layout) => layout,
                other => panic!("第 {cycle} 次加载失败：{other:?}"),
            };
            assert_eq!(*loaded, layout, "第 {cycle} 次往返必须完全一致");
            save_layout(&root, &loaded).expect("save");
        }
        let final_bytes = std::fs::read(layout_path(&root)).expect("read");
        assert_eq!(
            first_bytes, final_bytes,
            "100 次保存/恢复后文件必须逐字节一致"
        );
        let _ = std::fs::remove_dir_all(root);
    }

    /// v1 文件（阶段 2 之前写的）只缺 `dock_tree`：那不是损坏，读回来就是"没存过面板树"，
    /// 版本号盖章升到当前版本，下一次保存即为完整的 v2 形状。
    #[test]
    fn a_v1_file_loads_without_a_dock_tree_and_upgrades_its_version() {
        let root = temp_root("v1");
        let path = layout_path(&root);
        std::fs::create_dir_all(path.parent().unwrap()).expect("dir");
        std::fs::write(
            &path,
            "{\"version\": 1, \"workspace_tab\": \"game\", \"scene_zoom\": 2.0}",
        )
        .expect("write v1");
        let loaded = match load_layout(&root) {
            LayoutLoad::Loaded(layout) => layout,
            other => panic!("v1 文件不该走回落：{other:?}"),
        };
        assert_eq!(loaded.version, LAYOUT_VERSION, "旧版本号必须升级");
        assert_eq!(loaded.dock_tree, None, "缺键就是不存");
        assert_eq!(loaded.workspace_tab, "game");
        save_layout(&root, &loaded).expect("save");
        let text = std::fs::read_to_string(&path).expect("read");
        assert!(
            text.contains("\"dock_tree\""),
            "升级后必须写出 v2 形状：{text}"
        );
        let _ = std::fs::remove_dir_all(root);
    }

    /// `dock_tree` 只按"是不是对象"接受：类型不符就当没存过，绝不在这一层解析内容，
    /// 也绝不因此把整份布局判成损坏（其它字段照旧生效）。
    #[test]
    fn a_dock_tree_of_the_wrong_type_is_ignored() {
        for (label, value) in [
            ("null", serde_json::Value::Null),
            ("string", serde_json::json!("Scene|Game")),
            ("array", serde_json::json!([1, 2, 3])),
            ("number", serde_json::json!(7)),
        ] {
            let mut json = EditorLayout::default().to_json();
            *json
                .as_object_mut()
                .expect("object")
                .get_mut("dock_tree")
                .expect("key") = value;
            let layout = EditorLayout::from_json(&json);
            assert_eq!(layout.dock_tree, None, "{label} 形态的 dock_tree 必须忽略");
            assert_eq!(layout.version, LAYOUT_VERSION);
        }
    }

    #[test]
    fn corrupt_files_fall_back_without_panicking() {
        let root = temp_root("corrupt");
        let path = layout_path(&root);
        std::fs::create_dir_all(path.parent().unwrap()).expect("dir");

        for (label, text) in [
            ("truncated", "{\"version\": 1, \"panel_widths\": {"),
            ("not-object", "[1, 2, 3]"),
            ("garbage", "\u{0}\u{1}not json at all"),
            ("empty", ""),
        ] {
            std::fs::write(&path, text).expect("write");
            let load = load_layout(&root);
            assert!(load.is_fallback(), "{label} 必须走回落路径：{load:?}");
            assert!(load.reason().is_some(), "{label} 必须给出原因");
            assert_eq!(
                load.layout(),
                EditorLayout::default(),
                "{label} 回落后必须是默认布局"
            );
            // 损坏文件不被静默覆盖：内容保持原样，用户可见可修。
            assert_eq!(std::fs::read_to_string(&path).expect("read"), text);
        }
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn out_of_range_values_are_clamped_and_reported() {
        let mut layout = EditorLayout::default();
        layout
            .panel_widths
            .insert(PANEL_HIERARCHY.to_owned(), f32::NAN);
        layout.panel_widths.insert(PANEL_RESOURCE.to_owned(), -50.0);
        layout
            .panel_widths
            .insert(PANEL_INSPECTOR.to_owned(), 9_999.0);
        layout.scene_zoom = f32::INFINITY;
        layout.preview_resolution = (0, 0);
        layout.workspace_tab = "nope".to_owned();
        layout.scene_view_mode = "4d".to_owned();
        layout.density = "huge".to_owned();
        assert!(layout.validate().is_err());
        layout.clamp();
        assert!(layout.validate().is_ok(), "{layout:?}");
        assert_eq!(layout.panel_width(PANEL_HIERARCHY), 240.0);
        assert_eq!(layout.panel_width(PANEL_RESOURCE), PANEL_WIDTH_MIN);
        assert_eq!(layout.panel_width(PANEL_INSPECTOR), PANEL_WIDTH_MAX);
        assert_eq!(layout.scene_zoom, 1.0);
        assert_eq!(layout.preview_resolution, (1280, 720));
        assert_eq!(layout.workspace_tab, "scene");
        assert_eq!(layout.scene_view_mode, "2d");
        assert_eq!(layout.density, "compact");
    }

    #[test]
    fn unknown_top_level_keys_survive_a_save() {
        // 前向兼容：新版本写的键，旧版本保存布局时不得抹掉。
        let root = temp_root("forward");
        let path = layout_path(&root);
        std::fs::create_dir_all(path.parent().unwrap()).expect("dir");
        std::fs::write(
            &path,
            serde_json::to_string_pretty(&serde_json::json!({
                "version": 1,
                "future_docking": { "tab": "left" },
                "panel_widths": { "inspector": 300.0 },
            }))
            .expect("json"),
        )
        .expect("write");

        let load = load_layout(&root);
        let mut layout = load.layout();
        layout.workspace_tab = "game".to_owned();
        save_layout(&root, &layout).expect("save");

        let text = std::fs::read_to_string(&path).expect("read");
        let value: serde_json::Value = serde_json::from_str(&text).expect("json");
        assert_eq!(
            value.get("future_docking"),
            Some(&serde_json::json!({ "tab": "left" })),
            "未知键必须保留"
        );
        assert_eq!(
            value.get("workspace_tab").and_then(|v| v.as_str()),
            Some("game")
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn reset_writes_defaults() {
        let root = temp_root("reset");
        let layout = EditorLayout {
            scene_zoom: 4.0,
            workspace_tab: "game".to_owned(),
            ..EditorLayout::default()
        };
        save_layout(&root, &layout).expect("save");

        let reset = reset_layout(&root).expect("reset");
        assert_eq!(reset, EditorLayout::default());
        assert_eq!(load_layout(&root).layout(), EditorLayout::default());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn partial_files_keep_defaults_for_missing_fields() {
        let root = temp_root("partial");
        let path = layout_path(&root);
        std::fs::create_dir_all(path.parent().unwrap()).expect("dir");
        std::fs::write(&path, "{\"version\": 1, \"scene_zoom\": 3.0}").expect("write");

        let load = load_layout(&root);
        assert!(matches!(load, LayoutLoad::Loaded(_)), "{load:?}");
        let layout = load.layout();
        assert_eq!(layout.scene_zoom, 3.0);
        assert_eq!(layout.workspace_tab, "scene", "缺失字段回落默认");
        assert_eq!(layout.panel_width(PANEL_INSPECTOR), 320.0);
        assert!(layout.panel_is_visible(PANEL_CONSOLE));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn wrong_typed_fields_are_ignored_not_fatal() {
        let root = temp_root("wrong-types");
        let path = layout_path(&root);
        std::fs::create_dir_all(path.parent().unwrap()).expect("dir");
        std::fs::write(
            &path,
            serde_json::to_string(&serde_json::json!({
                "version": "one",
                "panel_widths": { "inspector": "wide" },
                "panel_visible": { "console": "yes" },
                "scene_zoom": "big",
                "preview_resolution": ["1280"],
            }))
            .expect("json"),
        )
        .expect("write");

        let load = load_layout(&root);
        assert!(matches!(load, LayoutLoad::Loaded(_)), "{load:?}");
        let layout = load.layout();
        assert_eq!(layout.panel_width(PANEL_INSPECTOR), 320.0);
        assert!(layout.panel_is_visible(PANEL_CONSOLE));
        assert_eq!(layout.scene_zoom, 1.0);
        assert_eq!(layout.preview_resolution, (1280, 720));
        let _ = std::fs::remove_dir_all(root);
    }
}
