# 任务：主线一探针 M92-15——G09 动态 UI 分层与 WorldUI 渲染层（M92-15）

- 任务 ID：M92-15
- 状态：**已收口（探针采纳，含残留缺口登记）**
- 关联里程碑：M92；主线一「AI 驱动完善游戏引擎底座」，[docs/82](../../docs/82-引擎能力缺口登记.md) G09（残留另立 G12）
- 创建日期：2026-12-28
- 上位文档：[92-AI驱动开发定位与两条主线](../../docs/92-AI驱动开发定位与两条主线.md) §5、§7；[M92-00 路线总览](M92-00-Unity3D平替路线总览与依赖顺序.md)

## 1. 设计评审（为什么是「分层」而不是「按深度遮挡」）

先读代码定死边界，再动手：

| 事实 | 证据 |
|---|---|
| 2D overlay/UI 共用一次 `begin_render_pass`，`depth_stencil_attachment: None` | `rustlua-gpu/src/renderer/passes/screen.rs:34-48` |
| `Legacy2DOverlay` 与 `ScreenUI` 按 `stage.overlay_layers()` 分桶，桶内保序 | `screen.rs:88-189`、`rustlua-render/src/layer.rs` |
| `RenderPass::WorldSprite`（3D 世界精灵）在 `Tonemap` 之前，2D 通道全在其后 | `rustlua-render/src/render_plan.rs` |
| 动态 UI 由 `push_dynamic_ui` 统一发射，所有 `SceneDraw` 钉死 `ScreenUI` | `engine/src/host/runtime_scene/mesh_ui.rs` |

结论：**任何 2D 层都不可能被 3D 世界 Sprite 按深度遮挡**，因为 2D 通道没有深度附件且排在后面。
所以本探针交付的是「动态 UI 不再整层压在最顶」——新增 `WorldUI` 桶让跟随式 UI 落在世界
内容之后、叠加调试/HUD 与屏幕 UI 之前，HUD 可以盖住它；原缺口里「被角色按深度遮挡」那
一半**没有解决**，另立 G12 并明确写出补法方向，不拿"已实现"冒充。

选「不新增 RenderPass」而非新通道：`WorldUI` 并入 `Legacy2DOverlay` 的第三个桶即可复用
同一条 2D 管线与顶点缓冲，`RenderPass::ALL` 保持 12 条、`is_canonical` 语义不变，延续
G06「不新增 pass」的纪律；代价只是 `FrameFacts` 多一个事实字段。

## 2. 探针四件套

| 要素 | 内容 |
|---|---|
| **假设** | 在 `RenderLayer` 增加 `WorldUI` 并把它插进 `OVERLAY_DRAW_ORDER`，让 `ui.render_layer` 指定动态 UI 的目标桶，就能让跟随式 UI 不再全部处于最顶层；渲染器已有的分桶逻辑会保证桶间顺序，不必改 pass、管线或 `RenderPlan::is_canonical` |
| **最小可复现步骤** | ① `cargo test -p rustlua-render --lib`（四层覆盖、分桶保序、`RenderPlan` 11 位穷举）；② `cargo test -p engine --lib host::runtime_scene::tests::dynamic_ui`（桶拆分 + `layered_indices` 顺序 golden）；③ `cargo test -p rustlua-gpu --lib world_ui_bucket -- --test-threads=1`（离屏像素读回，且**打乱 `draws` 发射顺序**后复跑）；④ `cargo test -p engine --lib host::sample_project`（新增 API 的演示覆盖门） |
| **量化判据** | ① 默认不调 `ui.render_layer` 时所有动态 UI draw 仍为 `ScreenUI`，既有画面逐字不变；② 指定 `world_ui` 后该 item 的所有 draw 落 `WorldUI`，`layered_indices` 结果里 WorldUI 全部先于 ScreenUI；③ GPU 离屏中心像素在规范顺序与倒序发射两种情况下**都是 ScreenUI 绿**（倒序若变成蓝即证明分桶失效）、`dropped_draws=0`、计划 `[Clear, Legacy2DOverlay, ScreenUI]` 且执行与计划一致；④ `RenderPass::ALL.len() == 12`；⑤ API 面 53 表 / 486 函数、文档桩 280、`check-doc-claims.mjs` / `gen-lua-api-docs.js --check` / `--surface ... --check` / `engine-pub-surface.mjs --check` 全绿 |
| **止损条件** | 若必须新增 `RenderPass`、改 `RenderPass::ALL` 或改 `is_canonical` 才能成立，或 GPU 离屏像素证明分桶顺序不受 `OVERLAY_DRAW_ORDER` 控制，则判「收敛」：回退到只用 `ui.layer` 表达桶内子序，并登记为渲染架构缺口，不静默改渲染计划 |

## 3. 证据口径（诚实边界）

- **已覆盖**：纯函数层/计划层单测、发射层顶点 golden、真实 wgpu 离屏渲染 + CPU 像素读回
  （包含发射顺序倒序的反向对照）、Lua 层参数校验与三入口组合、示例工程覆盖门与能力图谱门。
- **未覆盖**：`WorldUI` 与 3D 世界 Sprite 的深度遮挡（G12）；矢量文字走独立 `VectorText`
  通道，`ui.render_layer` 不作用于它；HDR / 后处理 / Web 目标下的 WorldUI 像素 golden
  （层分桶与颜色目标无关，本轮未单独取读数）。
- **完整总门（2026-12-29 重跑）**：`verify.ps1 -TreeQuietSeconds 0` 在 HEAD `650a1069` 上收口为
  `verify_result verdict=pass exit=0 mode=full steps=53 quick_skipped=0 blocked_lines=2 duration_s=7464`
  （日志 [verify-20261229-150347.log](../../artifacts/logs/quality/verify-20261229-150347.log)；
  `blocked_lines=2` 为既有 Android 硬件证据登记与 `git_hooks_skipped reason=missing_sh`）。
  首轮在 `Crate public Rust surface` 判红：`engine items=3387 baseline=3386 added=1`，新增项正是本探针的
  `method|engine::host::SceneDraw::world_ui`（与既有 `screen_ui()` / `overlay()` 同模式的公开构造器，
  属有意新增公开 API），系基线（12-24 生成）早于 G09 漏登。按脚本提示 `--update` 重生成本地基线
  （`engine 3386→3387`，`rustlua_gpu` 维持 1610，因 `baselines/` 不入库仅本地生效），复跑两项
  `pub_surface_ok`；同轮 `gpu_suite_ok mode=single-thread require_gpu=1`（`344 passed; 0 failed`，
  3876.94 s）、工作区测试 0 failed。

## 4. 实施清单

| 层 | 文件 | 改动 |
|---|---|---|
| 渲染层类型 | `rustlua-render/src/layer.rs` | 新增 `RenderLayer::WorldUI`（`as_str = "world_ui"`、屏幕空间、不参与深度），`OVERLAY_DRAW_ORDER` 3→4 层 `World2D → WorldUI → Overlay2D → ScreenUI`；四层覆盖与分桶保序单测 |
| 帧几何 | `rustlua-render/src/frame.rs` | 新增 `SceneDraw::world_ui()` 构造器 |
| 渲染计划 | `rustlua-render/src/render_plan.rs` | `Legacy2DOverlay.overlay_layers()` 扩为三桶；`FrameFacts::world_ui_draws`；`for_frame` 条件纳入该事实；`every_fact_combination` 扩到 11 位穷举；新增「只有 WorldUI 也走 Legacy2DOverlay、ALL 仍 12 条」断言。**`is_canonical` 未改** |
| 帧事实装配 | `rustlua-gpu/src/renderer/passes/setup.rs` | `count_layer_draws(mesh, RenderLayer::WorldUI)` |
| UI 状态 | `rustlua-ui/src/ui.rs` | 新增 `UiRenderLayer { WorldUI, ScreenUI(default) }`；`DynamicUiPlacement::render_layer` |
| Lua 入口 | `rustlua-ui/src/ui_layout_lua.rs` | 新增 `ui.render_layer(id, "world_ui"\|"screen_ui")`，只改 `render_layer`、保留 `space/anchor/layer/order`；参数错误抛 `api_error`；组合单测 |
| 发射 | `engine/src/host/runtime_scene/mesh_ui.rs` | `push_dynamic_ui` 发射后按 item 统一回填 `render_layer`（记录 `draws.len()`，把新增 draw 设成该 item 目标层），保证同 item 同层且不把层参数穿进每个 `emit_*` |
| 顶点 golden | `engine/src/host/runtime_scene/tests/dynamic_ui.rs` | 新增 `render_layer_splits_dynamic_ui_into_world_and_screen_buckets` |
| 像素 golden | `rustlua-gpu/src/renderer/tests/passes.rs` | 新增 `world_ui_bucket_is_drawn_before_screen_ui_regardless_of_emit_order`（离屏读回 + 发射顺序倒序对照） |
| 既有 golden 兼容 | `engine/examples/wp0_hud_golden.rs` | 层计数 match 补 `WorldUI`（计入叠加档，默认无 draw 落该桶 ⇒ 既有读数不变） |
| API 面与文档 | `api_surface_snapshot/lua_api_surface*.json`、`rustlua_api*.d.lua`、`lua_api/doc/ui.md`、`baseline.json`、`lua_api.rs`、`gen-lua-api-docs.js`（无需改）、`docs/18`/`59`/`60`/`62`/`74`/`81`/`README`/`demos/README` | 定点加 `ui.render_layer`（53 表 / 485→486 函数），补 `ui.render_layer` 真实文档（桩数维持 280、documented 206），同步 `ui.layer` 文案与所有 API 计数声明 |
| 演示 | `examples/game_api/scripts/demo_ui.lua` | `primitives` 步 `world_ui` ↔ `screen_ui` 真实往返后回到默认档（画面不变），补负例断言与 `api`/`code` 清单 |
| 台账 | `docs/82`、`docs/changelog/最新条目.md`、本任务书 | G09 改「已实现（分层）」、新登记 G12 并写清补法方向 |

## 5. 证据

- **层与计划**：`cargo test -p rustlua-render --lib` → `300 passed; 0 failed`。
- **发射层**：`cargo test -p engine --lib host::runtime_scene::tests::dynamic_ui` → `4 passed; 0 failed`。
- **GPU 像素**：`cargo test -p rustlua-gpu --lib world_ui_bucket -- --test-threads=1` → `2 passed; 0 failed`
  （同一测试被两个 test target 收录）；中心像素为 ScreenUI 绿，倒序发射后逐字节相同。
- **示例工程**：`cargo test -p engine --lib host::sample_project` → `16 passed; 0 failed`，
  含 `sample_project_demos_cover_every_lua_api`、`sample_project_capability_catalog_is_complete`、
  `sample_project_demos_self_test`。
- **API 面**：`cargo test -p rustlua-scripting --lib lua_api_surface_matches_baseline` → `1 passed`；
  `cargo test -p rustlua-ui --lib` → `177 passed; 0 failed`。
- **静态门**：`cargo fmt --all`、`cargo clippy --workspace --all-targets --all-features -- -D warnings`、
  `gen-lua-api-docs.js --check`、同一脚本 `--surface ...lua_api_surface_2d.json --check`、
  `check-doc-claims.mjs`（`tables=53 funcs=486 components=38 gates=16 claims=22`）、
  `engine-pub-surface.mjs --check`、`check-docs.ps1` 全部 exit 0。

## 6. 收口与飞轮回流

- **三态收口**：`采纳`——G09 以「分层」口径关闭；残留的「按深度被 3D 世界 Sprite 遮挡」
  显式登记为 G12（L，需渲染层设计评审），不悄悄变绿。
- **飞轮回流**：`ui.anchor`（G04）/ `ui.layer`（G06）/ `ui.render_layer`（G09）三个入口共用
  `DynamicUiPlacement` 且互不覆盖，动态 UI 现在有「布局空间 + 桶内子序 + 渲染桶」三个正交
  维度；主线二由 MCP 生成跟随式 HUD / 名字牌时不必再靠"UI 分区 + 中间留白"绕开最顶层。
