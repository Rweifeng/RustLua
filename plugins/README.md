# plugins/ —— 宿主适配与插件生态

这个目录**不属于引擎核心**：它承载平台适配器、第三方插件示例与本地插件市场目录。
引擎只通过 `engine/crates/rustlua-editor-api`（叶子契约 crate）与插件发生关系。

## 目录

| 路径 | 作用 |
|---|---|
| `android/`、`webgl/`、`wechat-minigame/` | 平台宿主适配（发布产物的一部分） |
| `community/` | 社区插件包（只依赖 `rustlua-editor-api`，不编进编辑器默认构建） |
| `registry/` | 本地插件市场目录：`catalog.json`、`trust.json`、`blacklist.json` |

## 插件生态的硬规则

1. **插件不进入核心**：新增插件只改 `plugins/community`（模块清单 + 摘要门），
   不改 `engine/` 源码。
2. **写项目必须走提案**：`FileProposal` → 用户确认 → 原子提交；没有"插件直接写文件"的 API。
3. **包内容可复核**：`catalog.json` 里的摘要与签名必须与源码一致；
   改动插件后跑 `node scripts/verify/check-plugin-registry.mjs --bless`。
4. **黑名单优先**：`plugins/registry/blacklist.json` 命中的 id 不加载（内置插件同样生效）。
5. **权限只约束插件通道**：进程内 Rust 插件是受信代码，见
   [docs/73](../docs/73-plugin-api.md) §已知限制。

## 常用命令

```powershell
cargo test -p rustlua-editor-api --lib                  # 契约层
cargo test -p rustlua-plugin-community --tests          # 社区插件契约
cargo test -p editor --bin editor plugins::tests       # 编辑器宿主/提案/快照
node scripts/verify/check-plugin-registry.mjs           # 摘要 + 签名 + 信任库
node scripts/verify/check-plugin-registry.mjs --bless   # 插件改动后重签
```
