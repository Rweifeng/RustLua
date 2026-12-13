# Lua 模块 `character`

> 运行期 API 面基线里本模块有 10 个函数。本页由 `scripts/docgen/gen-lua-api-docs.js` 生成：
> **函数清单与标题里的签名**不要手改；在每个小节里把
> `TODO(文档桩)` 换成真实说明即可，再生成会保留已补的内容。

<!-- 以上为自动生成头，以下第一段散文是模块说明（再生成时保留） -->

> 稳定性：`stable`（每条 API 的分级见 `api_surface_snapshot/lua_api_meta.json`）

## `character.camera_pose(id: i64, distance: Option<f32>, height: Option<f32>, yaw_offset: Option<f32>, pitch: Option<f32>)`

> 绑定：`engine/crates/rustlua-physics/src/character_lua.rs:193`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

给出第三人称相机姿态：按角色脚底、yaw 与给定距离/俯仰算出相机位置和注视点；仍由脚本调用 `camera.set`，相机模型不反向依赖角色。
- 参数：`id`；`distance` 默认 6；`height` 默认 1.2；`yaw_offset` 默认 0；`pitch` 默认 0.35（弧度）。
- 返回：`{px,py,pz,tx,ty,tz,yaw,distance}`。
- 失败：实体没有控制器、距离非正或数值非有限。
- 示例：`local p = character.camera_pose(id, 6.5, 1.4); camera.set(cam, p.px,p.py,p.pz, p.tx,p.ty,p.tz)`

## `character.events()`

> 绑定：`engine/crates/rustlua-physics/src/character_lua.rs:261`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

取走本次固定步角色 sweep 产生的碰撞事件（取走即清）。每条含 `entity`、`other`（0 表示无实体）、法线 `nx/ny/nz`；实体 `on_collision` 另有独立队列，轮询这里不会饿死回调。
- 参数：无。
- 返回：数组。
- 失败：无（无事件返回空数组）。
- 示例：`for _, hit in ipairs(character.events()) do ... end`

## `character.get_enabled(id: i64)`

> 绑定：`engine/crates/rustlua-physics/src/character_lua.rs:135`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

读取角色电机是否启用。
- 参数：`id`。
- 返回：布尔。
- 失败：实体没有控制器。
- 示例：`local on = character.get_enabled(id)`

## `character.jump(id: i64)`

> 绑定：`engine/crates/rustlua-physics/src/character_lua.rs:105`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

请求下一固定步起跳。只有 `grounded=true` 时生效；命令是一次性的，不要求松开再按。
- 参数：`id`。
- 返回：`true`。
- 失败：实体没有控制器。
- 示例：`if input.just_pressed("space") then character.jump(id) end`

## `character.look(id: i64, yaw: f32)`

> 绑定：`engine/crates/rustlua-physics/src/character_lua.rs:90`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

设置角色朝向（弧度，绕 +Y）。下一固定步按 `turn_speed` 最短弧转过去；不调用则朝移动方向。
- 参数：`id`、`yaw`。
- 返回：`true`。
- 失败：实体没有控制器或 `yaw` 非有限。
- 示例：`character.look(id, math.pi)`

## `character.set_enabled(id: i64, enabled: bool)`

> 绑定：`engine/crates/rustlua-physics/src/character_lua.rs:118`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

启用/挂起角色电机。挂起会清空移动、跳跃与朝向命令，但保留物理胶囊。
- 参数：`id`、`enabled`。
- 返回：`true`。
- 失败：实体没有控制器。
- 示例：`character.set_enabled(id, false)`

## `character.set_move(id: i64, x: f32, z: f32, sprint: Option<bool>, enabled: Option<bool>)`

> 绑定：`engine/crates/rustlua-physics/src/character_lua.rs:65`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

设置世界空间 XZ 移动方向（`x`/`z` 会被夹到单位长度）。方向是**保持式**：设置一次后每个固定步都按它移动，直到调用 `character.stop`（或传 0,0）改掉。
- 参数：`id` 实体；`x`/`z` 方向分量；`sprint` 是否加速；`enabled` 可选开关。
- 返回：`true`。
- 失败：实体没有 `CharacterController3d`、非有限数值。
- 示例：`character.set_move(id, 1, 0, input.is_down("shiftleft"))`

## `character.state(id: i64)`

> 绑定：`engine/crates/rustlua-physics/src/character_lua.rs:151`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

读取角色状态：位置、yaw、竖直速度、是否着地、是否启用、胶囊半径与总高。
- 参数：`id`。
- 返回：`{x,y,z,yaw,velocity_y,grounded,enabled,radius,height}`。
- 失败：实体没有控制器。
- 示例：`local s = character.state(id); if s.grounded then ... end`

## `character.stop(id: i64)`

> 绑定：`engine/crates/rustlua-physics/src/character_lua.rs:114`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

停止水平移动：清空保持式方向与加速标记，保留竖直速度与是否着地；跳跃/朝向命令一并清掉。
- 参数：`id`。
- 返回：`true`。
- 失败：实体没有 `CharacterController3d`。
- 示例：`character.stop(id)`

## `character.teleport(id: i64, x: f32, y: f32, z: f32)`

> 绑定：`engine/crates/rustlua-physics/src/character_lua.rs:243`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

把角色脚底瞬移到世界坐标，并清除着地状态；下一次 sweep 重新判定地面。
- 参数：`id`、`x`、`y`、`z`。
- 返回：`true`。
- 失败：实体没有角色胶囊或坐标非有限。
- 示例：`character.teleport(id, 0, 2, 0)`
