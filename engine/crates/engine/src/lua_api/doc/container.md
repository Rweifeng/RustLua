# Lua 模块 `container`

> 运行期 API 面基线里本模块有 4 个函数。本页由 `scripts/docgen/gen-lua-api-docs.js` 生成：
> **函数清单与标题里的签名**不要手改；在每个小节里把
> `TODO(文档桩)` 换成真实说明即可，再生成会保留已补的内容。

<!-- 以上为自动生成头，以下第一段散文是模块说明（再生成时保留） -->

> 稳定性：`deprecated`（每条 API 的分级见 `api_surface_snapshot/lua_api_meta.json`）

> 弃用：移除版本 `0.2`；无直接替代：容器绑定由项目层用 inv + 实体映射自行实现，没有同名替代 API
> 说明：把实体 ID 关联为箱子背包并与玩家背包互转；出货工程 0 静态调用点（2026-10-20 审计）

## `container.close(entity_id: i64)`

> 绑定：`engine/crates/rustlua-gameplay/src/inventory_lua.rs:361`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

TODO(文档桩)：一句话说明这个函数做什么、什么时候该用它。

- 参数：
- 返回：
- 失败：
- 示例：

## `container.get(entity_id: i64)`

> 绑定：`engine/crates/rustlua-gameplay/src/inventory_lua.rs:352`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

TODO(文档桩)：一句话说明这个函数做什么、什么时候该用它。

- 参数：
- 返回：
- 失败：
- 示例：

## `container.move(entity_id: i64, from_index: i64, to_id: String, to_index: i64)`

> 绑定：`engine/crates/rustlua-gameplay/src/inventory_lua.rs:369`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

TODO(文档桩)：一句话说明这个函数做什么、什么时候该用它。

- 参数：
- 返回：
- 失败：
- 示例：

## `container.open(entity_id: i64, capacity: Option<i64>)`

> 绑定：`engine/crates/rustlua-gameplay/src/inventory_lua.rs:342`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

TODO(文档桩)：一句话说明这个函数做什么、什么时候该用它。

- 参数：
- 返回：
- 失败：
- 示例：
