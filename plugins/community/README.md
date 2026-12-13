# 社区插件包（第三方插件示例）

这是一个**不依赖引擎内部 API** 的插件包：只依赖叶子契约 crate
`rustlua-editor-api`，代码在 `plugins/` 下，不在 `engine/crates/` 里。
它是"第三方开发者不修改引擎源码也能开发插件"的可运行证据。

## 当前示例

| 插件 | 能力 | 说明 |
|---|---|---|
| `community.readonly_tool` | 工具面 + 面板 + 命令 + 诊断窗口 | 只读：`ProjectRead` + `data/**`，经宿主读文件 |
| `community.importer_demo` | 资源导入器 | 声明 `rldemo` 扩展名（v1 声明式） |

## 新增一个插件（四步）

1. 复制 `template/plugin.rs.tpl` 到 `src/<你的插件>.rs`，改 id/名称/能力/权限；
   只读工具不要声明 `ProjectSuggest`/`ProjectWrite`。
2. 在 `src/lib.rs` 的 `plugins()` 里加 `Box::new(YourPlugin)`，并在 `PLUGIN_IDS` 加 id。
3. 在 `plugins/registry/catalog.json` 加一条目录项（可复制 `catalog-entry.json.tpl`），
   `version`/`revision`/`abi_version` 与 manifest 一致。
4. 跑门并重签：

```powershell
cargo test -p rustlua-plugin-community --tests
node scripts/verify/check-plugin-registry.mjs --bless
node scripts/verify/check-plugin-registry.mjs
```

`--bless` 会重算 `plugins/community` 的目录摘要、重签 catalog、并刷新
`trust.json` 的允许列表。**摘要是源码的审计痕迹，不要手改。**

## 装载路径（宿主侧）

1. 宿主对包目录调用 `digest_package`；
2. 用 `TrustStore` + `TrustPolicy::RequireTrusted` 判定 `(id, version, digest)`；
3. `PluginRegistry::register_external` → `load`；
4. 只读工具的命令经 `PluginHost::read_project_file` 读文件；写项目只能提交提案。

契约门在 `tests/registry_contract.rs`：加载、只读命令、catalog 摘要/签名、篡改拒绝、
只读插件不能提交写提案。

## 边界

- 编辑器默认**不**链接本包（`editor` 不依赖它）；装载路径由测试与仓库门证明。
- 签名是仓库里的开发密钥（HMAC），只证明"包与登记内容一致"，不证明发布者身份。
- `Tool`/`Gizmo`/`PublishStep`/`LuaModule`/`SettingsPage`/导入器在 v1 是**声明式**：
  进能力快照与诊断，不等于真正执行；见 [docs/73](../../docs/73-plugin-api.md)。
