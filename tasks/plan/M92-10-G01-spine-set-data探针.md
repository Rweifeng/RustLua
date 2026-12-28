# 任务：主线一探针 M92-10——G01 `spine.set_data` 运行期换骨骼（M92-10）

- 任务 ID：M92-10
- 状态：**已收口（探针采纳）**
- 关联里程碑：M92；主线一「AI 驱动完善游戏引擎底座」，[docs/82](../../docs/82-引擎能力缺口登记.md) G01/G10 的换骨骼部分
- 创建日期：2026-12-24
- 上位文档：[92-AI驱动开发定位与两条主线](../../docs/92-AI驱动开发定位与两条主线.md) §5、§7；[M92-09 §0](M92-09-MCP从零到一内容生产闭环探针.md) 优先级清单 P2

## 1. 探针四件套

| 要素 | 内容 |
|---|---|
| **假设** | 把装配期 `load_spine_player` 提到 `rustlua-spine` 的共享加载器，再用它实现 `spine.set_data(id, path)`，就能在不破坏运行态、不留下第二条加载路径、不静默回退的前提下关闭 G01；且 `game_api` 演示与全量门可同步收口 |
| **最小可复现步骤** | `cargo test -p engine --test spine_set_data`：① 从组合根 `RuntimeScene::from_scene` 载入 `api_spine.scene`；② Lua 侧设 `animation/skin/speed/enabled` 运行态；③ 调 `spine.set_data(id, 'assets/spine/spineboy.spine')`；④ 对照 `SpinePlayer.component()` 的十个字段与动画/皮肤/图集页清单，并与 `rustlua_spine::loader::load_spine_player` 直接加载结果比对；⑤ 四类非法输入（无效实体、无组件实体、清单缺失、空路径）断言抛错且旧骨骼不被破坏；⑥ 启用状态下换骨后断言已采出顶点 |
| **量化判据** | ① 十个组件字段与动画/皮肤/图集页清单逐一保留；② 与共享加载器产出的骨架事实一致；③ 四类错误全部为 `api_error`，旧 `data/animation/speed` 逐字不变；④ 换骨后立即有非零顶点；⑤ `game_api` 演示 `set_data` 步与行为自检通过、API 覆盖门不回退；⑥ 3D/2D API 面、活文档、桩数基线同步，fmt/clippy/相关测试与文档门全绿 |
| **止损条件** | 若运行期换骨必须另写一套资源解析、或要静默回退到旧骨骼才不崩、或演示需要改动既有场景资产才能跑通，则判「收敛」：退回共享加载器设计重做，不放宽门阈值 |

## 2. 证据口径（诚实边界）

- **已覆盖**：同源加载、十字段运行态保留、即时姿态采样（`snap_pose`）、四类 `api_error` 与旧状态不变、演示与覆盖门、3D/2D 文档/API 面同步。
- **未覆盖**：不同骨架之间的换骨（本仓 `game_api` 只有一份 `.spine` 骨骼资源，测试用同一清单验证同源与运行态保留；换到另一份真实骨架时，新骨架缺少当前 `animation`/`skin` 名会按契约抛 `api_error`，需要调用方先设合法动画/皮肤）。

## 3. 实施清单

| 层 | 文件 | 改动 |
|---|---|---|
| 共享加载器 | `engine/crates/rustlua-spine/src/loader.rs`（新增）、`lib.rs`、`Cargo.toml` | 把 `load_spine_player` 从组合根提到 `rustlua-spine`，依赖 `rustlua_infra::vfs::read_resource`（provider 优先级与解码一致） |
| 组合根 | `engine/crates/engine/src/host/script_packs.rs` | 两个 `SpineSkeleton` applier 改调 `rustlua_spine::loader::load_spine_player`，删本地重复实现并把工程根写进 `SpineState` 供 `spine.snapshot` / `spine.set_data` 使用 |
| Lua 绑定 | `engine/crates/rustlua-spine/src/spine_lua.rs` | 新增 `spine.set_data(id, path)`：克隆当前运行态组件 → 改 `data` → 共享加载器重建 → `snap_pose` 立即采样 → 成功后替换 ECS `SpinePlayer` 并转发 `start` 事件；失败抛 `api_error` 不动旧骨骼 |
| 测试 | `engine/crates/engine/tests/spine_set_data.rs`（新增） | 2 项跨 crate 集成测试：同源加载与运行态保留、四类非法输入与失败不破坏旧状态 |
| 演示 | `examples/game_api/scripts/demo_spine.lua`、`capabilities.lua` | 新增 `set_data` 演示步（成功换骨 + 清单缺失报错 + 旧状态不变）与能力图谱条目 |
| 基线/文档 | `lua_api_surface.json` / `_2d.json`、`rustlua_api.d.lua` / `_2d.d.lua`、`engine/crates/engine/src/lua_api/doc/spine.md`、`baseline.json`、`docs/18`、`docs/82`、`docs/34/59/60/61/62/74/81`、`docs/README.md`、`README.md`、`docs/demos/README.md` | 3D 53 表 / 483 函数（+1）、2D 42 表 / 339 函数（+1）、桩数基线 `{funcs: 483, stubs: 281, documented: 202}`；G01 与 G10 状态改为「已实现」；各文档当前计数 482→483 |

## 4. 证据

- **集成测试**：`cargo test -p engine --test spine_set_data` → 2 passed / 0 failed
  - `set_data_rebuilds_player_from_the_same_loader_and_preserves_runtime_state`
  - `set_data_rejects_invalid_inputs_without_damaging_old_player`
- **演示与覆盖门**：`cargo test -p engine --lib host::sample_project` → 16 passed / 0 failed（含 `sample_project_demos_self_test`、`sample_project_demos_cover_every_lua_api`、`sample_project_capability_catalog_is_complete`）。
  - 自检曾抓到一次真实缺陷：`set_data` 替换后的 `SpinePlayer.output` 为空，导致后续 `spine.snapshot` 报「no vertices sampled yet」；修法是在 `set_data` 内立即 `snap_pose()`，并加断言 `vertices > 0` 锁住「换骨不闪没一帧」。
- **全量质量门（同口径逐项）**：
  - `cargo fmt --all -- --check` 通过；`cargo clippy -j 2 --workspace --all-targets --all-features -- -D warnings` 通过；
  - `cargo test -j 2 --workspace --all-features --exclude rustlua-gpu` → 111 个测试套件全绿、0 FAILED；
  - `cargo run -p game -- --project examples/game_api --check` → `game_check_ok ... lua_api_surface tables=53 funcs=483`；`editor --check` → `editor_project_ok ... schema_errors=0`；
  - `gen-lua-api-docs.js --check` 与 `--surface ... --check` 均 `lua_api_docs_ok`；`check-doc-claims.mjs` → `doc_claims_ok tables=53 funcs=483 components=38 gates=16 plan_files=5`；`check-docs.ps1` → `check_docs_ok docs=84 links=568`；`engine-pub-surface.mjs --check` → `pub_surface_ok engine items=3386 / rustlua_gpu items=1610`；`check-api-2d.ps1` → `check_api_2d_ok`。
  - 说明：本轮未重跑整条 `verify.ps1`（其第 51 步「Editor performance baseline」在本机仍受文件 I/O 硬预算限制，归因为环境，见 [M92-08 §4](M92-08-G02G10运行期组件能力与AI闭环探针.md)）；上述逐项读数覆盖该完整门除 GPU 套件外的全部阶段，GPU 套件已在上轮单跑全绿（342 passed / 0 failed）。

## 5. 收口与飞轮回流

- **三态收口**：`采纳`——G01 与 G10 的换骨骼部分关闭，`spine.set_data` 纳入正式 API 面与演示覆盖门。
- **飞轮回流**：从 M92-08「运行期组件同源装配」到 M92-10「运行期换骨同源加载」，主线一持续把"装配期专有路径"收敛为单一事实源；G01 的关闭同时解除了 `docs/18` 中「运行期换不了骨骼」的旧表述，为 P3 动态 UI 三件套清掉一个前置约束。
