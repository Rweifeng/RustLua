# 3D 渲染与能力参考

- 适用范围：`engine/crates/engine` 的 3D 能力（glTF 导入、网格/材质、相机、光照、骨骼动画、3D 物理与渲染管线）。
- 对应里程碑：M8（3D 基础）、M9（3D 可玩垂直切片）、M10（编辑器 3D 视口）。
- 配套文档：[坐标和颜色约定](06-coordinate-and-color-conventions.md)、[Lua API](18-lua-api.md)、[场景格式](16-scene-format.md)。

## 1. 坐标与单位约定

参考 [ADR-0007](02-technical-decisions.md#adr-0007m8-3d-坐标单位和深度约定)：

- **右手系**，`+Y` 向上、`+Z` 指向观察者；长度单位为**米**。
- 矩阵按列向量语义组合，渲染使用 `clip = projection * view * model * position`。
- 透视相机使用 `fov_y`（场景组件中写**度**，内部转弧度）、正的 `near`/`far`（`near > 0`，`far > near`）。
- 深度纹理 `Depth32Float`，清除值 `1.0`，比较函数 `LessEqual`；3D pass 启用深度测试与写入，2D pass 保持无深度行为。
- 颜色纹理按 sRGB 采样；法线/金属度/粗糙度与深度数据按线性处理。
- glTF 节点坐标在导入边界按该约定转换（[gltf_asset.rs](../engine/crates/rustlua-assets/src/gltf_asset.rs)）。

## 2. 3D 场景组件

组件以 `key=value;...` 字符串形式写在 `.scene` 文件（见 [16-scene-format.md](16-scene-format.md)），运行时由 `instantiate_scene` 解析进 World。

### Transform3D

`position=x,y,z;rotation=rx,ry,rz,rw;scale=sx,sy,sz`

- `rotation` 是单位四元数（`rx,ry,rz,rw`，非单位长度报错）。
- `scale` 各分量必须为正。
- 模型矩阵 `T * R * S`（WP2/WP5 收敛后 2D 与 3D 变换同址：[transform.rs](../engine/crates/rustlua-ecs/src/transform.rs)）。

### MeshRenderer

`mesh=<项目相对路径 .glb/.gltf>`

- 只接受项目相对路径，扩展名必须为 `.glb`/`.gltf`；特殊值 `__ground_plane__` 由渲染器合成地面接收平面，`__terrain__` / `__water__` / `__cells__` 分别由地形、水面、逐格网格生成器按**串里的数字**合成（串就是全部输入，所以没有第二份高度/位图状态）。
- 网格来自 [gltf_asset.rs](../engine/crates/rustlua-assets/src/gltf_asset.rs) 的 CPU 侧 glTF 2.0/GLB 导入器（`IMPORTER_VERSION = "gltf-m8-07"`）：支持多 primitive、材质（`base_color_factor` / `base_color_texture`）、skins（JOINTS_0/WEIGHTS_0）、animations、图片。

### Camera3D

`position=x,y,z;target=x,y,z;fov=<度>;near=<n>;far=<f>`

- `fov` 为垂直视场角（度），内部转弧度；宽高比**不在组件里**——它每帧由**视口**给出
  （`Viewport::aspect`，全仓库唯一的推导处），因此组件串里从来没有、也不会有 `aspect` 字段。
  投影/NDC/射线/视锥一族 API 都要一个 `Viewport`：只有拿到本帧视口才可能算出矩阵，
  于是"组件里存一份比例、宿主每帧写回它"那类两份状态从类型上不可表达（拾取与渲染因此必然同源）。
- `up` 未在组件中给出，look-at 由渲染器/运行时推导；退化（相机看向自身位置、零向量）报错。
- 实体上可放多个相机，`camera.set_active` 切换活动相机，未设置时回退到首个 `Camera3D` 实体。

### Light

`direction=x,y,z;color=r,g,b;intensity=<i>`

- 方向光，`direction` 是**光传播方向**（着色器取反得到表面→光源向量 `l = normalize(-direction)`）；`color` 为线性 RGB 分量 `0..1`；`intensity` 非负。
- **符号约定（写反的代价很大，因此在这里写死）**：天空里的太阳是**自上而下**照，所以
  `direction` 的 **y 分量为负**：`direction=0.4,-0.8,0.5`。写成 y 为正等于"光往上照"，
  朝上的表面 `diffuse = 0`，整个场景只剩 `0.15` 环境光（而且阴影也看不见）。
- **阴影相机与光照同源**：`renderer::light_view_projection` 把阴影相机放在 **`-direction`**
  一侧（光源那一侧）。两处符号必须一致，否则"阴影贴图算出的遮挡关系"和"着色器算出的明暗"
  互相打架。这两个约定由单测
  `host::renderer::tests::shadow_camera_sits_on_the_light_side_of_the_documented_direction`
  与像素门 `engine/crates/engine/examples/wp0_lighting_golden.rs` 同时钉住。
- **四级方向光 CSM + 边界混合 + 平移稳定化（P3-R12/R13/R15）**：`write_light_uniforms` 用 `scene.camera.target` 作为焦点，
  把一张 `2048² × 4 层` 的 `texture_depth_2d_array` 铺成近/中/远/超远四级。前三级保持
  半宽 `clamp(distance*0.16, 20, 40)` m、`clamp(distance*0.34, 45, 85)` m、
  `clamp(distance*0.58, 85, 150)` m；第四级只兜远端，半宽
  `clamp(distance*0.90, 160, 260)` m。上帝视角 270 m 时覆盖
  **80 m 近景 + 170 m 中景 + 300 m 远景 + 486 m 超远景**。片元依次试
  近→中→远→超远，仍在四级裁剪体外才视为无阴影。**平移稳定化（P3-R15）**：焦点在
  光源平面的 `right/up/forward` 三轴上各按 `2*half/2048` 纹素 snap，再重建焦点；
  斜射光下只 snap 世界 x/z 仍会逐帧抖，三轴对齐后小于一个纹素的相机平移得到
  逐字节相同的阴影矩阵。单测 `focused_shadow_camera_centers_on_the_camera_target`、
  `shadow_extent_tracks_camera_distance_with_clamps`、
  `far_shadow_cascade_covers_beyond_the_near_cascade`、
  `ultra_shadow_cascade_covers_beyond_the_far_cascade` 与
  `shadow_projection_is_stable_under_sub_texel_focus_motion` 钉住焦点、伸缩、
  逐级覆盖与亚纹素稳定。
  **级联边界混合（P3-R13）**：每级 UV 的 `max(|2u-1|)` 超过 `0.86` 时，对下一级再采一次，
  用 `smoothstep(0.86, 1.0, edge)` 混合，消掉级接缝；中心区域仍只采一级。
  单测 `shadow_cascades_blend_at_their_edges` 钉住两套着色器都有边界函数、三处接缝
  `mix` 和四层采样。仍是单方向光；平移稳定化、**P3-R17 的 2 m 级联缩放量化**与
  **P3-R18 的 PCSS-lite** 已做（连续距离变化时半宽按档跳，纹素尺寸不逐帧漂；
  软阴影按遮挡距离做接触硬化）。**P3-R24 已补 ESM filtered shadow**：`RenderSettings.filtered_shadows`
  （默认 false）打开后，`esm_shadow.wgsl` 把四级 **2048² 深度原分辨率**写成
  `2048² × 4` 的 `R16Float` **exp(depth·10)** 滤波图（32 MiB）；主着色器对 3×3 邻域求平均，
  再乘 `exp(−10·receiver_depth)` 得可见度。CPU 侧 `PointShadow`/`Light` 布局不变，
  开关在 `Light.params.z`；`RenderFrameMetrics.filtered_shadows_active` 区分开关与本帧
  真生成。仍无跨帧复用/跨帧 VSM，点光源阴影见下一条。
- **前八盏点光的六面阴影 + 3×3 PCF（P3-R11/R14/R16/R19/R21）**：
  `RenderSettings.point_shadows`（默认 false）打开后，从 `Scene3d.point_lights`（最多 16 盏）里按到相机
  的距离取最近 8 盏（阴影预算，`POINT_SHADOW_LIGHTS=8`）各用 6 层，合计 `1024² × 48` 的
  `texture_depth_cube_array`（192 MiB）渲染
  +X/−X/+Y/−Y/+Z/−Z 六个 90° 面；远平面 `clamp(range*1.2, 5, 100)` m。
  `PointShadow` 3200B = 48 个面矩阵 + 8 组 `xyz=位置 / w=远平面`；面矩阵只用于
  生成 pass 与参考深度，采样走 **cube array 方向**，由硬件在 6 个面之间做跨面过滤，
  消掉手工选面 + UV clamp 的面边界接缝。槽位由光源位置与 `params[].xyz` 匹配，
  `w=0` 表示未用。默认单次 `textureSampleCompare`；`soft_shadows` 打开后
  `sample_point_shadow` 先做 5×5 遮挡体深度搜索，再按 `clamp((receiver−blocker)·48,1,3)`
  放大 5×5 方向 PCF（开关复用 `Light.params.y`），与方向光 PCSS-lite 同一套接触硬化。
  GPU 像素门 `point_shadow_darkens_only_the_occluded_ground` 覆盖硬/软路径，
  `two_point_lights_cast_two_independent_shadow_sets` 覆盖两盏各丢自己的颜色，
  `eight_point_lights_each_cast_a_shadow_set` 覆盖第 8 个槽位/48 层真的被写。
- **方向光 PCSS-lite + 点光 3×3 PCF（P3-R05b/R18）**：
  `RenderSettings.soft_shadows`（默认 false）打开后，Legacy/PBR 片元对方向光做
  **PCSS-lite**：先在 5×5 邻域 `textureLoad` 原始深度求遮挡体平均深度，再按
  `clamp((受光深度 − 平均遮挡深度) * 48, 1, 3)` 纹素放大 5×5 PCF 半径，得到
  「贴地硬、离地软」的联系硬化；没有遮挡体时直接返回 1。点光仍做 3×3
  `textureSampleCompare`，不改面选择/远平面。关闭时两路都是一次硬件比较，
  旧像素逐字节不变。开关打包在 `Light.params.y`；声明 `Environment` 的宿主自动打开。
  像素门 `directional_pcss_keeps_the_shadow_under_soft_shadows` 同时验硬/软方向光，
  点光门仍由 `point_shadow_darkens_only_the_occluded_ground` 守。
- 默认 `direction=0.4,-0.8,0.5`、`color=1,1,1`、`intensity=1`。
- 未设置活动灯时回退到首个**方向光** `Light` 实体（点光源不会被选成这一盏）。
- **点光源**：同一组件加 `type=point;position=x,y,z;range=<r>`（`range > 0`），最多 **16 盏**参与同一帧着色
  （`MAX_POINT_LIGHTS`；PBR 与默认 legacy 路径共用同一上限，两份 WGSL 的数组与循环都由
  `both_mesh_shaders_declare_the_cpu_point_light_limit` 钉住）；
  **阴影预算内最多 8 盏**可在 `RenderSettings.point_shadows` 打开时各投六面阴影（详见上一条）；
  `position` 是世界坐标，不跟实体 `Transform` 走。
  超出 16 盏的部分按实体顺序丢弃（帧同步两端必须看到同一份列表，所以不按距离裁剪）；**阴影的 8 盏**
  与实体顺序无关——按到相机的距离取最近 8 盏（见 `point_shadow_light_indices`）。
  PBR 与默认（非 PBR）着色路径都参与；方向光强度为 0 时即可做"纯点光"场景。
  像素门：`engine/crates/engine/examples/wp0_point_light_golden.rs`（两盏异色点光 + range 截断，
  同时覆盖两条着色路径）。

### Animation3D

`mesh=<路径>;clip=<剪辑名>;looped=true|false`

- 剪辑来自同一 glTF 资产的 `animations`；支持 `translation/rotation/scale` 通道（`STEP` 保持、其余线性插值）。
- 骨骼蒙皮：每帧渲染器推进剪辑时间，产出关节调色板（最多 `MAX_BONES = 128`）上传 GPU。
- 切换剪辑：`set_clip` 硬切（时间归零）；`crossfade_to(name, seconds)` 交叉淡入——新剪辑从 0 秒起播，
  旧剪辑在**自己的时间轴**上继续推进并淡出，姿态按平移/缩放线性插值、旋转走最短弧的 nlerp。
  淡入期间的调色板由两条剪辑的局部 TRS 混合后再求全局矩阵，不做矩阵插值。
- Lua 侧见 `animation3d` 模块（[18-lua-api.md](18-lua-api.md)）。

### Environment

`map=<项目相对 .rlenv|.hdr>[;intensity=<>=0>][;rotation=<弧度>]`（P3-R03-4，[environment.rs](../engine/crates/rustlua-render/src/environment.rs)）

- 环境是**场景级**状态：组件挂在哪个实体上都一样，`RuntimeScene` 只取**实体 id 排序后的第一个合法声明**
  （重复声明不再报错，取值确定；见 [environment.rs](../engine/crates/engine/src/host/runtime_scene/environment.rs) 的
  `environment_payload`）。渲染器只有一份环境 uniform/绑定，因此"多份环境"没有可表达的差异。
- `map` 必须项目相对（绝对路径与越出工程根都报错），扩展名只接受 `.rlenv`/`.hdr`（大小写不敏感）。
  `.hdr` 是**作者写的源文件**，运行时读的是同名 `.rlenv`（导入期烘焙产物，见 §3.7）——
  `EnvironmentComponent::resolved_rlenv_path()` 负责这次换名，编辑器写回时仍保留作者原来写的 `.hdr`。
- `intensity` 必须有限且 `>= 0`，`rotation` 必须有限（只旋转环境采样方向，绕 Y 弧度）。
  未知字段直接报错：拼错的字段名不该静默变成默认值。
- 组件串由 `rustlua-render` 的 codec 注册进场景装表（`scene_codec`），`typed_scene` 有
  `ComponentId::Environment`，`rustlua-ecs/component_schema` 提供 Inspector 字段
  （`map`/`intensity`/`rotation`），所以**没有手写面板**也无需新增 match 分支。

### Collider3D

- 3D 物理使用 [Rapier](https://rapier.rs)（[ADR-0008](02-technical-decisions.md#adr-0008m9-采用-rapier3d-作为-3d-物理后端)）。
- 形状（[physics3d.rs](../engine/crates/rustlua-physics/src/physics3d.rs)）：
  - `shape=ball;radius=<r>`
  - `shape=cuboid;half_x=<x>;half_y=<y>;half_z=<z>`
  - `shape=capsule;half_height=<h>;radius=<r>`（沿本地 Y 轴）
  - 可选 `;sensor=true`（触发器）。
- 与 Transform3D 双向同步，固定时间步推进；碰撞事件进 Lua `physics3d.events()`。

## 3. 渲染管线

> 本节写的 `engine/crates/rustlua-gpu/` 是 M77-01（2026-10-24）的落点，**已随 `c247fe99` 入库**：
> 本文与 `docs/62` 当时和该批的目录形状同笔提交，否则指向新 crate 的链接会在干净检出上被
> `check-docs.ps1` 判红（工作区里 `Test-Path` 走文件系统，当场看不出来）。交接口径与提交态三条复跑
> 见 [M77-00 交接清单](../tasks/done/M77-00-宿主侧模块化与渲染器下沉-总览与依赖顺序.md)。

宿主渲染器（[rustlua-gpu `src/renderer/`](../engine/crates/rustlua-gpu/src/renderer/mod.rs)、[shader.rs](../engine/crates/rustlua-gpu/src/shader.rs)）每帧执行的通道由 [`RenderPlan`](../engine/crates/rustlua-render/src/render_plan.rs) **统一决定**（纯函数，单测可断言顺序；渲染循环不再各自写 `if`）：

```text
Clear → WorldSpriteOpaque → Shadow → PlanarReflection → DepthOpaque → WorldSprite → Particle
      → Tonemap → Legacy2DOverlay → ScreenUI → VectorText → PostProcess
```

> `PlanarReflection` 只在 PBR + HDR + SSR + 场景里有 `__water__` + 有网格时出现（`RenderPlan::for_frame`
> 的 `planar_reflection` 事实）；SSAO/SSR/ESM/特效叠加层是 Tonemap 内或主通道内的**子 pass**，不是
> 顶层 `RenderPass`，所以不出现在这张顺序图里（执行段与顺序图的偏差见 §3.19）。

1. **阴影 pass**（`SHADOW_SHADER`）：从**光源那一侧**（`-light.direction`）依次渲染近/中/远/超远四级
   深度到 `texture_depth_2d_array` 的四层（各一个 render pass）。`point_shadows` 打开时，
   同一段再对**阴影预算内最多 8 盏**点光各渲染 6 个 90° 面，合计 `1024² × 48` 的深度数组
   （WebGL2 没有 cube array，pass 按平台短路并告警一次，见 §3.19）。
2. **3D pass**（`MESH3D_SHADER`）：
   - 逐实例模型矩阵只有一条语义、两种取法：有存储缓冲的设备走 `instance_models` storage 数组并按网格合批；
     没有存储缓冲的设备（WebGL2）把 binding 2 换成 **64 字节 uniform**，`instance_model` 每条 draw 一个，
     实例化合批在构造期按能力关掉（`InstanceMode::{Storage,Uniform}`，`construct.rs`）。两条路都真画网格与阴影，
     不再有"能力不足就把 3D 通道整个占位"的分支。
   - 材质 uniform（P3-R165 起 **10×`vec4` = 160 字节**）：`base_color`、`surface`（`x=metallic`、`y=roughness`、`z=skinned`、`w=detail_scale`）、
     `emissive`（已乘强度）、`params`（`x=有 MR 贴图`、`y=有 emissive 贴图`、`z=有 normal 贴图`、`w=normal_scale`）、
     `flags`（`x=有 occlusion 贴图`、`y=occlusion_strength`、`z=alpha_mode`（0=opaque/1=mask/2=blend）、`w=alpha_cutoff`）、
     `animation`（`x=动画模式`），外加 P3-R162–165 的四行 `clearcoat`（`x=factor`、`y=清漆粗糙度`）、
     `sss`（`x=strength`、`y=wrap/厚度`）、`iridescence`（`x=factor`、`y=ior`、`z/w=厚度区间 nm`）、
     `sheen`（`xyz=绒毛颜色`、`w=绒毛粗糙度`），见 §3.16。
     旧 `mesh3d.wgsl` 只读前两个 `vec4`，缓冲区扩大不影响旧像素；打包点只有 `renderer/arena.rs` 一处，
     `construct.rs` 的 `min_binding_size` 与之同为 160（两者共用常量 `MATERIAL_UNIFORM_ROWS`，
     离线用例 `material_uniform_rows_match_the_wgsl_struct` 再把它与 WGSL `struct Material` 的
     行数对账——三处单独漂移不会编译失败，只会在画面上表现成"某一瓣静默不生效"）。
   - 光照：方向光（`light.direction` 取反做漫反射）、`specular = pow(max(dot(reflect(-l,n), view),0), 2/(roughness^2))`、金属度混合镜面与漫反射；阴影按级联层采样 `textureSampleCompare`（`texture_depth_2d_array`），带 `0.002` 深度偏移。
   - 骨骼蒙皮：按 draw 的 `skinned` 选 `SKIN` 变体；开启时用 `joint_palette`（128 骨骼调色板）做 GPU 蒙皮，关闭时顶点着色器不含权重求和。
   - 环境基础光 `0.15`，最终 `brightness = (0.15 + (diffuse*(1-metallic) + specular*mix(0.04,1,metallic)) * shadow) * intensity`。
3. **世界 Sprite / 粒子**：与 3D 网格共用相机、视口与深度附件（docs/54 §8-③/④）。
4. **Tonemap（P3-R01，可选）**：把 HDR 场景色映射回 LDR，见 §3.1。
5. **2D / UI / 矢量文字**：Sprite/Tilemap/Text/UI（`TEXTURED_SHADER`，含 MSDF 字形），无深度；**始终画在 Tonemap 之后**。
6. **后处理（可选）**：曝光/色调/暗角/最终输出；HDR 帧的泛光在 Tonemap 前叠加。

### 3.1 HDR 与 Tonemap（P3-R01）

- **开关**：`rustlua_render::render_settings::RenderSettings` 是唯一配置源（`hdr/pbr/ibl/variants/bloom/soft_shadows/filtered_shadows/fxaa/ssao/ssr/contact_shadows/fog/god_rays/dof/point_shadows/motion_blur`），默认全关——旧 2D/3D 画面逐字节不变。注意 `variants` 目前**没有被渲染器读取**（变体缓存恒开），保留字段只为兼容旧工程与 A/B 预留；`ibl_intensity` 已在 P3-R312 接进 PBR 的 IBL 项（见 §3.4）。
- **启用条件**（四件事同时成立，纯函数 `hdr_activation`）：策略允许（`Auto`/`On`）+ 设备探针通过（`Rgba16Float` 可渲染、可读回、可线性过滤）+ 本帧有 3D/世界内容 + `PostProcess.exposure == 1.0`（或无后处理）。纯 2D 帧不创建 HDR 目标。
- **目标**：场景画进 `Rgba16Float` 线性附件（可保存 >1 的高光）；`Tonemap` 用 ACES（默认）或 Reinhard 先乘 `2^exposure_ev` 再映射到 8 位 sRGB 目标。UI/矢量文字/后处理仍写 LDR 目标，因此曲线不会改 UI 颜色。
- **曝光归属**：HDR 帧的曝光只走 `PostProcess.exposure_ev`（`exposure` 必须为 `1.0`，否则该帧回退 LDR 并告警）；LDR 帧把 EV 折进后处理的曝光增益。
- **HDR 泛光（P3-R01b）**：`PostProcess.bloom`（0..1，默认 0）或场景级 `RenderSettings.bloom`（默认 false；声明 `Environment` 时自动开）在 Tonemap 前做 **3 个半径 × 8 方向**的亮部采样（近/中/远环加权，半径按 900 逻辑高缩放），只叠加 >1 的 HDR 能量；2D/UI 在 Tonemap 之后，不会被泛光。LDR 没有 Tonemap pass，因此不产生泛光。
- **FXAA-lite（P3-R06）**：`RenderSettings.fxaa`（默认 false；声明 `Environment` 时自动开）
  在 Tonemap 片元里做 5 采样边缘平滑：取上下左右四个已 Tonemap 的邻居，按亮度对比
  选边方向并加权混合；只在 3D 的 Tonemap 阶段执行，UI 在其后绘制，不受影响。关闭时
  走原单采样路径，旧像素不变。
- **SSAO-lite（P3-R09/R30）**：`RenderSettings.ssao`（默认 false；声明 `Environment` 的自动档**仍为 false**——Helios-9 平坦地形上的观感未目验通过，需要 `render.set_quality(3)` 或显式打开）
  先由独立 `ssao.wgsl` pass 写**半分辨率 `R8Unorm` AO**：从深度重建世界坐标与法线，
  沿切/副切/法线生成 **3 圈 × 4 方向共 12 个半球样本**，同时保留 8 方向近邻深度差作
  **深度断层回退**；再走一遍**双边 3×3 模糊**（以深度差为权重，边缘两侧 AO 不互相
  拖带），Tonemap 最后做 **5 抽头双线性升采样**后乘回颜色。深度纹理以
  `Depth32Float + TEXTURE_BINDING` 创建，纯世界 Sprite 场景绑定独立的
  `world_sprite_depth_view`；AO pass 不写 UI。它仍**不是**完整 HBAO/GTAO：没有屏幕
  空间法线通道、逐像素几何法线与多半径积分的解析近似；`RenderFrameMetrics.ssao_active`
  只在**本帧真的执行**（HDR + 有 3D 场景）时为 true，开关打开但 LDR/无场景时为 false。法线半球由
  `ssao_shader_builds_a_normal_oriented_hemisphere` 盯住，像素门仍是
  `ssao_darkens_background_next_to_a_depth_discontinuity`。
  **坐标系口径（P3-R310）**：UV 只能由**半分辨率目标尺寸**反算（`position.xy * frame.zw`），
  不能除以全分辨率深度图尺寸（那会把 AO 压进左上四分之一再被拉伸成整屏，地形上表现为
  大片错位的明暗带）；遮挡/断层阈值统一换算成**视空间米**（`OCCLUSION_BIAS=0.03`、
  `EDGE_BIAS=0.05`），不再用 NDC 常数（0.0015 在 20 m 处≈6 m，会让“多远算遮挡”随距离
  漂移）。采样权重改为 `smoothstep` 连续值，AO 不再按 7.5% 一档切台阶；强度上限从
  `0.52` 收到 `0.62`（最多压暗 38%，原来的 48% 在连续权重下会把地形低频区压得过狠）。
  门：`ssao_uses_target_texel_and_linear_depth_thresholds`（结构）+
  `ssao_keeps_ao_on_the_screen_region_it_was_computed_for`（像素；旧 UV 下必红）。
- **SSR-lite（P3-R20/R32）**：`RenderSettings.ssr`（默认 false；声明 `Environment` 的自动档**仍为 false**，同 SSAO）先由
  独立 `ssr.wgsl` pass 写**半分辨率 `Rgba16Float` 反射图**（rgb=反射、a=命中）：用深度重建
  世界坐标与法线，沿反射方向做 **10 步定长世界空间推进**，每步经 `view_projection` 投回
  屏幕与深度图比较；命中后按菲涅耳 `0.12 + 0.88·F³` 衰减并写 HDR 场景颜色。随后
  `ssr_blur.wgsl` 按深度差做**双边 3×3 去噪**，并用上一帧 `view_projection` 重投影
  上一帧反射图做 **0.75 时序累积**，并用上一帧屏幕位置在当前深度图上的深度跳变
  （`|Δdepth|>0.01`）拒绝去遮挡处的历史；Tonemap 再对反射图做 **5 抽头**升采样后叠回。
  只反射屏幕内已有内容，不做屏幕外/未渲染几何的补全；相机跳变/尺寸变化时清历史。
  `RenderFrameMetrics.ssr_active` 只在本帧真的执行时 true（同 SSAO；LDR 帧不跑 SSR）。定长循环是 FXC 的硬
  约束（带 `break` 会 `unable to unroll loop`），已由
  `tonemap_shader_reconstructs_world_space_ssr` 改读 `ssr.wgsl` 盯住。
  **地形与掠射角（P3-R310）**：场景里有 `__terrain__` 网格时，从深度重建出的**朝天面**
  （`normal.y > 0.86`）整块返回零——粗糙横平面的屏幕空间反射只会变成“整片地面照镜子”；
  同时反射权重乘 `smoothstep(0.06, 0.40, N·V)` 的**掠射淡出**（视线几乎平行于表面时，
  10 步定长推进的命中步数离散跳变，正是条带的来源）。SSR uniform 因此从 176B 扩到
  **192B**（新增 `flags` 四元组；x = 本帧有地形，y/z = near/far）。命中窗同时从 NDC 常数
  `0.0015..0.05` 换成**视空间米**（3 cm 偏置 + 1.5 m 厚度，按 `dz/dd` 换算），命中后再做
  **4 步二分细化**把命中距离从「第 i 步」收敛到交界面。门：
  `ssr_rejects_upfacing_terrain_and_grazing_angles`；`ssr_sky_*` 三条像素门继续在
  无地形场景里钉天空回退。
- **接触阴影（P3-R22）**：`RenderSettings.contact_shadows`（默认 false；声明 `Environment` 时自动开）
  在 Tonemap 前沿**指向光**的方向做 **8 步定长屏幕空间推进**，每步投影回屏幕并把深度与当前
  像素比较；被更近几何挡住就按 `1 − 0.12·命中数` 压暗（下限 0.55），补 CSM 分辨率不足时
  物体根部/缝隙里丢掉的小尺度暗部。Tonemap uniform 因此从 176B 扩到 **192B**（新增
  `light_direction`）；循环同样必须定长，已由
  `tonemap_shader_marches_contact_shadows_toward_the_light` 盯住。
- **距离雾/空气透视（P3-R27）**：`RenderSettings.fog`（默认 false；声明 `Environment` 时
  自动开，密度 `fog_density=0.0015`）在 Tonemap 前用深度重建世界坐标，按相机距离
  `1 − exp(−density·distance)` 把颜色混向雾色，天空像素直接跳过。Tonemap uniform 从
  192B 扩到 **208B**（新增 `fog` 四元组），由
  `tonemap_shader_reconstructs_distance_fog` 与 `distance_fog_tints_distant_pixels` 盯住。
- **屏幕空间神光（P3-R28）**：`RenderSettings.god_rays`（默认 false；`Environment` 自动开）
  把「相机 + 指向光 × 1000」投到屏幕得到太阳 UV，沿“像素 → 太阳”的 12 步定长方向累积
  亮部，叠回 Tonemap；太阳在屏外/相机背后时直接返回 0。**P3-R29** 再补太阳盘：
  屏幕内天空像素按 `smoothstep(0.045, 0.012, sun_distance)` 画实心盘，前景只留
  `exp(-16·d)` 柔光。没有阴影图/体积散射，属于屏幕空间光晕，不生成屏外几何补全；由
  `tonemap_shader_projects_sun_for_god_rays` 与 `god_rays_add_energy_when_the_sun_is_on_screen` 盯住。
- **屏幕空间景深（P3-R37）**：`RenderSettings.dof`（默认 false）在 Tonemap 内用深度重建
  世界距离，按 `clamp(|distance−focus|/range·strength,0,1)` 算 CoC，做 8 方向 10 px
  半径的 HDR 采样后混回；Tonemap uniform 从 208B 扩到 **224B**（新增 `dof`），
  `RenderFrameMetrics.dof_active` 区分开关与本帧执行。由
  `tonemap_shader_reconstructs_depth_of_field` 与 `depth_of_field_blurs_off_focus_pixels` 盯住。
- **地形贴图 splat（P3-R38）**：`__terrain__?...&detail=<世界单位/瓦片>`（默认 0 = 关闭）
  在 `terrain_detail.rs` 里按 seed 生成 **2×2、512² 的可平铺地面图集**（草/苔/落叶/裸土：
  周期值噪声 fBm + 环绕椭圆叶子/石子/草叶），作为内嵌 `GltfTextureImage` 塞进地形材质，
  **不需要工程贴图文件**，所以 mesh path 仍是纯数字 spec、真机与打包产物一致。
  贴图走 `mip_chain_rgba8` 生成完整 mip 链一次上传（albedo sampler 改三线性），
  PBR 地形分支以 `world.xz / detail` 采样四层、按顶点 splat 权重混合，并按纹素足迹选
  LOD（0..3、半纹素内缩防止图集邻层渗色）。另加 0.045/0.12 两档世界空间大尺度明暗，
  远景 mip 平均后仍不会退成一整片纯色。`detail=0` 时保持原纯色路径逐字节不变。
  契约门：`detail_atlas_is_opt_in_embedded_and_round_trips`、`tiles_wrap_seamlessly`、
  `terrain_detail_atlas_is_sampled_in_world_space`，以及回读门
  `embedded_material_texture_keeps_level0_pixels`、
  `embedded_terrain_atlas_matches_cpu_pixels`（后者证明 512² 图集逐字节进 GPU）。
  Myrmex 的 `ground.lua` 用 `detail=100`，并去掉旧的 480×480 草甸平面，让高度场成为可见地面。
- **地形细节法线图集（P3-R41）**：`terrain_detail::normal_atlas` 从颜色图集亮度逐瓦片
  （瓦片内环绕）求梯度，生成 512² 2×2 法线图集（R=n.x、G=n.z、B=n.y），内嵌为
  `normal_texture`，线性上传并带 mip。PBR 地形分支用同一世界 UV / 四层权重混合法线，
  直接替换 `n`（强度 2.0）；通用切线基法线路径加 `animation.x < 1.5` 跳过地形，避免拿
  height/slope UV 采错。`detail=0` 不带法线。契约门：
  `normal_atlas_is_derived_from_colour_luminance`、
  `embedded_terrain_normal_atlas_matches_cpu_pixels`，shader 断言在
  `terrain_detail_atlas_is_sampled_in_world_space` 内。
- **连续水面与波法线（P3-R40）**：`__water__?...&bed=<地形 spec>` 仍是平面网格，但 Myrmex
  不再沿河铺 19+10 块 10 单位水面，而是铺一张 480×480 的连续面：地形（不透明）先画，
  水面在 y=-0.33 处只从河床低于水位的连续河道露出；`bed=` 给每个顶点烘水深，岸线/深浅/
  泡沫按深度结算，**`has_bed` 时不再乘 UV 边缘淡出**（那是方块接缝的来源）。着色器补
  **世界空间波法线 + 菲涅尔**：三组方向波求斜率扰动 `n`，直射高光、IBL 镜面反射和菲涅尔
  朝向一起动；水材质 roughness 0.16、metallic 0。**P3-R42** 再补**逐像素河床深度图**：
  `bed=` 存在时烘 256² RGBA8（R 通道，线性 `[-1,8]` 编码），通过 normal 槽位线性上传
  （避免 sRGB 扭曲），`detail_scale=-1` 作片元标记；水片元优先读它算深浅/岸线/泡沫，
  缺失时回退逐顶点 `splat.x`。通用切线基法线路径收紧到 `animation.x < 0.5`，避免把
  水面深度图当法线。仍无平面反射/折射、体积、逐像素折射；视觉河宽由地形下切决定，
  与玩法 `water_half` 尚未统一。契约门：
  `water_shader_bends_normals_and_skips_tile_edges_for_bed`、
  `bed_bakes_a_per_pixel_depth_texture`；`ui_probe` 的“三维水面”阶段断言
  `count()==1` 且雨天 `flooded()` 为真。**P3-R49** 再补**水面天空反射**：
  `reflect(-view_dir, n)` 按菲涅耳混入程序化地平线/天顶渐变与太阳盘，仍无场景物体平面反射。
  **P3-R50** 把波斜率抽成 `water_wave_slope`（三长波 + 局部雨点环），同一斜率也偏移
  河床深度 UV（`uv + slope*0.004`），岸线/泡沫随波折射漂移。**P3-R51** 再给低于岸线的
  地形叠 `caustic(world, time)`（两束调制正弦脊 + 噪声），透过半透明水面形成移动河床光斑。
  **P3-R52** 在 Tonemap 里加**屏幕空间水面物体反射**：解析 `__water__` 世界平面，
  求相机射线交点、14 步屏幕空间步进，按菲涅耳叠加；只覆盖屏幕内可见场景，无反射纹理/屏幕外补全。
  **P3-R53** 把平面解析抽成可单测的 `water_plane_from_drawables`，反射采样加法线 UV 扰动
  与 3 抽头柔化（不再是硬镜子），强度 0.65。
- **程序化天空（P3-R45）**：HDR Tonemap 对 `depth=1` 背景用逆视图投影重建相机射线，
  地平线→天顶渐变 + 太阳盘/日晕；与距离雾同一开关（HDR + `fog` + 场景相机），
  `Tonemap.Params` 224→240 B，新增 `sky_active` 指标。俯视 god view 主要看到地平线霾，
  抬头/照片模式可见天空。像素门 `sky_fills_hdr_background_when_fog_is_on` 断言角像素偏蓝。
- **程序化云影（P3-R46 / P3-R49）**：`mesh3d_pbr.wgsl` 用
  `cloud_shadow(world.xz, camera.position.w)`（两 octave `value_noise`、世界尺度 0.0035、
  随时间漂移）压最终光照颜色；**P3-R49** 起统一作用于所有 3D 网格（地形/水面/树冠/蚁巢），
  强度 26%，不再只压地形/水面。不占阴影贴图、不加 uniform；白盒门
  `terrain_cloud_shadows_use_world_space_and_camera_time`。
- **低空湿雾（P3-R47）**：`fog_at` 在距离雾上叠按世界高度衰减的湿雾
  （`exp(-max(y-0.5,0)*0.35)`、远距 `smoothstep(40,220)`、强度 0.18），近景保持对比度、
  远景低洼多一层薄雾；天空像素仍跳过。契约门
  `tonemap_shader_adds_height_weighted_mist`。
- **逐像素地形 splat（P3-R48）**：`TerrainSpec::build_splat_map` 按与顶点相同的
  `splat_weights` 烘 512² RGBA8 四通道权重图，内嵌到 occlusion 槽位（线性、无 mip）；
  `occlusion_strength` 对地形携带世界尺寸，arena 打包到 `material.animation.y`。
  片元用 `world.xz/size+0.5` 采样并归一化，取代逐顶点插值；地形显式跳过通用 AO。
  白盒门 `splat_map_is_per_pixel_and_normalized` + shader 断言。
- **地形单步视差（P3-R58 / P3-R59）**：法线图集 B 通道改存亮度高度；PBR 地形分支按
  splat 权重混合四层高度，P3-R58 单步偏移、P3-R59 升级为固定点迭代 2 次的多步视差；
  再用中心/四邻高度曲率做 crevice AO（负曲率压暗叶片/石缝）。俯视偏移小，
  近景/低角度可见贴图起伏；强度 0.035。P3-R60 把多步视差/AO 限定在 `lod < 1`，远景不再多采 ~24 次高度。
- **逐格巢体网格（P3-R213）**：`__cells__?cell=<米>&ox=&oy=&oz=&w=&h=&d=[&ds=1]&bits=<base64url>`
  在 [cellmesh.rs](../engine/crates/rustlua-render/src/cellmesh.rs) 里按位图逐格生成实心立方体的**外露面**：
  相邻实心格之间的共用面直接不出 ⇒ 面数随表面积而非体积走（3×3×3 满格 54 面；挖掉中心那格变 60 面，
  因为六个邻居各多出一块内壁；挖掉一个角格仍是 54 面——少三块外壁、多三块内壁，但轮廓改了）。
  规格串就是网格的唯一状态：Lua `cells3d.dig/fill` 返回**新的规范化路径**，由调用方交给 `MeshRenderer.mesh`
  赋值，于是 GPU 侧那张按路径键的 `mesh_cache` 天然不需要脏标记或版本号（与 `terrain3d.raise` 返回新 spec 同形）。
  默认 `ds=0` 单面。限制：单轴 ≤64 格、总格数 ≤32 768、`cell` ∈ 0.05..=64 米；下标越界、位图长度不符、
  尾位非零都**报错而不是夹取**（夹取会挖到邻居）。位图用 base64url（`A-Za-z0-9-_`）手写编解码，不引新依赖。
  这条是给「可挖巢体/巢内深度」用的引擎前置：Myrmex 侧 sim 格子 → `cells3d.build` → `mesh.set` 那半步未接。
  契约门：`shared_faces_are_culled`、`dug_cell_reveals_its_six_inner_faces`、`spec_path_round_trips`、
  `malformed_specs_are_rejected`（rustlua-render）；像素门：
  `cells_sentinel_renders_and_digging_a_corner_changes_pixels`、
  `cells_double_sided_bit_reaches_the_material_only_where_back_faces_are_seen`（rustlua-gpu）。
- **降级留痕**：能力不足时 `hdr_active=false`、告警一次并给出 `hdr_unavailable_reason()`；`RenderFrameMetrics` 暴露 `hdr_active/scene_format/tonemap`，本轮起再暴露 `bloom_active/fxaa_active/soft_shadows_active/filtered_shadows_active/ssao_active/ssr_active/contact_shadows_active/fog_active/sky_active/god_rays_active/dof_active/planar_reflection_active/point_shadows_active`，性能面板与「复制报告」可查。`ssao_active/ssr_active` 以**本帧真的执行**为准（P3-R312 起不再把「开关打开」写成「生效」）。
- **验收**：`cargo test -p engine hdr`；HDR golden 报告 `pre_tonemap_max>1`、`post_tonemap_max≤1`、`ui_delta≤1`（见 `baselines/p3/hdr`）。

顶点格式（[mesh3d.rs](../engine/crates/rustlua-render/src/mesh3d.rs)）：

| 属性 | 类型 | 说明 |
|---|---|---|
| `position` | `vec3<f32>` | 局部坐标 |
| `normal` | `vec3<f32>` | 法线 |
| `texcoord` | `vec2<f32>` | UV |
| `tangent` | `vec4<f32>` | `xyz` 切线、`w` 手性（±1）；`w=0` 表示无可用切线基（UV 退化/镜像） |
| `joints` | `vec4<u32>` | 骨骼索引；非蒙皮顶点 `[0;4]` |
| `weights` | `vec4<f32>` | 骨骼权重；非蒙皮顶点 `[1,0,0,0]` |

`MeshVertex` 共 80 字节；`tangent` 位于 `@location(5)`，骨骼仍在 3/4，旧着色器不读 5。
PBR 变体额外使用顶点缓冲槽 1 传逐实例法线矩阵（4×`vec4<f32>`，`Instance` 步进，stride 64，`@location(6..9)`），不属于 `MeshVertex`。

### 3.2 Shader 源文件与预处理（P3-R04）

- **源文件**：14 份 `.wgsl` 在 [crates/rustlua-gpu/shaders/](../engine/crates/rustlua-gpu/shaders/)，其中 **13 份**由 [rustlua-gpu `src/shader.rs`](../engine/crates/rustlua-gpu/src/shader.rs) 注册进 `ALL_SHADERS`（`batch_motion.wgsl` 由 `batch_motion_gpu.rs` 直接 `include_str!`，不在注册表/热重载范围内）；其余源由 `include_str!` 在**编译期**嵌入二进制；运行时不读文件，部署不需要附带 shader 目录。旧的 `*_SHADER` 常量保留为别名，调用点不变。
- **身份**：`ShaderSource` 提供 `name` / 仓库内 `path` / 64 位 FNV-1a `hash` / `source`；`ALL_SHADERS` 与 `find(name)` 是唯一注册表。新增 shader 必须同时注册——单测钉住数量、名字/路径唯一性与 hash。
- **预处理器**：`host::shader_preprocess` 支持 `//#if` / `//#elif` / `//#else` / `//#endif` / `//#include "x.wgsl"`：
  - feature 必须出现在调用方给的 `known_features` 里，拼错（如 `SKN`）直接报错，不会静默走 `#else`；未激活分支同样校验；
  - 嵌套 16 层、include 链 8 层上限；include 循环报完整链；重复 `#else`/游离 `#endif` 都是错误；
  - 输出逐行记录 `line_map`（原文件 + 行号），wgpu 编译错误可回指；
  - 不读文件系统：include 源由调用方提供，单测不需要临时目录。
- **变体（R04-3/4）**：`host::renderer::pipeline_cache` 是唯一入口。
  - `ShaderVariantKey { family, shading, skin, target, alpha, double_sided }` 是固定轴结构体（`Copy + Hash`）；`mesh3d.wgsl` / `mesh3d_pbr.wgsl` / `shadow.wgsl` 用 `//#if SKIN` 在**编译期**分叉，运行时不再读 `material.surface.z`。
  - 构造 `Renderer` 时预热矩阵：网格静态/蒙皮 × LDR/HDR（HDR 能力不足时省略），阴影静态/蒙皮；每条键只编译一次，存放在 `HashMap<ShaderVariantKey, Arc<RenderPipeline>>`。
  - 绘制循环按 `draw.material.skinned` + 当前颜色目标 + `alpha_mode`/`double_sided` 选键，**只在键变化时** `set_pipeline`（同一材质的连续 draw 不重复设置）。alpha/双面组合在首次出现时按需编译（见 §3.6）。
  - 硬上限：每个 family 32、全局 64；超限返回带键的错误，**不淘汰**旧变体。统计 `hits/misses/compile_ms/variants` 进 `RendererResourceStats` 与性能面板「Shader 变体」三行，复制报告的 `shaders:` 行同源。
  - 启动预编译预算 `VARIANT_COMPILE_BUDGET_MS = 250`；超出只告警并保留已编译变体，避免把卡顿挪到首帧。
  - 设备无存储缓冲（WebGL2）时按 `InstanceMode::Uniform` 编译**真管线**：网格与阴影变体全都在，
    只是材质布局 binding 2 是 uniform 缓冲；只有矢量文字那两个存储绑定不构造。
  - **尚未接线**的轴：`shadow`（R03 后续接入）；`normal_map` 不设变体轴——是否采样由材质 uniform 在片元里分支。R02-4 已把 `alpha`/`double_sided` 接入（§3.6），R03-2 已把 `ibl` 接入（§3.8，仅 PBR 网格；Legacy/阴影恒为 Off）。现在不伪造这些读数。
- **验收**：`cargo test -p engine host::shader`（4 条）、`cargo test -p engine shader_preprocess`（10 条）、`cargo test -p engine shader_variants`（4 条，含真实设备上的变体矩阵编译）、`wp0_variant_golden`（`variant_count/compile_ms/cache_hits` 与预算）、`wp0_3d_golden`/`wp0_2d_golden` 报告零 diff。

### 3.3 PBR 着色（P3-R02-1）

- **开关**：`RenderSettings.pbr`（默认 `false`）。关闭时网格通道仍走 `mesh3d.wgsl`（旧 Blinn-Phong 路径），`wp0_2d_golden`/`wp0_3d_golden`/`wp0_lighting_golden` 读数逐字段不变；打开后网格通道改用 `mesh3d_pbr.wgsl`，阴影仍由 `shadow.wgsl` 生成。
- **BRDF**：Cook-Torrance GGX（Trowbridge-Reitz NDF、Smith height-correlated visibility、Schlick Fresnel）；`F0 = mix(0.04, baseColor, metallic)`、`kD = (1-F)(1-metallic)`；方向光 + 阴影，环境项暂为常数 `0.15`（IBL 在 R03 接入）。CPU 参考实现在 `host::renderer::pbr`（`direct_brdf`），与 GPU 公式逐项对应。
- **几何修正**：法线乘 `transpose(inverse(mat3(model)))`，逆转置在 CPU 侧按实例算（WGSL 无 `inverse` 内建）；相机视线用 `normalize(camera.position - world_position)`，不再是固定 `(0,0,1)`。蒙皮法线先过 joint palette 再过法线矩阵。
- **法线矩阵传递**：顶点缓冲槽 1（`@location(6..9)`，4×`vec4<f32>`、`Instance` 步进、stride 64），与模型矩阵共用帧级环形缓冲的不同偏移。不用存储绑定，是因为在软件适配器上新增一个 bind group 布局条目会把启动编译从 233ms 推到 255–276ms，越过 250ms 预算。
- **相机 uniform**：`view_projection` + `position`（80 字节）；旧 `mesh3d.wgsl` 只读前 64 字节，缓冲区扩大不影响旧像素。
- **变体**：`ShaderVariantKey` 增加 `shading: Legacy | Pbr` 轴；PBR 变体在首次 `pbr=true` 时编译（静态/蒙皮 × LDR/HDR），不占默认启动预算，编译耗时单独告警。设备无存储缓冲（WebGL2）时 PBR 走同一套 uniform 变体，着色结果一致。
- **验收**：`cargo test -p engine pbr`（8 条：非均匀缩放/刚体旋转/奇异矩阵/5×5 金属度-粗糙度网格/退化输入/旋转不变性）；`wp0_pbr_golden` 读数 `switch=34`、PBR 刚体旋转差 `0`（旧路径 `57`）、PBR 相机环绕差 `8`（旧路径 `0`）；engine lib 254 条测试通过。

### 3.4 材质资产与 ORM/自发光（P3-R02-2）

- **单一资产类型**：glTF 材质与 `.material` 都落到 `rustlua_assets::mat_asset::MaterialAsset`
  （base color / metallic-roughness / emissive / 五类贴图 / normal_scale / occlusion / alpha /
  double_sided / ibl_intensity，以及 P3-R162–165 的 clearcoat / sss_strength / iridescence /
  sheen_color+sheen_roughness 四组，见 §3.16）。GPU 侧只有 `GpuMaterial::from_material` 一条解释路径。
  `ibl_intensity` 自 P3-R312 起真正消费：打包进 `Material.sss.z`，PBR 的 SH9 漫反射与预过滤镜面
  各乘一次（常量环境回退分支不乘）；默认 1.0，旧资产逐字节不变。
- **`.material` 格式**：`version=1` + 严格 `key=value`（未知字段、重复 `version`、非有限数、
  越界值、非法路径都报「文件:行号:原因」）。解析器与编码器同在 `rustlua-assets/src/mat_asset.rs`，
  往返测试覆盖全字段；贴图路径必须是工程相对的 png/jpg/jpeg。
  **为什么住在运行时层而不是渲染层**：导入层的 `MaterialImporter` 必须用同一台解析器校验
  （否则资源浏览器说「导入成功」而物体在场景里悄悄坏掉），而导入层不许依赖 `rustlua-render`；
  `mat_asset` 只需要 glTF 类型与 `infra::paths`，搬家没有新增依赖边。`rustlua-render::mesh3d`
  以 `pub use` 原样转发，渲染侧调用点不变。
- **覆盖语义**：`MeshRenderer` 组件串可写 `mesh=...;material=assets/materials/x.material`。
  覆盖**整体替换**内嵌材质（未写字段取 glTF 默认值）。解析/读取失败只告警一次并回退内嵌材质，
  不会让物体消失；单张贴图失败只回退该张贴图（告警含材质路径与贴图路径）。
- **glTF 导入**：`gltf_asset.rs` 读取 `base_color_texture`、`metallic_roughness_texture`（G=粗糙度、
  B=金属度）、`emissive_texture` / `emissive_factor` / `KHR_materials_emissive_strength`、
  `normal_texture`、`occlusion_texture`、`alpha_mode/cutoff`、`double_sided`。R02-2 先把 ORM 与
  emissive 接到着色器；normal/occlusion 的取样与切线生成见 §3.5（R02-3）。
  P3-R162/R164/R165 起另读 `KHR_materials_clearcoat`、`KHR_materials_iridescence`、
  `KHR_materials_sheen` 的因子，P3-R163 读厂商扩展 `RUSTLUA_materials_sss`
  （`gltf` crate 开了 `extensions` feature，四者都经 `Material::extensions()` 的原始 JSON
  取值，缺失即回落到默认；sheen 颜色按分量夹到 0..=1），见 §3.16。
- **GPU 上传**：base color / emissive 用 `Rgba8UnormSrgb`，ORM 用 `Rgba8Unorm`（数据贴图不能过
  gamma）。贴图按「内容 hash + 尺寸 + 色彩空间」去重；缺省绑定为 1×1 白（因子直通）。
- **着色**：PBR 片元 `metallic = factor × MR.b`、`roughness = factor × MR.g`（下限 0.045），
  `emissive = emissive_factor × strength × emissive_texture`，最后加在直接光/环境项之后。
  旧 `mesh3d.wgsl` 不声明绑定 5/6，`pbr=off` 的像素门逐字节不变。
- **资产图**：`ResourceKind::Material`（扩展名 `material`，族名「材质」）**并注册了
  `MaterialImporter`**（`core_importers()` 八项之一）——只有 kind 没有导入器时，扫描会把项目里
  每一份 `.material` 报成「不支持的资源类型」（这一步就漏过，见 P3 计划 §10 的补漏行）。
  `.material` 的 `assets/` 贴图行自动成为依赖边，`#` 注释行不参与扫描。
  唯一的**故意坏掉的**夹具 `assets/materials/_p3-r02-invalid.material` 用 `_` 前缀走
  「开发期文件」约定（`assetc::is_dev_artifact`）：不进扫描/导入/发行包，因此负向门不会把
  示例项目的导入结果打成失败，而 `wp0_pbr_material_golden` 照样读得到它。
- **验收**：`cargo test -p rustlua-assets mat_asset`（4 条：往返、缺省值、25 条非法输入
  （其中 11 条是 §3.16 的新键）、glTF 映射）；
  `cargo test -p rustlua-assets-import material_importer`（合法通过 / 非法逐条报错含行号 / BOM 拦下）；
  `cargo test -p assetc`（示例项目整体导入 `errors=0`）；
  `wp0_pbr_material_golden` 读数 `override=60`、`orm_vs_flat=13`、`emissive=191`、
  `invalid_fallback=0`、`missing_fallback=0`、`legacy_emissive=0`；`wp0_pbr_golden` /
  2D/3D/lighting golden 读数不变；变体启动预算 `compile_ms=240.8 < 250`。

### 3.5 法线/遮蔽贴图与切线（P3-R02-3）

- **绑定**：PBR 材质 bind group 在 6（emissive）之后增加 7 = normal map、8 = occlusion map，均为
  `Rgba8Unorm`（线性数据，不能过 sRGB 解码）；缺省绑定是 1×1 白。旧 `mesh3d.wgsl` 不声明 7/8，
  `pbr=off` 的像素门仍逐字节不变。
- **TBN 法线映射**：片元只在 `params.z > 0.5`（材质有 normal map）且 `tangent.w != 0` 时启用；
  `B = cross(N, T) * w`，采样值 `*2-1` 后按 `normal_scale` 缩放 x/y，再与几何法线合成并归一化。
  条件不满足时直接使用几何法线——退化数据永远退回平光照，不会产生 NaN。
- **遮蔽**：occlusion 只乘**环境项**（`ambient = base * 0.15 * radiance * mix(1, ao, strength)`），
  不改直接光与高光，与 glTF 的 ORM 语义一致。
- **切线生成**：glTF 没有 `TANGENT` 时按三角形 UV 行列式累积生成；`|det| ≤ 1e-12`、非有限值，
  或同一网格同时出现正/负手性（镜像 UV）判为 `TangentBasis::Degenerate`，写全零切线（`w=0`）
  并由渲染器 `tracing::warn!` 告警一次。文件自带 `TANGENT` 时归一化 xyz、`w` 归一到 ±1，
  零长度同样退化。
- **glTF 导入**：`GltfPrimitive.tangents` 与 POSITION 数量不一致或含非有限值直接报错；
  夹具 `p3-r02-material.gltf` 断言 TANGENT `[1,0,0,-1]`、ORM/emissive/alpha mask 与法线缩放。
- **网格缓存**：`AssetStore` 句柄只在单个 `RuntimeScene` 内唯一，渲染器命中 `mesh_slots` 时
  同时核对路径；编辑器重建运行时（句柄从 (0,1) 重新发号）不会把旧网格当成新网格。
- **验收**：`cargo test -p rustlua-render mesh3d`（17 条，含正交化/手性/退化/镜像/glTF 夹具）、
  `cargo test -p rustlua-assets gltf`（5 条，含 PBR 夹具）、`wp0_pbr_normal_golden` 读数
  `normal=32@2 scale_zero=0@0 degenerate=0@0 occlusion=36@2 legacy_normal=0 baseline=0`；
  2D/3D/lighting 报告与 R02-2 逐字节相同；变体启动预算 `compile_ms=218.7 < 250`。

### 3.6 Alpha、双面与透明排序（P3-R02-4）

- **材质字段**：`alpha_mode = opaque | mask | blend`、`alpha_cutoff ∈ [0,1]`（默认 0.5）、
  `double_sided`。glTF 的 `alphaMode/alphaCutoff/doubleSided` 与 `.material` 同名落地；
  有效 alpha 是 `base_color.a × albedo.a`。
- **mask**：有效 alpha `< cutoff` 时片元 `discard`；opaque 强制 alpha=1；blend 保留 alpha 交给
  固定管线混合。alpha 模式编码在材质 uniform `flags.z`（0/1/2），阈值在 `flags.w`。
- **blend**：网格管线用 `ALPHA_BLENDING`（`src×α + dst×(1−α)`）并**关闭深度写入**，深度测试仍开。
  半透明 draw 不参与实例合批，单独排队后按实例平移的相机平方距离**从远到近稳定排序**再绘制；
  等距时保留场景声明顺序，因此同一场景互换声明顺序像素逐字节一致（golden gate）。
- **双面**：`double_sided=true` 使用独立剔除状态（`cull_mode=None`）的网格/阴影管线；片元用
  `@builtin(front_facing)` 翻转几何法线，背面光照方向正确。正面渲染与单面逐字节一致。
- **阴影**：shadow pass 增加只做 alpha 剔除的片元阶段——mask 低于阈值 `discard`（不写深度），
  opaque 分支不采样贴图；blend 材质**不进入**阴影通道。双面材质的阴影使用同样禁剔除的管线。
- **变体**：`ShaderVariantKey` 增加 `alpha` 与 `double_sided` 两轴；启动期只预热 opaque 单面，
  mask/blend/双面组合在首次出现时按需编译（网格/阴影各一条），仍受 family 32 / 全局 64 上限
  与预算统计约束；Legacy 着色把两轴归零，`pbr=off` 不因材质多编译或改变像素。
- **验收**：`cargo test -p engine --lib`（256 条，含 alpha/双面变体键单测）；
  `wp0_pbr_alpha_golden` 读数 `mask_left=79 mask_right_bg=0 mask_low_right=78 mask_low_opaque=0
  blend_bg=71 blend_solid=40 sort=0 front_parity=0 back_culled=0 back_visible=111
  shadow_opaque=65 shadow_mask_clear=0 shadow_mask_visible=65 shadow_blend=0 legacy_alpha=0`；
  2D/3D golden 报告与 R02-3 逐字节相同；变体 golden `compile_ms=243.4 < 250`、`variant_count=6`。

### 3.7 环境资产与 `.rlenv`（P3-R03-1）

- **分层**：`.hdr`（Radiance RGBE）解码、equirect→cubemap、SH9 投影与 GGX 预过滤只在
  `rustlua-assets-import::environment`（构建工具/编辑器）编译；运行时与 wasm 只读
  [env_asset.rs](../engine/crates/rustlua-assets/src/env_asset.rs) 的 `.rlenv`，不引入 `image`。
- **源校验**：HDR 最大 8192×4096 且 ≤16MP（解码前经 `image::Limits` 预检），像素必须有限、非负；
  坏 magic/截断/超限都返回带原因的错误。
- **`.rlenv` 布局**（little-endian，版本 1）：magic `RLEN`、format=1（RGBA16F）、`source_hash`
  （原始 `.hdr` 字节的 FNV-1a）、`face_size`、`mip_count`、27 个 SH9 f32、mip-major 的 6 面
  RGBA16F 像素、尾部 FNV-1a 校验和。面顺序固定 `+X,-X,+Y,-Y,+Z,-Z`；未知版本/格式、坏校验和、
  长度不符、非有限或负 texel 一律拒绝。
- **烘焙**：equirect 双线性 → cubemap mip0；SH9 按 cubemap texel 均匀立体角累加后乘
  `A_l/π`（`A=[1,2/3,1/4]`），因此 `sh_irradiance` 直接给出可乘 albedo 的 `E/π`；mip>0 用
  确定性 Hammersley 序列做 GGX importance sampling，`roughness = mip/(mip_count-1)`，每 texel
  固定 64 样本。默认 128px/5mip，单 env 约 1 MiB，预算 ≤10s/≤8MB。
- **工具**：`cargo run -p rustlua-assets-import --example bake_environment -- --fixture` 生成
  `examples/game_api/assets/env/studio.hdr`（64×32，带 HDR 太阳）并烘焙 `studio.rlenv`；
  也可传 `<in.hdr> <out.rlenv> [face_size] [mip_count]`。同一份烘焙逻辑（`bake_hdr_file`）
  已接进批量导入，工程里的 `.hdr` 在导入时就会补齐同名产物（P3-R03-4，见 §3.10）。
- **验收**：`cargo test -p rustlua-assets-import hdr`（11 条：往返/坏文件/超大/NaN/负值/版本/
  校验和/确定性/常量白 SH/面朝向/夹具同步）；`studio` 烘焙 `1,047,696` 字节、debug
  `bake_ms=434.2`；同一输入两次烘焙逐字节相同。SH/镜面采样进 shader 与 `Environment` 组件在
  R03-2..4 接线。

### 3.8 SH9 漫反射 IBL 与 `ibl` 变体轴（P3-R03-2）

- **运行时形态**：`EnvironmentLighting { sh: [f32; 27], settings }`；`settings` 为 `intensity`
  与 `rotation`（弧度，绕 Y 轴）。`uniform(mode)` 打成 40 个 f32（160 字节）：9×`vec4`
  （rgb=SH 系数，a=0）+ `params = [intensity, rotation, mode.code(), 0]`。多出的 a 通道让
  WGSL 用 `array<vec4<f32>, 9>` 直接寻址，不存在跨槽读取。
- **渲染器接口**：`set_environment/clear_environment/environment`；`ibl_mode()` 先看
  `RenderSettings.pbr`，再看是否有环境，最后经 `resolve_ibl(settings, has_environment,
  specular_available)` 得到 `Off/Diffuse/Specular/Full`。R03-2 的 `specular_available=false`，
  因此 `On/Auto` + 环境只落到 `Diffuse`；R03-3 接入镜面后改为真实能力。未设置环境时
  uniform 写全零 SH + `mode=Off`，不残留上一帧。
- **着色器**：PBR 管线 layout 增加 group 2（binding 0，160 字节 uniform）。`//#if IBL_DIFFUSE`
  分支新增 `rotate_y` 与 `sh_irradiance`（基函数/常数与
  `rustlua_assets::env_asset::sh_irradiance` 逐项一致），环境项改为
  `base_rgb * sh_irradiance(rotate_y(n, -rotation)) * intensity * (1-metallic) * occlusion`；
  `//#else` 分支保持 R02 的常数环境 `0.15`，逐字节不变。
- **管线分界**：Legacy 网格仍用 2 组 layout（camera/material），只有 PBR 网格绑定 group 2；
  阴影不看着色模型也不绑环境。`ShaderVariantKey.ibl` 只在 `Shading::Pbr && Mesh3d` 时生效，
  Legacy/阴影恒归一到 `Off`，不会为它们重复编译 IBL 变体。基础 6 变体仍在构造期预热；
  IBL 变体在首次绘制时按需编译，标签后缀 `-ibl-sh/-ibl-spec/-ibl-full`。
- **验收**：`RUSTLUA_REQUIRE_GPU=1 cargo test -p engine --lib` 260 条通过，含
  `ibl_is_a_pbr_mesh_variant_axis`（Off 默认、PBR 键分叉、Legacy/阴影归一到 Off、标签）、
  `pbr_diffuse_ibl_replaces_constant_ambient`（Off 分支保留 `AMBIENT_FACTOR * radiance`，
  Diffuse 分支含 SH 常数/`rotate_y`/`(1.0 - metallic)`）、
  `ibl_diffuse_variant_compiles_with_environment_binding`（真实设备上编译带环境绑定的变体）、
  `constant_environment_sh_evaluates_to_unit_irradiance`（常量白环境任意方向 = 1，uniform
  布局与 params 模式码）；`cargo test -p rustlua-render --lib` 144 条通过。回归：
  `wp0_3d_golden`/`wp0_pbr_golden` 报告与 R02-4 逐字节相同（无环境时零变化）；
  `wp0_variant_golden` `variant_count=6`、`cache_hits=0`、`compile_ms=226.6 < 250`。
- **250 ms 预算的机器相关性（2026-10-24 复测，未标机型的旧读数要按这条打折看）**：本机 WARP
  （`Dx12 / Microsoft Basic Render Driver`）上 4 次跑稳定读 `compile_ms=501~521`、
  `variant_count=6` 与 `cache_hits=0` 都不变，只有编译耗时越过预算 ⇒ `within_budget=false`。
  上面那条 226.6 没有记机型，不能拿来当同机对照；这条门要判"预编译有没有变慢"，必须先确认
  adapter 是同一档（`wp0_variant_golden` 不在 `verify.ps1` 的任何门里，靠手工跑，所以不会自己显形）。

### 3.9 镜面 IBL：预过滤 cubemap + EnvBRDFApprox + mip 选择（P3-R03-3）

- **GPU 上传**（`host/renderer/environment.rs`）：`.rlenv` 的 6 面 / 逐 mip 像素直接写成一张
  `Rgba16Float` cube 纹理（`TEXTURE_BINDING | COPY_DST`），不重新过滤、不重排 mip。上传前校验
  面尺寸为非零 2 的幂、不超过 `max_texture_dimension_2d`、mip 数不超过 `log2(face_size)+1`、
  每级尺寸/mip 面 texel 数匹配且全为有限值——失败返回带原因的错误，**不改动**当前环境。
  `set_environment_asset(asset, settings)` 成功后才替换视图、SH 与参数；`clear_environment`
  同时卸载 cubemap 并恢复 1×1 黑 cube。
- **group 2 布局**：binding 0 = 160 B 环境 uniform，1 = `texture_cube<f32>`，2 = sampler。
  1×1 黑色 fallback cube 让 PBR 管线布局只有一种，IBL 开关不触发重编译。设备支持浮点线性
  过滤时纹理/采样器按 `filterable + Linear` 声明；否则按 `NonFiltering + Nearest`（Tier B），
  避免布局校验失败。
- **着色器**：`//#if IBL_SPECULAR` 分支用 Karis `EnvBRDFApprox`（常数与 CPU 参考
  `host::renderer::pbr::env_brdf_approx` 逐项一致，负权重夹到 0）计算 F0/roughness/N·V 的权重；
  反射方向 `reflect(-v, n)` 先按环境旋转转 `-θ`，再以
  `lod = roughness * params.w`（`params.w = mip_count - 1`）采样预过滤 cubemap。
  间接项 = 强度 × 遮蔽 × 预过滤辐射 × BRDF 权重。`Specular`-only 档不保留常数环境漫反射，
  `Full` = SH 漫反射 + 镜面，`Off` 仍逐字节保持 R02 公式。
- **档位**：`ibl_mode()` 的镜面能力 = 已上传 cubemap 且设备可绑定 `Rgba16Float`
  （`capabilities.hdr_color`）；`On/Auto` + 环境 → `Full`，仅 SH → `Diffuse`。
- **验收**：`RUSTLUA_REQUIRE_GPU=1 cargo test -p engine --lib` 265 条通过，其中
  `specular_ibl_roughness_selects_the_prefiltered_mip` 在真实设备上渲染金属地面
  （metallic=1、方向光强度 0、SH 全零、三级 mip 红/绿/蓝），中心像素随 roughness
  0.05/0.5/1 依次为红/绿/蓝，直接证明上传、绑定、BRDF 与 mip 映射四段接线；
  `pbr_specular_ibl_samples_prefiltered_cube` 离线钉住预处理分支；
  `env_brdf_approx_is_energy_bounded_and_monotonic_in_f0` 与
  `specular_lod_maps_roughness_across_prefiltered_mips` 钉住 CPU 参考。
  `wp0_3d_golden`/`wp0_pbr_golden` 与 R02-4 逐字节相同；`wp0_variant_golden`
  `variant_count=6`、`compile_ms=216.1 < 250`。新素材：
  `examples/game_api/assets/materials/p3-r03-metal-{smooth,mid,rough}.material`。

### 3.10 `Environment` 组件到 GPU：场景装配、tier 与回退（P3-R03-4）

- **装载点只有一个**：`RuntimeScene::init` 调 `runtime_scene::environment::load(project_root, &scene)`，
  把结果存成 `RuntimeScene.environment`。编辑器 Play 预览、编辑器 3D 视口与独立 `game.exe`
  都从这一份读数走（`environment_report()` / `environment_lighting()` / `environment_asset()`），
  所以"场景里声明的环境"不可能在不同宿主里解析成不同结果。
- **失败是可见状态，不是静默忽略**：组件无效 / 没有工程根目录 / 文件缺失 / `.rlenv` 解码失败，
  都会留下带原因的 `RuntimeSceneEnvironment.error`（`status_line()` 写成一行中文读数），
  光照与资产为 `None`。读文件先 `std::fs`、失败再退到 `rustlua_infra::vfs`（发布包/Web 同一口径）。
- **应用**（`apply_scene_environment` = `environment::apply_to_renderer`）：
  - 场景**没有**声明 `Environment` → 只 `clear_environment()`，**不动**渲染设置，旧场景像素逐字节不变；
  - 声明了 → 打开 `hdr=On; pbr=true; ibl=On`（保留宿主原来的 `variants` 策略），优先上传 cubemap；
    上传失败或没有资产时退 `set_environment(lighting)`（SH-only），原因写进
    `EnvironmentApplyReport.fallback_reason`；
  - Tier C（`capabilities.hdr_color == false`）即使 cubemap 上传成功也不可能有镜面，
    报告里追加"Tier C：Rgba16Float cubemap 不可用，镜面 IBL 关闭（保留 SH9 漫反射）"。
- **tier 是纯函数**：`ibl_tier(hdr_color, float_linear_filter)` → `A`（浮点立方体 + 浮点线性过滤）/
  `B`（浮点立方体、`NonFiltering` 采样）/ `C`（无浮点颜色，SH-only）；`supports_specular()` 只对 `C` 为假。
  `resolve_ibl(settings, has_environment, specular_available)` 决定 `Off/Diffuse/Specular/Full`
  （见 §3.8、§3.9）。`On` 与 `Auto` 的差别只在"没有环境"时体现：两者都不凭空造环境，
  `On` 遇到设备不支持镜面时**显式回退 `Diffuse` 并报原因**，不静默回到 `Off`。
- **资源侧**：`.hdr`/`.rlenv` 都是 `ResourceKind::Environment`（中文名"环境"），由
  `EnvironmentImporter`（`version=environment-1`）校验：`.rlenv` 走 `EnvironmentAsset::decode`，
  `.hdr` 走 Radiance 解码。批量导入在源项就绪后调用
  `rustlua_assets_import::environment::bake_hdr_file`，把 `.hdr` 就地烘成**同名** `.rlenv`
  （先写 `.tmp` 再 `rename`，内容已是最新时不重写）——所以设计者只丢一个 `.hdr` 进
  `assets/env`，运行时读的那份就存在了；烘焙失败会让整项导入判失败并把原因写进资源库
  （`ResourceState::ImportFailed`），而不是留下一个运行时必坏的空壳。编辑器把该-kind 的
  拖放目标目录定为 `assets/env`。离线重烘工具仍在：
  `cargo run -p rustlua-assets-import --example bake_environment -- --fixture`。
- **编辑器可见**：Inspector 用通用 schema 编辑器画 `map/intensity/rotation`，`map` 带
  `ProjectPath{extensions=["rlenv","hdr"]}` 规则，因此走既有的资产选择器（候选来自资源库、
  当前值即使缺失也保留在列表里）；Play 预览在创建渲染器时应用一次环境，并把 `EnvironmentApplyReport`
  缓存下来；性能面板新增两行——`IBL`（`mode（Tier X）`）与`环境`（`<map>`，失败时显示原因并标警示），
  文本报告同一口径输出 `ibl: mode=… tier=… map=… status=…`。3D Scene 视图左上角状态行的尾部
  直接挂当前档位（`IBL full（Tier A）`；场景没声明环境时写 `环境未声明 · Tier A`，避免把
  "没环境"读成"设备不行"），回退原因同时进视图诊断与控制台。
- **验收**：`RUSTLUA_REQUIRE_GPU=1 cargo run -p engine --example wp0_ibl_golden`
  （报告 `wp0-ibl-golden-v1`，`artifacts/p3/ibl`）在真实 WARP 设备上给出
  `tier=A`、`mode=full`、`map_size=128×5mip`、`env_bytes=1047696`、`bake_ms≈425.8`、
  `fallback_reason=none`、`draw_calls=8`、`triangles=6914`，并钉住五组观测：
  ① 未声明环境与"声明环境但 `ibl=off`"逐字节相同（LDR 默认设置保持 R02）；
  ② `Full` 相对 `Off` 最大通道差 255（环境真的进了着色）；
  ③ 三颗金属球（`metallic=1`，roughness 0.05/0.5/1）的反射随粗糙度变宽：
  6×6 盒式平均后的 coarse TV `1702 > 1080 > 894`、高光峰值 `210 > 193 > 183`、
  原始 TV `10554 > 6727 ≈ 6698`（mid/rough 接近打平，且 roughness=1 走 16px mip 时
  双线性会引入块状噪声，所以判据用低通后的轮廓而不是高频能量）；
  ④ 只上传 SH9、不上传 cubemap 时 `ibl_mode=Diffuse`、`environment_map_info()=None`，
  画面与 `Full` 最大差 255（Tier C 分支真的有 golden）；
  ⑤ 关掉 IBL 后再次逐字节回到基线。
  导入侧同时重新烘焙 `studio.hdr` 并断言与提交的 `studio.rlenv` **逐字节一致**。
  新增夹具：`examples/game_api/assets/models/p3-sphere.glb`（自造 UV 球，48×24、
  1225 顶点 / 2304 三角，`gen_p3_sphere_glb` 可重生）与
  `scenes/api_3d.scene` 里的 `StudioEnvironment` 实体。
  离线门：`host::runtime_scene::environment::tests` 6 条（首个声明生效、`.hdr`→`.rlenv`、
  缺文件/坏文件/无工程根/坏组件都只报原因、`RuntimeScene` 真的带出环境）。

### 3.11 Shader 源覆盖与热重载（P3-R05）

- **一条解析口径**：`host::shader_library::shader_override_dir(显式参数, RUSTLUA_SHADER_DIR, 兜底)`，
  优先级 参数 > 环境变量 > 兜底；空字符串/空白值按"没给"处理（脚本里 `RUSTLUA_SHADER_DIR=` 不该改变行为）。
  两个宿主只差兜底：
  - 编辑器兜底 **项目 `shaders/`** —— 开发工具默认就是开发态，始终监听；
  - 桌面运行时兜底 **`None`** —— 只有 `game --shader-dir <dir>` 或 `RUSTLUA_SHADER_DIR` 显式开启才监听，
    发布形态一次 shader 文件 IO 都不做（单测 `shader_hot_reload_is_off_until_a_directory_is_given` 钉住）。
- **覆盖文件**：`<dir>/<内置文件名>.wgsl`，只认直接子文件（子目录里的永远读不到，也就不该为它付全量校验的钱）。
  缺文件 = 回退内置源并在报告里点名；空文件或读不到 = **错误**，不静默回退（否则"我改了但没生效"会表现为回到内置外观）。
- **两条入口**：`Renderer::set_shader_override_dir(Option<PathBuf>)`（首次应用，返回完整报告）与
  `reload_shaders_if_changed()`（轮询，内容哈希没变返回 `Ok(None)`，一次编译都不做）。
  重载范围是 **8 个内置 shader root**：3D 的 `mesh3d` / `mesh3d_pbr` / `shadow` 变体，加 5 个 2D 固定槽位。注册表里的 ESM/SSAO/SSR/blur 等 shader 目前不参与热重载；`batch_motion.wgsl` 也不在热重载范围内。
  任一预处理/校验/编译失败 ⇒ 整批不 swap，旧管线继续画。
- **诊断文本自带位置**：`ShaderReloadError`/`ShaderValidateError` 的 `Display` 就是给用户看的一行，
  naga 错误带 `文件:行:列`（例：`WGSL 解析失败：… mesh3d.wgsl:41:12`），接口变更带旧→新的绑定槽位 diff。
  行号来自预处理器的 `line_map`（§3.2），所以指向**原始文件**而不是展开后的缓冲。
- **编辑器接线**（[shader_watch.rs](../engine/crates/editor/src/shader_watch.rs)）：
  - `WatchScope::default()` 的根多了 `shaders`（沿用既有 500ms 轮询观察器，项目相对路径）；
  - 命中 `shaders/*.wgsl` → 把 150ms 去抖窗口推到 `now + 150ms`（一次保存的多个中间态并成一次重载）；
    去抖到期时主动 `request_repaint_after`，否则空闲编辑器要等下一次鼠标动才变画面；
  - `--shader-dir` 指到项目**外**时观察器给不了事件，改由每帧自轮询（此时不约帧，避免空闲编辑器永远 150ms 重绘一次）；
  - 成功：状态栏 `shader 重载 R/V 个变体 · Xms` + Console 摘要（列出被覆盖的源、回退告警）+
    **作废 Scene View 的 2D/3D 视图缓存**（管线换了，离屏纹理里那张画面已经过期）+ 约一帧；
    Profiler 记 `shader_watch_hits` / `shader_reloads` / `shader_reload_failures` 三个计数器与
    `shader_reload_validate_ms` / `shader_reload_compile_ms` 两个 gauge（性能面板「计数器/Gauge」两节）；
  - 失败：Console 一行 + Scene View 浮层，同一条原因只播一次（观察器每轮都会重新命中同一份坏文件），
    状态栏 `shader 重载失败`；**不**作废视图缓存（管线一个都没换）；
  - 恢复：下一次检查「没有变化」就是恢复信号——作者删掉坏覆盖文件后，生效源回到内置、而管线里编译着的
    本来就是内置源，于是一次重编都不做；这时清掉自己写的那句失败诊断（按前缀认领，不动拖拽/框选的诊断）、
    Console 留一行「已回到可用状态」、状态栏 `shader 源正常`、约一帧让浮层真的消失。
- **运行时接线**：`GameApp::redraw` 开头一次到期检查（默认形态是一次 `None` 判断即返回），
  成功写 `tracing::info!` 摘要，失败按文本去重写 `tracing::error!`；初始应用失败**不**阻止启动，
  也**不**关轮询——作者修好文件后下一次就恢复。
- **Play 预览**：`PreviewSession::create` 多一个 `shader_dir` 参数，会话创建时应用与 Scene View **同一个**目录
  （两条路径不许读不同的源），但不每帧轮询——改完文件要重 Play 才进预览（刻意的取舍：预览线程不该带文件 IO 节奏）。
- **Web/release 无入口**：`shader_library`、`shader_reload`、`renderer::shader_hot_reload` 三个模块
  与渲染器的覆盖字段都是 `#[cfg(not(target_arch = "wasm32"))]`；wasm 目标只有内置源，
  `cargo check -p game_web -p gpu-web-probe --target wasm32-unknown-unknown` 是这条门的形状证明。
- **不在范围内**：`renderer/compute.rs` 的计算管线由设备创建时编译，覆盖目录不影响它（§3.12）。
- **验收**：`cargo test -p engine --lib shader`（50 条）、`cargo test -p editor`（bin 422 条 / lib 190 条，
  含 8 条 `shader_watch`）、`cargo test -p game`（24 条）、`cargo run -p engine --example wp0_shader_hot_reload`
  （`variants=11 rebuilt=4 unchanged=7`、`validate 16.2ms + compile 13.1ms`、`[146,159,177] → [255,0,0]`）。
  其中 `shader_watch::tests::a_broken_project_shader_reports_its_source_line_and_recovers` 走**真实离屏渲染器**：
  项目 `shaders/textured.wgsl` 写坏 → Console 那行含 `textured.wgsl:4:`、状态栏 `shader 重载失败`、
  Scene View 浮层非空；删掉覆盖文件 → 下一次检查是「没有变化」，失败状态与浮层一起消失。
  这条没有 GPU 时直接 `return`，所以在 `RUSTLUA_REQUIRE_GPU=1` 下改成硬失败——没跑不许记成通过。

### 3.12 Compute 接缝与 GPU 粒子（P3-R06 / P3-R07-1）

本仓只有**一条** compute 通道，消费者是 GPU 粒子。两条线各自的地盘要分清楚：接缝管"能不能算"，
粒子层管"算的是不是同一件事"。

- **能力判据只有一处**：`Renderer::capabilities().compute` = `DownlevelFlags::COMPUTE_SHADERS`
  **与** compute 限制值（workgroup 三维 > 0）两条都满足。`Renderer::set_compute_enabled(false)` 是
  策略位（回滚档），不改硬件能力读数；关掉后 `dispatch_compute`、`read_storage_buffer`、
  `step_gpu_particles`、`configure_gpu_particles` 一律返回 `ComputeError::Unsupported`，
  **不 panic、不把失败当成"这一帧没有粒子"**。
- **接缝 API**（`host::renderer::compute`）：`ComputeRequest{label,shader,entry_point,bindings,workgroups,bind_group_key}`
  → `ComputeDispatch{workgroups,pipeline_compiled,bind_group_created}`；管线缓存按 shader 内容 hash
  + 入口 + 绑定签名命中，绑定组缓存的**身份由调用方给**（wgpu 的 `Buffer` 没有可哈希稳定 id，
  缓冲重建后必须换 key，否则"画面不动但也没报错"）。`ComputeStats` 记 dispatch/编译/命中。
- **消费者**：`configure_gpu_particles` 用 CPU 的**同一套** `ParticleEmitter` 语义生成初始 burst
  （随机数不进 shader，两档对拍比的才是积分而不是 RNG），compute 每步只把**状态**写进 48 B/槽的
  存储缓冲，渲染侧零回读。v1 只支持 burst（`rate > 0` 显式拒绝）；`read_gpu_particles` 仅给验收/调试。
  绘制侧从 **R07-3** 起是独立的 instanced 管线（见 §3.14）；R07-2 之前它每步额外展开
  `6 × WorldSpriteVertex` 写进 `STORAGE | VERTEX` 缓冲、复用世界 Sprite 管线画进 `RenderPass::Particle`。
- **场景侧的 `mode`/`seed`（R07-1）**：`ParticleEmitter` 增 `mode=cpu|gpu`（默认 cpu）与可选 `seed`；
  落点判定是纯函数 `placement(compute_available)`，条件与 `configure_gpu_particles` 的拒绝条件逐条一致
  （要 gpu、有 compute、burst 语义）。不满足就**用同一份参数回 CPU**，原因 `no_compute` /
  `continuous_rate` / `not_wired` 进运行时落点报告 `ParticlePlacementReport`，每种原因只喊一层日志。
  **R07-1 只有判定与回退，没有派发**：`mode=gpu` 的场景粒子今天仍全部在 CPU 池里，画面与旧粒子
  golden 逐字节相同。语义边界写死：GPU 粒子是**视觉层**，Lua 与玩法读不到它的位置；需要读位置的
  玩法用 `cpu`。场景字段与 Lua `opts` 的取值必须逐字命中（`mode=GPU` 报错，不静默退回默认）。
- **为什么能力由宿主下推**：`RuntimeScene::step_scene_emitters` 跑在调度系统里，拿不到渲染器
  （渲染器属于 `GameApp.renderer` / 编辑器 `scene_renderer`），所以运行时只有
  `set_particle_compute_available(bool)`，由 GameApp 启动、Play 预览会话、Scene View 三处各推一次——
  与 §3.10 的 `apply_scene_environment` 同一条先例，三条路径判出的落点必须是同一个答案。
- **验收**：`renderer/tests/compute.rs` 6 条（5 条真设备门：回读逐项正确 + 两级缓存命中、CPU/GPU 对拍
  `max_position_error < 1e-4`、连续发射显式拒绝、像素可见、无 compute 档 `Unsupported`；另 1 条钉住
  48/36 字节布局常量）；
  接缝独立门 `RUSTLUA_REQUIRE_GPU=1 cargo run -p engine --example wp0_compute_readback`
  （256 槽整数核逐值相等 + 双绑定浮点核容差 1e-6 + 同 key 二次 dispatch 命中缓存 + 关闭后
  dispatch/读回都 `Unsupported`；本机 WARP `Dx12 / Microsoft Basic Render Driver`，
  `workgroup=[256,256,64]`、`invocations=256`、`workgroups_per_dimension=65535`、
  `storage_binding=128MiB`、`float_max_abs_error=0`、`dispatches=2 pipeline_compiles=1 cache_hits=1`）；
  M74-03 侧 `cargo run -p game --example jhyt_m95_gpu_particles` 在真实 GPU 上跑 10k × 120 步，
  CPU/GPU 位置差 `9.155e-5`。WebGL2/微信上 compute=false 的回退是**纯函数单测的形状证明**，
  本轮没有跑 `gpu-web-probe`。

### 3.13 GPU 粒子派发通道（P3-R07-2）

R07-1 只回答了"该不该上 GPU"，本节回答"什么时候交给渲染器"。通道是**一条每帧的抽取**：
`RuntimeScene::dispatch_gpu_particle_bursts(&mut Renderer, delta_seconds) -> ParticleDispatchReport`，
调用点在脚本步进**之后**、图形提交**之前**（compute 必须赶在本帧 render pass 前提交）。
三条跑脚本的宿主各接一处：`game_app::run_simulation_steps`、编辑器 Play 预览
`preview_session::update_due`、Web `engine_core` 的步进尾部。Scene View 的**编辑态**不跑 Lua，
因此没有派发需求（它只推能力位）。

- **不丢粒子是硬约束**，三条回退都用**同一份参数**退回 CPU 池，照旧模拟、照旧被画：
  ① 渲染器预算拒绝 → `dispatch_rejected`；② 脚本侧单帧队列超限
  （`MAX_GPU_BURSTS_PER_FRAME = 32`）→ 溢出批次**就地**进 CPU 池并计数；③ 宿主没接派发通道 →
  队列里的残批在 `run_script_steps` **入口**倒回 CPU 池，报告记 `deferred` + `not_wired`
  （最多晚一帧出现，语义与 CPU 档一致）。
- **能力位每帧从渲染器重取**：`set_particle_compute_available` 是宿主启动时的一次性下推，
  设备重建或后端切换后只有派发这一步能把它拉回来。所以"启动时报了 GPU 可用但设备已丢 compute"
  不会继续谎报——测试 `gpu_bursts_reach_the_renderer_pool_and_stay_out_of_the_cpu_pool` 正是
  用"场景先被告知 `false`、渲染器实际有 compute"来钉住这个优先级。
- **GPU 粒子是视觉层**：渲染器收下的一批不进 CPU 池，`particles.count` 因此只数玩法可见的那些。
  场景（rate 驱动）发射器**永远**不可能走 GPU：`take_steps` 在 `rate <= 0` 时返回 0，而 GPU 路径
  拒绝 `rate > 0`——所以本节的通道是 burst 专用，`ParticlePlacementReport` 里的 `Gpu → not_wired`
  映射留着只是防御。
- **预算与回收**：`MAX_GPU_PARTICLE_SYSTEMS = 16`、`MAX_GPU_PARTICLE_SLOTS = 65_536`
  （instanced 之后每槽只有一份 48 B 状态 ⇒ 65_536 槽约 3.1 MB；R07-3 之前是 264 B/槽，见 §3.14）。
  `count` 超过 `u32` 时先饱和成 `u32::MAX`，于是"capacity ≥ count"的校验把
  **整批**拒掉，而不是截断成一小撮。系统 `elapsed > emitter.life` 即回收——这条是可证明的安全：
  CPU 侧 `max_life` 归一化到 `life × 0.5..=1.0`，所以寿命到点的系统里不可能还有活粒子。回收同时
  作废该系统的绑定组，`compute_bind_group_cache_len()` 是"缓存真的缩小了"的唯一可读证据。
- **每种回退原因只喊一层**：`particle_warned` 是位图，同一原因不因换发射器、换帧或换通道而刷屏；
  `fallback_reason` 只报第一个命中的原因，位图给全部。
- **验收**：`renderer/tests/particle_dispatch.rs` 5 条真设备门（两条 GPU 请求 `gpu=2`、CPU 池
  `0`、`systems=2`、`gpu_particles=6`、`read_gpu_particles().len()=6`；关 compute 后
  `fallback=Some(NoCompute)` 且 60 步后 CPU 池仍是 5；未派发的 4 粒晚一帧倒回并报 `not_wired`；
  预算满时 1 批 6 粒整批回 CPU 且 `systems` 停在 16；空报告默认值逐字段相等），
  `renderer/tests/compute.rs` 新增 4 条池语义门（两批互不干扰：64 下落 + 32 静态，静态批
  `x=100` 偏差 <1e-4、聚合 `capacity=96 spawned=96 steps=30`；两条预算各自拒绝；过期系统
  逐步回收，绑定组缓存 `2 → 1 → 0`，清空后 `read_gpu_particles` 报 `NotConfigured`；
  1k 粒子首帧与 CPU 参考逐项对拍 `max_position_error=0`、`state_bytes=48000`
  （R07-2 当轮还报过 `vertex_bytes=216000`——那是"每步展开 6 顶点"的旧路径读数，R07-3 起门里
  不再有这一项，见 §3.14），120 步后全部 `life > 0`）。
  `verify.ps1 -Quick`、旧粒子 golden 与 2D/3D/HDR 系列的读数见 P3 计划 §10 实施台账
  （`tasks/done/P3-渲染与编辑器能力.md`）。

### 3.14 GPU 粒子 instanced 绘制（P3-R07-3）

R07-2 的粒子是"compute 算、CPU 管线下发"：每步把每个粒子展开成 6 个 `WorldSpriteVertex`
（36 B/顶点 ⇒ **216 B/粒子/帧**的写带宽），1k 粒子实测 `vertex_bytes=216000`。R07-3 把它换成
一条真正的 instanced 通道，`RenderPass::Particle` 的入口不变，变的是谁生成四边形。

- **数据流**：`48 B/槽状态缓冲 → compute（只积分状态，死槽一位不写）→ 同一块缓冲当实例流
  （group2 只读存储）→ instanced 管线：4 顶点 triangle strip、无顶点缓冲、无索引缓冲`。
  几何（尺寸曲线 `size_start→size_end`、旋转、颜色插值、寿命淡出）全在顶点着色器里按
  `life/max_life` 算出来，所以每粒子每帧的写带宽从 216 B 降到**只在活着时写 48 B 状态**。
- **相机与贴图复用世界 Sprite**：`group0`（相机 uniform）与 `group1`（白贴图 + 采样器）直接绑
  `world_sprite_camera_bind_group` 与 `ensure_white()` 的绑定组，深度策略（`DepthPass::WorldSprite`：
  `LessEqual`、不写深度）与 alpha 混合逐字段相同——半透明叠加的观感与切换管线之前一致。
  粒子自己的资源在 `group2`（参数 uniform + 状态存储），所以复用前两组不产生绑定冲突。
- **两份 WGSL、一份声明**：compute 与 draw 是两个 shader 模块（绑定接口不同），但 `struct Particle`
  与常量由 `macro_rules! particle_common!` 同一段文本展开，两边不可能各写一份布局；
  单测 `compute_and_draw_share_one_state_declaration` 用文本前缀相等 + `struct` 计数钉住这件事，
  `gpu_layouts_match_wgsl_sizes` 钉住 Rust 侧 48 B 状态 / 64 B 参数与 WGSL 一致。
  WGSL **留在 `gpu_particles.rs` 内联**，不进 R04 的 `ShaderSource` 注册表，因此不在热重载范围内。
- **管线按目标格式惰性编译**：HDR 帧目标是 `Rgba16Float`、LDR 帧是 `self.config.format`，
  缓存 `Option<(TextureFormat, RenderPipeline)>` 一条，格式变了才重编译。**不做"用 LDR 管线画进
  HDR 附件"**——那会被 wgpu 校验层判成错误绘制；格式对不上或编译失败时记 `dropped_draws` 并喊一层，
  不 panic（粒子是视觉层，丢一帧比崩掉整局可接受）。惰性编译也是为了不碰 R04 的 250 ms 启动预算。
- **死粒子由顶点着色器剔除**：实例数恒等于 `capacity`，所以每帧不需要"还活着几个"的 GPU→CPU 读数；
  `life <= 0` 的实例在顶点着色器里退化成零面积四边形。代价是 `vertices = 4×capacity`、
  `triangles = 2×capacity` 是**常数**，`instances` 与 `vertices` 从此是两个量而不是 6 倍关系。
- **验收**：设备门 `RUSTLUA_REQUIRE_GPU=1 cargo test -p engine --all-features --lib -- gpu_particle`
  8 条，其中 `dead_gpu_particle_instances_draw_nothing_and_stay_frozen` 用 `elapsed == life` 这个精确
  窗口（池还在、粒子全死）钉两件事：死槽状态逐位不变（compute 一位没写）与画面回到纯背景
  （`changed_pixels=0`），同时活帧读数 `draw_calls=1 instances=1024 vertices=4096 triangles=2048`。
  场景级门 `RUSTLUA_REQUIRE_GPU=1 cargo run -p engine --release --example wp0_gpu_particles_golden`
  （10k 粒子、固定 seed、`dt=1/60`；首帧与 CPU burst **逐位**相同、0.5 s 对拍、9 s 状态在界、
  instanced 记账、两帧像素校验和、关掉 compute 的回滚档），报告进 `baselines/p3/`，
  语义契约由 `verify.ps1 -Benchmarks` 的 golden 段判红。读数见计划 §10 的 P3-R07-3 行。

### 3.15 GPU 粒子 3D billboard 与 50k 基准（P3-R07-4）

R07-3 的 instanced quad 一直在世界 XY 平面上展开：2D 正交相机下正确，但换成 3D 透视相机后
粒子是"躺在地上"的——正对 +Z 看还行，侧看投影面积趋近零。本节补上 billboard 分支，并用 50k
规模回答"默认档该不该换 GPU"。

- **billboard 不新增 uniform**：透视分支把 quad 的两个展开轴换成相机的世界右/上基，基向量直接
  取自 `view_projection` 的第 0/1 行——透视投影对该两行只有对角缩放，归一化之后就是视图矩阵
  的相机基，因此不会与相机矩阵不同步。**正交（2D）保持历史行为**（世界 XY 平面内展开），
  否则带旋转的 2D 相机会让既有粒子画面整体翻转。
- **透视/正交判别式看齐次 w 行的线性部分**：
  `|vp[0][3]| + |vp[1][3]| + |vp[2][3]| > 0.5`。不能用 `vp[3][3]`：正交下它是 1，而透视相机
  恰好位于原点时它是 0——与"透视/正交"没有对应关系；透视的 w 行线性部分是相机前向，正交恒为 0。
  判别式写错不会崩，只会静默画成"永远 2D"或"永远 billboard"，所以设备门用**侧视相机**
  （世界 XY 平面上的 quad 侧影面积为零）钉住：只有 billboard 分支才画得出像素。
- **50k 基准**（`wp0_gpu_particles_50k`）：renderer 级、同一发射器参数、固定 seed/dt。CPU 档 =
  模拟 + 发射 + `SpriteBatch::build_world_into` 顶点展开；GPU 档 = compute 积分 + instanced draw
  编码 + `device.poll` 的墙钟。报告版本 `wp0-gpu-particles-50k-v1`，由 `verify.ps1 -Benchmarks`
  按结构契约判红：规模 50k、状态 2 400 000 B + params 64 B、内存 ≤16 MiB、帧间不增长、
  一次 draw / 50k 实例 / 200k 顶点 / 100k 三角形、无非有限值、默认档与门槛读数自洽。
  报告里含中文的 `default_mode_reason`，脚本**显式按 UTF-8** 读（Windows PowerShell 5.1 的
  `Get-Content` 默认 ANSI 会把 UTF-8 字节截断成非法 JSON）。
- **本机读数（WARP，`Dx12 / Microsoft Basic Render Driver`）**：CPU 档 `step=0.385 ms`、
  `emit=6.298 ms`、`frame=6.684 ms`；GPU 档 `dispatch=0.150 ms`、`draw=0.185 ms`、
  `cpu_frame=0.335 ms`、`wall=206.717 ms`；`cpu_side_ratio=0.050`、`total_ratio=30.928`。
  CPU 侧（主线程提交成本）GPU 档便宜约 20×，但 WARP 的光栅化把总帧拉到 200 ms 量级，
  总帧门槛不成立。
- **默认档结论：仍是 `cpu`**（计划 R07-4 的规则："未达 1.5× 收益则默认仍 cpu"）。
  `default_mode=gpu` 只在 `(cpu_side_ratio ≤ 0.5 || total_ratio ≤ 0.8) && total_ratio ≤ 1.0`
  时为真；报告把本机为什么是 cpu 写进 `default_mode_reason`（WARP 总帧不代表真实 GPU）。
  验收门只判"结论与读数自洽"，不强迫任何一台机器选 gpu——真实 GPU 上的复测仍待补。
- **未跑**：真实 GPU 复测、`gpu-web-probe -Stage backend|render`、WebGL2/微信上的 50k 档。
  Web 端 compute=false 时 `mode=gpu` 走 CPU 回退，这条语义有单测覆盖，但本轮没有实测读数。
- **验收**：设备门 `gpu_particle_quads_billboard_to_a_perspective_camera`（侧视相机
  `changed_pixels=1344`，中心像素为粒子颜色；2D 路径由 10k golden 的逐像素校验和钉住）；
  基准 `RUSTLUA_REQUIRE_GPU=1 cargo run -p engine --release --example wp0_gpu_particles_50k`
  （`count=50000`、`state_bytes=2400000`、`content_pixels=578`、`default_mode=cpu`）；
  报告候选进 `baselines/p3/particle-r07-4`。读数见计划 §10 的 P3-R07-4 行。

### 3.16 现代材质模型：清漆 / SSS / 薄膜虹彩 / 绒毛（P3-R162–165）

四个"近景才看得见"的材质瓣，用来把甲壳、复眼、半透腹部、绒毛轮廓这类有机表面从
"一层 GGX 塑料"里救出来。四瓣**只在 PBR 片元里**参与着色，数据面共用一条路：
`.material` 键 → `MaterialAsset` → `GpuMaterial::from_material` → `arena.rs` 的
10×`vec4`（160 B）→ `mesh3d_pbr.wgsl` 的 `Material`。

| 瓣 | `.material` 键 | glTF 来源 | 默认值 |
|---|---|---|---|
| 清漆（R162） | `clearcoat`、`clearcoat_roughness` | `KHR_materials_clearcoat` | 0（关闭） |
| SSS 近似（R163） | `sss_strength`、`sss_thickness` | 厂商扩展 `RUSTLUA_materials_sss { strength, thickness }` | 0（关闭） |
| 薄膜虹彩（R164） | `iridescence`、`iridescence_ior`、`iridescence_thickness_min/max` | `KHR_materials_iridescence` | 0；ior 1.3、厚度 100–400 nm（KHR 默认） |
| 绒毛（R165） | `sheen_color`（0..=1 三分量）、`sheen_roughness` | `KHR_materials_sheen` | 颜色 0（关闭）、粗糙度 0 |

- **清漆**：在基层之上叠**第二个 GGX 瓣**（`clearcoat_lobe`），F0 固定为介电质 `0.04`、
  粗糙度独立于基层（下限同 `MIN_ROUGHNESS`）；基层被 `1 - factor·F_cc` 衰减，能量不凭空多出来。
  直接光与点光各算一次，IBL 侧同口径再叠一层环境清漆并衰减 `spec_ibl`。
- **SSS 近似**：两项，都乘 `sss_strength` 且被 `metallic` 压掉（金属没有次表面）。
  ① **wrap 漫反射**：`max((n·l + w)/(1 + w), 0)` 把明暗终止线推过 90°，`w = sss_thickness`；
  ② **背向透光**（Frostbite 式）：`trans_l = normalize(l + n·0.35)`、`pow(max(dot(v,-trans_l),0), 3)`，
  用 base color 染色后加在直接光之外，逆光时勾出薄甲壳的轮廓。
- **薄膜虹彩**：`iridescent_f0` 按光程差 `OPD = 2·ior·thickness·cos(薄膜内折射角)` 在
  650/510/475 nm 三个波长上取 `0.5 + 0.5·cos(phase)`，用 `iridescence` 因子把基础 F0
  混向薄膜 F0。**只在 PBR 里改 F0**，不做真光谱积分，也不改相位以外的能量分布。
- **绒毛**：`sheen_lobe` 用 Estevez–Kulla 的 ASA/Charlie 分布
  `D = (2 + 1/r)·sin²θ_h^(1/(2r)) / 2π`、`V = 1/(4(n·l + n·v − n·l·n·v))`，直接光与点光
  各算一次；基层按 `1 − max(sheen_color)` 衰减，能量不凭空多出来。与清漆相反：D 在
  `n·h≈1` 处为 0、能量集中在掠射角——这正是 setae 在逆光里的绒边。**有意不进 IBL**：
  环境侧的绒毛需要方向相关的积分，这一批不做，避免在半解析的环境光上伪造一层假高光。
  `sheen_color` 全 0 时 `rgb` 精确为 0、衰减精确为 1，调用点逐字节回到旧路径。
  实现上写成**单出口**：`n·l`/`n·v` 用掩码归零而不是早退（实测同一表达式写成早退版本，
  swiftshader 回退适配器会把整帧渲成纯黑；清晰度上也无损失）。
- **为什么 SSS 走厂商扩展而不是 `KHR_materials_diffuse_transmission`**：那个扩展的语义是
  **折射透射**（能看穿物体、要 thickness 贴图与 IOR），本引擎这套是 wrap + 背向透光的
  **不透光**近似。把玻璃资产解释成半透甲壳是错的语义，所以宁可自己起名也不借标准名。
  `gltf` crate 1.4 没有 clearcoat/iridescence 的类型化 API，三者统一经
  `Material::extensions()` 的原始 JSON 读取（crate feature `extensions`）。
- **零值逐字节退化**：四瓣的因子为 0 时每条改过的表达式都精确回到原式
  （`x·1.0`、`x+0.0`、`mix(a,b,0.0)`、`if factor <= 0 { return 衰减=1 }`、
  `color·0 = 0` 且 attenuated=1），所以不含新键的旧 `.material`/glTF 渲染结果不变。
  这条由**像素门自己的复原断言**盯：`material_lobes` ⑥ 与 `material_preview` 都要求
  "清掉预览后与磁盘材质逐字节相同"。`wp0_pbr_golden` 是手工 example（不在 verify.ps1 里），
  本批**没有**重跑它，不能拿它当证据。**不新增变体轴**：四瓣都按 uniform 值求值，
  编译预算与变体矩阵不变。
- **验收**：`cargo test -p rustlua-assets`（104 条，含 10 个新键的往返、11 条越界拒绝
  （非法输入用例总数因此从 14 涨到 25）、glTF 四扩展映射）；像素门
  `RUSTLUA_REQUIRE_GPU=1 cargo test -p rustlua-gpu --lib material_lobes -- --test-threads=1 --nocapture`
  实测 `liveness=97 clearcoat=99 sss=14 iridescence=43 sheen=141 sheen_shape=34 restored=true`
  （对照值：四瓣全 0 恒为 0；门槛取实测约一半 = 40/7/20/70/17）。门的场景把主光与相机
  关于地面法线**镜像对齐**，否则针尖清漆瓣（α = roughness² ≈ 1e-3）在 n·h≈0.65 处恒为 0，
  门会假红。⑤b 单独钉**分布项**：两次 `max(sheen_color)` 相同 ⇒ 基层衰减逐字节相同，
  差值只可能来自 ASA 随粗糙度（0.15 vs 0.9）的变化，`distribution` 整项写错会红。
- **买不到的部分**：清漆没有独立法线贴图（不能用清漆层做磨损划痕）；SSS 不是真扩散剖面
  （没有 profile/半径，厚度是标量而非贴图，背光项的 `n·0.35` 是固定经验值）；
  虹彩按**整份材质**生效，没有 mask 贴图，因此"只有复眼虹彩"要靠拆网格/拆材质而不是靠一张图；
  三波长近似在厚度极大时会缺色带（真光谱要 30+ 采样）；绒毛没有环境项（IBL 侧不发亮）、
  没有颜色/粗糙度贴图（整份材质一个值），也不是真丝状几何——轮廓绒边靠瓣而不是
  alpha card 壳层（docs/03 §10.3 的近景壳层方案仍未做）。

### 3.17 地形实体剖面封口（P3-R166）

高度场只有一层皮：相机裁剪平面把近侧地形整块丢弃后，屏幕上留下一个能看见天空的缺口，
而真实土块应当是实心的。`sect=1` 让 Tonemap 在切口处补上实体土壤，**不需要额外几何**，
也不需要为每个视角重建模型。

- **数据面**：`TerrainSpec::section`（spec 串 `&sect=1`）→ `TerrainSpec::height_map()`
  烘 512² RGBA8（R=高 8 位、G=低 8 位，16 位定点，覆盖整张 `size`）→
  `Renderer::upload_section_height`。分块地形（`cx/cz/cs/sk`）共用**整张**高度图：
  `section_fields` 的键是去掉分块参数的 spec，每块只在 `CachedMesh.section_height`
  里额外记块心偏移，合成时补进 `world_to_local` 的平移列。
- **uniform**：Tonemap 参数扩到 **140 floats / 560 B**（P3-R241 起；`struct Params` 与绑定尺寸同源，见 `tonemap_uniform_layout_matches_the_wgsl_struct`）：`section_plane`（`xyz` 法线、
  `w` 偏移）、`world_to_local`（4×4）、`section_terrain`（`x=min_y`、`y=span`、
  `z=半边长`、`w=启用`）。没有 `sect=1` 地形时 `w=0` 并绑 1×1 占位高度图。
- **着色器**：`section_cut(uv)` 先按 `world_from_depth(uv, 1.0)` 重建相机射线，
  求与平面的交点 `t`；交点过远/出屏/被场景几何挡住（比场景深度更远）都跳过；
  再变换到地形局部坐标、按 `local/size+0.5` 双线性解码高度。交点**高于**地表说明
  射线还没进土块，跳过；低于地表则画层理：按世界 `y` 的正弦分层（黏土↔钙积层，
  低频噪声让层线随地形起伏）+ 两级颗粒噪声 + 顶端 0.25 单位内压草皮色 +
  随深度变暗（低成本 AO）。平面法线参与单向光照，所以切口朝向随镜头变化。
- **位置**：合成发生在距离雾之后、闪电之前，只在 HDR Tonemap 路径执行；LDR 回退
  路径没有封口（与其它 Tonemap 能力同一条边界）。
- **验收**：离线 `tonemap_uniform_layout_matches_the_wgsl_struct`（解析 WGSL `Params`
  对账，反面对照改常量 → 红）+ `tonemap_validates_with_naga`；像素门
  `section_cut_fills_the_clipped_terrain_hole` 在 `sect=1` + 裁剪平面时要求探针为暖色，
  去掉 `sect=1` 回到清屏蓝 `[50,78,112]`，清掉平面后必须与封口帧有差；反面对照
  关掉合成 → 门红。
- **买不到的部分**：层理是程序化颜色，没有根系/石块/含水层的真实几何；高度图分辨率
  0.94 单位/texel（480 单位地形），细窄沟壑的轮廓会软；剖面只画高度场内部的土，
  巢道/巢室等内部空间没有深度信息，玻璃折射与可挖巢体仍未做。

### 3.18 开发期 A/B 开关与性能归因口径（P3-R183–R203）

这些开关只用于开发期归因与基线对照，发布默认全部「不启用」——缺省行为逐字节不变：

| 开关 | 作用 | 落点 |
| --- | --- | --- |
| `--no-cull` / `--no-instance` | 关视锥剔除 / 关实例合批（M8-08 基线） | `Renderer::new_offscreen` 的 `cull/instancing` |
| `--skip-mesh <子串>` | 网格路径含该子串的 3D drawable 整个跳过（P3-R184 归因） | `frame_3d_draws` 缓存查询之前 |
| `--no-depth-sort` | 关不透明前到后排序（P3-R185） | `frame_3d_draws` 末尾 |
| `--no-planar-cull` | 关平面反射的镜像视锥剔除（P3-R191） | `PlanarReflection` 通道 |
| `--no-point-face-cull` | 关点光阴影逐面方向锥剔除（P3-R194） | 点光阴影面循环 |
| `--planar-divisor <1..=8>` | 平面反射目标分辨率除数（P3-R196，默认 2 = 半分辨率） | `ensure_planar_reflection_target` |
| `--water-cheap` | 全部水面强制廉价光照档（P3-R197：跳过 SH9/点光/级联阴影，保留直射+镜面 IBL） | `WaterSpec.cheap_lighting` / arena 的 `animation.z` |
| `--shadow-resolution <512/1024/2048/4096>` | 方向光 CSM 阴影图边长（P3-R198，默认 2048）：构建期一次建纹理与绑定组，512/1024 只省显存、时间收益≈0（阴影 pass 非填充瓶颈） | `Renderer::new_with_shadow_resolution` |
| `--shadow-cascades <1..=4>` | 方向光 CSM 实际渲染的级联层数（P3-R199，默认 4）：少渲染的远级联在构建期清成「全亮」，只失去该距离的阴影；四周恒定的几何/命令成本随档线性下降 | `Renderer::new_with_shadow_resolution` 的级联上限参数 |
| `--point-shadow-resolution <512/1024>` | 点光 cube 阴影面的边长（P3-R200，默认 1024）：8×6 面的深度数组按档建，512 档显存 192→48 MiB，默认路径不变 | `Renderer::new_with_shadow_resolution` 的点光面参数 |
| `--point-shadow-lights <1..=8>` | 点光阴影盏数预算（P3-R202，默认 8 = 旧行为）：只给相机焦点最近的 N 盏录 6 面，其余槽位 params 全零 ⇒ 着色器 `params.w>0` 判定无效；运行期 setter，不重建纹理 | `Renderer::set_point_shadow_light_budget` |
| `--quality <default/medium/low>` | 宿主画质预设（P3-R204 起三档）：medium = planar 1/4（R196）+ 水面廉价光照（R197）；low = medium + 点光 cube 阴影 512（R200）。地形廉价档未并入（视觉未定档）。在逐项开关之后应用，覆盖同名单项值 | `GameApp::with_quality_medium` / `with_quality_low` |
| `--terrain-cheap` | 地形廉价细节档（P3-R203）：按块 `__terrain__?cheap=1` 或宿主全局覆盖，跳过近处的 2 步视差 + 5 点裂缝 AO + 5 步太阳微阴影；图集/法线/splat 不变，默认像素逐字节不变 | `TerrainSpec.cheap` / `Renderer::set_terrain_cheap_override`（uniform `animation.w`） |
| `--draw-distance <米>` | 3D 最大绘制距离（P3-R206，默认 0 = 关闭）：按「圆心距 − 包围球半径」剔，超出的实例并入 `cull_frustum`（候选分母不变）；硬截断无渐隐，视觉代价未目鉴定档、未并入 `--quality` | `Renderer::set_max_draw_distance` |
| `--draw-distance-filter <子串>` | 距离档只作用于网格路径含该子串的实例（P3-R206；默认全体，植被只掐草用 `grass`，Myrmex 草路径为 `assets/models/grass*.glb`） | `Renderer::set_max_draw_distance_filter` |
| `--water-refraction <增益>` | 水面折射偏移按光程加权（P3-R207）：Tonemap 水掩码内把写死的 `0.0035` 换成 `基准 + 增益 × 逐像素光程 × 掠射角`，光程复用 P3-R171 的「水位 − 河床 y」；两个值走 `water_under.zw` 空槽（132 浮点布局不变）。默认 0 = 旧常数，默认像素逐字节不变；增益非成本档而是画质档，视觉代价未目验、未并入 `--quality` | `Renderer::set_water_refraction_gain`（宿主 `GameApp::with_water_refraction`） |
| `--underwater-view <0..=1>` | 水下视角把水-气界面换成 Snell 窗口 + 全反射镜像（P3-R208）：只在相机入水（沿用 P3-R173 的开关）且档位 > 0 时，向上打到界面的像素按 `refract` 取界面上方的世界，临界角外（η = 1/1.333 ⇒ θc ≈ 48.6°）换成全反射银面 + 临界角亮环，光程改用「相机 → 界面」的深度；四值走新增 `submersion` vec4 ⇒ Tonemap uniform 布局 132 → 136。默认 0 = 只有 P3-R173 的整帧吸收，像素逐字节不变；画质档而非成本档，视觉代价未目验、未并入 `--quality` | `Renderer::set_submerged_view_gain`（宿主 `GameApp::with_underwater_view`） |
| `--clip-cap <米>` | 剖切口的实体封口深度（P3-R209）：`mesh3d_pbr.wgsl` 在相机裁剪平面处给背面画的那条封口带宽，从写死的 0.08 m（P3-R54）改成 `select(0.08, camera.cap.x, camera.cap.x > 0.0)` —— > 0 时从切面向内这么深一路画实体截面，切口不再是薄皮而是一段有厚度的剖切体；值走新增 `cap: vec4<f32>` ⇒ Camera uniform 布局 40 → 44 浮点（160 → 176 字节）。默认 0 = 逐字节复现旧的 0.08 薄带；只有双面网格进得了这一档（水面 `double_sided`、地形 `skirt > 0`），单面 glb 壳的背面被剔除 ⇒ 没有封口像素——开关在数据侧：`.material` 的 `double_sided=true` 或 glTF `doubleSided`（金标门 `double_sided_removes_culling`），也可不改数据、由下一行的 `--clip-cap-both-sides` 在运行期强制双面（P3-R211）；运行期由脚本推进：`render.set_clip_cap(米)`（P3-R210，0..=128 校验、0 = 关档，宿主每帧只在值变化时写渲染器；这一段接线无门，见 Myrmex §21.496 反面对照 D）；画质档而非成本档，**未目验、未并入 `--quality`** | `Renderer::set_clip_cap_depth`（宿主 `GameApp::with_clip_cap`；反射 pass 固定传 0，那条裁剪面是水位不是会话剖面） |
| `--clip-cap-both-sides` | 让封口吃到**单面**网格（P3-R211）：本帧真挂了会话裁剪平面时，主网格通道的双面轴取 `材质.double_sided \|\| 本档`，于是 glb 壳、`__ground_plane__` 这类背面第一遍就被剔除的网格也能在切口侧拿到实体截面；命中的是 P3-R170 反射 pass 早已预热的同一份双面 opaque 变体 ⇒ **不新建管线**，而阴影与平面反射的选键仍按材质自身（否则剖面的背面会进阴影图，把 P3-R54 起的阴影几何改掉）。无值开关，默认关 = 像素逐字节不变；`--clip-cap <米>` 的深度档对它照样有效（关＝贴着切面的 0.08 m 薄皮，开＝向内铺开一段实体剖切体）。运行期由 Lua `render.set_clip_cap_both_sides(bool)` 推进；画质/几何档而非成本档，**未目验、未并入 `--quality`**，Myrmex 特写已接线（Myrmex §21.498），但实测其 `assets/models` 下 glb 全部 `doubleSided=true`（生成器默认）⇒ 对现有内容是空操作，这条档留给以后的单面资产 | `Renderer::set_clip_cap_both_sides`（宿主 `GameApp::with_clip_cap_both_sides`） |
| `--shader-dir <dir>` | shader 源覆盖 + 150ms 去抖热重载（P3-R05，见 §3.11） | 启动期 + 轮询 |

性能读数口径（活体 A/B 必须遵守）：

1. 只认**同批相邻**两跑的档间差；整批桶同向 +20~30% 是 GPU 时钟/场景状态漂移，跨批绝对值不可比。P3-R205 起台账 JSON 自带 `environment`（生效后的 quality/planar/water/terrain/阴影/绘制距离九项），跨批引用前先核这一组，排除档位错配。
2. 每帧剔除读数走台账 JSON `cull` 桶与 **F3 覆盖层**（CULL CAND / CULL REJ / PCULL / SCULL / PL CULL / FACE CULL，P3-R193）；覆盖层不是 UI 元素，目验通道是 F2 截图（`screenshots/`）。
3. 用 `--shader-dir` 覆盖档做逐项归因时，**不能把某个 binding 的全部用途删掉**——naga 会改变模块签名，管线布局校验会拒绝覆盖并回退内置源（tonemap 实测；见 §21.481）。改用运行期恒假的 uniform 阈值让分支保留。
### 3.19 2026-12 自检回归修复（P3-R311/R312）

按 Unity 高级渲染五支框架做的一轮只读审计（完整矩阵与剩余差距见
[docs/86](86-Unity高级渲染对标与自检.md)），落地了 6 处代码修复与 1 条测试基础设施修复：

1. **默认路径点光上限**：`mesh3d.wgsl` 的数组/循环从 8 统一到 `MAX_POINT_LIGHTS=16`
   （PBR 早已 16，默认 `pbr=false` 时第 9–16 盏被静默丢弃）。门：
   `both_mesh_shaders_declare_the_cpu_point_light_limit` +
   `legacy_shading_consumes_lights_past_the_old_eight_light_cap`。
2. **未渲染 ESM 级联清屏值**：从颜色白 `1.0` 改为 `exp(10)`（采样乘 `exp(-10z)`）；
   否则 `--shadow-cascades<4` + `filtered_shadows` 时远级联整片发黑。门：
   `unrendered_cascades_clear_to_full_visibility`。
3. **SSAO/SSR 指标与 LDR 空跑**：`ssao_active/ssr_active` 只由本帧执行置位；执行段加
   `hdr_active` 守卫（LDR 没有 Tonemap 消费者，不再白跑两趟半分辨率 pass）。门：
   `ssao_flag_is_reported_only_when_the_pass_actually_runs` /
   `ssr_flag_is_reported_only_when_the_pass_actually_runs`。
4. **WebGL2 点光阴影短路**：没有 cube array 时 `point_shadows` 直接不录 pass（首次告警一次），
   不再白跑 48 个面；受支持的原生后端恒真、行为不变。原生 GL 的 ESM 因深度 `textureLoad` 无 GLSL 对应物而排除，但点光 cube 分支只用 `textureSampleCompare`/`textureSample`，不能此外推为不支持；wgpu-hal 的 GLES adapter 声明 `CUBE_ARRAY_TEXTURES`。当前原生 GL point cube 保持启用，尚缺真机运行验证。
5. **`ibl_intensity` 接线**：见 §3.4。
6. **`set_post_fx` 在默认 LDR 帧上生效（P3-R312，docs/86 D1）**：此前 `set_post_fx` 只写
   `self.vignette/self.grain`，离屏后处理路线只认 `PostProcess`，LDR 帧上暗角/颗粒静默无效。现在
   任一非零即强制走离屏后处理（`fx_active`），暗角经 `PostProcess.vignette` 为零时回落到脚本值，
   颗粒写入 uniform 槽 3（原 `_pad0`，布局仍 32 字节），`post_process.wgsl` 用确定性哈希噪声叠加。
   零强度时与基线逐字节一致。门：`set_post_fx_takes_effect_on_default_ldr_frames`。
7. **PBR feature 清单漂移**：`mesh3d_pbr_parses_with_every_feature_combination` 的 `known`
   补齐 7 条平台分支，并改为从源码抽 feature 再要求全部登记（漏登记先红在断言上）。

未修项（材质绑定缓存按序位、合批退化、`variants` 死开关等）在 docs/86 §4 逐条留档；
LDR `set_post_fx` 的 D1 已在本轮修复，D2 的暗角入口收敛仍待处理。

### 3.20 角色控制器、导航体积与 3D 动画状态机（M92-05）

这一段补的是“玩法专业能力”里最先被垂直切片真实用到的三项，API 都是
**固定步**语义，Lua 只做输入与查询。

**`CharacterController3d` 组件**（场景/Inspector 可编辑）：

- 组件串：`radius=0.35;half_height=0.55;speed=6;sprint=1.6;jump=5;gravity=18;
  turn_speed=12;max_slope=45;step_height=0.3;snap=0.25;air_control=0.35;enabled=true`。
- 实体位置是**脚底**，胶囊中心自动抬高 `half_height + radius`；该组件自己创建
  kinematic 胶囊，因此与 `Collider3d` 二选一（同一实体同时挂会报 `DuplicateBody`）。
- 电机在 `rustlua-physics`：`KinematicCharacterController::move_shape` 提供滑墙、
  斜坡上限、autostep、贴地；宿主固定步只做重力/跳跃/转向/输入缓冲与 `Transform` 回写。
- Lua：`character.set_move`（保持式方向）、`character.look`、`character.jump`
  （一次性）、`character.state`、`character.teleport`、`character.events`、
  `character.camera_pose`。`camera_pose` 只给姿态，仍由脚本调用 `camera.set`，
  相机模型不反向依赖角色。
- 碰撞事件同时进 `character.events()` 与实体 `on_collision`，两条队列独立，
  轮询其中一条不会饿死另一条。

**朝向与第三人称相机（M92-07 修正）**：character.state().yaw 的 forward 约定是
(sin yaw, cos yaw)，set_move(x, z) 得到的 yaw 是 tan2(x, z)（写成 tan2(z, x) 会让
角色相对移动方向偏 90°）。character.camera_pose 把相机放在角色**背后**（沿 forward 反方向退开
distance），这样 W 前进时镜头看到的是背影；此前相机在正前方，镜头对着脸。回归门：
character_faces_the_direction_it_walks 与 character_lua::state_and_camera_pose_are_plain_tables。

**导航体积烘焙**（`nav.bake_grid`，轻量 NavMesh 替代）：

- 输入是 XZ 边界、格子尺寸、agent 半径与静态 AABB 障碍；障碍按半径膨胀后栅格化。
  这是可解释、确定性的替代，不做多边形三角化，也不承诺动态重烘焙。
- 查询：`nav.grid_stats`、`nav.world_walkable`、`nav.nearest_walkable`、
  `nav.blocked_cells`；路径与流场沿用既有 `find_path`/`find_world_path`/`flow_vector`。
- 局部避障：`nav.agent_create/set_path/update/state/destroy`。`agent_update` 的
  `update_with_neighbors` 对前方的邻居加横向让位，再用近距径向分离兜底；
  头对头的一对代理会各走一侧而不是互相顶住。
- 编辑器：工具栏“覆盖层 → 导航网格”把当前场景静态 `Collider3d` 烘焙后在 3D 视图
  画出阻挡格（只读调试，不写文档）。相机外/空场景不画。

**3D 动画状态机**（`Animation3D` 上的 M92-05 扩展）：

- `speed`（播放倍率，0 冻结但状态机仍评估）、`looped` 与既有 `crossfade` 保留；
- 参数：`animation3d.set_param/param/clear_param`（布尔/数字）；
- 转移：`animation3d.add_transition(id, from, to, {param=,value=,fade=,exit_time=})`；
  同一帧按数组顺序取第一条匹配，目标片段不存在/参数越界在注册期报错；
- 事件：`animation3d.add_event(id, clip, name, time)` 在 `advance` 跨过时刻时触发一次，
  循环片段每次绕回再触发；`animation3d.events()` 一次取走；
- 根运动：`animation3d.set_root_motion` 打开后，根关节平移增量每帧写回实体
  `Transform`；`animation3d.root_motion` 读上一帧应用值与开关。

## 4. Lua API 概览

3D 相关全局表（完整签名见 [18-lua-api.md](18-lua-api.md)）：

| 表 | 常用函数 |
|---|---|
| `transform3d` | `attach/get/set/move` |
| `mesh` | `set/get/clear` |
| `camera` | `set_active/get_active/get` |
| `light` | `set_active/get/set` |
| `animation3d` | `get/set/list/paused/set_paused/time` |
| `physics3d` | `get_velocity/set_position/events/raycast/overlap` |

## 5. 编辑器支持

- 编辑器 3D 视口（透视）支持轨道导航与平移/旋转/缩放 Gizmo；[ADR-0010](02-technical-decisions.md#adr-0010m9-编辑器-3d-gizmo-首版只做平移) 的“首版只做平移”是历史决策，现已被后续实现取代。
- Inspector 可编辑 `Transform3D`、`MeshRenderer`、`Camera3D`、`Light`、`Collider3D` 字段；
  `Environment`（P3-R03-4）注册了 typed schema，由**通用** schema 编辑器接管（没有手写面板，
  也没有 match 分支），字段为 `map`（工程内相对路径 + `.rlenv`/`.hdr` 资产选择器）、
  `intensity`（非负）、`rotation`（绕 Y 轴弧度）。
- **项目级渲染设置（`[render]` 段）**：菜单 **文件 → 渲染设置…** 编辑当前工程
  `project.toml` 的 `[render]` 段，覆盖生产画质项（阴影、平面反射、水面、几何与植被）。
  同一份配置被编辑器 Scene 视图、Play 预览与 `game.exe` 读取，优先级为命令行显式项 >
  `[render]` > 内置默认；`--quality` 预设最后套用。方向光阴影图边长、级联层数、点光 cube
  面边长是**构建期**参数：保存后编辑器会丢弃并重建 Scene 渲染器，Play 下次进入时生效。
  未声明 `[render]` 段的工程与收敛前逐字节一致；开发期 A/B 归因旗标（`--no-cull`、
  `--skip-mesh`、`--gpu-motion` 等）不进该面板。
- Play 预览与 3D 视口都在创建渲染器时应用一次场景环境；3D 视口的左上角状态行尾显示当前档位
  `IBL <mode>（Tier X）`（场景没声明环境时写 `环境未声明 · Tier X`）；性能面板（P3-R03-4）多两行读数
  `IBL = mode（Tier X）` 与 `环境 = <map>`（读取/上传失败时显示原因并标警示），
  文本报告同步输出 `ibl: mode=… tier=… map=… status=…`。
- 编辑器内嵌游戏预览复用同一 wgpu 设备 + offscreen 渲染目标（[ADR-0012](02-technical-decisions.md#adr-0012编辑器引擎内嵌采用单一-wgpu-设备--offscreen-渲染目标)）。
