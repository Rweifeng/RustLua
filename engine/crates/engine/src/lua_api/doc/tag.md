# Lua 模块 `tag`

> 运行期 API 面基线里本模块有 2 个函数。本页由 `scripts/docgen/gen-lua-api-docs.js` 生成：
> **函数清单与标题里的签名**不要手改；在每个小节里把
> `TODO(文档桩)` 换成真实说明即可，再生成会保留已补的内容。

<!-- 以上为自动生成头，以下第一段散文是模块说明（再生成时保留） -->

> 稳定性：`deprecated`（每条 API 的分级见 `api_surface_snapshot/lua_api_meta.json`）

> 弃用：移除版本 `0.2`；无直接替代：标签语义改由项目层用 ECS/存档承载，没有同名替代 API
> 说明：给实体附加字符串标签；出货工程 0 静态调用点（2026-10-20 审计），保留给 game_api 与行为契约

## `tag.get(id: i64, key: String)`

> 绑定：`engine/crates/rustlua-ecs/src/entity_lua.rs:234`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

TODO(文档桩)：一句话说明这个函数做什么、什么时候该用它。

- 参数：
- 返回：
- 失败：
- 示例：

## `tag.set(id: i64, key: String, value: String)`

> 绑定：`engine/crates/rustlua-ecs/src/entity_lua.rs:248`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

TODO(文档桩)：一句话说明这个函数做什么、什么时候该用它。

- 参数：
- 返回：
- 失败：
- 示例：
