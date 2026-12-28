# Lua 模块 `entity`

> 运行期 API 面基线里本模块有 10 个函数。本页由 `scripts/docgen/gen-lua-api-docs.js` 生成：
> **函数清单与标题里的签名**不要手改；在每个小节里把
> `TODO(文档桩)` 换成真实说明即可，再生成会保留已补的内容。

<!-- 以上为自动生成头，以下第一段散文是模块说明（再生成时保留） -->

> 稳定性：`stable`（每条 API 的分级见 `api_surface_snapshot/lua_api_meta.json`）

## `entity.destroy(id: i64)`

> 绑定：`engine/crates/rustlua-ecs/src/entity_lua.rs:248`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

TODO(文档桩)：一句话说明这个函数做什么、什么时候该用它。

- 参数：
- 返回：
- 失败：
- 示例：

## `entity.find(name: String)`

> 绑定：`engine/crates/rustlua-ecs/src/entity_lua.rs:190`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

TODO(文档桩)：一句话说明这个函数做什么、什么时候该用它。

- 参数：
- 返回：
- 失败：
- 示例：

## `entity.find_id(persist_id: String)`

> 绑定：`engine/crates/rustlua-ecs/src/entity_lua.rs:207`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

TODO(文档桩)：一句话说明这个函数做什么、什么时候该用它。

- 参数：
- 返回：
- 失败：
- 示例：

## `entity.is_alive(id: i64)`

> 绑定：`engine/crates/rustlua-ecs/src/entity_lua.rs:235`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

TODO(文档桩)：一句话说明这个函数做什么、什么时候该用它。

- 参数：
- 返回：
- 失败：
- 示例：

## `entity.persist_id(id: i64)`

> 绑定：`engine/crates/rustlua-ecs/src/entity_lua.rs:219`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

TODO(文档桩)：一句话说明这个函数做什么、什么时候该用它。

- 参数：
- 返回：
- 失败：
- 示例：

## `entity.remove_component(id: i64, name: String)`

> 绑定：`engine/crates/rustlua-ecs/src/entity_lua.rs:285`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

运行期移除实体上的一个组件（G02）。只有组合根显式登记过 remover 的组件才能移除
（当前为 `Active`、`Camera`、`Visibility`、`SpineSkeleton`）；未登记者明确报错，不静默成功。

- 参数：`id` 为活实体句柄；`name` 为组件名（非空）。
- 返回：`true`。
- 失败：非法/已销毁句柄、空组件名、或 `component has no runtime remover: <name>` 时返回 `api_error`。
- 示例：`entity.remove_component(id, 'Visibility')`

## `entity.set_active(id: i64, active: bool)`

> 绑定：`engine/crates/rustlua-ecs/src/entity_lua.rs:304`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

切换实体的激活/显隐状态（G10）：写入 `Active` 组件，`false` 时该实体从所有渲染视图的提取中隐藏；
缺 `Active` 组件的实体默认激活。物理与脚本确定性步序不受影响。

- 参数：`id` 为活实体句柄；`active` 为是否激活。
- 返回：`true`。
- 失败：非法/已销毁句柄返回 `api_error`。
- 示例：`entity.set_active(id, false)`

## `entity.set_component(id: i64, name: String, value: String)`

> 绑定：`engine/crates/rustlua-ecs/src/entity_lua.rs:268`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

运行期给已有实体装配或替换一个组件（G02），与 `.scene` 场景装配共用同一批 applier
和工程根解析口径，资源类组件（如 `SpineSkeleton`）支持相对路径。

- 参数：`id` 为活实体句柄；`name` 为已注册的组件名；`value` 为组件串（与 `.scene` 同文法）。
- 返回：`true`。
- 失败：非法句柄、空组件名、`unknown component: <name>`、或 applier 解析/装配失败时返回 `api_error`；既有组件不被破坏。
- 示例：`entity.set_component(id, 'Visibility', 'layers=0b1010')`

## `entity.set_visible(id: i64, visible: bool)`

> 绑定：`engine/crates/rustlua-ecs/src/entity_lua.rs:316`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

`entity.set_active` 的同义别名，写入同一份 `Active` 组件，用于"隐藏多余槽位"一类直觉调用（G10）。

- 参数：`id` 为活实体句柄；`visible` 为是否可见。
- 返回：`true`。
- 失败：非法/已销毁句柄返回 `api_error`。
- 示例：`entity.set_visible(id, true)`

## `entity.spawn(name: Option<String>, persist_id: Option<String>, components: Option<Value>)`

> 绑定：`engine/crates/rustlua-ecs/src/entity_lua.rs:136`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

生成一个带 `Transform` 的实体；第三参可选，用于一次性装配带组件的实体（G02），
与 `.scene` 装配走同一批 applier。前两参传 `nil` 表示不登记名字/稳定 ID。

- 参数：`name` 为可选名字（`entity.find` 查询键）；`persist_id` 为可选稳定 ID（`entity.find_id` 查询键）；`components` 为可选数组 `{ { name = '...', value = '...' }, ... }`，按组件名排序依次装配、同名以后者为准。
- 返回：Lua 侧实体句柄（整数）。
- 失败：`persist_id` 已被活实体占用、参数形状非法、或任一组件装配失败时返回 `api_error`；半装配实体连同名字/稳定 ID 账本一并回滚。
- 示例：`entity.spawn('DynamicHero', 'dyn-1', { { name = 'SpineSkeleton', value = 'data=assets/spine/spineboy.spine;animation=idle' } })`
