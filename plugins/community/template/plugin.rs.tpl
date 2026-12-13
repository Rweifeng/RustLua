// 插件模块模板：复制到 plugins/community/src/<your_plugin>.rs 后按注释改。
use rustlua_editor_api::{
    Capability, CommandDescriptor, EditorPlugin, PanelDescriptor, PathScope, Permission,
    PluginAction, PluginContext, PluginHost, PluginManifest,
};

pub const PLUGIN_ID: &str = "community.your_plugin";

/// 一个只读工具：面板 + 命令，只读 `data/**`。
pub struct YourPlugin;

impl EditorPlugin for YourPlugin {
    fn manifest(&self) -> PluginManifest {
        PluginManifest::new(PLUGIN_ID, "你的插件", env!("CARGO_PKG_VERSION"))
            .with_revision(0)
            .with_capability(Capability::Tool)
            .with_capability(Capability::Panel)
            .with_capability(Capability::Command)
            .with_permission(Permission::ProjectRead)
            .with_path_scope(PathScope::new("data/**"))
    }

    fn register(&mut self, context: &mut PluginContext) {
        context.tool(
            rustlua_editor_api::ToolDescriptor::new(
                "community.your_plugin.inspect",
                "你的工具",
            )
            .with_description("只读示例"),
        );
        context.panel(PanelDescriptor::new("community.your_plugin.panel", "你的面板"));
        context.panel_draw("community.your_plugin.panel", |ui, host| {
            ui.label("只读插件");
            if ui.button("读取 data/items.lua").clicked() {
                let summary = match host.read_project_file("data/items.lua") {
                    Ok(text) => format!("读取成功：{} 字节", text.len()),
                    Err(error) => format!("读取失败：{error}"),
                };
                host.submit(PluginAction::SetStatus(summary));
            }
        });
        context.command(CommandDescriptor::new(
            "community.your_plugin.inspect",
            "你的命令",
        ));
        context.command_handler("community.your_plugin.inspect", |host| {
            let summary = match host.read_project_file("data/items.lua") {
                Ok(text) => format!("读取成功：{} 字节", text.len()),
                Err(error) => format!("读取失败：{error}"),
            };
            host.submit(PluginAction::SetStatus(summary));
        });
    }
}
