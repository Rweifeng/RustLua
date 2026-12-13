# Lua 模块 `animation3d`

> 运行期 API 面基线里本模块有 18 个函数。本页由 `scripts/docgen/gen-lua-api-docs.js` 生成：
> **函数清单与标题里的签名**不要手改；在每个小节里把
> `TODO(文档桩)` 换成真实说明即可，再生成会保留已补的内容。

<!-- 以上为自动生成头，以下第一段散文是模块说明（再生成时保留） -->

> 稳定性：`stable`（每条 API 的分级见 `api_surface_snapshot/lua_api_meta.json`）

## `animation3d.add_event(id: i64, clip: String, name: String, time: f32)`

> 绑定：`engine/crates/rustlua-animation/src/animation_lua.rs:706`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

在指定片段的绝对时间点注册命名事件。事件在 `advance` 跨过该时刻时触发一次，循环片段每次绕回都会再触发。
- 参数：`id`、片段名、事件名、`time`。
- 返回：`true`。
- 失败：片段不存在、事件名为空、时间越界。
- 示例：`animation3d.add_event(id, "Attack", "hit", 0.4)`

## `animation3d.add_transition(id: i64, from: Option<String>, to: String, options: Option<mlua::Table>)`

> 绑定：`engine/crates/rustlua-animation/src/animation_lua.rs:635`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

追加一条状态转移：满足参数条件时按 `fade` 交叉淡入到目标片段。`from` 省略表示任意状态；`options.exit_time` 是 0..1 的归一化门限。
- 参数：`id`、`from`（可 nil）、`to`、`options={param=,value=,fade=,exit_time=}`。
- 返回：`true`。
- 失败：端点片段不存在、fade/exit_time 越界、条件参数为空。
- 示例：`animation3d.add_transition(id, "Idle", "Run", {param="moving", value=true, fade=0.2})`

## `animation3d.clear_param(id: i64, name: String)`

> 绑定：`engine/crates/rustlua-animation/src/animation_lua.rs:620`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

删除状态机参数。已存在的带该参数条件的 transition 将不再匹配。
- 参数：`id`、参数名。
- 返回：是否真的删除了。
- 失败：实体没有 `Animation3D`。
- 示例：`animation3d.clear_param(id, "moving")`

## `animation3d.clear_transitions(id: i64)`

> 绑定：`engine/crates/rustlua-animation/src/animation_lua.rs:690`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

清空全部状态转移，保留当前片段与交叉淡入状态。
- 参数：`id`。
- 返回：`true`。
- 失败：实体没有 `Animation3D`。
- 示例：`animation3d.clear_transitions(id)`

## `animation3d.crossfade(id: i64, name: String, seconds: f64)`

> 绑定：`engine/crates/rustlua-animation/src/animation_lua.rs:424`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

TODO(文档桩)：一句话说明这个函数做什么、什么时候该用它。

- 参数：
- 返回：
- 失败：
- 示例：

## `animation3d.events()`

> 绑定：`engine/crates/rustlua-animation/src/animation_lua.rs:726`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

取走本帧 3D 动画事件（取走即清），每条含 `entity`、`clip`、`name`、`time`。
- 参数：无。
- 返回：数组。
- 失败：无（无事件返回空数组）。
- 示例：`for _, e in ipairs(animation3d.events()) do ... end`

## `animation3d.get(id: i64)`

> 绑定：`engine/crates/rustlua-animation/src/animation_lua.rs:367`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

切换骨骼剪辑并做**交叉淡入**：目标剪辑从 0 秒起播，旧剪辑在它自己的时间轴上继续走并在
`seconds` 内淡出；姿态按平移/缩放线性插值、旋转走最短弧的归一化插值。适合 idle↔walk 这类
"同一条骨骼、不同动作"的切换；`animation3d.set` 仍是硬切（时间直接归零）。

- 参数：`id`：实体 id（必须有 `Animation3D` 组件）；`name`：目标剪辑名（来自 `animation3d.list`）；
  `seconds`：淡入时长（秒），`≤ 0` 或 NaN 退化为硬切。
- 返回：`true` 表示当前剪辑已切换；目标就是当前剪辑时返回 `false`（不重启、不淡入）。
- 失败：实体没有 `Animation3D` 报 `entity has no animation3d`；剪辑名未知报 `unknown 3D animation clip`。
- 示例：`animation3d.crossfade(warrior, "Walk", 0.25)`

## `animation3d.list(id: i64)`

> 绑定：`engine/crates/rustlua-animation/src/animation_lua.rs:441`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

TODO(文档桩)：一句话说明这个函数做什么、什么时候该用它。

- 参数：
- 返回：
- 失败：
- 示例：

## `animation3d.param(id: i64, name: String)`

> 绑定：`engine/crates/rustlua-animation/src/animation_lua.rs:602`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

读取状态机参数；不存在返回 `nil`。
- 参数：`id`、参数名。
- 返回：布尔/数字/`nil`。
- 失败：实体没有 `Animation3D`。
- 示例：`local moving = animation3d.param(id, "moving")`

## `animation3d.paused(id: i64)`

> 绑定：`engine/crates/rustlua-animation/src/animation_lua.rs:459`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

TODO(文档桩)：一句话说明这个函数做什么、什么时候该用它。

- 参数：
- 返回：
- 失败：
- 示例：

## `animation3d.root_motion(id: i64)`

> 绑定：`engine/crates/rustlua-animation/src/animation_lua.rs:552`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

读取根运动开关与上一帧应用的世界位移。
- 参数：`id`。
- 返回：`{enabled,x,y,z}`。
- 失败：实体没有 `Animation3D`。
- 示例：`local rm = animation3d.root_motion(id)`

## `animation3d.set(id: i64, name: String)`

> 绑定：`engine/crates/rustlua-animation/src/animation_lua.rs:407`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

TODO(文档桩)：一句话说明这个函数做什么、什么时候该用它。

- 参数：
- 返回：
- 失败：
- 示例：

## `animation3d.set_param(id: i64, name: String, value: mlua::Value)`

> 绑定：`engine/crates/rustlua-animation/src/animation_lua.rs:572`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

设置状态机参数（布尔或数字），供 `add_transition` 的条件求值。
- 参数：`id`、参数名、值。
- 返回：`true`。
- 失败：值为非 bool/数字、参数名为空、实体没有 `Animation3D`。
- 示例：`animation3d.set_param(id, "moving", true)`

## `animation3d.set_paused(id: i64, paused: bool)`

> 绑定：`engine/crates/rustlua-animation/src/animation_lua.rs:473`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

TODO(文档桩)：一句话说明这个函数做什么、什么时候该用它。

- 参数：
- 返回：
- 失败：
- 示例：

## `animation3d.set_root_motion(id: i64, enabled: bool)`

> 绑定：`engine/crates/rustlua-animation/src/animation_lua.rs:536`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

开关根运动：开启后片段根关节的平移增量会在每帧应用到实体 `Transform`；关闭会清空累计量。
- 参数：`id`、`enabled`。
- 返回：`true`。
- 失败：实体没有 `Animation3D`。
- 示例：`animation3d.set_root_motion(id, true)`

## `animation3d.set_speed(id: i64, speed: f32)`

> 绑定：`engine/crates/rustlua-animation/src/animation_lua.rs:504`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

设置播放速率倍率（0 冻结片段但不进入 paused，状态机仍评估）。
- 参数：`id`、`speed`（有限且 >= 0）。
- 返回：`true`。
- 失败：实体没有 `Animation3D` 或速率非法。
- 示例：`animation3d.set_speed(id, 1.4)`

## `animation3d.speed(id: i64)`

> 绑定：`engine/crates/rustlua-animation/src/animation_lua.rs:522`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

读取播放速率倍率。
- 参数：`id`。
- 返回：`f32`。
- 失败：实体没有 `Animation3D`。
- 示例：`local speed = animation3d.speed(id)`

## `animation3d.time(id: i64)`

> 绑定：`engine/crates/rustlua-animation/src/animation_lua.rs:489`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

TODO(文档桩)：一句话说明这个函数做什么、什么时候该用它。

- 参数：
- 返回：
- 失败：
- 示例：
