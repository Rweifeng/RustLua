# WebGL 平台插件

浏览器 WebGL 发布所需的平台侧文件都放在这个目录，`scripts/build/package.ps1 -Platform webgl`
会把它们复制/生成进发布包。

- `web-runtime.js`：浏览器运行时。负责从 `pack/` 读取工程与场景、经 **wasm Lua 桥**（`__RUSTLUA_LUA_BRIDGE`，执行层在 wasm 侧 mlua）执行 Lua、
  把 `ui.*` 调用与场景静态 UI（`UiLayout` + `Image`/`Text`）画到 2D canvas，并接入
  键盘/鼠标输入、音频后端（浏览器 `new Audio` / 微信 `wx.createInnerAudioContext`，
  验收读数写在 `data-rustlua-audio`）与启动自检标记（`data-rustlua-boot` / `data-rustlua-drawn` / `data-rustlua-ui-*`）。
  **微信小游戏发布共用这一份文件**（见 `plugins/wechat-minigame/README.md`）。
- `index.html`：浏览器页面模板。`package.ps1` 负责替换 `__PUBLISH_NAME__` /
  `__PUBLISH_NAME_JSON__` / `__FONT_PATH__` 三个占位符（标题、脚本字符串与字体路径）。
  `__FONT_PATH__` 当前替换为**空串**：webgl 不随包带 17 MB 完整字体，`web-runtime.js` 的
  `loadGameFont()` 检测到空路径直接跳过，中文由浏览器系统字体（`sans-serif`）渲染。
  若日后要字体保真，可改为打包期子集字体（微信侧已是 247 KB 子集方案）。
- `test-webgl.bat`：**包内双击壳模板**。`package.ps1` 把它复制进每个 webgl 产物目录；
  它不写死游戏工程名或目录深度，定位引擎仓库根（含 `scripts\test\test-bundle.ps1` 的目录）的顺序是：
  ① `RUSTLUA_ROOT` 环境变量；② 发布时由 `package.ps1` 烧进脚本的构建机仓库绝对路径（游戏工程在
  引擎仓库之外时，例如游戏在 `D:\GitHub\Helios9`、引擎在 `D:\GitHub\RustLua`，向上查找永远找不到）；
  ③ 从产物目录向上查找、并在每一级扫描同级目录（引擎与游戏互为兄弟目录的常见布局）；
  ④ 都找不到时（产物被搬到别的机器/目录）不报“无法验证”就退出，而是退化为纯静态服务：
  有 `python`/`py` 就 `python -m http.server`，否则打印手工启动命令并以 2 退出。
  必须由发布脚本复制、不能手工丢进产物目录：`scripts/build/release-atomic.ps1` 的原子替换会把发布根下
  所有非 `.staging-*`/`.backup-*` 条目移入备份后删除，手工文件活不过一次发布。
- `pkg/game_web.js`、`pkg/game_web_bg.wasm`：发布时由 `wasm-bindgen` 生成（不入库）。
  wasm 即 Lua 执行层（mlua 移植，Lua 5.4 + vendored），另导出 6 个 Lua 桥函数
  （`lua_boot` / `lua_do_string` / `lua_call_global` / `lua_register_js_callback` /
  `lua_missing_globals` / `lua_execute_main`）收编全部 Lua 交互。

## 限制

`web-runtime.js` 只读**明文** `pack/`：它不做 RustLua 解包，也不做 gzip 解压（那是 Rust 运行时的能力）。
因此 `package.ps1 -Platform webgl|wechat-minigame` 会拒绝 `-Encrypt` / `-Compress`，
避免产出"打包成功但运行不起来"的发布包。

## 发布与验证

```powershell
# 发布
powershell -NoProfile -File scripts\build\package.ps1 -Platform webgl

# 一条命令试玩：自动发现本机唯一的合格产物 → 验证 → 起本地服务
powershell -NoProfile -File scripts\test\test-bundle.ps1

# 只做产物层验证（启动静态服务器 + 无头浏览器，断言 boot 与画面像素）；
# 省略 -BundleRoot 时同样自动发现
powershell -NoProfile -File scripts\verify\verify-webgl-bundle.ps1

# 完整玩法剧本验收：URL `?rustlua-drive=jhyt` 在真实浏览器里驱动 game_jhyt 跑完整玩法链路
# （标题确认 → 新游戏(manor) → 移动 → 背包/任务面板开合 → 山庄↔云泽村真实切图 → 回山庄），
# M1–M6 里程碑逐段落定，`data-rustlua-drive=done` 才算通过；已挂 verify.ps1 总门
# （webgl_playthrough_ok）。与 -Drive 互斥（后者是 `?rustlua-drive=auto` 的最小剧本）。
powershell -NoProfile -File scripts\verify\verify-webgl-bundle.ps1 -DriveJhyt
```

## Rust GPU 宿主（默认开，`?rustlua-gpu=0` 关）

`package.ps1 -Platform webgl -Gpu2d` 把引擎 GPU 2D 宿主编进 wasm，**默认就走这条通道**：
它从工程启动场景启动并执行工程脚本，`?rustlua-sim=scene-only` 只用于隔离渲染诊断。

默认值曾经是反的（要显式 `?rustlua-gpu=1`），理由是"未启用时沿用既有 Canvas2D 宿主"；
第 48 轮把旧 JS 世界改成默认不启动之后，这句话就不成立了——旧世界不跑、GPU 又不默认开，
默认页面就**没有任何帧所有者**：`boot=ok`、控制台一条错都没有、纯黑一屏（实测默认 URL 截图
1,967 B vs `?rustlua-gpu=1` 48,820 B 的标题画面）。所以默认改成开，并留两个显式出口：

| URL | 谁画 |
| --- | --- |
| （不带查询串） | Rust GPU 宿主（推荐）；**产物没编 GPU 宿主时自动退回旧 JS 世界** |
| `?rustlua-gpu=0` | GPU 那条路不画。`-Gpu2d` 产物上就没有别的绘制者了（空屏，只验启动链时用）；**非** `-Gpu2d` 产物本来也没有 GPU 宿主，仍走下面的兜底 |
| `?rustlua-js-host=1` | 旧 JS/Canvas2D 世界；此时 GPU 让位（要两层同框就两个开关都写） |
| `?rustlua-js-host=0` | 显式禁止旧世界（含上面那条兜底），配合 `?rustlua-gpu=0` 得到"谁都不画" |

那条兜底是**能力探针**、不是猜测：`index.html` 留住 `init()` 的返回值（wasm-bindgen `--target web`
的 `init()` 解析出来的就是 `instance.exports`），看 `gpu_host_run` 在不在——`mod gpu_host` 带
`cfg(feature = "gpu2d")`，所以不带 `-Gpu2d` 的产物里它**真的不存在**。这类产物因此回到
"单宿主 Canvas2D"（它本来就只有这一条路），页面上会打一行
`[host] this build has no GPU host …` 说明是兜底在跑，而不是静默改变形态。

GPU 宿主用浏览器 `requestAnimationFrame` 时间戳驱动共享 60 Hz `FrameClock`，追帧上限为 8 步，
单帧 elapsed 上限为 0.25 秒。`?rustlua-gpu-frames=N` 仅用于自动化有限帧回归；不设时持续运行。
页面隐藏时重置时间基准、释放 Rust 侧按键/鼠标/摇杆并暂停浏览器音频；恢复时从新的时间基准继续。
这些生命周期接线目前只覆盖 WebGL GPU 宿主，不能据此推断微信入口行为。

```powershell
# Rust-only 真实发布包跑满 240 个 present 帧（不启动共享 JS 世界）
powershell -NoProfile -File scripts\verify\verify-webgl-bundle.ps1 `
  -BundleRoot examples\game_jhyt\builds\webgl -Gpu2d -StubJsRuntime `
  -SimRoute script -GpuFrames 240 -NoSceneVerify
```

产物的定位规则收在 `scripts/lib/bundle-discovery.ps1`：扫 `examples\<工程>\builds\webgl`，
标记文件清单与 `package.ps1` 的产物校验数组**逐项一致**（含 `pkg/game_web_bg.wasm`——正是它把随包
wasm 核心之前的历史产物挡在发现之外，否则一个「index.html 与 wasm 都在、却在浏览器里进不了 Lua」
的包会被选中）。本机有多个合格产物时不做猜测，要求显式 `-BundleRoot`。

发布包目录下还带一个 `test-webgl.bat`：双击即验证并起本地服务器，
然后浏览器打开 `http://127.0.0.1:8137/` 即可试玩。默认端口被占时它会自动改用
8138…8147 中第一个空闲端口（验收与服务同端口，屏幕上打印的地址即实际地址）；
验证失败时双击窗口不会立刻关闭，工具/管道调用则不暂停。

## 画面自检

`verify-webgl-bundle.ps1` 除了断言 `data-rustlua-boot`，还读取运行时写入的画布采样。

**这些读数默认不写**（`web-runtime.js` 的 `DIAGNOSTICS_ON`）：它们要么是全画布 `getImageData`
（一次 GPU 同步读回 + `width×height×4` 临时内存），要么每帧两次跨 wasm 边界的 Lua 调用，
而发布包里没有任何消费方。要读就先打开诊断：

- URL 加 `?rustlua-diagnostics=1`，或设置 `window.__RUSTLUA_DIAGNOSTICS = true`（`__RUSTLUA_DEBUG` 同样认）；
- 两个验收入口（`verify-webgl-bundle.ps1`、微信 harness）**已显式打开**，所以照常跑门即可；
- 例外：`data-rustlua-timing`（`steps=`/`dropped=`/`acc=`）**常驻**——三个数字、无跨界调用，
  而"刷新率无关性"要在真机上不开任何开关就能自证。
- 同样**常驻**的还有 `data-rustlua-input`（`frames=`/`bits=`/`unmapped=`）：每帧输入走的是
  `RLFI` 批量二进制（一次跨界、原地改常驻表），这三个数都是 JS 侧计数器、不额外跨界，
  却是"输入协议真的在落地"的唯一免开关读数：
  `bits` 恒为 0 说明宿主与 wasm 对"这一帧该变哪些位"理解不一致；
  `unmapped` 列出行不进线路键表的键名（`unmapped=0` 才说明宿主送来的键名线路表全认得）——
  "某个键按了没反应"因此能一眼分辨是"宿主没送到"还是"线格式不认这个名"。

打开后可见的读数：

- `data-rustlua-drawn`：非背景色采样点数量。`-1` 表示像素不可读，`0` 表示"启动了但黑屏"（判定失败）。
- `data-rustlua-ui-elements` / `data-rustlua-ui-summary`：当前帧由 Lua `ui.*` 绘制的元素数量与 id 摘要。
- `data-rustlua-world`：**世界状态**，每帧刷新：
  `scene=<场景声明实体数> map=<当前地图> spawn=<落点|none> alive=<存活实体数>
  player=<主角名>@x,y/<当前动画> drawn=<渲染器侧主角>x,y`。
  前四项由 Lua 侧给，`scene=`/`drawn=` 由渲染器侧补。

这样可以区分"Lua 在跑"和"真的画出了画面"，避免出现启动成功却没有任何画面的情况。

`data-rustlua-world` 再往前一步，区分的是"画面在动"和**世界真的在动**：一个只有背景与 HUD 的
画面同样能让 `drawn` 与 `ui_elements` 全绿。`alive` 少于 `scene` 说明实体表在场景切换中丢了，
`alive` 等于 `scene` 说明"运行期生成角色"（`entity.spawn` + `sprite.set` + `animation.attach`）
这条链路没生效，`player=` 与 `drawn=` 不一致说明**回写通道**（Lua → 渲染器）断了。
微信小游戏的无头 harness 用这三个量做质量门（`--drive-new-game --expect-runtime-spawns
--drive-move`），WebGL 与微信共用同一份运行时，因此两边读到的字段含义完全一致。
