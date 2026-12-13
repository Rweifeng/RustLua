# 编辑器插件 API（P3-E04 / M92-08）

本文记录插件接口边界、扩展点、生命周期、权限与提案、版本兼容、可审计快照与生态治理，
并给出 Lua 项目插件 / 进程外插件的决策门结论。

实现分两层：

- **契约层**：`engine/crates/rustlua-editor-api`（叶子 crate，不依赖任何 workspace crate）。
- **宿主**：`engine/crates/editor/src/plugins.rs`（内置插件、宿主通道、诊断页、提案确认）。
- **社区插件包**：`plugins/community`（仓库内第三方示例，只依赖契约层，**不编进编辑器默认
  构建**）。

## 版本与加载方式

- `PLUGIN_ABI_VERSION = 2`（M92-08 起；v1 的旧名字 `PLUGIN_API_VERSION` 保留同义）。
  与 v1 的差异**全是增量**：资源锁、依赖版本要求、引擎版本范围、废弃窗口、摘要/签名、
  权限与路径范围、提案、工具面/Gizmo/发布步骤/Lua 模块/诊断窗口描述符、诊断窗口绘制
  回调、能力快照与事件日志。
- `api_version` 不是 2 的插件在注册期拒绝：
  - v1 → `IncompatibleVersion`，文案带迁移动作（把 `api_version` 改成 2；v1 代码照常编译）；
  - 更高版本 → 同一错误，文案提示升级编辑器或把插件钉在 ABI v2。
- **只支持静态编译插件**：`editor/src/plugins.rs` 维护构造器清单，启动时 register → load。
  v1 不加载 `.dll`/`.so`，**不承诺 Rust `cdylib` 稳定 ABI**；进程外插件是 v3 决策门。
- 启动时先读用户级「插件开关」：被用户关掉的插件**只 register 不 load**（它的 `on_load`
  不会跑，例如往全局可视化脚本表注册节点）。
- 外部插件（`register_external`）必须由宿主计算包摘要并按信任策略判定，见「版本兼容」。

## 能力注册表

`Capability` 是 manifest 里的**声明**；真正的扩展点在 `register(&mut PluginContext)` 里登记。
声明用于诊断页、能力快照与"禁用后哪些入口该消失"，不代替登记。

| 能力 | 描述符 | 宿主行为 |
|---|---|---|
| `Tool` | `ToolDescriptor`（id/title/description/read_only） | 声明式：进能力快照、诊断页与工具面审计；v1 不执行 |
| `Panel` | `PanelDescriptor` + `panel_draw` | 独立 `egui::Window`，可开关；禁用后不绘制 |
| `MenuItem` | `MenuItemDescriptor` | 追加到对应顶级菜单；引用的命令必须已声明 |
| `Command` | `CommandDescriptor` + `command_handler` | 菜单、命令面板、快捷键、诊断页共用同一执行入口 |
| `InspectorSection` | `InspectorSectionDescriptor` + `inspector_section_draw` | 有主选中实体时画在 Inspector 尾部 |
| `AssetImporter` | `ImporterDescriptor`（扩展名） | 声明式：登记扩展名；v1 不执行自定义导入逻辑 |
| `VisualScriptNode` | `VisualScriptNodeDescriptor` | 描述符进注册表；真实 `NodeSpec` 由插件在 `on_load` 调 `rustlua_visual_script::register_plugin_node` 注册 |
| `SettingsPage` | `SettingsPageDescriptor` | 声明式：v1 只进快照/诊断 |
| `Gizmo` | `GizmoDescriptor`（可选 scene 限定） | 声明式：v1 只进快照/诊断 |
| `PublishStep` | `PublishStepDescriptor`（`order`） | 声明式：进快照并参与发布计划审计；执行需要 `Publish` 权限 |
| `LuaModule` | `LuaModuleDescriptor`（模块名 + 函数名） | 声明式：v1 只进快照/诊断（不改玩法 VM） |
| `DiagnosticsWindow` | `DiagnosticsWindowDescriptor` + `diagnostics_window_draw` | 宿主在「插件诊断」页里画；与面板同一套 panic 隔离与动作通道 |

加载后统一校验：id/kind 非空、同插件内不重复、跨插件不撞名、导入器扩展名不带点且小写、
Lua 模块名与函数名是合法标识符、菜单引用的命令已声明、回调必须挂在已声明项上、
资源锁不与已加载插件冲突。违规返回 `PluginError::Context`，插件不进入已加载状态。

## 宿主通道

插件拿不到 `&mut EditorApp`：

- 只读：`PluginHost::snapshot() -> &HostSnapshot`（项目根、场景名、主选中实体、实体数、
  资源数、是否播放、可见插件面板）。
- 读文件：`PluginHost::read_project_file(path)`，编辑器实现要求 `ProjectRead` + manifest
  的路径范围，并校验解析后的真实路径仍在项目根内（`read_scope_file`）。默认实现拒绝。
- 写入：`PluginHost::submit(PluginAction)`，动作只有
  `SetStatus` / `SetPanelVisible` / `TogglePanel` / `ProposeFile(FileProposal)`。
  **写项目只能走提案**，没有直接写文件的 API。
- 面板、检查器段、诊断窗口、命令的回调都在 `catch_unwind` 里执行；panic 只记录到
  插件错误/状态栏，不会终止编辑器。

## 生命周期

状态机：`register → validate → on_load → loaded`；`unload → on_unload → 清空上下文`；
`enable/disable` 是用户级开关（禁用会先卸载；启用会立即尝试加载）。

- **依赖**：`dependencies: Vec<DependencySpec>`，每条形如 `id@^1.2`。加载前检查依赖已注册、
  版本满足（`VersionReq`，支持 `*`/`^`/`~`/`=`/`>=`/`<`/`1.*`/逗号或空白分隔）；
  缺失/版本不符/成环都拒绝，且不留下"半加载的依赖链"。
- **资源锁**：`context.lock("scene:main", LockMode::Exclusive)`。共享锁之间兼容；独占锁与
  任何同资源锁冲突。冲突在加载期拒绝（`PluginError::Context`，文案带持有者），
  锁随上下文卸载释放，不做运行期抢占。
- **事务式重载**：`PluginRegistry::reload` 先在**临时上下文**里跑一遍 `register` 并校验
  冲突，全部通过才卸载旧上下文。新版本 register panic / 扩展点冲突时，**旧上下文原地保留**
  （插件继续可用，只记录错误）。`on_load` 的副作用（例如全局节点注册）**不能回滚**；
  若它失败/panic，插件进入未加载状态——这一点与 `load` 一致。
- **revision**：manifest 的 `revision: u32` 是作者自管的内容修订号，进能力快照与签名载荷；
  改内容必须进位（否则签名对不上）。
- **panic 隔离**：register/on_load/on_unload/面板/命令/检查器/诊断窗口的 panic 都被
  `catch_unwind` 捕获，只写该插件的 `error` 与事件日志；其他插件不受影响。

## 权限与提案制

### 权限档位

| 权限 | 能做什么 | 确认 |
|---|---|---|
| `ProjectRead` | 经宿主读取范围内文件 | 不需要 |
| `ProjectSuggest` | 提交 `Create`/`Update` 提案 | **必须**逐条确认 |
| `ProjectWrite` | 提交提案（含 `Delete`） | **必须**逐条确认 |
| `Network` | 声明需要网络；v1 只登记，不构成放行 | — |
| `Publish` | 声明发布步骤；v1 只登记 | — |

`ProjectWrite` **没有**"自动提交"档位：静默覆盖正是这条管道要防的事。区别只在能提交的
种类：`ProjectSuggest` 不能 `Delete`。

### 路径范围

`PathScope` 是项目内 glob：`*`/`?` 只在一段内匹配，`**` 跨任意段；`scripts/**`、`data/*.lua`、
`**/*.json` 都支持。范围为空 = 任何写入提案都会被拒。

### 提案管道

1. **提交**：`FileProposal { path, kind, contents, reason }` 经
   `PluginAction::ProposeFile` 进入宿主队列；宿主按**正在执行回调的插件 id** 归属，插件不能冒名。
2. **校验**（入队时与提交时各一次）：权限、路径规范化（拒绝绝对路径/盘符/`..`/NUL/
   Windows 保留名/`.git/`）、命中至少一条范围、体积 ≤ 1 MiB、`reason` 非空、删除只允许
   `ProjectWrite`。
3. **确认**：诊断页逐条显示 `#id 插件 · create/update/delete 路径 · 范围 · 原因 · 字节数`，
   用户点「确认」才进入提交；点「拒绝」只记历史。
4. **原子提交**：解析后的真实路径必须落在项目根内（逐级 canonicalize，挡符号链接逃逸）；
   写临时文件 → 原文件改名备份 → 临时文件改名到目标 → 删备份；任一步失败都回滚。
   删除同样是"改名到备份 → 删备份"，失败则恢复原文件。

历史与失败原因都留在队列里（`Confirmed`/`Rejected`/`Failed`），诊断页显示最近 5 条。

## 版本兼容、摘要与信任

- **ABI**：`PLUGIN_ABI_VERSION = 2`；见「版本与加载方式」。
- **引擎版本范围**：manifest 的 `engine_requirement`（默认 `>=0.1.0`）对比编辑器版本；
  不满足给 `IncompatibleEngine`，文案带要求范围与实际版本。
- **废弃窗口**：`Deprecation { message, remove_after_engine }`。窗口内照常加载（诊断页黄字
  提示）；引擎到达 `remove_after_engine` 后拒绝（`PluginError::Removed`）。
- **包摘要**：`digest_package(dir)` 的算法是"排序的相对路径 + 归一化内容的 SHA-256 清单再做
  SHA-256"；CRLF/CR 归一成 LF，跳过 `target/`、`.git/`、`node_modules/`、`.temp/`、
  `*.tmp`/`*.bak`。Node 侧 `scripts/verify/check-plugin-registry.mjs` 逐条同算法。
- **签名载荷**：`rustlua-plugin-manifest-v1\nid\nversion\nabi\nrevision\ndigest\n`；
  签名 = HMAC-SHA256(信任库密钥, 载荷) 的十六进制。**v1 是本地信任密钥**，证明"包与仓库
  登记的密钥/摘要匹配"，不证明发布者身份；公钥签名/证书链是 v3 决策门。
- **信任策略**（`TrustPolicy`）：`AllowUnsigned`（内置插件）/`RequireDigest`/`RequireTrusted`
  （外部插件）。编辑器对外部插件用 `RequireTrusted`。
- **黑名单**：`plugins/registry/blacklist.json`，按 id（可带版本范围/摘要）命中即拒绝，
  **优先于白名单**，对内置插件同样生效。
- **本地插件市场目录**：`plugins/registry/catalog.json` 逐插件记录
  `id/version/abi/revision/package/digest/signature/license/capabilities`；
  `trust.json` 的允许列表必须覆盖目录项。

社区插件的装载路径（示例）：宿主对包目录算摘要 → 信任库判定 → `register_external` →
`load`。`plugins/community/tests/registry_contract.rs` 用仓库里的 catalog/trust 文件走通
这条链，并验证签名与源码一致。

## 可审计：能力快照与事件日志

### 能力快照

`PluginRegistry::capability_snapshot()` 生成确定性 JSON：

- 插件按 id 排序；每个条目含 id/name/version/revision/ABI/enabled/loaded/origin、
  权限、路径范围、声明的能力、各扩展点 id（面板、菜单、命令、检查器段、导入器、
  工具面、Gizmo、发布步骤、Lua 模块、诊断窗口、可视化脚本节点、设置页）、资源锁、
  废弃提示、摘要/签名/信任结论；
- 快照体（不含 `digest`）的 SHA-256 写进 `digest`；`verify()` 可自检；
  读回时校验 `schema_version`（当前 1）与摘要。

仓库基线：`engine/crates/editor/tests/fixtures/plugin_capabilities.golden.json`，
由 `plugins::tests::capability_snapshot_matches_the_committed_baseline` 逐字节比对
（引擎版本归一成 `0.0.0`，其余字段全比）。改插件能力后先看门红，确认无误再用
`PLUGIN_CAPABILITY_BLESS=1` 刷基线。

诊断页「导出能力快照」把快照与事件日志写到 `<project>/.rustlua/plugins/`
（`plugin-capabilities.json`、`plugin-events.jsonl`）。

### 事件日志与重放

`PluginEvent`（`registered`/`loaded`/`load_failed`/`unloaded`/`enabled`/`disabled`）是注册表
唯一的状态迁移记录，可写 JSONL。`PluginRegistry::replay_events` 在同一组插件上重放事件，
重放后的快照摘要/插件表必须与录制时一致；事件里出现未注册的 id 或版本不符直接报错。
门：`event_journal_replays_to_the_same_capability_snapshot`。

## 生态治理

- **官方模板**：`plugins/community/template/`（Cargo 清单、插件模块、目录项、检查清单）。
- **开发文档**：本文件 + `plugins/community/README.md`。
- **最小示例**：`plugins/community` 的只读工具与资源导入器；`cargo test -p
  rustlua-plugin-community` 即契约门。
- **许可证与素材来源**：catalog 每条必须有 `license`；素材在插件 README 声明来源。
- **安全扫描**：`node scripts/verify/check-plugin-registry.mjs`（目录摘要、HMAC 签名、
  信任允许列表、黑名单、字段体检；`--self-test` 带正反例）。
- **本地插件市场目录**：`plugins/registry/catalog.json`。
- **不进入核心**：社区插件包在 `plugins/` 下，不依赖 `engine/crates/*` 的内部 API，
  也不被 `editor` 默认依赖；引擎只提供 `rustlua-editor-api` 契约。
- **第三方边界**：新增插件不需要改 `engine/` 源码——只改 `plugins/community` 的模块清单，
  然后重跑摘要门并 `--bless`。

## 内置示例

`EditorApp` 启动时注册：

- `core`：核心编辑器占位插件，无扩展点。
- `project_stats`：面板 + 菜单 + 两条命令 + 检查器段 + `.rlstats` 导入器声明 +
  `plugin.project_stats.log` 可视化脚本动作节点（模板 `print({text})`）。

示例只读快照、只提交动作，因此禁用/卸载不会改变场景文档。

## 启用状态持久化（2026-10-30）

插件的启停是**用户级**设置，落在 `~/.rustlua/editor.json` 的 `plugins` 段：

- **禁用即刻落盘**：写回**所有**插件的当前状态（不只写变化那条）。
- **启动时读回**：register 之后、load 之前套用；被关掉的插件**根本不 load**。
- **范围是用户，不是工程**：换工程、带不带 `--project` 都保持同一份启停状态。
- **容错**：不是布尔值的条目整条丢弃；不认识的 id 原样保留。

门：`plugins::tests::disabled_plugin_stays_disabled_across_a_restart`。

## 命令面板与快捷键

- 插件菜单条目、未被菜单引用的命令都进命令面板（`Ctrl+Shift+P`）；没有第二条命令通道。
- 命令声明的 `shortcut` 真绑定：与内置动作生效键位冲突的不绑定（内置优先），
  文本焦点在输入框时不触发，坏声明降级为不绑定且诊断页写明原因。
- 门：`plugin_entries_join_the_command_palette`、`plugin_command_shortcuts_are_really_bound`、
  `plugin_shortcuts_do_not_fire_while_a_text_field_has_focus`。

## 诊断页

「窗口 ▸ 插件诊断」列出每个已注册插件的 id、名称、版本、**修订号**、API 版本、来源与
信任结论、能力、权限、路径范围、资源锁、废弃提示、启用/加载状态与最近错误；
提供启用/禁用/重新加载按钮、命令「运行」按钮、诊断窗口绘制、**待确认提案的确认/拒绝**、
以及「导出能力快照」。

## Lua 项目插件决策门（v2，2026-10-31 结论仍有效）

**P3 不做 Lua 项目插件。** 理由与触发条件：

- 现有 `rustlua-scripting` 是游戏运行时 VM，不是编辑器扩展沙箱；直接复用会让项目脚本拿到
  编辑器进程的完整文件/网络能力，权限模型、超时与内存配额都不存在。
- 编辑器 UI 只接受 Rust 回调；开放任意 egui 绘制会绕过 `PluginAction` 单一写入口。
- 若未来出现**至少两个真实项目插件需求**，且要求"不改编辑器二进制即可发布"，再启动 v2；
  前置条件是：项目根内文件访问白名单、网络默认拒绝、单回调超时/内存配额、错误与审计日志、
  仅开放菜单/命令/受限对话框（不开放任意绘制）。
- 进程外插件（JSON-RPC）属于 v3 决策门；只有重型工具或跨语言复用时才评估。

## 已知限制（如实登记）

1. **进程内 Rust 插件仍是受信代码**：权限位只约束**经插件通道**的读/写与能力声明；
   插件直接 `std::fs` 拦不住。沙箱是进程外插件（v3）的前置条件，不是 v1 的承诺。
2. **签名是本地信任密钥**：仓库里带开发密钥，用于证明"包与登记摘要/密钥一致"；
   生产化要换离线密钥/CI secret 或公钥签名。
3. **声明式能力不执行**：`Tool`/`Gizmo`/`PublishStep`/`LuaModule`/`SettingsPage` 与导入器
   目前只进注册表/快照/诊断；导入器 v1 不做自定义导入逻辑，可视化脚本节点没有反注册接口。
4. **`on_load` 副作用不可回滚**：事务式重载只保证"新 register 失败时旧上下文不丢"；
   `on_load` 失败后插件进入未加载状态（与首次加载一致）。
5. **Windows 原子替换是"备份 + 改名"**：不是 OS 级原子 API；崩溃窗口内可能留下 `.bak`
   备份文件（不会被当作插件内容，`digest_package` 也跳过 `*.bak`）。
6. **社区包不编进编辑器默认构建**：装载路径由契约测试与摘要在仓库里证明；安装器/市场
   客户端不在本任务范围。
7. **能力快照 golden 含内置插件版本号**：workspace 版本变化会让门红，需要一起刷基线
   （这是有意的 ABI 审计点）。

## 验收与证据

本任务的定向读数（2026-12-13）：

| 证据 | 命令 | 读数 |
|---|---|---|
| 契约层单测 | `cargo test -p rustlua-editor-api --lib` | 51 passed / 0 failed |
| 编辑器插件门 | `cargo test -p editor plugins::tests` | 18 passed / 0 failed |
| 社区插件契约 | `cargo test -p rustlua-plugin-community --tests` | 5 passed / 0 failed |
| 格式 | `cargo fmt -p editor -p rustlua-editor-api -p rustlua-plugin-community -- --check` | 0 diff |
| Clippy | `cargo clippy --no-deps -p rustlua-editor-api -p rustlua-plugin-community --all-targets -- -D warnings` 与 `cargo clippy --no-deps -p editor --bins -- -D warnings` | 0 告警（`editor --all-targets` 的测试目标里有并发在途的 `actions/tests/slice_project.rs`，其 `len_zero` 不是本任务改动） |
| 插件仓库门 | `node scripts/verify/check-plugin-registry.mjs` + `--self-test` | `plugin_registry_ok packages=2 trusted=2 blacklist=1` |
| 能力快照门 | `plugins::tests::capability_snapshot_matches_the_committed_baseline` | 与 golden 逐字节一致 |
| 阶段结构门 | `powershell -File scripts/verify/check-verify-stages.ps1` | `verify_stages_ok stages=21 checks=63` |
| 编辑器全量单线程 | `RUST_TEST_THREADS=1 cargo test -p editor` | `872 passed / 1 failed / 2 ignored`；唯一红是既有的 `ui_source_layout` golden 样例数（14→15，来自工作区在途的 M92-05 `api_character.scene`），与本任务无关 |

新增门已接进 `scripts/verify/verify/44-ai-ui-gates.ps1`：能力快照、社区插件契约、
插件仓库摘要/签名。完整 `verify.ps1` 本轮**未跑**（工作区带着 M92-05 的在途改动，
`cargo fmt --all`/`clippy --all-targets` 在 `engine/src/host/slice_project.rs` 有非本任务的
在途红），因此本任务只声明上表定向读数，不声明总门通过。
