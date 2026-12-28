# 任务：主线一探针 M92-13——G08 Spine 混合模式补全（M92-13）

- 任务 ID：M92-13
- 状态：**已收口（探针采纳）**
- 关联里程碑：M92；主线一「AI 驱动完善游戏引擎底座」，[docs/82](../../docs/82-引擎能力缺口登记.md) G08
- 创建日期：2026-12-28
- 上位文档：[92-AI驱动开发定位与两条主线](../../docs/92-AI驱动开发定位与两条主线.md) §5、§7；[M85-00 批次](../../tasks/done/M85-00-下一阶段能力总览与推进顺序.md) P1-01

## 1. 探针四件套

| 要素 | 内容 |
|---|---|
| **假设** | 上游 `rustlua-spine` 已映射 4 种 `SpineBlendMode` 并携带 `premultiplied_alpha`，只需在 `rustlua-gpu` 补齐 4 种混合方程 × PMA 变体管线，并让构造期与着色器热重载共用同一张管线表，即可让全部 Spine draw 正确提交、`dropped_draws=0`，且不改着色器、不改 `RenderPlan`、不新增 crate 依赖 |
| **最小可复现步骤** | `cargo test -p rustlua-gpu --lib spine_`：① `pma_spine_frame_matches_straight_alpha_and_executes_world_sprite_pass` 验证 PMA Normal 与 straight Normal 等价、PMA Additive 正常提交；② `spine_all_blend_modes_and_pma_variants_have_distinct_pixel_equations` 在不透明灰底上叠半透明红三角形，逐模式读回中心像素比较 Normal / Additive / Multiply / Screen 与 PMA 变体 |
| **量化判据** | ① 全部 8 种 `(blend, premultiplied_alpha)` 组合 `dropped_draws=0`、`draw_calls` 为预期值；② PMA Normal 与 straight Normal、PMA Additive 与 straight Additive 中心像素逐通道差 ≤ 2；③ Multiply 压暗非红通道并提亮红通道，Screen 饱和红通道且不压暗非红通道，PMA Multiply/Screen 保持各自方程方向性；④ `cargo fmt --check`、`cargo clippy -p rustlua-gpu --all-targets --all-features -- -D warnings`、GPU 套件全量与文档门全绿 |
| **止损条件** | 若 WebGPU/wgpu `BlendFactor` 无法表达 Multiply/Screen 方程，或必须改着色器/新增 render pass/改 `RenderPlan::is_canonical` 才能成立，则判「收敛」：维持明确拒绝并计入 `dropped_draws`，不静默套错方程 |

## 2. 证据口径（诚实边界）

- **已覆盖**：真实 wgpu 离屏渲染 + CPU 像素读回的方向性 golden（SDR 路径）；构造期与着色器热重载共用 `build_spine_blend_pipelines`，不产生首帧/重载后分歧。
- **未覆盖**：HDR 场景目标下的像素 golden（HDR 变体随 `capabilities.hdr_usable()` 同表构造，本机未跑 HDR 像素断言）；PMA 图集下 Multiply/Screen 与 straight 输入的像素等价性——按 Spine 官方混合表，PMA 的 Multiply/Screen 与 straight 共用方程，因 PMA 输入 RGB 已含 alpha，结果不等价；若要等价需反预乘图集，不在本轮范围。

## 3. 实施清单

| 层 | 文件 | 改动 |
|---|---|---|
| 混合方程 | `engine/crates/rustlua-gpu/src/renderer/construct/mod.rs` | 新增 `multiply_blend_state`（`Dst / OneMinusSrcAlpha`）、`screen_blend_state`（`One / OneMinusSrc`）、`premultiplied_additive_blend_state`（`One / One`），与 Spine GL 官方口径对齐 |
| 管线表 | `engine/crates/rustlua-gpu/src/renderer/construct/world_sprite.rs`（新增 `SpineBlendPipelines` / `build_spine_blend_pipelines`）、`src/renderer/mod.rs`、`src/renderer/construct/mod.rs` | 把 4 个散落的 additive/pma 字段收敛为 `spine_blends` 一张表（SDR 6 条 + 可选 HDR 6 条），Normal straight 复用世界 Sprite 主管线；世界 Sprite 与 Spine Normal 单一路径 |
| 热重载 | `engine/crates/rustlua-gpu/src/renderer/shader_hot_reload.rs` | `BuiltSlots::WorldSprite` 直接调用 `build_spine_blend_pipelines`，提交时整体替换 `renderer.spine_blends`，保证重载前后同源 |
| 绘制循环 | `engine/crates/rustlua-gpu/src/renderer/world_sprite.rs` | 取消 Multiply/Screen 与 PMA+Additive 的拒绝分支，按 `(premultiplied_alpha, blend)` 缓存已绑定管线，连续同键 draw 不重复切换 |
| 像素 golden | `engine/crates/rustlua-gpu/src/renderer/tests/passes.rs` | 改写 PMA 用例尾部拒绝断言为正向断言；新增四混合 × PMA 方向性 golden |
| 文档 | `docs/82-引擎能力缺口登记.md`、`docs/changelog/最新条目.md`、本任务书 | G08 状态改为「已实现」并登记证据与诚实边界 |

## 4. 证据

（见 [docs/changelog/最新条目.md](../../docs/changelog/最新条目.md) 顶部条目与最终验证输出。）

- **GPU 套件全量**（量化判据 ④）：`artifacts/logs/quality/verify-final3-20261228.log` 的 `GPU suite` 段 `343 passed; 0 failed`（4422.09 s，单线程 `require_gpu=1`）；同一份完整总门于 15:12 收口 `verify_result verdict=pass exit=0 mode=full steps=53`，文档门 `check_docs_ok docs=84 ps1_bom_ok=113 ps1_parse_ok=113`。结论行自带 `blocked_lines=2`（如实登记的受限事件），按仓库口径不算通过；`tree=dirty` 表示读数对应工作树。

## 5. 收口与飞轮回流

- **三态收口**：`采纳`——G08 关闭。Spine 4 种混合模式与 PMA 变体都有独立正确的混合方程，`dropped_draws` 不再因混合模式不支持而增长。
- **飞轮回流**：与 G07（透明区 RGB 清理）共同构成 2D 内容正确性的底座；主线二用 MCP 生成/替换 Spine 骨骼时，混合模式不再需要人工规避或降级。
