# Lua 模块 `audio`

> 运行期 API 面基线里本模块有 20 个函数。本页由 `scripts/docgen/gen-lua-api-docs.js` 生成：
> **函数清单与标题里的签名**不要手改；在每个小节里把
> `TODO(文档桩)` 换成真实说明即可，再生成会保留已补的内容。

<!-- 以上为自动生成头，以下第一段散文是模块说明（再生成时保留） -->

> 稳定性：`stable`（每条 API 的分级见 `api_surface_snapshot/lua_api_meta.json`）

`load_settings` / `save_settings` 读写 `project.toml` 的 `[audio]` 段；除四路音量外，
`mono`、`bass_db`、`treble_db` 也走同一段，因此 `set_mono` / `set_tone_cut` 的档位能跨启动保留。
旧文件缺这三行时按关/0/0 处理；值越界会夹到 `-24..=0`，不阻止启动。

## `audio.apply_settings(text: String)`

> 绑定：`engine/crates/rustlua-audio/src/lua.rs:185`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

TODO(文档桩)：一句话说明这个函数做什么、什么时候该用它。

- 参数：
- 返回：
- 失败：
- 示例：

## `audio.bus_volume(bus: String)`

> 绑定：`engine/crates/rustlua-audio/src/lua.rs:112`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

TODO(文档桩)：一句话说明这个函数做什么、什么时候该用它。

- 参数：
- 返回：
- 失败：
- 示例：

## `audio.buses()`

> 绑定：`engine/crates/rustlua-audio/src/lua.rs:90`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

TODO(文档桩)：一句话说明这个函数做什么、什么时候该用它。

- 参数：
- 返回：
- 失败：
- 示例：

## `audio.effective_volume(bus: String)`

> 绑定：`engine/crates/rustlua-audio/src/lua.rs:156`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

TODO(文档桩)：一句话说明这个函数做什么、什么时候该用它。

- 参数：
- 返回：
- 失败：
- 示例：

## `audio.listener()`

> 绑定：`engine/crates/rustlua-audio/src/lua.rs:257`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

读回当前的听者位姿。

- 参数：无。
- 返回：`{x, y, z, fx, fy, fz}`（位置 + 前方向）；宿主还没接线时返回**空表**。
- 失败：不失败。
- 用途：调试"声音为什么偏了"时看宿主灌进来的到底是什么；也可给 HUD 画一个听者朝向标。
- 示例：`local l = audio.listener(); if #l == 0 then log("听者还没接线") end`

## `audio.load_settings()`

> 绑定：`engine/crates/rustlua-audio/src/lua.rs:209`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

TODO(文档桩)：一句话说明这个函数做什么、什么时候该用它。

- 参数：
- 返回：
- 失败：
- 示例：

## `audio.music(name: String)`

> 绑定：`engine/crates/rustlua-audio/src/lua.rs:236`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

TODO(文档桩)：一句话说明这个函数做什么、什么时候该用它。

- 参数：
- 返回：
- 失败：
- 示例：

## `audio.play(name: String)`

> 绑定：`engine/crates/rustlua-audio/src/lua.rs:69`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

TODO(文档桩)：一句话说明这个函数做什么、什么时候该用它。

- 参数：
- 返回：
- 失败：
- 示例：

## `audio.play_at(name: String, x: f32, y: f32, z: Option<f32>, occlusion: Option<f32>)`

> 绑定：`engine/crates/rustlua-audio/src/lua.rs:226`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

在世界坐标处播放一次音效（SFX 总线），按听者位姿算距离衰减与左右声像；距离还会
压低高频（空气吸收），`occlusion` 再按遮挡把增益/截止频率往下压（0=无遮挡、1=完全挡住）。
2D 工程省略 `z`（视作 0）；省略 `occlusion` 等价于 0，旧调用不变。

- 参数：`name` 同 `audio.play`（不带扩展名，按 `mp3 → wav → ogg` 找工作区音频目录）；
  `x, y, z` 声源的世界坐标；`occlusion` 可选 `0..=1`。
- 返回：`ok, gain, pan` 三个值。`ok` 与 `audio.play` 同口径（"这次播放发生了没有"），
  后两个是引擎算出的增益（0..1）与声像（-1 全左、+1 全右）——要做"越远越轻"的自定义淡出时读它们。
- 失败：宿主还没接线（听者缺失）、参数非有限值、模型/遮挡非法时 `ok=false` 并记一条 warn；
  缺文件同样是 `ok=false`。**不会**静默按原点衰减。
- 注意：听者由宿主每帧从活动相机灌入，正常游戏不需要自己设；纯逻辑用例才用 `audio.set_listener`。
  桌面低通在 `rustlua-audio` 的 rodio 出口实现；只有音量的平台会显式忽略 cutoff。
- 示例：`local ok, gain, pan = audio.play_at("sfx_campfire", 12, 3)`（2D 坐标：x=12、y=3，
  `y` 参与距离、`x` 决定左右）。

## `audio.play_on(bus: String, name: String)`

> 绑定：`engine/crates/rustlua-audio/src/lua.rs:165`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

TODO(文档桩)：一句话说明这个函数做什么、什么时候该用它。

- 参数：
- 返回：
- 失败：
- 示例：

## `audio.save_settings()`

> 绑定：`engine/crates/rustlua-audio/src/lua.rs:224`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

TODO(文档桩)：一句话说明这个函数做什么、什么时候该用它。

- 参数：
- 返回：
- 失败：
- 示例：

## `audio.set_bus_volume(bus: String, level: f32)`

> 绑定：`engine/crates/rustlua-audio/src/lua.rs:102`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

TODO(文档桩)：一句话说明这个函数做什么、什么时候该用它。

- 参数：
- 返回：
- 失败：
- 示例：

## `audio.set_listener(x: f32, y: f32, z: f32, fx: f32, fy: f32, fz: f32)`

> 绑定：`engine/crates/rustlua-audio/src/lua.rs:243`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

手动设定听者位姿（位置 + 前方向），上方向固定为 `+Y`。

- 参数：`x, y, z` 听者位置；`fx, fy, fz` 前方向（不必归一化，不能为零、不能与 `+Y` 平行）。
- 返回：无。
- 失败：当场**不**校验——非法值（NaN、零向量、与前方向平行）会在下一次 `audio.play_at`
  时由 `spatial::evaluate` 统一拒绝（`ok=false` + 一条 warn）。校验只留一处，避免两套口径。
- 用途：**宿主每帧已经从活动相机灌入听者**，所以正常游戏不该调它。它给的是两种场合：
  ① 没有相机的纯逻辑用例（测试、菜单音效）；② 想做"比相机更靠前"的调试视角。
- 示例（2D，听者固定在屏幕中心、朝 +Y 俯视）：
  `audio.set_listener(160, 90, 0, 0, 1, 0)`。

## `audio.set_mono(mono: bool)`

把后续所有播放（含 BGM 续播、空间音效）切到单声道；`true` 时空间音效退回普通 Sink，不再重新铺成立体声。

- 参数：`mono` 布尔值。
- 返回：无。
- 失败：不失败；单声道开关只改播放器状态，不改已解码数据。
- 示例：`audio.set_mono(true)`。

## `audio.set_tone_cut(bass_db: f32, treble_db: f32)`

设置低/高频衰减。两段都只允许 `[-24, 0]`，`0` 表示不切；**不做 boost**。

- 参数：`bass_db` 低频衰减分贝；`treble_db` 高频衰减分贝。
- 返回：`(ok, reason)`；`ok=false` 时 `reason` 是具体越界值。
- 失败：非有限值或超出 `[-24, 0]`，不静默夹紧。
- 示例：`local ok = audio.set_tone_cut(-6, -12)`。

## `audio.settings_path()`

> 绑定：`engine/crates/rustlua-audio/src/lua.rs:198`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

TODO(文档桩)：一句话说明这个函数做什么、什么时候该用它。

- 参数：
- 返回：
- 失败：
- 示例：

## `audio.settings_text()`

> 绑定：`engine/crates/rustlua-audio/src/lua.rs:179`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

TODO(文档桩)：一句话说明这个函数做什么、什么时候该用它。

- 参数：
- 返回：
- 失败：
- 示例：

## `audio.stop_music()`

> 绑定：`engine/crates/rustlua-audio/src/lua.rs:247`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

TODO(文档桩)：一句话说明这个函数做什么、什么时候该用它。

- 参数：
- 返回：
- 失败：
- 示例：

## `audio.tone()`

读回当前无障碍音色。

- 参数：无。
- 返回：`{mono=Boolean, bass_db=Number, treble_db=Number}`。
- 失败：不失败。
- 示例：`local t = audio.tone(); if t.mono then ... end`。

## `audio.volume(level: f32)`

> 绑定：`engine/crates/rustlua-audio/src/lua.rs:80`（直写）；签名由 `scripts/docgen/gen-lua-api-docs.js` 从绑定源码推断，需人工核对。

TODO(文档桩)：一句话说明这个函数做什么、什么时候该用它。

- 参数：
- 返回：
- 失败：
- 示例：
