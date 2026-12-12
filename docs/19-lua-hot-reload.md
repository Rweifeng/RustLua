# M4-06 Lua 热重载

- 状态：PASS
- 完成日期：2026-08-20

## 实现

`LuaRuntime` 增加：

- `reload_if_changed()`：按文件修改时间、长度和内容哈希检测变更；
- `reload()`：强制重新加载当前脚本；
- `ReloadStatus::{Unchanged, Reloaded}`；
- 新 Lua VM 候选加载和原子替换；
- `on_create`、`on_destroy` 生命周期回调；
- 新脚本编译或初始化失败时保留旧 VM，旧脚本继续可更新。

## 每实体脚本（docs/54 §4.1）

`Script` 组件声明的脚本（`file=scripts/ai/patrol.lua`）也能热重载，但**不在** `reload_if_changed()`
的范围内——那个入口看的是 `scripts/main.lua` 一个文件。多了一个入口：

- `RuntimeScene::reload_scripts()`：一次返回 `(工程级脚本状态, 被重载的实体脚本文件数)`；
  工程级脚本没变而实体脚本改了时，前者是 `Unchanged`、后者是 `> 0`（两个数字分开报，避免
  "状态未变"被误读成"什么都没重载"）；
- `LuaRuntime::reload_entity_scripts()`：只重载文件指纹变化过的每实体脚本，返回文件数；
- `LuaRuntime::entity_script_files()`：当前已加载的脚本文件（诊断/验收用）。

边界与工程级一致：重载会**清掉该文件 Lua 状态里的一切**（顶层局部变量、模块缓存、闭包），因此
每实体状态请放在实体组件里，或放在脚本内以实体 `id` 为键的表里，并接受重载时重建。已经调用过
`on_spawn(id)` 的实体不会因为重载而重复触发生成。

**M92-03 补的两条硬语义**：

- **跨文件两阶段提交**：先把所有指纹变化的文件都编译成候选，全部成功后才统一替换；任何一个
  文件语法/加载失败，整批保持旧 VM（不再出现"第一个文件换了、第二个没换"的半初始化）。
- **重载解除该文件的实体预算**：旧脚本连续报错把 `on_update` 停用后，修好文件并重载会清掉
  命中文件的实体的钩子预算与停用键（其他实体与工程级槽位不动）。"改完还是不动"不应该发生。
- **组合重载先预检**：`RuntimeScene::reload_scripts()` 在碰工程级 VM 之前先编译所有变更的
  实体脚本；任何一个坏掉就整批返回错误，工程级脚本也保持旧版（不再"工程级已换新、实体级
  重载失败"的半新半旧）。预检只编译，不执行脚本。

**已知边界**：工程级重载的候选 `on_create` 跑在共享世界/状态上，失败时**世界副作用不回滚**
（VM 会保旧）。这是"VM 原子 ≠ 世界原子"的边界，换工程级状态前需要脚本自己保证幂等。

## 状态迁移契约（M92-03 阶段 3）

热重载替换的是**代码**，不是世界。唯一被支持的迁移路径：

- **组件状态保留**：`Transform`/`Health`/自定义组件都在 ECS 里，重载不碰它们；
- **脚本内状态重建**：chunk 重新执行，字段回到**新版本源码里的默认值**；旧 Lua 全局、
  闭包、协程不迁移，也**不会偷偷保留**——源码里删掉的字段重载后真的消失；
- 每实体脚本里以 `id` 为键的表同样随 VM 重建；要跨重载的每实体状态请落到组件，
  或走 `data.blob` / `map.state` 这类持久化面。

契约由 `reload_keeps_component_state_and_applies_new_chunk_defaults` 钉住：组件里的 `x`
跨重载保留、新 chunk 的默认值生效、删掉的字段不残留。

**未做**：把旧 VM 的 Lua 表序列化后回灌新 VM（`on_save_state`/`on_load_state` 之类）。
理由：那会引入"组件 + Lua 表"两份状态真源，迁移规则和冲突处理都得再定义一遍；本仓库的
明确口径是每实体状态放组件（见 docs/54 §4.1）。

## 生命周期回调一览（M92-03 阶段 2 收口）

| 时机 | 工程级 `scripts/main.lua` | 每实体脚本 |
|---|---|---|
| 加载 / 重载 | chunk 执行；重载走"候选 `on_create` → 旧 `on_destroy` → 交换" | chunk 执行（不重跑 `on_spawn`） |
| 进入场景 | `on_create()` | `on_spawn(id)`（每实体一次） |
| 离开场景 | **`on_destroy()`**（M92-03 起在切场景时调用；失败只记现场，不阻断切换） | `on_despawn(id)`（切场景 / 实体消亡 / 组件移除） |
| 逻辑步（固定步） | `update()` | `on_update(id, dt)` |
| 渲染帧 | `on_frame(dt)` | 无（实体脚本只跑固定步） |
| 交互 / 碰撞 | — | `on_interact(owner, target)` / `on_collision(owner, other)` |
| 启用 / 停用 | — | **`on_disable(id)`**（`Script.enabled: true→false`，实例与 Lua 状态保留、`on_update` 挂起）/ **`on_enable(id)`**（恢复，不重跑 `on_spawn`） |
| 运行收尾（Stop/退出） | **`on_destroy()`**（`shutdown()`，幂等） | **`on_despawn(id)`**（`shutdown()` 先给所有存活实体收尾） |
| 编辑器暂停 / 恢复 | **`on_pause()` / `on_resume()`**（可选；Play 暂停、断点命中、崩溃冻结都算暂停） | 无独立回调 |

未实现（刻意的）：实体级 `on_frame`（实体脚本只跑固定步，表现层更新放工程级 `on_frame`）、
实体级 `on_pause/on_resume`。

## 策略边界

- 热重载不迁移旧 VM 中的 Lua 全局变量、闭包和协程；
- Rust 侧共享的引擎状态继续保留；
- 重载提交顺序为：候选脚本加载 → 候选 `on_create` → 旧脚本 `on_destroy` → 替换 VM；
- 候选加载失败时，不调用旧脚本清理，也不改变当前 VM；
- 回调自身失败会报告错误，项目可选择停止脚本系统。

## 验收

```text
cargo clippy --workspace --all-targets --all-features -- -D warnings
通过

cargo test --workspace --all-features
96 passed; 0 failed

cargo run -p game_runner --example lua_hot_reload_demo --release
lua_hot_reload_demo_ok unchanged=true reloaded=true rollback=true update=v2
```
