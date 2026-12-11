# 86 Unity 高级渲染对标与自检（2026-12-09）

- 目的：以「Unity 高级渲染全景」的五支知识框架为对照坐标，审计 RustLua 的渲染栈，区分
  **已实现 / 部分实现 / 两边都没有**，并把自检发现的真实缺陷落成可复跑的修复与门。
- 事实源：审计时工作树快照（2026-12-10，HEAD `c6691ffe` + 当时未提交改动）；当前结论需按新 HEAD 复核。本文所有代码证据都带
  `file` 或 `file:line`；被改动的行为以测试与命令读数为准，不以本文复述为准。
- 与既有文档的分工：[docs/24](24-3d-rendering.md) 是渲染能力的权威实现说明；
  [docs/62](62-成熟引擎差距分析.md) 是引擎级差距矩阵；本文只回答「按 Unity 这套框架看，
  RustLua 现在到哪、这一轮修了什么、还剩什么」。

## 1. 对照框架

参考的思维导图（`Unity高级渲染全景.xmind`）只有 5 支 20 叶，本文按叶子逐条对照：

| 支 | 叶子 |
|---|---|
| ① 场景与资源（输入） | 网格 Mesh / 材质与贴图 / 灯光 / 相机参数 |
| ② 渲染管线（核心枢纽） | URP：跨平台·性能 / HDRP：高画质·物理精确 / SRP 可编程架构 |
| ③ 着色与光照（像素计算） | Shader 着色器 / PBR 基于物理的渲染 / 全局光照 GI / 阴影 |
| ④ 图像后处理（屏幕修饰） | 色调映射 / Bloom 辉光 / 景深 |
| ⑤ 输出与优化（性能交付） | SRP Batcher / GPU 实例化 / 绘制请求打包 |

RustLua 没有 URP/HDRP/SRP 这些产品名，对照时按**能力**而不是按术语套：
URP ≈ 跨端能力探针 + 质量预设；HDRP ≈ PBR/HDR/IBL/CSM/点光阴影；
SRP ≈ `RenderPlan` 纯函数 + 数据驱动的 pass 取舍。

## 2. 覆盖矩阵（20 叶）

| 叶子 | 状态 | 证据与边界 |
|---|---|---|
| Mesh | **完整（有边界）** | glTF 2.0/GLB 多 primitive、TANGENT、JOINTS/WEIGHTS、skins、animations（[gltf_asset.rs](../engine/crates/rustlua-assets/src/gltf_asset.rs)）；无 morph target（导入期显式拒绝）；程序化盒/球/柱/锥/环/面（`__primitive__`） |
| 材质与贴图 | **完整（有边界）** | 5 槽贴图 + metallic/roughness/emissive/alpha/double_sided/normal_scale/occlusion/`ibl_intensity`；清漆/SSS/虹彩/绒毛四瓣（`mesh3d_pbr.wgsl` §P3-R162–165）。贴图仍无 mipmap/各向异性/压缩，是已知边界 |
| 灯光 | **部分（对齐后）** | 1 盏方向光 + **16 盏点光**（`MAX_POINT_LIGHTS`，两份 WGSL 同一上限）；从全部 16 盏中按到相机焦点的距离取最近 8 盏投六面阴影（`POINT_SHADOW_LIGHTS=8`）。**无聚光灯/面光**；聚光灯列为下一优先级（见 §5） |
| 相机参数 | **部分** | 透视 `position/target/up/fov(度)/near/far`；宽高比只来自 `Viewport`（无第二份状态）；每帧最多两个视图。**无 3D 正交相机、无物理相机（焦距/传感器/曝光）、无 per-camera 层遮罩** |
| URP 对应物 | **部分** | 跨端判据在 `renderer/capabilities.rs` + `InstanceMode::{Storage,Uniform}` + wasm 三特征裁剪；`--quality default/medium/low` 与 Lua `render.set_quality(1..3)` 是两套**不同**预设（前者管 planar/water/point-shadow 分辨率，后者管 SSAO/SSR/接触阴影/泛光/神光/点光阴影开关） |
| HDRP 对应物 | **部分** | PBR + HDR ACES/Reinhard + IBL（SH9 漫反射 + 预过滤 cubemap 镜面）+ 4 级 CSM + 点光 cube + SSAO/SSR lite。**无 GI/探针/lightmap、无面光、无 MSAA/TAA、无透射/各向异性** |
| SRP 可编程架构 | **部分（枚举式）** | `RenderPlan::for_frame` 是纯函数、12 条固定 `RenderPass`；只能通过现有开关取舍，**不能注册自定义 pass**。唯一自定义像素入口是全屏特效叠加层（`effect_overlay.rs`） |
| Shader | **完整** | 14 份 `.wgsl`，注册表 13 份（`batch_motion.wgsl` 由 `batch_motion_gpu.rs` 直接 `include_str!`，不在注册表/热重载内）；`//#if` 预处理、变体缓存、原生热重载、naga 校验 |
| PBR | **完整（有边界）** | Cook-Torrance GGX + Smith + Schlick；直接光 + 点光 + IBL + 四材质瓣；CPU 参考 `renderer/pbr.rs`。无逐材质 sheen IBL、无清漆独立法线 |
| 全局光照 GI | **缺失（只有环境光）** | 全仓无 `lightmap/LightProbe/ReflectionProbe/DDGI/VXGI`；只有**场景级** SH9 + 预过滤 cubemap（[24](24-3d-rendering.md) §3.8–3.10）。这是与 Unity 差距最大的一叶，见 §5 |
| 阴影 | **完整（lite 档）** | 4 级 CSM（边界混合、平移稳定化、PCSS-lite）、可选 ESM、8 盏点光 cube（3×3 PCF/soft）、接触阴影。无跨帧 VSM、无聚光阴影、无遮挡剔除 |
| 色调映射 | **完整** | ACES Narkowicz / Reinhard；HDR `Rgba16Float` → LDR；曝光归属由 `PostProcess.exposure_ev` 唯一消费 |
| Bloom | **完整（单 pass 档）** | Tonemap 内 3 环 × 8 方向亮部采样，只叠 >1 的 HDR 能量，UI 不受影响；无多级 mip/质量档/脏污 |
| 景深 | **完整（lite 档）** | 深度重建 + 8 方向 10 px CoC；无预降采样/散景形状 |
| SRP Batcher | **不存在（按能力等价物评估）** | 有按 draw 序位的材质绑定缓存（`arena.rs`），但没有"持久材质常量缓冲 + 按材质主序提交"的 SRP Batcher 等价物；`set_pass_calls` 是唯一同口径指标 |
| GPU 实例化 | **完整（有退化）** | 静态网格按 `(mesh, primitive, material)` 分组；storage 设备一次画 10k 实例，WebGL2 走 64B uniform 逐 draw。蒙皮/Blend/GPU 运动批次不实例化 |
| 绘制请求打包 | **部分** | 视锥/距离剔除、不透明前到后排序、透明远到近、LOD；**无遮挡剔除**，合批出序随 HashMap 波动，`set_pass_calls` 不可复现 |

## 3. 自检发现（本轮修复）

以下 6 条都是「文档/注释说 A、代码做 B」或有可观测代价的真实缺陷；每条都补了门。另有 D1（LDR `set_post_fx`）已在 §4 关闭。

### 3.1 默认路径只画 8 盏点光（高）

- 现象：`MAX_POINT_LIGHTS=16`、CPU 打包 16 盏、PBR shader 读 16，但 `pbr` 默认 **false**，
  默认走的 `mesh3d.wgsl` 数组与循环都写死 8 ⇒ 第 9–16 盏被静默丢弃。
- 修复：`mesh3d.wgsl` 数组/循环统一到 16；`light.rs`/`frame_data.rs` 注释同步。
- 门：`shader::tests::both_mesh_shaders_declare_the_cpu_point_light_limit`（两份 WGSL 的
  `array<PointLight, N>` 与 `min(u32(light.params.x), N)` 都必须等于 `MAX_POINT_LIGHTS`）+
  像素门 `legacy_shading_consumes_lights_past_the_old_eight_light_cap`（前 8 盏零强度占位、
  第 9/10 盏真实发光；循环退回 8 时采样点与无灯帧相同）。

### 3.2 未渲染的 ESM 级联清成「颜色白」而不是「全亮」（高）

- 现象：ESM 存 `exp(depth*10)`，采样乘 `exp(-10*receiver)`；`shadow_cascade_limit < 4` 时
  远级联被清成 `1.0`，可见度变成 `exp(-10) ≈ 4.5e-5` ⇒ 打开 `filtered_shadows` 且级联数
  小于 4 时，远级联整片发黑。原注释写的是「清成全亮」。
- 修复：清屏值改为 `exp(10)`（`construct/esm.rs::unrendered_clear_value`），注释写明为什么
  不能是颜色白。
- 门：`esm::tests::unrendered_cascades_clear_to_full_visibility`（可见度必须为 1；改回 1.0 必红）。

### 3.3 SSAO/SSR 指标把「开关打开」谎报成「本帧执行」，LDR 还白跑两趟（高）

- 现象：`metrics.ssao_active` 先按开关置 true，只有有 `scene3d` 时才被覆盖；`scene=None` 的
  测试因此把「没跑」钉成「生效」。同时 LDR 帧没有 Tonemap 消费者，SSAO 两条半分辨率 pass
  照跑，AO 图永远不被采样。
- 修复：`*_active` 默认 false，只由本帧执行结果置位；SSAO/SSR 执行段统一加 `hdr_active` 守卫。
- 门：改写 `ssao_flag_is_reported_only_when_the_pass_actually_runs` 与
  `ssr_flag_is_reported_only_when_the_pass_actually_runs`（无场景 / LDR 都必须是 false）；
  真执行路径仍由 `ssao.rs` / `ssr_sky.rs` 的带场景像素门覆盖。

### 3.4 WebGL2 上点光阴影「无消费者仍全量执行」（中）

- 现象：wasm 侧绑定组与 shader 声明都裁掉了 cube array，但点光阴影 pass 只看开关，48 个
  1024² 面照录。
- 修复：pass 录制前按 `platform_keeps_point_shadow_cube()` 短路，首次命中告警一次；
  `point_shadows_active` 保持 false。方向光 CSM 不受影响。
- 仍未做：48 层深度纹理仍在**构造期无条件创建**（192 MiB）；按开关惰性创建要动
  `construct/shadow_textures.rs` 与绑定组的生命周期，留作 D9。
- 门：结构改动随 wasm 编译门；桌面默认路径不受影响（编译期常量恒真）。

### 3.5 `ibl_intensity` 是死字段（中）

- 现象：`.material` 可写、Inspector 可编、解析/往返都有测试，但 GPU 侧从未消费：调 0 和
  调 1 画面一样。
- 修复：`GpuMaterial.ibl_intensity` → `Material.sss.z`（PBR 第 8 个 vec4 的空槽，不新增布局），
  IBL 漫反射与预过滤镜面各乘一次；常量环境回退分支不乘，保证旧资产像素不变。
- 门：`material_ibl_intensity_reaches_both_ibl_terms`（CPU 携带 + shader 恰好两处 `material.sss.z`）。

### 3.6 PBR 着色器 feature 清单漂移导致测试恒红（中）

- 现象：工作树给 `mesh3d_pbr.wgsl` 加了 `CUBE_ARRAY_SHADOWS`/`VERTEX_TANGENT`/
  `DEPTH_TEXTURE_LOAD` 三条平台分支，`mesh3d_pbr_parses_with_every_feature_combination` 的
  `known` 清单没跟着涨，测试在预处理阶段恒报「未知 shader feature」。
- 修复：`known` 补齐 7 条；测试改为**从源码抽 feature** 再要求全部登记，以后漏登记会先红在
  这条断言上，而不是红在预处理器里。feature 组合扩到含平台分支。

## 4. 自检发现（未修，留档）

| # | 发现 | 影响 | 为什么本轮不动 |
|---|---|---|---|
| D1 | ~~LDR 下 `render.set_post_fx(vignette, grain)` 无消费者~~ **已修复（P3-R312）**：非零暗角/颗粒现在强制走离屏后处理路线；颗粒接入 `post_process.wgsl` 的 `grain` 槽（原 `_pad0`），布局仍 32 字节 | 门 `set_post_fx_takes_effect_on_default_ldr_frames`：零强度逐字节等于基线、暗角压暗角落、颗粒改变像素 | 已关闭 |
| D2 | HDR 下 `self.vignette`（Tonemap）与 `PostProcess.vignette`（PostProcess pass）是两个入口 | 两处都设会叠两次暗角 | 与 D1 同一处收敛；需要定义唯一归属 |
| D3 | 材质绑定缓存按 draw 序位做键 | 相机移动换序即大面积 miss（depth sort 默认开） | 改键为材质身份要动 arena 的绑定组生命周期，收益需 A/B |
| D4 | 合批在蒙皮/Blend/GPU 运动批次/无 storage 时退化为逐条 draw；绘制顺序随 HashMap 波动 | `set_pass_calls` 不可复现，移动端 draw 数上升 | 属渲染器主序重构，风险大于本轮范围 |
| D5 | `RenderSettings.variants` 字段从未被渲染器读取 | 文档把它写成开关，实际变体缓存恒开 | 要么接线（A/B 关缓存）要么删字段，需产品决定 |
| D6 | `IblMode::Specular` 分支/变体存在，但 `resolve_ibl` 永不返回它 | 死分支 | 只有"有 cubemap 无 SH"的资产形态才会用到，当前资产不产生 |
| D7 | Legacy 镜面高光视向恒为 `(0,0,1)`（`mesh3d.wgsl`） | 默认路径相机一转高光错位 | 会改默认路径像素与旧 golden，需单独一批并重签基线 |
| D8 | 未渲染 ESM 级联的修复只改清屏值；`--shadow-cascades<4` + `filtered_shadows` 仍缺像素门 | 回归靠纯函数门，不靠画面 | 像素门要专用 cascade-limit 设备场景，成本 S–M |
| D9 | 点光 cube 阴影的 48 层深度纹理与 ESM 4 层在构造期无条件创建（192 + 32 MiB） | 默认关档也付显存 | 惰性建纹理要动绑定组生命周期，收益是显存不是帧时间 |

## 5. 与 Unity 的剩余差距（下一优先级）

按"对 3D 表现力/性能的实际收益 ÷ 改动面"排序：

1. **聚光灯（spot light）**：Unity 三种基础灯型里唯一缺的。改动面已探明：`LightKind` + 解析/编码、
   `PointLight` 增方向/内外角、`LIGHT_UNIFORM_WORDS` 从 560 涨到 816（3×vec4/灯）、两份 WGSL、
   schema/Inspector、Lua `light.move`；阴影槽按位置匹配需排除聚光。估 **M–L**，建议单独一批。
2. **GI 的"最小可用"形态**：不做 lightmap/DDGI，先做**逐物体 SH9 光照探针**（场景里放探针、
   运行时按最近探针取 SH9 替换场景级 SH），把"室内/阴影里偏冷、室外偏暖"做出来。估 **M**。
3. **反射探针**：当前只有 SSR + 场景环境 cubemap；Unity 的 Reflection Probe 是"离屏立方体捕获 +
   最近探针混合"。估 **L**（要新增 cube 渲染目标与 pass，牵动 `RenderPlan`）。
4. **后处理入口收敛（D2）**：D1 的 LDR grain/暗角已修复；剩余问题是 `self.vignette` 与
   `PostProcess.vignette` 两个入口同时设置时会叠加。估 **S–M**，需定义唯一归属。
5. **SRP Batcher 等价物**：持久材质常量缓冲 + 按材质主序提交；当前材质绑定缓存已有一半。估 **M**，
   需要先有跨网格材质合批的实测收益（docs/62 记录现有数据只能省 0–3 个 draw）。
6. **MSAA/TAA、贴图 mipmap/各向异性/压缩**：跨端画质与带宽的基础项。估 **M–L**，WebGL2 约束要先核。

## 6. 本轮验证

- `cargo test -p rustlua-gpu --lib shader::tests`（8 条，含 3.1/3.6 的文本门）
- `cargo test -p rustlua-gpu --lib unrendered_cascades_clear_to_full_visibility`
- `cargo test -p rustlua-gpu --lib flag_is_reported_only_when_the_pass_actually_runs`（2 条，真设备）
- `cargo test -p rustlua-gpu --lib ssao_`（6 条，真设备，含像素门）
- `cargo test -p rustlua-gpu --lib legacy_shading_consumes_lights_past_the_old_eight_light_cap`
- `cargo test -p rustlua-gpu --lib point_light_range_boundary_is_exact`
- `cargo test -p rustlua-gpu --lib material_ibl_intensity_reaches_both_ibl_terms`
- `cargo fmt --all -- --check`、`cargo test -p rustlua-render --lib`（298 条）
- 本机适配器是 **WARP（Dx12 / Microsoft Basic Render Driver）**：以上"真设备"指软件光栅，
  读数只证明通道与像素关系，不代表硬件性能。审计当时未串跑全量 `rustlua-gpu`；后续 M89-01/02
  已在单线程 + `RUSTLUA_REQUIRE_GPU=1` 下完成 **337/337**，并通过完整 `verify.ps1`。

## 7. 边界与回滚

- 3.1 的像素变化只发生在**点光超过 8 盏**的默认（legacy）场景：这是修复本身，不是回退；
  8 盏以内的场景逐字节不变。
- 3.2 只影响 `shadow_cascade_limit < 4` **且** `filtered_shadows` 打开的帧；默认全 4 级不受影响。
- 3.3 让 LDR 不再执行 SSAO/SSR：这两条 pass 在 LDR 本来就没有消费者，属纯省。
- 3.4 只在 wasm（无 cube array）生效；原生路径常量恒真，不改变行为。
- 3.5 默认 `ibl_intensity=1.0`，旧资产逐字节不变；只有显式写 ≠1 的材质才变化。
- 回滚单位：3.1 = 两份 WGSL 的数组/循环；3.2 = `unrendered_clear_value`；3.3 = 两个 `hdr_active`
  守卫与 metrics 初值；3.4 = pass 录制前的一条短路；3.5 = `sss.z` 打包与两处乘法；互相独立。
