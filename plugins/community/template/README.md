# 官方插件模板（复制即可用）

这个目录是**模板**，不是被编译的 crate：文件名以 `.tpl` 结尾，避免 Cargo 把它当包。
复制到 `plugins/community` 后按下面四步改。

## 1. 插件模块

复制 `plugin.rs.tpl` 到 `plugins/community/src/<your_plugin>.rs`；要点：

- `manifest()` 里 `id` 用 `community.` 前缀，`revision` 从 0 开始；
- 只读工具只声明 `Permission::ProjectRead` + 精确的 `PathScope`；
- 需要写项目时声明 `ProjectSuggest`（Create/Update）或 `ProjectWrite`（含 Delete），
  通过 `PluginAction::ProposeFile` 提交提案——**永远不要直接写文件**；
- 回调里只拿 `&mut dyn PluginHost`（快照 + 提交动作），不持有 `&mut EditorApp`。

## 2. 应用到插件包

`plugins/community/src/lib.rs`：

```rust
pub mod your_plugin;
pub use your_plugin::YourPlugin;

pub fn plugins() -> Vec<Box<dyn EditorPlugin>> {
    vec![Box::new(ReadOnlyToolPlugin), Box::new(ImporterDemoPlugin), Box::new(YourPlugin)]
}

pub const PLUGIN_IDS: [&str; 3] = [
    "community.readonly_tool",
    "community.importer_demo",
    "community.your_plugin",
];
```

## 3. 目录项

复制 `catalog-entry.json.tpl` 到 `plugins/registry/catalog.json` 的 `plugins` 数组；
`version` / `revision` / `abi_version` 必须与 manifest 一致（契约测试会核对）。

## 4. 跑门并重签

```powershell
cargo test -p rustlua-plugin-community --tests
node scripts/verify/check-plugin-registry.mjs --bless
node scripts/verify/check-plugin-registry.mjs
```

`--bless` 计算包目录摘要、写 catalog 的 `digest`/`signature`、刷新 `trust.json` 的
`trusted`。**不要手改这三个数字。**

## 检查清单

见 `CHECKLIST.md`；契约细节见 [docs/73](../../../docs/73-plugin-api.md)。
