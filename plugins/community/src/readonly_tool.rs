//! 只读工具示例：一个工具面条目、一个面板、一条命令、一个诊断窗口。
//!
//! 它只声明 [`Permission::ProjectRead`] 与 `data/**` 范围：读取走宿主通道
//! （`PluginHost::read_project_file`），不碰 `std::fs`，也不提交任何写入提案。

use rustlua_editor_api::{
    Capability, CommandDescriptor, DiagnosticsWindowDescriptor, EditorPlugin, PanelDescriptor,
    PathScope, Permission, PluginAction, PluginContext, PluginHost, PluginManifest, ToolDescriptor,
};

pub const PLUGIN_ID: &str = "community.readonly_tool";
const DATA_FILE: &str = "data/items.lua";

pub struct ReadOnlyToolPlugin;

impl EditorPlugin for ReadOnlyToolPlugin {
    fn manifest(&self) -> PluginManifest {
        PluginManifest::new(PLUGIN_ID, "只读工具（社区示例）", env!("CARGO_PKG_VERSION"))
            .with_revision(0)
            .with_capability(Capability::Tool)
            .with_capability(Capability::Panel)
            .with_capability(Capability::Command)
            .with_capability(Capability::DiagnosticsWindow)
            .with_permission(Permission::ProjectRead)
            .with_path_scope(PathScope::new("data/**"))
    }

    fn register(&mut self, context: &mut PluginContext) {
        context.tool(
            ToolDescriptor::new("community.readonly_tool.inspect", "读取数据文件")
                .with_description("只读示例：读取 data/items.lua 并报告字节数"),
        );
        context.panel(PanelDescriptor::new(
            "community.readonly_tool.panel",
            "社区只读工具",
        ));
        context.panel_draw("community.readonly_tool.panel", |ui, host| {
            ui.label("只读示例：本插件没有写入权限");
            ui.weak(format!("读取范围：data/**（示例文件 {DATA_FILE}）"));
            if ui.button("读取数据文件").clicked() {
                let summary = read_summary(host);
                host.submit(PluginAction::SetStatus(summary));
            }
        });
        context.command(CommandDescriptor::new(
            "community.readonly_tool.inspect",
            "读取数据文件",
        ));
        context.command_handler("community.readonly_tool.inspect", |host| {
            let summary = read_summary(host);
            host.submit(PluginAction::SetStatus(summary));
        });
        context.diagnostics_window(DiagnosticsWindowDescriptor::new(
            "community.readonly_tool.diag",
            "只读工具诊断",
        ));
        context.diagnostics_window_draw("community.readonly_tool.diag", |ui, host| {
            ui.label(format!(
                "项目：{}",
                host.snapshot()
                    .project_root
                    .as_deref()
                    .unwrap_or("（未打开）")
            ));
            ui.label("只会读 data/**；写项目的能力没有声明。");
        });
    }
}

fn read_summary(host: &mut dyn PluginHost) -> String {
    match host.read_project_file(DATA_FILE) {
        Ok(text) => format!("只读工具：读取 {DATA_FILE} 成功（{} 字节）", text.len()),
        Err(error) => format!("只读工具：读取 {DATA_FILE} 失败：{error}"),
    }
}
