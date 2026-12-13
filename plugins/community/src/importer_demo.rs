//! 资源导入器示例：声明 `rldemo` 扩展名。
//!
//! v1 的导入器是**声明式**的：注册表把扩展名收进能力快照与诊断页，真正的导入逻辑由
//! 宿主的导入器接口消费（见 docs/73 §扩展点）。示例演示第三方插件声明一个导入器需要
//! 多少代码：一个结构体 + 一个 manifest + 一个描述符。

use rustlua_editor_api::{
    Capability, EditorPlugin, ImporterDescriptor, PathScope, Permission, PluginContext,
    PluginManifest,
};

pub const PLUGIN_ID: &str = "community.importer_demo";
pub const EXTENSION: &str = "rldemo";

pub struct ImporterDemoPlugin;

impl EditorPlugin for ImporterDemoPlugin {
    fn manifest(&self) -> PluginManifest {
        PluginManifest::new(PLUGIN_ID, "导入器示例（社区）", env!("CARGO_PKG_VERSION"))
            .with_revision(0)
            .with_capability(Capability::AssetImporter)
            .with_permission(Permission::ProjectRead)
            .with_path_scope(PathScope::new("data/**"))
    }

    fn register(&mut self, context: &mut PluginContext) {
        context.asset_importer(ImporterDescriptor::new(
            "community.importer_demo.rldemo",
            vec![EXTENSION.to_owned()],
        ));
    }
}
