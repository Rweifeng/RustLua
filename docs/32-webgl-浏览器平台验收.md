# WebGL / 浏览器平台验收（M20-04）

本文记录 `game_web`（WASM 入口）与当前唯一示例工程 `examples/game_api` 在浏览器上的构建方式、验收流程、
已实测证据与已知限制。

> **历史边界**：`examples/game_jhyt` 已迁出。文中的 `game_jhyt`、`-DriveJhyt`、`JHYT_EXITS`
> 以及 `ClashRoyale` 外部工程读数均为历史证据，**不是当前验收门**；当前命令与默认工程统一使用
> `examples/game_api`。

## 1. 组成

| 部件 | 位置 | 说明 |
|---|---|---|
| WASM 入口 | `engine/crates/game_web/src/lib.rs` | `start(canvas_id, title)`：设置画布与标题，按固定路径 `fetch` 资源 |
| 资源包 | `<release>/pack/` | 由 `assetc package` 产出；含 `manifest.txt`、`project.toml`、`scenes/`、`scripts/`、`assets/`、`chars.txt` |
| 发布页 | `scripts/build/package.ps1 -Platform webgl` | 生成 `index.html` + `web-runtime.js` + `pkg/`（wasm-bindgen 输出） |
| 浏览器契约检查 | `scripts/verify/webgl-contract/{index.html,web-check.js}` | 在真实浏览器中验证 WebGL 集成依赖的平台契约 |
| 验收脚本 | `scripts/verify/verify-webgl.ps1` | 组装 web 包 → 本地静态服务器 → 无头浏览器断言 → 记录日志 |

契约检查页是**仓库的测试资产，不是游戏内容**：它原先放在 `examples/game_jhyt/web/`（历史路径，该工程已迁出），
于是（a）游戏工程目录下多出一个不属于任何游戏子系统的目录，（b）`verify-webgl.ps1`
换一个 `-ProjectRoot` 就找不到页面（源路径跟着工程走）。现在它与门放在一起
（`scripts/verify/webgl-contract/`），由 `verify-webgl.ps1` 按 `$PSScriptRoot` 拷进检查包根目录。
**不要因为"游戏工程里没有这个目录"就把它当残留删掉**——删了 `verify.ps1 -Web` 会判红
（`Copy-Item` 失败 → 脚本 `trap` → exit 1）。

WASM 入口读取的资源路径（契约，改动需同步 `web-check.js`）：

- `pack/manifest.txt`（首行 `assetc_manifest=1<TAB>assetc-package-2`，其后每行 `相对路径<TAB>字节数<TAB>指纹`）
- `pack/project.toml`（`startup_scene` 决定首个场景）
- `pack/<startup_scene>`

## 2. 运行方式

```powershell
# 完整 WebGL 发布。外部工具链由脚本自己解析/按需安装，**不需要手工装**：
#   * zig   —— 编译 vendored Lua 的 C 源（`zig cc --target=wasm32-freestanding`）；
#              解析顺序 $env:ZIG → engine\.tools\zig → PATH，全落空时下载固定 0.16.0
#              到 gitignore 的 engine\.tools\zig\（scripts/build/zig-toolchain.ps1）
#   * wasm32 目标 —— 装到真正编 wasm 的那个 toolchain（1.88.0）上，见下方"工具链口径"
#   * wasm-bindgen CLI —— 版本取自 Cargo.lock 的 wasm-bindgen 条目，不匹配就
#              cargo install 精确版本到 engine\.tools\wasm-bindgen（scripts/build/wasm-bindgen.ps1）
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/build/package.ps1 -ProjectRoot examples/game_api -Platform webgl

# 浏览器集成回归（日志与 DOM 快照写到 artifacts/logs/webgl/）
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/verify/verify-webgl.ps1

# 产物层启动验收：真实发布包在无头浏览器里能否启动到 Lua（M31/P3 新增）
# 省略 -BundleRoot 即自动发现本机唯一的合格 webgl 产物（不再写死某个游戏工程）
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/verify/verify-webgl-bundle.ps1

# 显式指定产物（本机有多个合格产物，或想验证某个特定包）
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/verify/verify-webgl-bundle.ps1 `
    -BundleRoot examples/game_api/builds/webgl

# 一条命令试玩：定位产物 → 产物层验收 → 起本地服务（Ctrl-C 退出）
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/test/test-bundle.ps1

# 本地静态服务（发布目录必须经 HTTP 提供，不能 file:// 打开：浏览器会拦 WASM/资源请求）
node scripts/dev/serve-static.js examples/game_api/builds/webgl/<name> 8000
```

## 2.1 工具链口径（三条都踩过坑，写在明面上）

> M86-01 补充：工具链 pin 的**单一事实源**是 `scripts/build/wasm-toolchain.ps1`，打包脚本与 CI 一致性门
> `check-wasm-release-recipe.ps1` 读同一份；为什么不能升 ≥1.95 的 EH 探针读数见
> [docs/84](84-Web打包工具链EH探针与MSRV处置.md)。


* **wasm 必须用 rustc 1.88（LLVM 18）编**：1.97 对 vendored Lua C 的 setjmp 生成 new EH
  （`try_table`）、对 Rust 侧 `catch_unwind` 生成 legacy `try`(0x06)，同一模块里新旧混用，
  V8 直接拒绝编译（详见 `package.ps1` 里 WP10 那段）。所以 wasm32 目标要装到**这个 toolchain**
  上：`rustup target add wasm32-unknown-unknown --toolchain 1.88.0`。只跑不带 `--toolchain`
  的 `rustup target add` 只给默认 stable 装上，1.88.0 依旧报 `can't find crate for 'core'`
  （实测 2026-09-30）。
* **wasm-bindgen CLI 的版本事实源是 `engine/Cargo.lock` 里的 `wasm-bindgen`**，不是文档里的
  某个魔数：CLI 与 wasm 元数据 schema 必须精确一致，偏旧直接拒绝生成胶水。以前这里写死过
  `0.2.127`，而 crate 已是 `0.2.129`，照着文档装就把 webgl 与微信两条发布一起挂住。
  现在由 `scripts/build/wasm-bindgen.ps1` 读 lock 解析，必要时 `cargo install --root engine\.tools\wasm-bindgen`
  （不污染全局 `~\.cargo\bin`）。
* **zig 只服务 web 平台**（`zig cc` 编 vendored Lua 的 C 源），pc 构建完全不碰。以前写死在
  `engine/.cargo/config.toml` 的 `[env] ZIG` 里是某台机器的绝对路径，换机器就 panic
  `run zig cc: NotFound`，还被 `cargo ... | Out-Null` 吞成"WASM build failed"。现在由
  `scripts/build/zig-toolchain.ps1` 解析（`$env:ZIG` → `engine\.tools\zig` → PATH → 按需下载固定
  0.16.0），下载目录已 gitignore：仓库里只留脚本，不留二进制。

产物目录由 `scripts/lib/bundle-discovery.ps1` 定位，规则与 `package.ps1` 的产物校验清单逐项一致；
`test-bundle.ps1` 是**与平台无关**的试玩入口（`-Platform webgl|wechat-minigame`），它自身不做任何
产物断言，只把产物交给对应平台的验收脚本，因此两边的通过标准不会分叉。
产物目录里还带一个 `test-webgl.bat`（平台插件模板 `plugins/webgl/test-webgl.bat` 的副本，
发布时由 `package.ps1` 复制）：双击即验证并起服务，靠向上查找仓库根定位脚本，不依赖目录深度。

双击入口的两个兜底（2026-10-18）：默认端口 8137 被上一次运行/后台任务残留的静态服务占着时，
`test-bundle.ps1` 先自动改用 8138…8147 中第一个空闲端口（**验收与服务都用它**，打印的地址
即实际端口），整段都占满才按 4 退出；失败时若 stdout 仍是控制台（双击），批处理会 `pause` 住
窗口，错误信息不会随窗口一起消失。被工具以 `cmd /c ... > log` 或管道拉起时不暂停。

`verify-webgl.ps1` 的行为：

1. 检测 `wasm32-unknown-unknown` 是否安装；
2. 组装 web 包（`assetc package` + 契约检查页）；
3. 用 `scripts/dev/serve-static.js`（零依赖 Node 静态服务器）在本地端口提供该目录；
4. 用 **无头 Edge/Chrome**（`--headless=new --dump-dom`，带 60s 超时兜底）执行契约检查并断言 DOM 结果；
5. 把浏览器版本、构建产物、DOM 快照、结果 JSON 与日志写入 `artifacts/logs/webgl/`。

`verify-webgl-bundle.ps1`（产物层，M31/P3）的行为：

1. 断言发布产物完整（`index.html`/`web-runtime.js`/`pkg/game_web.js`/`pkg/game_web_bg.wasm`/
   `pack/manifest.txt`/`fonts/*.ttf`），并校验 wasm 魔数（`\0asm`，不是占位文件）；
2. 起静态服务器 + 无头浏览器打开 `index.html`，读页面上的机器可读启动标记
   `data-rustlua-boot`（`pending`/`booted`/`running`/`ok`/`failed`）与 `data-rustlua-boot-detail`；
3. `boot=ok|booted|running` → 退出 0 并写 `bundle-summary-*.json`；`failed` → 退出 1 并把
   **缺失的引擎宿主 API 全局**列出来；无 node/浏览器 → 退出 2（环境受限，不伪造通过）；
   省略 `-BundleRoot` 又没能唯一定位产物 → 退出 3（打印候选与被排除项及原因）。
4. 顺带把运行时的**世界状态自报**（`data-rustlua-world`：`scene=/map=/alive=/player=@x,y/clip`）
   写进 summary 与日志。它在这里只是**证据**、不是判定：无头浏览器通过 **CDP 轮询**
   （`--remote-debugging-port` + `scripts/lib/webgl-cdp-wait.js`）等页面状态落定后再 dump DOM，
   常规模式等 `boot` 落定即 dump——停在启动场景是正常的（玩家要按键才进玩法地图）。
   有牙的那一组断言在 `scripts/verify/wechat-minigame-harness.js --drive-new-game
   --expect-runtime-spawns --drive-move` 里；`-DriveJhyt` 的**完整玩法剧本门**是
   `game_jhyt` 迁出前的历史门（§3 证据块：M1 新局 → M2 移动 → M3 背包 → M4 任务 → M5/M6 山庄↔村庄切图，
   `data-rustlua-drive=done`），**不是当前门**。两个 web 平台共用同一份 `web-runtime.js`，
   字段含义一致，可以直接对照。

同一套退出码由 `test-bundle.ps1` 原样透传（它另外用 4 表示默认的 8138…8147 这些端口都不可用）。

## 3. 历史实测证据（game_jhyt 已迁出，非当前验收门）

以下读数保留用于追溯 WebGL 平台演进；当前可复跑入口以 §2 的 `examples/game_api` 命令为准。

`powershell -File scripts/verify/verify-webgl.ps1` → `webgl_browser_ok`：

- WebGL2 可用：`webgl2: true`，渲染器 `ANGLE (Microsoft, Microsoft Basic Render Driver …, D3D11)`
- 资源可获取：`manifestEntries: 662`、`startupScene` 解析正确并成功取回、manifest 首个资源可取（811 字节）
- 存储可用性探测：`storage.available: true`（不可用时会降级到内存并标记 `fallback: true`，不抛错）
- 缺失资源可诊断：请求不存在的资源返回 `404`（不静默成功）
- 产物：`artifacts/logs/webgl/{verify-webgl-*.log,dom-*.html,summary-*.json,wasm-target-*.txt}`

`package.ps1 -Platform webgl`（M31/P3，本机已具备 `wasm32-unknown-unknown` + `wasm-bindgen`）：

- `webgl_package_ok files=6`，`Package size: 21,522.8 KB, 673 files`
- 产物：`index.html`、`web-runtime.js`、`pkg/game_web.js`（17.0 KB）、
  `pkg/game_web_bg.wasm`（39.6 KB，wasm 魔数 `\0asm` 校验通过）、`pack/`（662 项）、`fonts/`

`powershell -File scripts/verify/verify-webgl-bundle.ps1` → **`webgl_bundle_boot_failed`（exit 1）**：

- 好消息：wasm 模块**真实加载**，页面**进入了 Lua 执行**（`scripts/main.lua` 已被加载执行）；
- 坏消息（历史）：`game_jhyt` 的脚本在一个 WebGL 运行时没有实现的宿主 API 上失败——
  `[string "scripts/main.lua"]:6545: attempt to index a nil value (global 'item')`，
  失败时页面标记 `data-rustlua-boot="failed"` 并给出缺失清单：

  `app, asset, calendar, clock, container, data, day, event, grid, interact, inv, item, light,
  map, shop, sprite, tag`（17 个）

即：`web-runtime.js` 目前实现的是**演示级子集**（`log/time/input/scene/entity/transform/
transform3d/tilemap/health/physics/physics3d/animation/animation3d/audio/ui/save/particles/
camera/mesh`），与桌面引擎注册的 36 个顶层全局并不等价。桌面发行（PC）不受影响。

**历史完整玩法剧本门（2026-10-02 新增，game_jhyt 迁出后停用）**：`verify-webgl-bundle.ps1 -DriveJhyt`（URL
`?rustlua-drive=jhyt`）曾在真实浏览器里驱动 `game_jhyt` 跑完整玩法链路，里程碑逐段落定，
写 `data-rustlua-drive=done`（失败写 `failed` + 卡点 detail）。该门**不是当前验收门**。历史实测 3.6 秒跑完：

- M1 新游戏：标题确认 → 进入 `manor`（33 实体，玩法 HUD 54 UI 元素）
- M2 移动：按 w 位移非零（528,112 → 528,138）
- M3 背包开合：UI 元素 54 → 74 → 54
- M4 任务面板开合：54 → 77 → 54
- M5 真实场景切换：`manor` → `village`（alive=37 ≥ scene=31，实体保持）
- M6 返回：`village` → `manor`（alive=33，回到山庄）

动线依赖 `data/maps.lua` 的出口表（山庄出口 cell(16,1)→world(528,48)，村庄出口
cell(19,1)→world(624,48)，world=(cell+0.5)×32），改动线必须与 `web-runtime.js` 的
`JHYT_EXITS` 两边同步。该剧本门当时曾挂进 `verify.ps1` 总门（`webgl_playthrough_ok`）；
随 `game_jhyt` 迁出，它只保留为历史证据，不再是当前门。

**音频后端读数（2026-10-03 新增，只记录不断言）**：`verify-webgl-bundle.ps1` 的常规那一轮
现在多输出一行 `audio:`，来自运行时写进 DOM 的 `data-rustlua-audio`：

```
audio: kind=browser created=1 played=1 gated=0 music_played=1 music=pack/assets/audio/bgm_title.mp3
```

口径与两个坑：

* `played` 只在 `play()` 真正 resolve 时 +1，`gated` 只记 `NotAllowedError`（浏览器自动播放
  策略）。**这条 flag 是那轮新加的**（`--autoplay-policy=no-user-gesture-required`）：不加时
  同一个构建在同一台机器上读到 `created=1 played=0 gated=1`——标题 BGM 在手势前起播，被策略
  拦住，不是链路坏。运行时对被拦的 BGM 有手势补播路径（首次 `pointerdown`/`keydown` 重放），
  该路径的实测与实现见 [docs/51](51-平台插件适配.md) 的"浏览器音频后端"一节。
* 门**没有**断言 `played>0`：剧本里的输入是 JS 合成事件、不构成浏览器手势，断言会把策略问题
  报成产品问题。要断言得先解决这条，与 docs/51 的"web 时间基缺口"同段。
* 浏览器侧还多一个 `window.__RUSTLUA_AUDIO.musicProbe()`，返回 `currentTime/paused/volume/
  readyState/src`：`currentTime` 随墙钟前进才等于"真的在放"（人工实测 1.5 s 前进 1.53 s），
  `play()` resolve 只等于"开始了"。手工复现：`node scripts/dev/serve-static.js examples/game_api/builds/webgl 8765`
  → 浏览器开 `http://127.0.0.1:8765/index.html` → 控制台读这两个接缝。
* 完整剧本那一轮（`-DriveJhyt`，同一份运行时）的音频读数：
  `audio: kind=browser created=9 played=9 gated=0 music_played=4 music=pack/assets/audio/bgm_manor.mp3`
  （2026-10-03，`artifacts/logs/webgl/bundle-20261003-125502.log`）——三张地图换过曲、五条音效
  都建了元素；开过新局之后 `musicProbe().volume` 从标题期的 `1` 变成 `0.7`（`audio.init()` 只在
  `new_game()` 里写主音量，标题期两个宿主都是引擎默认 1.0，逐条推演见
  [docs/51](51-平台插件适配.md) 的"浏览器音频后端"）。
* **别同时跑两轮 `verify-webgl-bundle.ps1`**：静态服务端口默认写死 `8137`。并发时后起那轮的
  `serve-static.js` 直接 `EADDRINUSE` 崩掉（看 `artifacts/logs/webgl/bundle-serve-<stamp>.log.err`），
  页面于是吃的是**前一轮**的服务；前一轮收尾 `Stop-Process` 之后，后一轮剩下的步骤就 404，
  `data-rustlua-boot` 永远停在 `pending`，L3 契约被报成 `unavailable`（实测 2026-10-03 12:55 两轮相差
  4 秒：先起的 `-DriveJhyt` 那轮 `drive_jhyt=done` 全绿，后起的常规轮 `scene_verify=done` 之后
  `api_contract: unavailable` 判红）。这不是产品回归——同一构建单轮重跑（13:00）即
  `api_contract: ok cases=31`。要么错开跑，要么给其中一轮传 `-Port`。

关键实现细节：无头下**不能用** `--virtual-time-budget`——虚拟时间预算会让 rAF 在页面稳定后
停止调度（实测 90s 只跑 63 帧、剧本永远停在某个阶段）。`verify-webgl-bundle.ps1` 用真实时钟 +
`--run-all-compositor-stages-before-draw` 强制每帧完整合成（rAF 稳定推进），并改用
**CDP 轮询**（`--remote-debugging-port` + `scripts/lib/webgl-cdp-wait.js`，Node 22 内置 WebSocket）
替代 `--dump-dom`：后者在页面 load 事件后立即 dump、常常早于游戏 boot（boot=pending），
CDP 轮询真实时钟等状态落定再 dump（常规 bundle 等 `boot`、scene-verify 等 scene 落定、
剧本门等 `drive` 落定，超时判红）。

**引擎宿主 3D + 工程设计分辨率（2026-10-28）**：`ClashRoyale`（720×1280 竖屏）的 WebGL 包在
无头 Edge 里由引擎宿主画出完整 3D 竞技场：

- 设计分辨率取自 `pack/project.toml` 的 `window_width/window_height`（不再写死 1280×720）；
  canvas 756×441 上按 contain 落成 `fit=248x441`，门读数
  `webgl_bundle_gpu_fit_ok viewport=756x441 fit=248x441 design=720x1280 ratio=0.5624 want=0.5625`。
- 宿主把 3D 喂进渲染器的现场读数（首帧一次）：
  `[gpu] 3d_first draws=10 camera=(0.0,44.0,-20.0)->(0.0,0.0,-4.0) items=[ArenaGround@(0.0,0.0,0.0)
  River@(0.0,0.0,0.0) BridgeLeft@(-4.5,0.0,0.0) BridgeRight@(4.5,0.0,0.0) P1King@(0.0,1.4,-11.0) …]`。
- WebGL2 报告 `max_storage_buffers_per_shader_stage=0`：3D 网格/阴影走 `InstanceMode::Uniform`
  （材质布局 binding 2 = 64 字节模型矩阵），浏览器里
  `[render] 3D baseline draws/instances draws=48 instances=48 cull=false instancing=false`。
- 门：`webgl_bundle_engine_state_ok … draws=109 tris=2164`、`webgl_bundle_ok wasm=5955.5KB`，
  截图写在 `-Shot` 给的路径（fit 盒内是竞技场，盒外是页面底色）。
- **不靠浏览器也能复现这条路径**：`RUSTLUA_WEBGL2_LIMITS=1 cargo run -q -p engine --example
  royale_shot` 用 `Limits::downlevel_webgl2_defaults()` 建离屏设备，实测
  `drawables=12 instances=72 triangles=1956 draw_calls=124 nonbg=903559 green=482374 blue=53638
  red=11024`；不开该变量走存储缓冲路径（同一场景 `triangles=2440 draw_calls=99`）。
  `arena.rs::single_instance_uniform` 的两条单测钉住"这 64 字节里装的是这条 draw 的模型矩阵"——
  它曾按行取 `..16`（列只有 4 个）恒落回单位矩阵，所有网格叠在原点。

**开始界面落在 WebGL 包里 + SDF 小字号补齐（2026-10-28 同日第二批）**：ClashRoyale 加开始界面后重新
打包/过门，落地读数与修复如下：

- 开始界面 = 3D 竞技场背景 + 标题/起始手牌/`PLAY`/`WATCH AI` 叠层；`scripts/main.lua` 用
  `screen="menu"` 把战斗核冻住，菜单帧不推进 `battle`、也不进输入序列（否则确定性对拍会漂）。
  只有 PLAY/WATCH 按钮与 `Space`/`Enter` 起效——菜单底下就是竞技场，任意点开局会变成"开战 + 同帧部署"。
- 官方门（退出码 0）读数：`webgl_bundle_ok wasm=5956.6KB`、
  `webgl_bundle_engine_state_ok builtin=False sim=rust(boot ok) draws=84 tris=1868`、
  `webgl_bundle_gpu_fit_ok viewport=756x441 fit=248x441 design=720x1280 ratio=0.5624 want=0.5625`。
  `draws=84 tris=1868` 是**菜单落点**的读数，比之前纯战斗的 `draws=109 tris=2164` 低，不是回归：
  同一浏览器会话点 PLAY 后探测到 `draw_calls=109 triangles=2164`。2D 贴图这一轮是
  `textures_done=6/6`（结算横幅 + 4 张起始手牌 + 按钮），3D baseline 为 `draws=38 instances=38`。
- 点击链路实测（CDP，`artifacts/logs/webgl/menu-click-probe.js`）：点击前
  `presented frames=60 draw_calls=84 triangles=1868 input_edges=0`；点 PLAY 中心后
  `presented frames=330 draw_calls=109 triangles=2164 input_edges=2 ptrM=1/1`——**帧推进 270**，
  菜单隐藏、战斗接管。截图 `artifacts/logs/webgl/menu-webgl.png` 与 `menu-click-battle.png`
  （工程内副本为 `E:/Qoder/ClashRoyale/artifacts/webgl-menu*.png`）。
- 桌面侧不靠浏览器的断言：`royale_verify` 新增
  `menu ok: title="CLASH ROYALE" frame_in_menu=0 spawned_in_menu=0 frame_after_play=1 hidden_after_play=true`，
  后续战斗读数不变（`frame=900 spawned=6 … checksum="92cc5d0c"`）。
- **SDF 小字号整字消失**：WebGL2 没有矢量文字，宿主强制 `TextRenderMode::Sdf`；桌面 `Auto` 走矢量档
  （fontdue 按精确字号光栅化），所以这类问题桌面看不到。Noto Sans SC 的 `I` 在 18px 墨迹只有
  0.67px 宽、`-` 只有 0.63px 高，`TextLayout::build` 原来按墨迹收紧四边形，可能一个像素中心都不覆盖
  → 整条笔画消失（实测 "OPEN NG HAND"、"1 4 CARD"、"RUSTLUA ENG NE"；先试过片元着色器 4 采样
  超采样，画面零变化，排除采样问题；只把四边形拉到 1.001px 仍会漏，因为退化采样点仍可能落在墨迹外）。
  最终修法（`engine/crates/rustlua-render/src/text.rs`）：墨迹窄于 1px 时四边形铺**整个带 padding 的
  图集格**，墨迹保持原尺寸落在格内，边缘由 SDF 过渡区解出；单测
  `sdf_quads_never_fall_below_one_pixel` 钉住"每个字形四边形 ≥1px"，与矢量档的
  `vector_quads_never_fall_below_one_pixel` 成对。片元侧保留 4 点覆盖超采样
  （`engine/crates/rustlua-gpu/shaders/textured.wgsl`），`cargo test -p rustlua-gpu
  every_builtin_shader_yields_a_valid_interface` 通过。修复后菜单文案与战斗 HUD
  （"ELIXIR 6.1"、"HP 320"、"DMG 52"、"RNG 1.4"）在 WebGL2 下完整。
- 菜单文案统一 ≥18px：15px 下同一批字仍会丢笔画（"KN GHT"、"DEI ERM N STIC"）。这是**当前 WebGL2
  SDF 档的下限经验值**，不是排版偏好；小字号排版要先复核这条。

## 4. 已知限制

- **宿主 API 子集**（原"M31/P3 实测未解决"一条已推进，2026-09-19 复测）：真发布包在无头 Edge 里
  `missing_host_api=0`、`boot=running`、canvas 有 15,987 个非背景采样点、世界自报
  `scene=17 map=main alive=17`，即**启动路径不再因缺失全局停下**。这只证明"启动 + 进入 Lua +
  画出画面"，**不等于**"WASM 跑通完整剧本"。`game_jhyt` 迁出前曾由完整玩法剧本门覆盖后者
  （见 §3 历史证据块）；该门已停用，当前浏览器回归只承诺平台契约、产物启动与场景切换机制。
  真正"浏览器内可玩"的两条路仍是：
  1. 把宿主 API 编译进 wasm（引擎侧 `core/script.rs` 的 Lua 桥 + `user_dir`/`save`/`input` 的
     wasm 实现，渲染走 wgpu 的 WebGL2 后端）——工作量最大，但能力与桌面一致；
  2. 明确"WebGL 只支持演示级子集"，把子集写成契约（允许的全局清单），让游戏工程按平台分叉，
     并在 `package.ps1 -Platform webgl` 时对不满足子集的工程**构建期报警**（而不是运行期报错）。
  当前默认按 (1) 规划、(2) 兜底（缺失清单已可机器读取：`bundle-summary-*.json` 的
  `missingHostApi`/`missingCount`）。

- **WP10（2026-09-27 立项）**：按 (1) 落地，设计见 `tasks/done/WP10-WebGL宿主API编译进wasm.md`。
  工具链事实：mlua-sys 的 build 用 `cc` crate 编译 Lua C 源码，`wasm32-unknown-unknown` 无 C 编译器
  → 整引擎 script.rs 进 wasm 不可行；方案①落地 = 17 个宿主 API 以**纯 Rust** 实现进 `game_web` wasm
  （wasm-bindgen 导出），fengari Lua 经 `web-runtime.js` 桥接（两条 web 路径共用）。
  Phase 1（批次 A：`app/clock/calendar/day`）已实现：`engine/crates/game_web/src/host_api.rs` +
  桥 + index.html 接线；缺失清单 17 → 13（eager `missingHostGlobals()`，运行门禁 boot 正常）。
  批次 B/C 见工作包文档。
- **浏览器回归验证的是平台契约 + 产物启动 + 场景切换机制**：常规 `verify-webgl-bundle.ps1`
  断言启动与场景切换机制（scene-verify）；`game_jhyt` 迁出前的 `-DriveJhyt` 完整玩法门只保留为历史证据，
  不是当前门；微信真机 harness 覆盖摇杆链路。
- **证据分档**：本页的 WebGL 结论按 [docs/89](89-平台证据矩阵与真机分档.md) 的 E0–E4 登记；
  当前矩阵为 **E3**（真实浏览器 + 硬件 WebGL2 的 boot/present/截图）。SwiftShader、WARP、
  Basic Render Driver 等软件适配器最高只算 E2；托管 runner 无 GPU 时必须显式 blocked/跳过，
  不得显示为通过。E3 只证明“这一帧真的画出来了”，不等于完整玩法、输入与存档（E4）。
- **Lua VM 随包分发、不依赖 CDN**：`index.html` 引 `./pkg/game_web.js`（wasm-bindgen 胶水）并实例化
  `./pkg/game_web_bg.wasm`——**Lua 就在那份 wasm 里**（mlua + vendored Lua 5.4），离线/纯内网可运行。
  fengari 回退已随 WP10 移除：低于新 EH 门槛的引擎现在连模块都编译不过，页面在下载 wasm 前
  就用 `EH_FLOOR` 给出可操作的提示（见 `plugins/webgl/index.html` 与 `scripts/verify/verify-webgl-eh.ps1`）。
- **本机曾装不上 wasm32 目标**，原因不是网络不通：`rustup target add wasm32-unknown-unknown` 用的是
  **已装 toolchain 的 manifest 里烘死的绝对 URL**（`~/.rustup/toolchains/<tc>/lib/rustlib/
  multirust-channel-manifest.toml`），那份 manifest 指向的镜像对该文件返回 403，而
  `RUSTUP_DIST_SERVER` 对已装 toolchain 的组件下载无效。把 manifest 里的镜像前缀改成
  `https://static.rust-lang.org/dist/` 再 `rustup target add` 即成功（2026-09-19 实测；
  同样的提示写进了 `scripts/verify/verify-webgl.ps1` 的诊断文件）。zig 与 wasm-bindgen CLI 现在
  都由 `package.ps1` 按需解析/安装（见 §2.1），不再需要手工 `cargo install`。
- 不承诺移动端浏览器与触摸设备体验；桌面无头浏览器结果不等同于桌面发行验收结果。
