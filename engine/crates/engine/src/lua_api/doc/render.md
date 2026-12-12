# Lua 模块 `render`

> 运行期 API 面基线里本模块有 25 个函数。本页由 `scripts/docgen/gen-lua-api-docs.js` 生成：
> **函数清单与标题里的签名**不要手改；在每个小节里把
> `TODO(文档桩)` 换成真实说明即可，再生成会保留已补的内容。

<!-- 以上为自动生成头，以下第一段散文是模块说明（再生成时保留） -->

> 稳定性：`stable`（每条 API 的分级见 `api_surface_snapshot/lua_api_meta.json`）

# Lua 模块 `render`

> 运行期 API 面基线里本模块有 14 个函数。本页由 `scripts/docgen/gen-lua-api-docs.js` 生成：
> **函数清单与标题里的签名不要手改**；在每个小节里把 `TODO(文档槽)` 换成真实说明即可。

## `render.play_effect(prefab: String, name: Option<String>)`

按 `.prefab` **特效预设**加载并播放一层特效。预设里写好了引用哪张 `.sgraph`、以及
一批参数取值，所以逻辑里不必关心 shader 细节。

- 参数：`prefab` 为工程内相对的 `.prefab` 路径（必须以 `.prefab` 结尾、不能有前后空白）；
  `name` 可选，是这层特效的实例名——**同名再 play 是替换而不是叠加**，因此可以放心每帧调它。
- 返回：`(ok, reason)`。
- 失败：路径为空、不是 `.prefab`、或带前后空白。**真正的加载发生在宿主**（下一帧），
  预设不存在或参数名写错时宿主记错误日志、画面表现为"没有特效"。
- 示例：`render.play_effect("assets/fx/flame_blade_slash.prefab")`

## `render.post_effects()`

> 绑定：`engine/crates/rustlua-scripting/src/script/api/render_tuning.rs:228`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

读取 `render.set_post_effects` 已显式设置的后处理开关。只有被脚本写过的键会出现在返回 table 中；
缺失键表示“脚本没表态”，由宿主画质档/场景环境决定。

- 参数：无。
- 返回：table，键为 `ssao/ssr/contact_shadows/bloom/god_rays/point_shadows`，值为布尔。
- 失败：无。
- 示例：`local fx = render.post_effects(); if fx.ssao == false then ... end`。
- 边界：当前仅桌面 `GameApp` 每帧消费这些覆盖；Web/微信宿主尚未接线，调用返回成功但画面不生效。

## `render.set_clip_cap(depth: f32)`

> 绑定：`engine/crates/rustlua-scripting/src/script/api/render_tuning.rs:331`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

TODO(文档桩)：一句话说明这个函数做什么、什么时候该用它。

- 参数：
- 返回：
- 失败：
- 示例：

## `render.set_clip_cap_both_sides(on: Value)`

> 绑定：`engine/crates/rustlua-scripting/src/script/api/render_tuning.rs:346`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

TODO(文档桩)：一句话说明这个函数做什么、什么时候该用它。

- 参数：
- 返回：
- 失败：
- 示例：

## `render.set_cloud_base(base: f32)`

覆盖云底高度（世界 y，40..200，默认 100）。天空体积云的采样区间变为
`[base, base+140]`；水面云反射的虚拟云平面也用它偏移。宿主每帧读一次写进渲染器。

- 参数：`base` 40..200。
- 返回：`(ok, reason)`。
- 失败：非有限或越界。
- 示例：`render.set_cloud_base(80)`（雨天低云）。

## `render.set_cloud_coverage(coverage: f32)`

覆盖云量（0..1）：地面/水面/世界 Sprite 的云影阈值按它偏移，天空体积云密度也按它偏移。
宿主每帧读一次并写入渲染器；`0.5` 为默认覆盖度。

- 参数：`coverage` 0..1。
- 返回：`(ok, reason)`。
- 失败：非有限或越界。
- 示例：`render.set_cloud_coverage(0.92)`（暴雨）。

## `render.set_cloud_shadow_strength(strength: f32)`

覆盖云影强度（0..0.6，默认 0.26）：地面/水面/Sprite 云影按
`1 − cloud·strength` 压暗；阴雨可调大，晴天可调小。

- 参数：`strength` 0..0.6。
- 返回：`(ok, reason)`。
- 失败：非有限或越界。
- 示例：`render.set_cloud_shadow_strength(0.38)`（暴雨）。

## `render.set_cloud_speed(speed: f32)`

覆盖云层漂移速度倍率（0..4，默认 1）。地面/水面/Sprite 云影与天空体积云共用同一速度；
宿主每帧读一次写进渲染器。

- 参数：`speed` 0..4。
- 返回：`(ok, reason)`。
- 失败：非有限或越界。
- 示例：`render.set_cloud_speed(1.8)`（大风）。

## `render.set_effect_param(name: String, value: f32)`

按**名字**改特效参数，不用记槽位号。名字来自 `.sgraph` 编译出的命名参数表
（见 `docs/80-可视化Shader编程面板与特效模板.md`）；同一张图里重名的参数会带节点前缀。

- 参数：`name` 为参数名（如 `spin` / `speed` / `color_r`）；`value` 为有限数。
- 返回：`(ok, reason)`。
- 失败：值非有限；名字不存在（`reason` 会列出可用参数）；宿主还没挂载任何特效
  （先配 `project.toml [render] effect_overlay`，或先 `render.play_effect`）。
- 示例：`render.set_effect_param("spin", 2.4)`

## `render.set_effect_params(slot: i64, x: f32, y: f32, z: f32, w: f32)`

按**槽位**整体写一个 `vec4`。给需要一次改四个分量、或名字表不可用时的场合；
槽位编号见 `.sgraph` 的参数表（最多 16 个）。

- 参数：`slot` 0..16；四个分量必须是有限数。
- 返回：`(ok, reason)`。
- 失败：槽号越界；任一分量非有限。
- 示例：`render.set_effect_params(1, 1.0, 0.42, 0.08, 0.0)`

## `render.set_effect_time(seconds: f32)`

覆盖特效时钟。不调时宿主按自己的时钟推进；调了就以脚本为准，适合做招式起手/收招的
节奏控制（比如整段招式共用一个 `elapsed`）。

- 参数：`seconds` 有限且 ≥ 0。
- 返回：`(ok, reason)`。
- 失败：负数或非有限。
- 示例：`render.set_effect_time(elapsed)`

## `render.set_exposure(ev: f32)`

设置曝光偏移（EV，-4..4），叠加在 Tonemap 的 `exposure_ev` 上；用于雨天压暗、
雪天提亮等天气观感。宿主每帧读一次。

- 参数：`ev` -4..=4。
- 返回：`(ok, reason)`。
- 失败：非有限或越界。
- 示例：`render.set_exposure(-0.35)`（雨天）。

## `render.set_flash(intensity: f32)`

设置屏幕闪电闪光（0..1）；Tonemap 在雾之后、色调映射之前叠加冷白色。脚本每帧
写 0/1 即可做闪电脉冲；`0` 关闭。

- 参数：`intensity` 0..1。
- 返回：`(ok, reason)`。
- 失败：非有限或越界。
- 示例：`render.set_flash(1.0)`（闪电帧）。

## `render.set_fog(density: f32)`

覆盖渲染器的距离雾密度（`RenderSettings.fog_density`）。宿主每帧读一次，只在值变化时
重建渲染设置；`density` 必须有限且在 `0..=0.05`。

- 参数：`density` 雾密度（0 关闭雾；默认场景常用 0.0015）。
- 返回：`(ok, reason)`；非法值返回 `(false, 原因)`，不改变当前值。
- 失败：NaN/Infinity 或越界。
- 示例：`render.set_fog(0.0032)`（雨天）。

## `render.set_fog_color(r: f32, g: f32, b: f32)`

覆盖渲染器的雾颜色（线性 RGB，`0..=1`）。宿主每帧读一次并应用到
`RenderSettings.fog_color`；非法值不再改当前颜色。

- 参数：`r, g, b` 各 `0..=1`。
- 返回：`(ok, reason)`。
- 失败：任一非有限或越界。
- 示例：`render.set_fog_color(0.52, 0.60, 0.70)`（雨天冷灰）。

## `render.set_post_effects(options: mlua::Table)`

> 绑定：`engine/crates/rustlua-scripting/src/script/api/render_tuning.rs:166`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

逐项覆盖后处理开关。只更新传入的键，未传入的键保持原值；显式 `false` 也会保留为 `Some(false)`，
用于关闭宿主默认开启的效果。当前没有“清回 None”的 API，若要恢复宿主默认只能重建运行时/场景。

- 参数：table，允许键 `ssao/ssr/contact_shadows/bloom/god_rays/point_shadows`，值必须为布尔。
- 返回：`(ok, reason)`。
- 失败：未知键或非布尔值；失败时不修改任何已写过的开关。
- 示例：`render.set_post_effects{ssao=false, bloom=true}`。
- 优先级：在 `render.set_quality` 与环境默认值之后应用，并持续覆盖它们。
- 边界：当前仅桌面 `GameApp` 生效；Web/微信宿主尚未消费。

## `render.set_post_fx(vignette: f32, grain: f32)`

设置暗角/颗粒强度（各 0..1）：暗角在 Tonemap 后按屏幕径向压暗，
颗粒叠加确定性像素噪声；`0,0` 关闭。宿主每帧读一次。

- 参数：`vignette, grain` 各 0..=1。
- 返回：`(ok, reason)`。
- 失败：非有限或越界。
- 示例：`render.set_post_fx(0.35, 0.08)`。

## `render.set_quality(level: u32)`

运行期画质档（1=低、2=中、3=高）。低档关 SSAO/SSR/接触阴影/泛光/点光阴影；
中档开这些但关神光；高档全开。宿主每帧只在档位变化时重建 `RenderSettings`。
`render.set_post_effects` 的逐项覆盖在档位之后应用，因此会持续压住档位默认值。

- 参数：`level` 1..=3。
- 返回：`(ok, reason)`。
- 失败：越界。
- 示例：`render.set_quality(1)`（低配）。

## `render.set_ripple(x: f32, z: f32)`

在世界 `(x,z)` 触发一圈水面涟漪（消费一次）：半径随时间扩到约 15，1.5 秒内淡出。
位置打包进相机 `surface.zw`，水面片元按世界距离画环；不改变水位/玩法。

- 参数：`x, z` 世界坐标。
- 返回：`(ok, reason)`。
- 失败：非有限。
- 示例：`render.set_ripple(12.0, -4.0)`（落水）。

## `render.set_shadow_caster_distance(meters: Value)`

> 绑定：`engine/crates/rustlua-scripting/src/script/api/render_tuning.rs:274`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

把阴影投射者的距离预算调到 `meters`（0..=1000 的整数米；`0` = 关）。相机到 drawable 超过预算的投射者
不进方向光 CSM 与点光 6 面链，**主视图与平面反射照画**——远处物体的阴影会消失，属观感取舍档。
宿主每帧只在值变化时写入渲染器。脚本没碰过时是 `None`，保持宿主启动档 `--shadow-caster-distance`；
显式写 `0` 会留痕 `Some(0)`，因此脚本能把启动档关掉。

- 参数：`meters` 0..=1000 的整数；`0` 关闭。
- 返回：`(ok, reason)`。
- 失败：非数、非有限、带小数（`20.5`）或越界（`1001` / `-1`）。
- 示例：`render.set_shadow_caster_distance(20)`（P3-R282 实测 6 万蚁档 shadow 11.4 → 0.22 ms）。

## `render.set_surface_cover(snow: f32, wet: f32)`

设置地面覆盖（各 0..1）：`snow` 把地形颜色拉向冷白，`wet` 压暗地表。宿主每帧读一次；
只影响地形材质分支，不影响水/天空。

- 参数：`snow, wet` 各 0..1。
- 返回：`(ok, reason)`。
- 失败：任一非有限或越界。
- 示例：`render.set_surface_cover(0.9, 0.2)`（雪后）。

## `render.set_water_refract_steps(steps: Value)`

> 绑定：`engine/crates/rustlua-scripting/src/script/api/render_tuning.rs:248`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

把水面折射的 Snell 步进数调到 `steps`（0..=32 的整数；0 = 关 = 回退到 P3-R207 的「光程加权偏移」）。
步数 > 0 时 Tonemap 从水像素的解析水面交点出发、沿折射射线步进，命中几何背面才换采样点；
宿主每帧只在值变化时写入渲染器。默认 0：宿主 `--water-refract-steps` 未开时逐字节不变。

- 参数：`steps` 0..=32 的整数；`0` 关闭。
- 返回：`(ok, reason)`。
- 失败：非数、非有限、带小数（`16.5`）或越界（`33` / `-1`）。
- 示例：`render.set_water_refract_steps(16)`（水下折射由偏移近似换成真步进）。

## `render.set_water_tint(r: f32, g: f32, b: f32, turbidity: f32)`

设置水体染色 rgb 与浑浊度 w（各 0..1）。水体先把基色乘 `rgb` 再按 0.65 混合；
浑浊度抬高最低不透明度，让水更“脏/不透明”。

- 参数：`r, g, b, turbidity` 各 0..1。
- 返回：`(ok, reason)`。
- 失败：任一非有限或越界。
- 示例：`render.set_water_tint(0.72, 0.76, 0.68, 0.45)`（雨后浑水）。

## `render.stats()`

返回上一帧渲染统计表：

- `draw_calls`、`vertices`、`triangles`、`set_pass_calls`；
- 首帧/无渲染时全为 0；
- 数据由宿主在每次 `Renderer::render` 后写回 `ScriptState`。

## `render.stop_effect(name: Option<String>)`

撤掉脚本播放的特效层。

- 参数：`name` 可选。给了就只撤这一层（没有则无操作）；不给则撤掉**全部**脚本层。
- 返回：固定 `true`（撤一个不存在的名字不是错误，避免"停止"要写 try）。
- 注意：只影响 `render.play_effect` 挂的层，`project.toml [render] effect_overlay` 那条
  工程级常驻特效不受影响——那是配置的意图，不该被脚本改写。
- 示例：`render.stop_effect()`
