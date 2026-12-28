# Lua 模块 `ui`

> 运行期 API 面基线里本模块有 59 个函数。本页由 `scripts/docgen/gen-lua-api-docs.js` 生成：
> **函数清单与标题里的签名**不要手改；在每个小节里把
> `TODO(文档桩)` 换成真实说明即可，再生成会保留已补的内容。

<!-- 以上为自动生成头，以下第一段散文是模块说明（再生成时保留） -->

> 稳定性：`stable`（每条 API 的分级见 `api_surface_snapshot/lua_api_meta.json`）

## `ui.anchor(id: String, ax: f32, ay: f32, dx: Option<f32>, dy: Option<f32>, space: Option<String>)`

> 绑定：`engine/crates/rustlua-ui/src/ui_layout_lua.rs:18`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

给动态 UI 元素设置归一化视口锚点，使同一套界面在不同分辨率下贴边/居中不错位（G04）。调用后元素的坐标按锚点解释，`dx/dy` 是相对锚点的偏移；不改变已设的 `layer/order`。作用于同 id 的文本、条、面板、图片、网格。

- 参数：`id` 动态元素 id；`ax/ay` 归一化锚点 `0..=1`（`0,0` 左上、`1,1` 右下、`0.5,0.5` 居中）；`dx/dy` 可选设计像素偏移，缺省 `0`；`space` 可选 `"canvas"`（默认，位置与尺寸按 `viewport/reference` 缩放）或 `"screen"`（1:1 原始像素）。
- 返回：`true` 表示至少更新了一个同 id 元素，`false` 表示 id 不存在。
- 失败：`ax/ay` 非有限或超出 `0..=1`、`dx/dy` 非有限、`space` 非 `canvas/screen` 时抛 `api_error`。
- 示例：`ui.panel("card", 0, 0, 360, 120, 1, 1, 1, 1); ui.anchor("card", 0.5, 1.0, 0, -20)` —— 卡片贴底居中、距底 20 设计像素。

## `ui.bar(id: String, x: f32, y: f32, width: f32, height: f32, ratio: f32, r: f32, g: f32, b: f32)`

> 绑定：`engine/crates/rustlua-ui/src/ui_lua.rs:131`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

TODO(文档桩)：一句话说明这个函数做什么、什么时候该用它。

- 参数：
- 返回：
- 失败：
- 示例：

## `ui.circle(id: String, cx: f32, cy: f32, radius: f32, r: f32, g: f32, b: f32, a: f32)`

> 绑定：`engine/crates/rustlua-ui/src/ui_panel_lua.rs:151`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

TODO(文档桩)：一句话说明这个函数做什么、什么时候该用它。

- 参数：
- 返回：
- 失败：
- 示例：

## `ui.clear(id: String)`

> 绑定：`engine/crates/rustlua-ui/src/ui_panel_lua.rs:487`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

TODO(文档桩)：一句话说明这个函数做什么、什么时候该用它。

- 参数：
- 返回：
- 失败：
- 示例：

## `ui.drag_active()`

> 绑定：`engine/crates/rustlua-ui/src/ui_panel_lua.rs:541`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

TODO(文档桩)：一句话说明这个函数做什么、什么时候该用它。

- 参数：
- 返回：
- 失败：
- 示例：

## `ui.drag_begin(id: String, index: i64)`

> 绑定：`engine/crates/rustlua-ui/src/ui_panel_lua.rs:504`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

TODO(文档桩)：一句话说明这个函数做什么、什么时候该用它。

- 参数：
- 返回：
- 失败：
- 示例：

## `ui.drag_cancel()`

> 绑定：`engine/crates/rustlua-ui/src/ui_panel_lua.rs:555`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

TODO(文档桩)：一句话说明这个函数做什么、什么时候该用它。

- 参数：
- 返回：
- 失败：
- 示例：

## `ui.drag_end(id: String, index: i64)`

> 绑定：`engine/crates/rustlua-ui/src/ui_panel_lua.rs:522`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

TODO(文档桩)：一句话说明这个函数做什么、什么时候该用它。

- 参数：
- 返回：
- 失败：
- 示例：

## `ui.focus_close(id: String)`

> 绑定：`engine/crates/rustlua-ui/src/lua_nav.rs:86`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

TODO(文档桩)：一句话说明这个函数做什么、什么时候该用它。

- 参数：
- 返回：
- 失败：
- 示例：

## `ui.focus_count(id: String)`

> 绑定：`engine/crates/rustlua-ui/src/lua_nav.rs:93`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

TODO(文档桩)：一句话说明这个函数做什么、什么时候该用它。

- 参数：
- 返回：
- 失败：
- 示例：

## `ui.focus_cycle(id: String, forward: Option<bool>)`

> 绑定：`engine/crates/rustlua-ui/src/lua_nav.rs:158`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

TODO(文档桩)：一句话说明这个函数做什么、什么时候该用它。

- 参数：
- 返回：
- 失败：
- 示例：

## `ui.focus_index(id: String)`

> 绑定：`engine/crates/rustlua-ui/src/lua_nav.rs:117`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

TODO(文档桩)：一句话说明这个函数做什么、什么时候该用它。

- 参数：
- 返回：
- 失败：
- 示例：

## `ui.focus_move(id: String, direction: String)`

> 绑定：`engine/crates/rustlua-ui/src/lua_nav.rs:132`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

TODO(文档桩)：一句话说明这个函数做什么、什么时候该用它。

- 参数：
- 返回：
- 失败：
- 示例：

## `ui.focus_open(id: String, count: i64, columns: Option<i64>)`

> 绑定：`engine/crates/rustlua-ui/src/lua_nav.rs:60`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

TODO(文档桩)：一句话说明这个函数做什么、什么时候该用它。

- 参数：
- 返回：
- 失败：
- 示例：

## `ui.focus_select(id: String, index: i64)`

> 绑定：`engine/crates/rustlua-ui/src/lua_nav.rs:103`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

TODO(文档桩)：一句话说明这个函数做什么、什么时候该用它。

- 参数：
- 返回：
- 失败：
- 示例：

## `ui.get(id: String)`

> 绑定：`engine/crates/rustlua-ui/src/ui_lua.rs:224`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

TODO(文档桩)：一句话说明这个函数做什么、什么时候该用它。

- 参数：
- 返回：
- 失败：
- 示例：

## `ui.grid(id: String, x: f32, y: f32, columns: i64, rows: i64, cell_size: f32, gap: f32)`

> 绑定：`engine/crates/rustlua-ui/src/ui_panel_lua.rs:257`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

TODO(文档桩)：一句话说明这个函数做什么、什么时候该用它。

- 参数：
- 返回：
- 失败：
- 示例：

## `ui.grid_cell(id: String, index: i64, texture: Option<String>, r: f32, g: f32, b: f32, a: f32)`

> 绑定：`engine/crates/rustlua-ui/src/ui_panel_lua.rs:303`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

TODO(文档桩)：一句话说明这个函数做什么、什么时候该用它。

- 参数：
- 返回：
- 失败：
- 示例：

## `ui.grid_clear(id: String)`

> 绑定：`engine/crates/rustlua-ui/src/ui_panel_lua.rs:335`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

TODO(文档桩)：一句话说明这个函数做什么、什么时候该用它。

- 参数：
- 返回：
- 失败：
- 示例：

## `ui.grid_hit(id: String, x: f32, y: f32)`

> 绑定：`engine/crates/rustlua-ui/src/ui_panel_lua.rs:350`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

TODO(文档桩)：一句话说明这个函数做什么、什么时候该用它。

- 参数：
- 返回：
- 失败：
- 示例：

## `ui.hide(id: String)`

> 绑定：`engine/crates/rustlua-ui/src/ui_lua.rs:181`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

TODO(文档桩)：一句话说明这个函数做什么、什么时候该用它。

- 参数：
- 返回：
- 失败：
- 示例：

## `ui.image(id: String, x: f32, y: f32, width: f32, height: f32, texture: String, r: f32, g: f32, b: f32, slice: Option<String>)`

> 绑定：`engine/crates/rustlua-ui/src/ui_panel_lua.rs:172`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

按 id 新增/覆盖一张屏幕空间的动态贴图，用来画会随状态变化的图标、条、框与卡面。同一 id 重复调用
改的是同一张图；不同图片之间按 id 字典序绘制，整层动态图片画在 `ui.panel` 之上。

- 参数：
  - `id`：图片 id，全局唯一。
  - `x, y, width, height`：左上角与尺寸，设计像素，必须有限且为正。
  - `texture`：工程内贴图路径，如 `assets/textures/ui/top_bar.png`。
  - `r, g, b`：0–1 的乘法着色（白色 `1, 1, 1` 保持原色）。
  - `slice`：可选九宫格边距字符串，两种写法：
    - 4 个数 `"l,r,t,b"`：纹理像素边距，同时用作目标边框（旧口径，适合贴图尺寸与显示尺寸
      接近的像素风皮肤）。
    - 8 个数 `"l,r,t,b,dl,dr,dt,db"`：前 4 个是纹理像素（切在贴图边框内沿），后 4 个是目标
      设计像素（边框在屏上的宽度）。贴图远大于显示尺寸时必须用这种写法——例如 1024×432 的
      皮肤只显示 34–58 px 高，源边距直接当目标边距会把整条吃成金边。
    - 目标尺寸必须大于目标边框之和（`width > dl+dr`、`height > dt+db`），否则中间格被压成 0，
      只剩两条边。传 `nil`、空串或非法字符串则退化为普通拉伸四边形，不报错。
- 返回：无。
- 失败：`x/y/width/height` 非有限或非正时报 Lua 错误
  `ui.image rect must be finite and positive`。
- 示例：
  ```lua
  -- 顶部状态条：1024×432 皮肤，贴图边框 140/140/120/120，屏上边框 95/95/16/16
  ui.image("top_bar", 12, 10, 696, 58, "assets/textures/ui/top_bar.png", 1, 1, 1,
           "140,140,120,120,95,95,16,16")
  -- 卡面按原比例普通拉伸
  ui.image("card0", 16, 1000, 128, 248, "assets/textures/cards/knight.png", 1, 1, 1)
  ```

## `ui.image_get(id: String)`

> 绑定：`engine/crates/rustlua-ui/src/ui_panel_lua.rs:223`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

TODO(文档桩)：一句话说明这个函数做什么、什么时候该用它。

- 参数：
- 返回：
- 失败：
- 示例：

## `ui.layer(id: String, layer: i64, order: Option<i64>)`

> 绑定：`engine/crates/rustlua-ui/src/ui_layout_lua.rs:80`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

设置动态 UI 元素在其 `RenderLayer` 桶（`ScreenUI` 或 G09 的 `WorldUI`）内的显式绘制子序，用于卡面「底框 → 立绘 → 描边 → 图标 → 文字」这类跨类型叠放（G06）。不新增渲染 pass、不改 `RenderPlan` 规范顺序；`layer` 越大越后画；同 `layer` 先按旧五类顺序（panel → image → grid → bar → text），再按 `order`，最后按 id 字典序。不改变已设的 `anchor/space`。

- 参数：`id` 动态元素 id；`layer` 显式层级（i32 范围，默认 `0`）；`order` 同层附加次序（i32 范围，默认 `0`）。
- 返回：`true` 表示至少更新了一个同 id 元素，`false` 表示 id 不存在。
- 失败：`layer/order` 超出 i32 范围时抛 `api_error`。
- 示例：`ui.panel("card", 0, 0, 200, 80, 1, 1, 1, 1); ui.text_at("card", 8, 8, "HP", 1, 14); ui.layer("card", 5)` —— 让面板整体压在别的 UI 之上。

## `ui.measure_text(text: String, size: Option<f32>)`

> 绑定：`engine/crates/rustlua-scripting/src/script/api/ui_measure.rs:19`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

TODO(文档桩)：一句话说明这个函数做什么、什么时候该用它。

- 参数：
- 返回：
- 失败：
- 示例：

## `ui.modal(id: String, x: f32, y: f32, width: f32, height: f32, title: String)`

> 绑定：`engine/crates/rustlua-ui/src/ui_panel_lua.rs:423`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

TODO(文档桩)：一句话说明这个函数做什么、什么时候该用它。

- 参数：
- 返回：
- 失败：
- 示例：

## `ui.modal_hide(id: String)`

> 绑定：`engine/crates/rustlua-ui/src/ui_panel_lua.rs:473`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

TODO(文档桩)：一句话说明这个函数做什么、什么时候该用它。

- 参数：
- 返回：
- 失败：
- 示例：

## `ui.modal_show(id: String)`

> 绑定：`engine/crates/rustlua-ui/src/ui_panel_lua.rs:459`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

TODO(文档桩)：一句话说明这个函数做什么、什么时候该用它。

- 参数：
- 返回：
- 失败：
- 示例：

## `ui.nav_stack(command: Table)`

> 绑定：`engine/crates/rustlua-ui/src/lua_advanced.rs:415`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

页面导航栈与模态遮罩。返回键语义固定：先关最上层模态，再弹出一页，根页不响应返回；
弹出时把进入该页前记下的焦点 id 交回调用方，避免返回后焦点落空。

- 参数：命令表 `{ op=… }`。`open{root=名字}` 建栈并返回页深；`state` 读状态；
  `push{page, restore_focus?}` 压页；`modal{id, restore_focus?}` 压模态（不增加页深）；
  `back` 返回 `{kind="modal"|"page"|"root"|"empty", id/page?, focus?}`；
  `close_modal{id}` 按 id 关模态，返回要恢复的焦点（无则 `-1`）。
- 返回：`open` 为页深整数；`push`/`modal` 为最新状态表
  `{depth, current, modal, accepts_input}`（有模态时 `accepts_input=false`）；
  `state` 为状态表；`back` 为结果表；未初始化时读操作返回 `nil`。
- 失败：缺少 `op`/`root`/`page`/`id`、未知 op、`close_modal` 指向不存在的模态时报错。
- 示例：`ui.nav_stack{ op="open", root="title" }`、
  `ui.nav_stack{ op="push", page="bag", restore_focus=7 }`、
  `local out = ui.nav_stack{ op="back" }`

## `ui.panel(id: String, x: f32, y: f32, width: f32, height: f32, r: f32, g: f32, b: f32, a: f32)`

> 绑定：`engine/crates/rustlua-ui/src/ui_panel_lua.rs:113`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

TODO(文档桩)：一句话说明这个函数做什么、什么时候该用它。

- 参数：
- 返回：
- 失败：
- 示例：

## `ui.panel_get(id: String)`

> 绑定：`engine/crates/rustlua-ui/src/ui_panel_lua.rs:84`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

TODO(文档桩)：一句话说明这个函数做什么、什么时候该用它。

- 参数：
- 返回：
- 失败：
- 示例：

## `ui.progress(id: i64, value: Option<f32>)`

> 绑定：`engine/crates/rustlua-ui/src/ui_controls_lua.rs:97`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

读写 `Progress` 组件的进度值；进度条是**只读展示型控件**，指针与键盘不会改它。
脚本写值后，宿主在下一帧按新值重写填充条矩形。

- 参数：`id`：`entity.find` 拿到的实体句柄；`value`：可选，新进度值（越界夹到
  `min..=max`，默认 `0..=1`）。
- 返回：当前值（number）；实体没有 `Progress` 时读返回 `nil`。
- 失败：`id` 非法或实体已销毁；给没有 `Progress` 的实体写值；`value` 不是有限数。
- 示例：`local bar = entity.find("HealthBar")`、
  `ui.progress(bar, 0.5)` → `0.5`、`ui.progress(bar)` → `0.5`

## `ui.render_layer(id: String, layer: String)`

> 绑定：`engine/crates/rustlua-ui/src/ui_layout_lua.rs:124`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

把动态 UI 元素放进指定的 2D 叠加桶：`"screen_ui"`（默认，最顶层）或 `"world_ui"`（世界内容之后、叠加调试/HUD 与屏幕 UI 之前），用于跟随角色的血条 / 名字牌 / 伤害数字（G09）。只改 `render_layer`，不改 `space/anchor/layer/order`；不新增渲染 pass，两个桶共用同一条 2D 管线与顶点缓冲，**都不参与深度测试**，所以 `world_ui` 不等于能被 3D 世界精灵按深度遮挡（见 docs/82 G12）。作用于同 id 的文本、条、面板、图片、网格。

- 参数：`id` 动态元素 id；`layer` 只能是 `"world_ui"` 或 `"screen_ui"`。
- 返回：`true` 表示至少更新了一个同 id 元素，`false` 表示 id 不存在。
- 失败：`layer` 不是上述两个值时抛 `api_error`。
- 示例：`ui.bar("hp", 0, 0, 64, 8, 1, 1, 0, 0); ui.render_layer("hp", "world_ui")` —— 血条不再整层压在 HUD 之上，HUD 可以盖住它。

## `ui.rich_text(text: String)`

> 绑定：`engine/crates/rustlua-ui/src/lua_advanced.rs:292`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

解析受限富文本。只认 `<b>`、`<color=#rrggbb>`、`<icon=name>`、`<br/>` 四种标签；
其余尖括号内容按字面量保留并记入 `unsupported`，外部文本不能借标签改变排版或执行指令。

- 参数：`text` —— 待解析的富文本源串。
- 返回：`{plain, lines, spans, unsupported}`。`spans` 每项为
  `{text, bold, color, icon, line_break}`（`icon` 非空时 `text` 为空，表示图标占位）；
  `plain` 是去掉标签后的纯文本，供朗读与宽度估算。
- 失败：不因未闭合或未知标签报错（标签原样保留），仅类型不符时报错。
- 示例：`local r = ui.rich_text("<b>金币</b> <color=#ffcc00>+12</color><br/><icon=coin>")`

## `ui.scene_text_visible(name: String, visible: Option<bool>)`

> 绑定：`engine/crates/rustlua-ui/src/ui_lua.rs:208`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

TODO(文档桩)：一句话说明这个函数做什么、什么时候该用它。

- 参数：
- 返回：
- 失败：
- 示例：

## `ui.scroll_by(id: String, delta: f32)`

> 绑定：`engine/crates/rustlua-ui/src/lua_nav.rs:217`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

TODO(文档桩)：一句话说明这个函数做什么、什么时候该用它。

- 参数：
- 返回：
- 失败：
- 示例：

## `ui.scroll_close(id: String)`

> 绑定：`engine/crates/rustlua-ui/src/lua_nav.rs:183`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

TODO(文档桩)：一句话说明这个函数做什么、什么时候该用它。

- 参数：
- 返回：
- 失败：
- 示例：

## `ui.scroll_extents(id: String, viewport: f32, content: f32)`

> 绑定：`engine/crates/rustlua-ui/src/lua_nav.rs:190`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

TODO(文档桩)：一句话说明这个函数做什么、什么时候该用它。

- 参数：
- 返回：
- 失败：
- 示例：

## `ui.scroll_lines(id: String, lines: f32, line_height: f32)`

> 绑定：`engine/crates/rustlua-ui/src/lua_nav.rs:226`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

TODO(文档桩)：一句话说明这个函数做什么、什么时候该用它。

- 参数：
- 返回：
- 失败：
- 示例：

## `ui.scroll_max(id: String)`

> 绑定：`engine/crates/rustlua-ui/src/lua_nav.rs:207`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

TODO(文档桩)：一句话说明这个函数做什么、什么时候该用它。

- 参数：
- 返回：
- 失败：
- 示例：

## `ui.scroll_offset(id: String)`

> 绑定：`engine/crates/rustlua-ui/src/lua_nav.rs:200`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

TODO(文档桩)：一句话说明这个函数做什么、什么时候该用它。

- 参数：
- 返回：
- 失败：
- 示例：

## `ui.scroll_open(id: String, viewport: f32, content: f32)`

> 绑定：`engine/crates/rustlua-ui/src/lua_nav.rs:173`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

TODO(文档桩)：一句话说明这个函数做什么、什么时候该用它。

- 参数：
- 返回：
- 失败：
- 示例：

## `ui.scroll_page(id: String, pages: f32)`

> 绑定：`engine/crates/rustlua-ui/src/lua_nav.rs:235`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

TODO(文档桩)：一句话说明这个函数做什么、什么时候该用它。

- 参数：
- 返回：
- 失败：
- 示例：

## `ui.scroll_to_visible(id: String, item_top: f32, item_height: f32)`

> 绑定：`engine/crates/rustlua-ui/src/lua_nav.rs:244`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

TODO(文档桩)：一句话说明这个函数做什么、什么时候该用它。

- 参数：
- 返回：
- 失败：
- 示例：

## `ui.scroll_visible(id: String)`

> 绑定：`engine/crates/rustlua-ui/src/lua_nav.rs:253`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

TODO(文档桩)：一句话说明这个函数做什么、什么时候该用它。

- 参数：
- 返回：
- 失败：
- 示例：

## `ui.scrollbar(id: i64, value: Option<f32>)`

> 绑定：`engine/crates/rustlua-ui/src/ui_controls_lua.rs:117`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

读写 `ScrollBar` 组件的 0..=1 滚动位置；滑块长度由组件的 `size` 决定。
宿主按 `value × 剩余行程` 重写手柄矩形——拖拽、键盘与脚本写值共用同一个值。

- 参数：`id`：`entity.find` 拿到的实体句柄；`value`：可选，新位置（越界夹到 `0..=1`）。
- 返回：当前值（number）；实体没有 `Scrollbar` 时读返回 `nil`。
- 失败：`id` 非法或实体已销毁；给没有 `Scrollbar` 的实体写值；`value` 不是有限数。
- 示例：`local bar = entity.find("ListScroll")`、
  `ui.scrollbar(bar, 0.3)`、`ui.scrollbar(bar)`

## `ui.show(id: String)`

> 绑定：`engine/crates/rustlua-ui/src/ui_lua.rs:161`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

TODO(文档桩)：一句话说明这个函数做什么、什么时候该用它。

- 参数：
- 返回：
- 失败：
- 示例：

## `ui.slider(id: i64, value: Option<f32>)`

> 绑定：`engine/crates/rustlua-ui/src/ui_controls_lua.rs:77`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

读写 `Slider` 组件值；写入先夹到 `min..=max`，`whole_numbers` 为真时再吸附到最近整数。
宿主按新值重写填充条与滑块矩形，与鼠标拖拽、方向键改值走同一套换算。

- 参数：`id`：`entity.find` 拿到的实体句柄；`value`：可选，新值。
- 返回：当前值（number）；实体没有 `Slider` 时读返回 `nil`。
- 失败：`id` 非法或实体已销毁；给没有 `Slider` 的实体写值；`value` 不是有限数。
- 示例：`local volume = entity.find("Volume")`、
  `ui.slider(volume, 0.25)`、`ui.slider(volume)`

## `ui.text(id: String, text: String)`

> 绑定：`engine/crates/rustlua-ui/src/ui_lua.rs:77`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

TODO(文档桩)：一句话说明这个函数做什么、什么时候该用它。

- 参数：
- 返回：
- 失败：
- 示例：

## `ui.text_at(id: String, x: f32, y: f32, text: String, scale: Option<f32>, font_size: Option<f32>, align: Option<String>)`

> 绑定：`engine/crates/rustlua-ui/src/ui_lua.rs:96`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

在指定屏幕坐标绘制动态文本，第 7 参可选水平对齐（G05）：Rust 侧用与渲染同一条后端判定路径的 measure 平移字形起点，`center`/`right` 随文本长度变化自动贴合，无需脚本每帧先 `ui.measure_text` 再手算 x。

- 参数：`id` 文本 id；`x/y` 起点坐标（受 `ui.anchor` 设置锚点/坐标系约束）；`text` 文本内容；`scale` 可选字形缩放（缺省 `1.0`）；`font_size` 可选像素字号（优先于 `scale`）；`align` 可选 `"left"`（默认）/ `"center"` / `"right"`。
- 返回：无。
- 失败：`align` 非 `left/center/right` 时抛 `api_error`，不写入文本。
- 示例：`ui.text_at("score", 700, 20, "12345", 1.0, 18, "right")` —— 数值右对齐到 x=700。

## `ui.text_get(id: String)`

> 绑定：`engine/crates/rustlua-ui/src/ui_lua.rs:238`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

TODO(文档桩)：一句话说明这个函数做什么、什么时候该用它。

- 参数：
- 返回：
- 失败：
- 示例：

## `ui.text_input(command: Table)`

> 绑定：`engine/crates/rustlua-ui/src/lua_advanced.rs:304`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

文本输入状态与 IME 最小支持。光标/选区都以**字符**下标表示（不是字节），中文与 emoji
不会被切半；预编辑文本单独存放，提交时才落正文。

- 参数：命令表 `{ op=… }`。`open{id, text?}` 建输入并聚焦，返回光标位置；
  `close{id}`；`state{id}`；`edit{id, action, value?/index?}`，`action` 取
  `insert/backspace/delete/left/right/home/end/select_all/set_cursor/focus/blur`；
  `composition{id, action=begin|update|commit|cancel, value?}`；
  `policy{host=desktop|web|wechat, bridge?}` 查询该宿主的输入后端与能力。
- 返回：`open` 为光标整数；`edit`/`composition` 为状态表
  `{text, cursor, selection, focused, composition, committed?}`；`policy` 为
  `{backend, supports_selection, note}`；未登记的 id 返回 `nil`。
- 失败：缺少 `op`/`id`/`action`、未知 op 或 action、`set_cursor` 传负数时报错。
- 示例：`ui.text_input{ id="name", op="open", text="角色" }`、
  `ui.text_input{ id="name", op="edit", action="insert", value="名" }`、
  `local p = ui.text_input{ op="policy", host="wechat", bridge=false }`

## `ui.toggle(id: i64, value: Option<bool>)`

> 绑定：`engine/crates/rustlua-ui/src/ui_controls_lua.rs:52`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

读写 `Toggle` 组件状态；写入走单选组语义，`group` 非空且置 `true` 时会关掉同组其他开关。
每个真正变化的实体各发一次 `value_changed`。

- 参数：`id`：`entity.find` 拿到的实体句柄；`value`：可选，新状态。
- 返回：写/读之后的状态（boolean）；实体没有 `Toggle` 时读返回 `nil`。
- 失败：`id` 非法或实体已销毁；给没有 `Toggle` 的实体写值。
- 示例：`local sound = entity.find("Sound")`、
  `ui.toggle(sound, false)` → `false`、`ui.toggle(sound)` → `false`

## `ui.tooltip(id: String, x: f32, y: f32, text: String, width: f32, height: f32)`

> 绑定：`engine/crates/rustlua-ui/src/ui_panel_lua.rs:373`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

TODO(文档桩)：一句话说明这个函数做什么、什么时候该用它。

- 参数：
- 返回：
- 失败：
- 示例：

## `ui.tooltip_hide(id: String)`

> 绑定：`engine/crates/rustlua-ui/src/ui_panel_lua.rs:409`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

TODO(文档桩)：一句话说明这个函数做什么、什么时候该用它。

- 参数：
- 返回：
- 失败：
- 示例：

## `ui.view_model(path: String)`

> 绑定：`engine/crates/rustlua-ui/src/ui_lua.rs:285`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

TODO(文档桩)：一句话说明这个函数做什么、什么时候该用它。

- 参数：
- 返回：
- 失败：
- 示例：

## `ui.view_model_clear(path: Option<String>)`

> 绑定：`engine/crates/rustlua-ui/src/ui_lua.rs:299`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

TODO(文档桩)：一句话说明这个函数做什么、什么时候该用它。

- 参数：
- 返回：
- 失败：
- 示例：

## `ui.view_model_set(path: String, value: Value)`

> 绑定：`engine/crates/rustlua-ui/src/ui_lua.rs:272`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

TODO(文档桩)：一句话说明这个函数做什么、什么时候该用它。

- 参数：
- 返回：
- 失败：
- 示例：

## `ui.virtual_list(command: Table)`

> 绑定：`engine/crates/rustlua-ui/src/lua_advanced.rs:173`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

虚拟列表：把上千项按固定行高映射成「可见窗口 + 有限槽位」。布局只绑定窗口内的行，
滚出窗口的 key 释放回槽位池，key 稳定时同一项始终复用自己的槽位。

- 参数：命令表 `{ op=… }`。`open{id, total, viewport, item_height, spacing?, overscan?}`
  （`item_height > 0`，`viewport/spacing >= 0`，`overscan` 默认 2、上限 64）；
  `close{id}`；`scroll{id, delta}`；`scroll_to{id, index}`；`window{id}`；
  `bind{id, keys?}`（`keys` 提供时必须与可见行数等长）。
- 返回：`open`/`window` 为 `{start, end, offset, total_height}`（`end` 为开区间）；
  `scroll` 为实际位移；`scroll_to` 为是否发生滚动；`bind` 为行数组，每行
  `{index, key, slot, x, y, content_y, width, height}`（`y` 已减去窗口偏移）。
  未登记的 id 返回 `nil`。
- 失败：缺少 `op`/`id`、`item_height` 非正、`viewport`/`spacing` 为负、`keys` 长度不匹配、
  未知 op 时报错。
- 示例：`ui.virtual_list{ id="bag", op="open", total=1000, viewport=200, item_height=20 }`、
  `local rows = ui.virtual_list{ id="bag", op="bind" }`
