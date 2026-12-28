---@meta
-- 生成物，请勿手改：`node scripts/docgen/gen-lua-api-docs.js --surface engine/crates/rustlua-scripting/src/api_surface_snapshot/lua_api_surface_2d.json`。
-- 事实源：`lua_api_surface_2d.json`——2d 构建面的运行期基线，由快照门钉住；
-- 签名与说明同全量 `rustlua_api.d.lua`（同一份绑定源码推断），这里只裁函数集。
-- 装进工程：与全量定义二选一挂进 `.luarc.json` 的 `workspace.library`（两份同挂会互相覆盖）。

--- ui.panel_get(id) 的返回表（不存在时返回 nil）
---@class UiPanelRect
---@field x number
---@field y number
---@field width number
---@field height number
---@field r number
---@field g number
---@field b number
---@field a number
---@field visible boolean

--- ui.image_get(id) 的返回表（不存在时返回 nil）
---@class UiImageRect
---@field x number
---@field y number
---@field width number
---@field height number
---@field texture string
---@field r number
---@field g number
---@field b number

--- ui.text_get(id) 的返回表（不存在时返回 nil）
---@class UiTextRect
---@field text string
---@field x number
---@field y number
---@field scale number
---@field size number
---@field visible boolean

--- ui.measure_text(text, size) 的与渲染同口径的度量结果
---@class UiTextMetrics
---@field width number
---@field height number
---@field lines integer
---@field glyphs integer
---@field missing table
---@field missing_count integer

--- calendar.now() 的日期时间表
---@class CalendarNow
---@field absolute_day integer
---@field day integer
---@field season integer
---@field year integer
---@field minute integer

--- day.now() 的日循环时间表
---@class DayNow
---@field day integer
---@field minute integer

--- animation：运行期 API 面基线里的 13 个函数
animation = {}

---@param id integer
---@param component string
---@return any
function animation.attach(id, component) end

---@param id integer
---@return any
function animation.clips(id) end

---@param id integer
---@return any
function animation.ended(id) end

---@return any
function animation.events() end

---@param id integer
---@return any
function animation.frame(id) end

---@param id integer
---@return any
function animation.get(id) end

--- 暂停 `.anim` 时间线播放器（`AnimationPlayer`），保留当前时刻；暂停期间仍按当前时刻采样，`seek` 后的姿态会立刻生效。
---@param id integer
---@return any
function animation.pause(id) end

--- 从当前时刻恢复 `.anim` 时间线播放（清掉播放结束标记）；`autoplay=false` 的播放器需要它来起步。
---@param id integer
---@return any
function animation.play(id) end

--- 取走本帧 `.anim` 播放器触发的事件（一次性队列，取走即清）；与旧状态机的帧事件 `animation.events()` 是两条独立队列。
---@return any
function animation.player_events() end

--- 把 `.anim` 播放器定位到指定秒数：循环剪辑折回 `[0, duration)`，非循环夹到 `[0, duration]`，并清掉结束标记。
---@param id integer
---@param seconds number
---@return any
function animation.seek(id, seconds) end

---@param id integer
---@param name string
---@return any
function animation.set(id, name) end

--- 停止 `.anim` 播放并把时间归零（下一次 `play` 从片头开始），同时清掉结束标记。
---@param id integer
---@return any
function animation.stop(id) end

---@param id integer
---@return any
function animation.time(id) end

--- app：运行期 API 面基线里的 3 个函数
app = {}

--- 返回当前宿主形态的标识串，用来回答"这台设备有没有键盘"。触屏宿主必须常驻屏上摇杆与虚拟按钮，
---@return any
function app.platform() end

---@return any
function app.project_root() end

---@return any
function app.quit() end

--- asset：运行期 API 面基线里的 2 个函数
asset = {}

---@param path string
---@return any
function asset.load(path) end

---@param token string
---@return any
function asset.release(token) end

--- `load_settings` / `save_settings` 读写 `project.toml` 的 `[audio]` 段；除四路音量外，
--- audio：运行期 API 面基线里的 20 个函数
audio = {}

---@param text string
---@return any
function audio.apply_settings(text) end

---@param bus string
---@return any
function audio.bus_volume(bus) end

---@return any
function audio.buses() end

---@param bus string
---@return any
function audio.effective_volume(bus) end

--- 读回当前的听者位姿。
---@return any
function audio.listener() end

---@return any
function audio.load_settings() end

---@param name string
---@return any
function audio.music(name) end

---@param name string
---@return any
function audio.play(name) end

--- 在世界坐标处播放一次音效（SFX 总线），按听者位姿算距离衰减与左右声像；距离还会
---@param name string
---@param x number
---@param y number
---@param z number?
---@param occlusion number?
---@return any
function audio.play_at(name, x, y, z, occlusion) end

---@param bus string
---@param name string
---@return any
function audio.play_on(bus, name) end

---@return any
function audio.save_settings() end

---@param bus string
---@param level number
---@return any
function audio.set_bus_volume(bus, level) end

--- 手动设定听者位姿（位置 + 前方向），上方向固定为 `+Y`。
---@param x number
---@param y number
---@param z number
---@param fx number
---@param fy number
---@param fz number
---@return any
function audio.set_listener(x, y, z, fx, fy, fz) end

--- 把后续所有播放（含 BGM 续播、空间音效）切到单声道；`true` 时空间音效退回普通 Sink，不再重新铺成立体声。
---@param mono boolean
---@return any
function audio.set_mono(mono) end

--- 设置低/高频衰减。两段都只允许 `[-24, 0]`，`0` 表示不切；**不做 boost**。
---@param bass_db number
---@param treble_db number
---@return any
function audio.set_tone_cut(bass_db, treble_db) end

---@return any
function audio.settings_path() end

---@return any
function audio.settings_text() end

---@return any
function audio.stop_music() end

--- 读回当前无障碍音色。
---@return any
function audio.tone() end

---@param level number
---@return any
function audio.volume(level) end

--- calendar：运行期 API 面基线里的 3 个函数
calendar = {}

--- 改写日历的体裁尺寸：`options.days_per_season`（每季天数）与 `options.seasons_per_year`（每年季数）。
---@param options table
---@return any
function calendar.configure(options) end

---@return CalendarNow
function calendar.now() end

---@param day integer
---@param season integer
---@param year integer
---@param minute integer
---@return any
function calendar.set(day, season, year, minute) end

--- `camera` 是**透视相机 payload** 的读写与选择链：`set_active` 只认带 `Camera` 组件的
--- camera：运行期 API 面基线里的 4 个函数
camera = {}

---@param id integer
---@return any
function camera.get(id) end

---@return any
function camera.get_active() end

---@param id integer
---@param x number
---@param y number
---@param z number
---@param tx number
---@param ty number
---@param tz number
---@param fov number?
---@return any
function camera.set(id, x, y, z, tx, ty, tz, fov) end

---@param id integer
---@return any
function camera.set_active(id) end

--- camera2d：运行期 API 面基线里的 10 个函数
camera2d = {}

---@param id integer?
---@param options table?
---@return any
function camera2d.follow(id, options) end

---@return any
function camera2d.get() end

---@return any
function camera2d.get_zoom() end

---@return any
function camera2d.mouse_world() end

---@param x number
---@param y number
---@return any
function camera2d.screen_to_world(x, y) end

---@param x number
---@param y number
---@return any
function camera2d.set(x, y) end

---@param zoom number
---@return any
function camera2d.set_zoom(zoom) end

---@param amplitude number
---@param duration number
---@return any
function camera2d.shake(amplitude, duration) end

---@return any
function camera2d.unfollow() end

---@param x number
---@param y number
---@return any
function camera2d.world_to_screen(x, y) end

--- clock：运行期 API 面基线里的 6 个函数
clock = {}

---@param minutes number
---@return any
function clock.add(minutes) end

---@return any
function clock.now() end

---@param paused boolean
---@return any
function clock.pause(paused) end

---@param day integer
---@param minute integer
---@return any
function clock.set(day, minute) end

---@param rate number
---@return any
function clock.set_rate(rate) end

---@return any
function clock.sleep_to_morning() end

--- container：运行期 API 面基线里的 4 个函数
container = {}

---@deprecated 把实体 ID 关联为箱子背包并与玩家背包互转；出货工程 0 静态调用点（2026-10-20 审计）（移除版本 0.2）
---@param entity_id integer
---@return any
function container.close(entity_id) end

---@deprecated 把实体 ID 关联为箱子背包并与玩家背包互转；出货工程 0 静态调用点（2026-10-20 审计）（移除版本 0.2）
---@param entity_id integer
---@return any
function container.get(entity_id) end

---@deprecated 把实体 ID 关联为箱子背包并与玩家背包互转；出货工程 0 静态调用点（2026-10-20 审计）（移除版本 0.2）
---@param entity_id integer
---@param from_index integer
---@param to_id string
---@param to_index integer
---@return any
function container.move(entity_id, from_index, to_id, to_index) end

---@deprecated 把实体 ID 关联为箱子背包并与玩家背包互转；出货工程 0 静态调用点（2026-10-20 审计）（移除版本 0.2）
---@param entity_id integer
---@param capacity integer?
---@return any
function container.open(entity_id, capacity) end

--- data：运行期 API 面基线里的 4 个函数
data = {}

---@return any
function data.cache_clear() end

---@param path string
---@return any
function data.load(path) end

---@param path string
---@return any
function data.reload(path) end

---@param path string
---@param spec any?
---@return any
function data.schema(path, spec) end

--- day：运行期 API 面基线里的 2 个函数
day = {}

---@return DayNow
function day.now() end

---@return any
function day.sleep() end

--- entity：运行期 API 面基线里的 10 个函数
entity = {}

---@param id integer
---@return any
function entity.destroy(id) end

---@param name string
---@return any
function entity.find(name) end

---@param persist_id string
---@return any
function entity.find_id(persist_id) end

---@param id integer
---@return any
function entity.is_alive(id) end

---@param id integer
---@return any
function entity.persist_id(id) end

--- 运行期移除实体上的一个组件（G02）。只有组合根显式登记过 remover 的组件才能移除
---@param id integer
---@param name string
---@return any
function entity.remove_component(id, name) end

--- 切换实体的激活/显隐状态（G10）：写入 `Active` 组件，`false` 时该实体从所有渲染视图的提取中隐藏；
---@param id integer
---@param active boolean
---@return any
function entity.set_active(id, active) end

--- 运行期给已有实体装配或替换一个组件（G02），与 `.scene` 场景装配共用同一批 applier
---@param id integer
---@param name string
---@param value string
---@return any
function entity.set_component(id, name, value) end

--- `entity.set_active` 的同义别名，写入同一份 `Active` 组件，用于"隐藏多余槽位"一类直觉调用（G10）。
---@param id integer
---@param visible boolean
---@return any
function entity.set_visible(id, visible) end

--- 生成一个带 `Transform` 的实体；第三参可选，用于一次性装配带组件的实体（G02），
---@param name string?
---@param persist_id string?
---@param components any?
---@return any
function entity.spawn(name, persist_id, components) end

--- event：运行期 API 面基线里的 5 个函数
event = {}

--- 同步调用 `name` 上的全部监听者，`data` 原样作为唯一参数（省略时是 `nil`）。
---@param name string
---@param data any?
---@return any
function event.emit(name, data) end

---@param name string
---@param callback fun(...)?
---@return any
function event.off(name, callback) end

---@param name string
---@param callback fun(...)
---@return any
function event.on(name, callback) end

---@param name string
---@param callback fun(...)
---@return any
function event.subscribe(name, callback) end

---@param name string
---@param callback fun(...)?
---@return any
function event.unsubscribe(name, callback) end

--- grid：运行期 API 面基线里的 4 个函数
grid = {}

---@param cx integer
---@param cy integer
---@param tile_size number
---@return any
function grid.cell_to_world(cx, cy, tile_size) end

---@param x number
---@param y number
---@param facing string
---@param tile_size number
---@return any
function grid.facing_cell(x, y, facing, tile_size) end

---@param cx integer
---@param cy integer
---@param width integer
---@param height integer
---@return any
function grid.in_bounds(cx, cy, width, height) end

---@param x number
---@param y number
---@param tile_size number
---@return any
function grid.world_to_cell(x, y, tile_size) end

--- health：运行期 API 面基线里的 3 个函数
health = {}

---@param id integer
---@param amount number
---@return any
function health.damage(id, amount) end

---@param id integer
---@return any
function health.get(id) end

---@param id integer
---@param value number
---@return any
function health.set(id, value) end

--- input：运行期 API 面基线里的 40 个函数
input = {}

---@param name string
---@return any
function input.action(name) end

---@param negative string
---@param positive string
---@return any
function input.action_axis(negative, positive) end

---@return any
function input.action_map_text() end

---@param name string
---@return any
function input.action_pressed(name) end

---@param name string
---@return any
function input.action_released(name) end

---@param name string
---@return any
function input.action_repeat(name) end

---@return any
function input.actions() end

---@param axis string
---@return any
function input.axis(axis) end

---@param name string
---@return any
function input.bindings(name) end

---@return any
function input.cursor_delta() end

---@return any
function input.cursor_position() end

---@return any
function input.diagnostics() end

---@param key string
---@return any
function input.is_down(key) end

---@param key string
---@return any
function input.just_pressed(key) end

---@param key string
---@return any
function input.just_released(key) end

---@return any
function input.last_device() end

---@param path string?
---@return any
function input.load_settings(path) end

---@return any
function input.migration_notes() end

---@param button string
---@return any
function input.mouse_is_down(button) end

---@param button string
---@return any
function input.mouse_just_pressed(button) end

---@param button string
---@return any
function input.mouse_just_released(button) end

---@param path string?
---@return any
function input.nav_settings(path) end

---@param index integer
---@return any
function input.pad_axis(index) end

---@param index integer
---@return any
function input.pad_button(index) end

---@return any
function input.pointer_count() end

---@param index integer?
---@return any
function input.press_position(index) end

---@param key string
---@return any
function input.pressed(key) end

---@param name string
---@param binding string
---@return any
function input.rebind(name, binding) end

---@param key string
---@return any
function input.released(key) end

---@return any
function input.reset_bindings() end

---@param low number
---@param high number
---@param ms integer
---@return any
function input.rumble(low, high, ms) end

---@param path string?
---@return any
function input.save_settings(path) end

---@return any
function input.scroll_delta() end

---@param text string
---@return any
function input.set_action_map(text) end

---@param threshold number
---@param delay_ms integer
---@param repeat_ms integer
---@return any
function input.set_nav_settings(threshold, delay_ms, repeat_ms) end

---@return any
function input.settings_path() end

--- 读取本帧宿主送来的**文本**（输入法组合串与上屏字符），同时可声明"这个字段在等字"。键位与文本是两条通道：`input.is_down("w")` 问的是键，`input.text_events()` 问的是打出来的字——中文由输入法转出来，键名通道永远拿不到"你"这个字。
---@param command table?
---@return any
function input.text_events(command) end

---@param name string
---@param binding string
---@return any
function input.unbind(name, binding) end

---@param name string
---@param down boolean
---@return any
function input.virtual_key(name, down) end

---@param name string
---@return any
function input.virtual_pressed(name) end

--- interact：运行期 API 面基线里的 4 个函数
interact = {}

---@deprecated 按距离/优先级查询可交互实体与提示；出货工程 0 静态调用点（2026-10-20 审计）（移除版本 0.2）
---@return any
function interact.clear_prompt() end

---@deprecated 按距离/优先级查询可交互实体与提示；出货工程 0 静态调用点（2026-10-20 审计）（移除版本 0.2）
---@return any
function interact.get_prompt() end

---@deprecated 按距离/优先级查询可交互实体与提示；出货工程 0 静态调用点（2026-10-20 审计）（移除版本 0.2）
---@param text string
---@return any
function interact.prompt(text) end

---@deprecated 按距离/优先级查询可交互实体与提示；出货工程 0 静态调用点（2026-10-20 审计）（移除版本 0.2）
---@param x number
---@param y number
---@param radius number
---@return any
function interact.query(x, y, radius) end

--- inv：运行期 API 面基线里的 15 个函数
inv = {}

---@param id string
---@param item_id string
---@param count integer
---@return any
function inv.add(id, item_id, count) end

---@param id string
---@return any
function inv.capacity(id) end

---@param id string
---@param item_id string
---@return any
function inv.count(id, item_id) end

---@param id string
---@param capacity integer?
---@return any
function inv.create(id, capacity) end

---@param id string
---@param slot string
---@param item_id string?
---@return any
function inv.equip(id, slot, item_id) end

---@param id string
---@param slot string
---@return any
function inv.equip_get(id, slot) end

---@param id string
---@return any
function inv.equip_list(id) end

---@param id string
---@return any
function inv.exists(id) end

---@param id string
---@return any
function inv.get(id) end

---@param id string
---@param size integer?
---@return any
function inv.hotbar(id, size) end

---@param from_id string
---@param from_index integer
---@param to_id string
---@param to_index integer?
---@param count integer?
---@return any
function inv.move(from_id, from_index, to_id, to_index, count) end

---@param id string
---@param item_id string
---@param count integer
---@return any
function inv.remove(id, item_id, count) end

---@param id string
---@param index integer
---@param item_id string?
---@param count integer?
---@return any
function inv.set(id, index, item_id, count) end

---@param id string
---@param index integer
---@return any
function inv.slot(id, index) end

---@param from_id string
---@param from_index integer
---@param to_id string
---@param to_index integer
---@return any
function inv.swap(from_id, from_index, to_id, to_index) end

--- item：运行期 API 面基线里的 2 个函数
item = {}

---@param id string
---@return any
function item.def(id) end

---@param id string
---@param definition table
---@return any
function item.define(id, definition) end

--- log：运行期 API 面基线里的 3 个函数
log = {}

---@param message string
---@return any
function log.error(message) end

---@param message string
---@return any
function log.info(message) end

---@param message string
---@return any
function log.warn(message) end

--- map：运行期 API 面基线里的 9 个函数
map = {}

---@return any
function map.current() end

---@param name string
---@param x number
---@param y number
---@return any
function map.enter(name, x, y) end

---@param name string
---@param x number?
---@param y number?
---@return any
function map.go(name, x, y) end

---@type fun(name: string, x: number?, y: number?): any
map["goto"] = function(name, x, y) end

---@param name string
---@param spec any?
---@return any
function map.schema(name, spec) end

---@param x number
---@param y number
---@return any
function map.set_spawn(x, y) end

---@return any
function map.spawn() end

---@param name string
---@param value any?
---@return any
function map.state(name, value) end

---@param name string?
---@return any
function map.state_clear(name) end

--- 一条到中继服务器（`ClashRoyale/server/server.mjs`）的长连接。桌面走裸 TCP
--- net：运行期 API 面基线里的 10 个函数
net = {}

--- 这个进程/页面是否被要求"启动就联机"。桌面读环境变量 `RUSTLUA_NET_AUTO`，
---@return any
function net.auto_start() end

--- 主动断开当前连接（没有连接时是空操作）。连接中/等待中/已配对都会转为 `closed`；
---@return any
function net.close() end

--- 连接中继服务器并加入房间。已有连接会先关闭；房间名必须匹配 `[A-Za-z0-9_-]{1,32}`。
---@param server string
---@param room string
---@return any
function net.connect(server, room) end

--- 连接 UDP 中继并加入房间（本端身份由 `player` 指定）。桌面专属；浏览器构建返回 `false`。
---@param server string
---@param room string
---@param player integer
---@return any
function net.connect_udp(server, room, player) end

--- 默认房间码：桌面取 `RUSTLUA_NET_ROOM`，浏览器取查询参数 `?room=`，都没有时是 `royale`。
---@return any
function net.default_room() end

--- 默认服务器地址：桌面取 `RUSTLUA_NET_SERVER`，默认 `tcp://127.0.0.1:8787`；
---@return any
function net.default_server() end

--- 单调毫秒时钟（桌面取进程启动后的 `Instant`，浏览器取 `performance.now()`）。给消息打时间戳、
---@return any
function net.now() end

--- 取一条已经到达的二进制消息（FIFO）。空字符串也是一条消息；没有消息时返回 `nil`。
---@return any
function net.recv() end

--- 发送一条二进制消息（对端 `net.recv` 原样收到）。只在 `online` 状态可发；
---@param bytes string
---@return any
function net.send(bytes) end

--- 读取连接状态表，并把传输层已到达的事件并入状态（桌面侧在此刻收事件）。
---@return any
function net.status() end

--- 粒子是**视觉层**：`particles.count()` 只读得到 CPU 池；`mode="gpu"` 的 burst 交给渲染器后，
--- particles：运行期 API 面基线里的 8 个函数
particles = {}

--- 在二维世界坐标 `(x, y)` 打一簇粒子。缺省参数保持历史行为（速度 120、寿命 0.6 秒、橙色）。
---@param x number
---@param y number
---@param count integer
---@param options table?
---@return any
function particles.burst(x, y, count, options) end

--- 清空全部 4 个局部风源槽（火灭/场景重置时用）。
---@return any
function particles.clear_wind_sources() end

--- 读回 CPU 粒子池里当前存活的粒子数（GPU 池不在这里计数，见模块说明）。
---@return any
function particles.count() end

--- 设置全局风加速度（世界单位/秒²）；CPU 粒子池与 GPU burst 共用同一份风，宿主每帧把它同步给 GPU 后端。
---@param x number
---@param y number
---@return any
function particles.set_wind(x, y) end

--- 在全局风之上加**风场**：高度剪切 + 空间阵风。倍率公式为
---@param shear number
---@param gust number
---@param gust_hz number
---@return any
function particles.set_wind_profile(shear, gust, gust_hz) end

--- 读回当前 Lua 连续流的条数（不是 GPU 粒子数，也不是场景流条数）。
---@return any
function particles.stream_count() end

--- 读回当前全局风加速度。
---@return any
function particles.wind() end

--- 读回当前风场 `(shear, gust, gust_hz)`。
---@return any
function particles.wind_profile() end

--- physics：运行期 API 面基线里的 10 个函数
physics = {}

---@param enabled boolean
---@return any
function physics.debug_draw(enabled) end

---@return any
function physics.events() end

---@param id integer
---@return any
function physics.get_ccd(id) end

---@param id integer
---@return any
function physics.get_velocity(id) end

---@param x number
---@param y number
---@param radius number
---@param opts table?
---@return any
function physics.overlap(x, y, radius, opts) end

---@param x number
---@param y number
---@param radius number
---@return any
function physics.positions_in_radius(x, y, radius) end

---@param x number
---@param y number
---@param dx number
---@param dy number
---@param max_distance number
---@param opts table?
---@return any
function physics.raycast(x, y, dx, dy, max_distance, opts) end

---@param id integer
---@param enabled boolean
---@return any
function physics.set_ccd(id, enabled) end

---@param id integer
---@param x number
---@param y number
---@return any
function physics.set_position(id, x, y) end

---@param ... any
---@return any
function physics.set_velocity(...) end

--- 把 `.prefab` 实体树在运行期实例化进活世界，是 UI 预设的运行时载体：版面（层级、锚点、
--- prefab：运行期 API 面基线里的 7 个函数
prefab = {}

--- 销毁一次 spawn 的整棵实例，并把它并进宿主布局快照的节点一起撤掉。撤干净的标准是：实体不
---@param handle integer
---@return any
function prefab.despawn(handle) end

--- 按预设里写的实体名取实例内的某个节点 id。同一个预设 spawn 两次会得到两套不同的实体，所以
---@param handle integer
---@param name string
---@return any
function prefab.node(handle, name) end

--- 取实例根实体的 id，用于整棵树的显隐、位移或挂组件——预设文件里 `root` 那一行写的是谁，
---@param handle integer
---@return any
function prefab.root(handle) end

--- 运行期改一个节点的**四边**——列表行按数据排位、进度条按数值改宽度就靠它，于是"版面在预设里、
---@param handle integer
---@param name string
---@param left number
---@param top number
---@param right number
---@param bottom number
---@return any
function prefab.set_rect(handle, name, left, top, right, bottom) end

--- 改实例内某节点 `Text` 组件的文字——写的是渲染真正读的那一份，所以这一条补上之后，"版面进
---@param handle integer
---@param name string
---@param text string
---@return any
function prefab.set_text(handle, name, text) end

--- 隐藏/显示实例里的一个节点**及其整棵子树**。一屏里"这一刻不该出现的那些东西"靠它收起来：
---@param handle integer
---@param name string
---@param visible boolean
---@return any
function prefab.set_visible(handle, name, visible) end

--- 读一个 `.prefab` 并把它整棵实体树实例化进活世界，返回实例 handle。路径相对工程根，读取走
---@param path string
---@return any
function prefab.spawn(path) end

--- quad：运行期 API 面基线里的 2 个函数
quad = {}

---@param id integer
---@return any
function quad.get(id) end

---@param id integer
---@param component string
---@return any
function quad.set(id, component) end

--- render：运行期 API 面基线里的 7 个函数
render = {}

--- 按 `.prefab` **特效预设**加载并播放一层特效。预设里写好了引用哪张 `.sgraph`、以及
---@param prefab string
---@param name string?
---@return any
function render.play_effect(prefab, name) end

--- 按**名字**改特效参数，不用记槽位号。名字来自 `.sgraph` 编译出的命名参数表
---@param name string
---@param value number
---@return any
function render.set_effect_param(name, value) end

--- 按**槽位**整体写一个 `vec4`。给需要一次改四个分量、或名字表不可用时的场合；
---@param slot integer
---@param x number
---@param y number
---@param z number
---@param w number
---@return any
function render.set_effect_params(slot, x, y, z, w) end

--- 覆盖特效时钟。不调时宿主按自己的时钟推进；调了就以脚本为准，适合做招式起手/收招的
---@param seconds number
---@return any
function render.set_effect_time(seconds) end

--- 运行期画质档（1=低、2=中、3=高）。低档关 SSAO/SSR/接触阴影/泛光/点光阴影；
---@param level integer
---@return any
function render.set_quality(level) end

--- 返回上一帧渲染统计表：
---@return any
function render.stats() end

--- 撤掉脚本播放的特效层。
---@param name string?
---@return any
function render.stop_effect(name) end

--- 预测与回滚账本。它**不碰模拟**：快照是脚本自己序列化的字节串（整张世界表、场景状态都行），
--- rollback：运行期 API 面基线里的 9 个函数
rollback = {}

--- 收下一条**远端**输入，并返回账本的判定。
---@param player integer
---@param frame integer
---@param payload string
---@return any
function rollback.accept(player, frame, payload) end

--- 确认这一帧已模拟完并推进 `next_frame`，同时淘汰窗口外的快照。
---@param frame integer
---@return any
function rollback.commit(frame) end

--- 取这一帧所有玩家要用的输入：已确认的用真值，远端还没到的沿用**上一帧的输入作为预测**。
---@param frame integer
---@return any
function rollback.inputs(frame) end

--- 当前应该模拟的帧号（`0` 起；回滚后会把光标退回到 `from`）。
---@return any
function rollback.next_frame() end

--- 登记本地玩家这一帧的输入（会和 `inputs()` 里本地那一项一致）。
---@param frame integer
---@param payload string
---@return any
function rollback.record_local(frame, payload) end

--- 建/重设账本。热重载保留账本对象，但显式 `reset` 会清空——开新局时调用。
---@param players integer
---@param local_ integer
---@param window integer
---@return any
function rollback.reset(players, local_, window) end

--- 取出 `from` 帧**模拟前**的快照字节，并把 `next_frame` 退到 `from`；调用方负责把世界恢复成这份快照再重跑。
---@param from integer
---@return any
function rollback.rollback_to(from) end

--- 保存这一帧**模拟前**的世界快照，供将来回滚；窗口外的旧快照会被自动淘汰。
---@param frame integer
---@param bytes string
---@return any
function rollback.save_snapshot(frame, bytes) end

--- 回滚账本的累计统计（给 HUD/诊断用，也可在无头对拍里断言）。
---@return any
function rollback.stats() end

--- save：运行期 API 面基线里的 9 个函数
save = {}

---@param key string
---@return any
function save.blob_read(key) end

---@param key string
---@param value any
---@return any
function save.blob_write(key, value) end

---@return any
function save.clear() end

---@return any
function save.commit() end

---@return any
function save.load() end

---@param key string
---@return any
function save.read(key) end

---@param slot string?
---@return any
function save.slot(slot) end

---@return any
function save.slot_get() end

---@param key string
---@param value string
---@return any
function save.write(key, value) end

--- scene：运行期 API 面基线里的 2 个函数
scene = {}

---@param name string
---@return any
function scene.load(name) end

---@return any
function scene.reload() end

--- shop：运行期 API 面基线里的 2 个函数
shop = {}

---@param name string
---@param item_id string
---@return any
function shop.price(name, item_id) end

---@param name string
---@param spec any
---@return any
function shop.set_catalog(name, spec) end

--- `spine` 是 **Spine 2D 骨骼动画**的运行期接口（M84 P1）。实体上挂 `SpineSkeleton` 组件后，
--- spine：运行期 API 面基线里的 11 个函数
spine = {}

--- 取本帧骨架网格在**世界空间**的轴对齐包围盒，用于点选、裁剪或血条对齐。
---@param id integer
---@return any
function spine.bounds(id) end

--- 取走本帧新触发的动画事件（轮询式，取走即清）。
---@return any
function spine.events() end

--- 读实体当前播放的动画名。
---@param id integer
---@return any
function spine.get_animation(id) end

--- 列出这份骨架里**所有**可用的动画名，用于菜单、调试或做动画存在性判断。
---@param id integer
---@return any
function spine.list(id) end

--- 切换实体正在播放的动画。
---@param id integer
---@param name string
---@param looped boolean?
---@return any
function spine.set_animation(id, name, looped) end

--- 运行期替换实体上的 Spine 骨骼资源（G01）：用于按出战名单给槽位换不同角色的骨骼，
---@param id integer
---@param path string
---@return any
function spine.set_data(id, path) end

--- 开关这个实体的 Spine 推进与更新。
---@param id integer
---@param enabled boolean
---@return any
function spine.set_enabled(id, enabled) end

--- 切换骨架皮肤（换装 / 换武器外观）。
---@param id integer
---@param name string
---@return any
function spine.set_skin(id, name) end

--- 设置动画播放速度倍率。
---@param id integer
---@param speed number
---@return any
function spine.set_speed(id, speed) end

--- 把实体**当前这一帧的姿态**软栅格化成一张 RGBA PNG（CPU 光栅化，不碰 GPU 渲染状态）。
---@param id integer
---@param width integer?
---@param height integer?
---@param path string
---@return any
function spine.snapshot(id, width, height, path) end

--- 把一段动作烤成**序列帧**：每帧先 `advance(dt)` 再各写一张 PNG，返回路径数组。
---@param id integer
---@param width integer?
---@param height integer?
---@param dir string
---@param frames integer?
---@param dt number?
---@param prefix string?
---@return any
function spine.snapshot_frames(id, width, height, dir, frames, dt, prefix) end

--- sprite：运行期 API 面基线里的 3 个函数
sprite = {}

---@param id integer
---@return any
function sprite.get(id) end

---@param id integer
---@param component string
---@return any
function sprite.set(id, component) end

--- 把实体的精灵贴图换成一张程序化贴图句柄：只写 `SpriteAsset` 为哨兵键 `__texture__?<tex_id>`，
---@param id integer
---@param tex_id integer
---@return any
function sprite.set_texture(id, tex_id) end

--- 合成音效原语（M82 C 批）：按规格表在 CPU 侧合成 PCM 采样（振荡器 + 噪声 + ADSR 包络 + biquad 滤波），
--- synth：运行期 API 面基线里的 1 个函数
synth = {}

--- 按规格表合成并播放一次性音效。桌面走音频设备（与 `audio.play` 同一条 Sink 通道）；规格非法 / 无设备 /
---@param spec table
---@return any
function synth.play(spec) end

--- tag：运行期 API 面基线里的 2 个函数
tag = {}

---@deprecated 给实体附加字符串标签；出货工程 0 静态调用点（2026-10-20 审计），保留给 game_api 与行为契约（移除版本 0.2）
---@param id integer
---@param key string
---@return any
function tag.get(id, key) end

---@deprecated 给实体附加字符串标签；出货工程 0 静态调用点（2026-10-20 审计），保留给 game_api 与行为契约（移除版本 0.2）
---@param id integer
---@param key string
---@param value string
---@return any
function tag.set(id, key, value) end

--- 程序化贴图（M82-B2）：按规格表在 CPU 侧确定性生成像素（棋盘/噪声/渐变/条纹），返回整型句柄，
--- texture：运行期 API 面基线里的 3 个函数
texture = {}

--- 释放一个程序化贴图句柄：从运行期注册表移除该贴图，此后再消费该 id 会退白兜底（同文件贴图缺失）。
---@param id integer
---@return any
function texture.free(id) end

--- 把一段文本用工程字体栅格化成一张独立 RGBA 贴图（容器编号/限重标签那种"画一次贴一张"），返回句柄；
---@param text string
---@param opts table?
---@return any
function texture.from_text(text, opts) end

--- 按规格表生成一张 `size×size` 的 RGBA8 贴图，登记并返回句柄。生成是纯 CPU、seed 确定的：同 spec
---@param spec table
---@return any
function texture.generate(spec) end

--- tilemap：运行期 API 面基线里的 17 个函数
tilemap = {}

--- 读出一格**这一帧实际采样图集里第几个条目**。开启逻辑瓦解算后，格子里存的 kind 与画出来用的
---@param id integer
---@param x integer
---@param y integer
---@return any
function tilemap.atlas_index(id, x, y) end

--- 4-bit 邻居掩码：上下左右四个方向"有没有同种邻居"，解算成过渡块的槽位序号。位序按 **index**
---@param id integer
---@param x integer
---@param y integer
---@return any
function tilemap.autotile_mask(id, x, y) end

--- 把一格退回**不染色**，即顶点色 `[1,1,1,1]`（乘法单位元）。阴影撤掉、季节切回常色走这条，
---@param id integer
---@param x integer
---@param y integer
---@return any
function tilemap.clear_tint(id, x, y) end

---@param width integer
---@param height integer
---@param tile_size number
---@param texture string?
---@param name string?
---@return any
function tilemap.create(width, height, tile_size, texture, name) end

---@param id integer
---@param from_x integer
---@param from_y integer
---@param to_x integer
---@param to_y integer
---@param diagonal boolean?
---@return any
function tilemap.find_path(id, from_x, from_y, to_x, to_y, diagonal) end

---@param id integer
---@return any
function tilemap.get(id) end

---@param id integer
---@param x integer
---@param y integer
---@return any
function tilemap.get_cell(id, x, y) end

---@param id integer
---@param x integer
---@param y integer
---@param key string
---@return any
function tilemap.get_meta(id, x, y, key) end

---@param id integer
---@param x integer
---@param y integer
---@return any
function tilemap.is_solid(id, x, y) end

--- 声明这张图集**有几列几行**——条目 `n`（1 基）取 `col=(n-1)%cols`、`row=(n-1)//cols` 的子矩形。
---@param id integer
---@param cols integer
---@param rows integer
---@return any
function tilemap.set_atlas(id, cols, rows) end

---@param id integer
---@param x integer
---@param y integer
---@param value integer
---@return any
function tilemap.set_cell(id, x, y, value) end

--- 切换**格子值的语义**：`variants<=1` 且 `autotile` 关时格子值**就是**图集条目号（恒等档，
---@param id integer
---@param kinds integer
---@param variants integer
---@param autotile boolean?
---@param seed integer?
---@return any
function tilemap.set_kinds(id, kinds, variants, autotile, seed) end

---@param id integer
---@param x integer
---@param y integer
---@param key string
---@param value string
---@return any
function tilemap.set_meta(id, x, y, key, value) end

---@param id integer
---@param x integer
---@param y integer
---@param solid boolean
---@return any
function tilemap.set_solid(id, x, y, solid) end

---@param id integer
---@param texture string
---@return any
function tilemap.set_texture(id, texture) end

--- 给一格涂**乘法**顶点色：季节/湿润的整体色调、建筑的阴影压暗都走这条路，而不是换贴图或盖一层
---@param id integer
---@param x integer
---@param y integer
---@param r number
---@param g number
---@param b number
---@param a number?
---@return any
function tilemap.set_tint(id, x, y, r, g, b, a) end

--- 读回一格当前的染色，与画进顶点色的是同一份数据（门用它对账"解算里的 id 有没有真的落到 mesh"）。
---@param id integer
---@param x integer
---@param y integer
---@return any
function tilemap.tint(id, x, y) end

--- time：运行期 API 面基线里的 1 个函数
time = {}

---@return any
function time.delta() end

--- transform：运行期 API 面基线里的 8 个函数
transform = {}

---@param id integer
---@param space string
---@return any
function transform.attach(id, space) end

---@param id integer
---@return any
function transform.get(id) end

---@param id integer
---@param dx number
---@param dy number
---@return any
function transform.move(id, dx, dy) end

--- 读取实体的**局部**位置，返回两个数 `x, y`，不创建 table。2D 实体走 `Transform`，
---@param id integer
---@return any
function transform.position(id) end

---@param id integer
---@param x number
---@param y number
---@param rotation number?
---@param scale_x number?
---@param scale_y number?
---@return any
function transform.set(id, x, y, rotation, scale_x, scale_y) end

---@param id integer
---@return any
function transform.space(id) end

---@param id integer
---@return any
function transform.world(id) end

--- 读取实体的**世界**位置，返回两个数 `x, y`，不创建 table。语义与 `transform.world` 相同：
---@param id integer
---@return any
function transform.world_position(id) end

--- ui：运行期 API 面基线里的 59 个函数
ui = {}

--- 给动态 UI 元素设置归一化视口锚点，使同一套界面在不同分辨率下贴边/居中不错位（G04）。调用后元素的坐标按锚点解释，`dx/dy` 是相对锚点的偏移；不改变已设的 `layer/order`。作用于同 id 的文本、条、面板、图片、网格。
---@param id string
---@param ax number
---@param ay number
---@param dx number?
---@param dy number?
---@param space string?
---@return any
function ui.anchor(id, ax, ay, dx, dy, space) end

---@param id string
---@param x number
---@param y number
---@param width number
---@param height number
---@param ratio number
---@param r number
---@param g number
---@param b number
---@return any
function ui.bar(id, x, y, width, height, ratio, r, g, b) end

---@param id string
---@param cx number
---@param cy number
---@param radius number
---@param r number
---@param g number
---@param b number
---@param a number
---@return any
function ui.circle(id, cx, cy, radius, r, g, b, a) end

---@param id string
---@return any
function ui.clear(id) end

---@return any
function ui.drag_active() end

---@param id string
---@param index integer
---@return any
function ui.drag_begin(id, index) end

---@return any
function ui.drag_cancel() end

---@param id string
---@param index integer
---@return any
function ui.drag_end(id, index) end

---@param id string
---@return any
function ui.focus_close(id) end

---@param id string
---@return any
function ui.focus_count(id) end

---@param id string
---@param forward boolean?
---@return any
function ui.focus_cycle(id, forward) end

---@param id string
---@return any
function ui.focus_index(id) end

---@param id string
---@param direction string
---@return any
function ui.focus_move(id, direction) end

---@param id string
---@param count integer
---@param columns integer?
---@return any
function ui.focus_open(id, count, columns) end

---@param id string
---@param index integer
---@return any
function ui.focus_select(id, index) end

---@param id string
---@return any
function ui.get(id) end

---@param id string
---@param x number
---@param y number
---@param columns integer
---@param rows integer
---@param cell_size number
---@param gap number
---@return any
function ui.grid(id, x, y, columns, rows, cell_size, gap) end

---@param id string
---@param index integer
---@param texture string?
---@param r number
---@param g number
---@param b number
---@param a number
---@return any
function ui.grid_cell(id, index, texture, r, g, b, a) end

---@param id string
---@return any
function ui.grid_clear(id) end

---@param id string
---@param x number
---@param y number
---@return any
function ui.grid_hit(id, x, y) end

---@param id string
---@return any
function ui.hide(id) end

--- 按 id 新增/覆盖一张屏幕空间的动态贴图，用来画会随状态变化的图标、条、框与卡面。同一 id 重复调用
---@param id string
---@param x number
---@param y number
---@param width number
---@param height number
---@param texture string
---@param r number
---@param g number
---@param b number
---@param slice string?
---@return any
function ui.image(id, x, y, width, height, texture, r, g, b, slice) end

---@param id string
---@return UiImageRect
function ui.image_get(id) end

--- 设置动态 UI 元素在其 `RenderLayer` 桶（`ScreenUI` 或 G09 的 `WorldUI`）内的显式绘制子序，用于卡面「底框 → 立绘 → 描边 → 图标 → 文字」这类跨类型叠放（G06）。不新增渲染 pass、不改 `RenderPlan` 规范顺序；`layer` 越大越后画；同 `lay…
---@param id string
---@param layer integer
---@param order integer?
---@return any
function ui.layer(id, layer, order) end

---@param text string
---@param size number?
---@return UiTextMetrics
function ui.measure_text(text, size) end

---@param id string
---@param x number
---@param y number
---@param width number
---@param height number
---@param title string
---@return any
function ui.modal(id, x, y, width, height, title) end

---@param id string
---@return any
function ui.modal_hide(id) end

---@param id string
---@return any
function ui.modal_show(id) end

--- 页面导航栈与模态遮罩。返回键语义固定：先关最上层模态，再弹出一页，根页不响应返回；
---@param command table
---@return any
function ui.nav_stack(command) end

---@param id string
---@param x number
---@param y number
---@param width number
---@param height number
---@param r number
---@param g number
---@param b number
---@param a number
---@return any
function ui.panel(id, x, y, width, height, r, g, b, a) end

---@param id string
---@return UiPanelRect
function ui.panel_get(id) end

--- 读写 `Progress` 组件的进度值；进度条是**只读展示型控件**，指针与键盘不会改它。
---@param id integer
---@param value number?
---@return any
function ui.progress(id, value) end

--- 把动态 UI 元素放进指定的 2D 叠加桶：`"screen_ui"`（默认，最顶层）或 `"world_ui"`（世界内容之后、叠加调试/HUD 与屏幕 UI 之前），用于跟随角色的血条 / 名字牌 / 伤害数字（G09）。只改 `render_layer`，不改 `space/anchor/layer/order`…
---@param id string
---@param layer string
---@return any
function ui.render_layer(id, layer) end

--- 解析受限富文本。只认 `<b>`、`<color=#rrggbb>`、`<icon=name>`、`<br/>` 四种标签；
---@param text string
---@return any
function ui.rich_text(text) end

---@param name string
---@param visible boolean?
---@return any
function ui.scene_text_visible(name, visible) end

---@param id string
---@param delta number
---@return any
function ui.scroll_by(id, delta) end

---@param id string
---@return any
function ui.scroll_close(id) end

---@param id string
---@param viewport number
---@param content number
---@return any
function ui.scroll_extents(id, viewport, content) end

---@param id string
---@param lines number
---@param line_height number
---@return any
function ui.scroll_lines(id, lines, line_height) end

---@param id string
---@return any
function ui.scroll_max(id) end

---@param id string
---@return any
function ui.scroll_offset(id) end

---@param id string
---@param viewport number
---@param content number
---@return any
function ui.scroll_open(id, viewport, content) end

---@param id string
---@param pages number
---@return any
function ui.scroll_page(id, pages) end

---@param id string
---@param item_top number
---@param item_height number
---@return any
function ui.scroll_to_visible(id, item_top, item_height) end

---@param id string
---@return any
function ui.scroll_visible(id) end

--- 读写 `ScrollBar` 组件的 0..=1 滚动位置；滑块长度由组件的 `size` 决定。
---@param id integer
---@param value number?
---@return any
function ui.scrollbar(id, value) end

---@param id string
---@return any
function ui.show(id) end

--- 读写 `Slider` 组件值；写入先夹到 `min..=max`，`whole_numbers` 为真时再吸附到最近整数。
---@param id integer
---@param value number?
---@return any
function ui.slider(id, value) end

---@param id string
---@param text string
---@return any
function ui.text(id, text) end

--- 在指定屏幕坐标绘制动态文本，第 7 参可选水平对齐（G05）：Rust 侧用与渲染同一条后端判定路径的 measure 平移字形起点，`center`/`right` 随文本长度变化自动贴合，无需脚本每帧先 `ui.measure_text` 再手算 x。
---@param id string
---@param x number
---@param y number
---@param text string
---@param scale number?
---@param font_size number?
---@param align string?
---@return any
function ui.text_at(id, x, y, text, scale, font_size, align) end

---@param id string
---@return UiTextRect
function ui.text_get(id) end

--- 文本输入状态与 IME 最小支持。光标/选区都以**字符**下标表示（不是字节），中文与 emoji
---@param command table
---@return any
function ui.text_input(command) end

--- 读写 `Toggle` 组件状态；写入走单选组语义，`group` 非空且置 `true` 时会关掉同组其他开关。
---@param id integer
---@param value boolean?
---@return any
function ui.toggle(id, value) end

---@param id string
---@param x number
---@param y number
---@param text string
---@param width number
---@param height number
---@return any
function ui.tooltip(id, x, y, text, width, height) end

---@param id string
---@return any
function ui.tooltip_hide(id) end

---@param path string
---@return any
function ui.view_model(path) end

---@param path string?
---@return any
function ui.view_model_clear(path) end

---@param path string
---@param value any
---@return any
function ui.view_model_set(path, value) end

--- 虚拟列表：把上千项按固定行高映射成「可见窗口 + 有限槽位」。布局只绑定窗口内的行，
---@param command table
---@return any
function ui.virtual_list(command) end

--- visibility：运行期 API 面基线里的 3 个函数
visibility = {}

---@return any
function visibility.all() end

---@param id integer
---@return any
function visibility.get(id) end

---@param id integer
---@param layers integer
---@return any
function visibility.set(id, layers) end

--- world_text：运行期 API 面基线里的 2 个函数
world_text = {}

---@param id integer
---@param component string
---@return any
function world_text.attach(id, component) end

---@param id integer
---@return any
function world_text.detach(id) end
