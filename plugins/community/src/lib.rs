//! M92-08：社区插件包（第三方插件的最小可运行示例）。
//!
//! 这个 crate **不在** `engine/crates/` 里，也**不依赖**编辑器或引擎内部 API：它只依赖
//! 叶子契约层 `rustlua-editor-api`。第三方开发者新增插件的全部动作是：
//!
//! 1. 在 `plugins/community/src/` 加一个实现 [`EditorPlugin`] 的模块；
//! 2. 在 [`plugins`] 的清单里 `Box::new(...)` 一行；
//! 3. `cargo test -p rustlua-plugin-community` 跑契约门；
//! 4. `node scripts/verify/check-plugin-registry.mjs --bless` 重签包摘要（git 门会红，
//!    这正是"包内容变了"的审计痕迹）。
//!
//! 不改任何引擎源码。本包默认**不编进**编辑器二进制（`editor` 不依赖它）；装载路径与
//! 信任判定在 `plugins/community/tests/registry_contract.rs` 与 `docs/73-plugin-api.md`。
//!
//! 当前示例：
//!
//! - [`readonly_tool`]：只读工具（工具面 + 面板 + 命令 + 诊断窗口），演示
//!   `ProjectRead` + 路径范围读取；
//! - [`importer_demo`]：资源导入器声明（`rldemo` 扩展名）。

pub mod importer_demo;
pub mod readonly_tool;

pub use importer_demo::ImporterDemoPlugin;
pub use readonly_tool::ReadOnlyToolPlugin;

use rustlua_editor_api::EditorPlugin;

/// 本包的全部插件。第三方新增插件只需要在这里加一行。
#[must_use]
pub fn plugins() -> Vec<Box<dyn EditorPlugin>> {
    vec![Box::new(ReadOnlyToolPlugin), Box::new(ImporterDemoPlugin)]
}

/// 包目录（用于计算目录指纹与校验签名；`digest_package` 的输入）。
#[must_use]
pub fn package_root() -> &'static std::path::Path {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
}

/// 本包声明的插件 id（与 `plugins/registry/catalog.json` 对账用）。
pub const PLUGIN_IDS: [&str; 2] = ["community.readonly_tool", "community.importer_demo"];
