// 微信小游戏发布包的无头验证器（scripts/verify/wechat-minigame-harness.js）
//
// 现状说明：CI/本机没有微信开发者工具与真机，因此这里用 Node 伪造一层 `wx` API，
// 加载发布包里的 game.js → wechat-adapter.js → web-runtime.js，真实执行：
//   - 读取 pack/ 资源（manifest / project.toml / 场景 / Lua 模块 / 贴图）
//   - 用 Fengari 跑 Lua 主脚本并驱动若干帧
//   - 触摸/键盘事件桥接
// 断言的是"这些东西真的被执行了"，而不是"文件存在"。
//
// 用法：node scripts/verify/wechat-minigame-harness.js <发布目录> [--frames N]
//   --drive-new-game          走玩家真实路径（标题按确认 → scene.load 换场景）
//   --expect-runtime-spawns   断言运行期生成了实体（alive > 场景声明数）
//   --drive-move N            世界起来后按住方向键 N 帧，断言主角坐标真的变化
//   --check-api-contract      再把 L3 行为契约（PC 那份 lua_api_contract.lua）注入这个活体
//                             Lua 状态跑一遍，与 PC transcript 逐行对拍；不一致 exit 1
//   --probe-host-api a,b,c    问活体 Lua 状态"这几条宿主 API 实没实现"（维护豁免表用，只出证据）
//   --check-save-persist      存档落盘（需配合 --drive-new-game）：往独立槽位写 blob/map.state/落点，
//                             断言宿主存储里真的出现 save_version=2 的 payload、清内存后 load 读得回来，
//                             并跑一遍真实 save_manager 的存-清-读往返；证据 save_persist="ok,probe=…,game=…"
//   --check-ui-layer-order  UI 两层的绘制序（需配合 --drive-new-game）：取最后一帧假 ctx 记下的
//                             drawImage src 序列，断言预设卡底（ui_skill_card_9s.png）整批排在
//                             动态招式图标（ui_skill_*.png）之前——反了图标就被不透明卡底埋掉。
//   --check-depth-order     角色遮挡跟脚位 Y（需配合 --drive-new-game）：三件 actor 层探针按已知 Y
//                             挂上，取最后一帧假 ctx 记下的 drawImage src 序列，断言"Y 变了 ⇒ 画的
//                             先后跟着翻"以及翻的方向（原生对应门是 jhyt_m35_depth_sort）。
//   --check-foreground-order 前景/投影两条**层带**（需配合 --drive-new-game）：三件探针分别落
//                             world+投影 order、actor、foreground+遮断 order（两个 order 当场从玩法
//                             自己的 data/lighting.lua 读，不在门里抄第二份），断言画的先后按层带走；
//                             再看盘上真的 16 张投影贴片全排在主角之前、11 件遮断物全排在主角之后；
//                             反面对照只改层名不改 order，必须翻过来——翻不过来就说明起作用的是
//                             order 而不是层带，那 sorting_layer 在这台宿主上就是死数据。
// 退出码：0 通过、1 失败（失败原因打印到 stderr）。
'use strict';

const fs = require('fs');
const path = require('path');
const os = require('os');
const vm = require('vm');
const http = require('http');
// 真机代码包规则（后缀白名单 / 被编译的文件）：与构建期、适配层判据同源。
const rules = require('../lib/code-package-rules.js');

// async：远端模式需要在 require(game.js) **之前**把本地服务起好并落配置，
// 而适配层在 start() 时就会读 remote-assets.json（同步时机）。
async function main(argv) {
  const root = path.resolve(argv[0] || '.');
  // 未处理的 Promise 拒绝必须被抓住。分包失败改走"可见但非致命"的通道之后，最危险的回归就是
  // 某个内部 Promise 悄悄 reject 掉——小游戏里那表现为彻底的静默（没有 unhandledRejection 提示），
  // 而"失败必须响亮"正是这一形态的核心承诺之一。
  const unhandledRejections = [];
  process.on('unhandledRejection', (reason) => {
    unhandledRejections.push(String((reason && reason.message) || reason));
  });
  let frames = 12;
let noFrames = false;
  // 模拟不同宿主对**代码包/分包路径形式**的接受程度：开发者工具、真机、不同基础库并不一致，
  // 适配层必须都能读通（--wx-path-style root|slash|sub-root|no-utf8）。
  let wxPathStyle = 'root';
  let wxPathStyleGiven = false;
  // 模拟宿主的 platform（--wx-platform ios|android|devtools|harness）：
  // 决定音频后端选 wav（iOS）还是 ogg（其余），与真机格式矩阵一致。
  let wxPlatform = 'harness';
  // 远端回落模式：
  //   auto    = 包内**读不到** pack/（整个资源包都在远端），应有远端证据并通过
  //   thin    = 瘦首包：pack/ 只留骨架（game.js/project.toml/settings.toml/manifest.txt），
  //             重资源全部走远端；此时包内读取必须**照样命中**（包内优先），远端只补缺
  //   corrupt = 应被校验和拦下；down = 应快速失败（不许挂死）
  let remoteMode = 'off';
  // 瘦首包/远端服务用的资源包根目录（内含 pack/）；默认就是发布目录本身。
  let remoteRoot = null;
  // 模拟"宿主连 Image.src 都不让改写"的基础库：用于验证适配层在远端模式下
  // **响亮失败**（而不是静默丢贴图），以及包内完整时的容忍行为。
  let frozenImageSrc = false;
  // 冻结用例的**自证探针**：只统计不猜测——setter 被调用了几次、第一个实例的 own 描述符后来
  // 是否还是我们那份（setter 身份比对）、现在 `configurable` 是什么。第 54 轮在这条用例上耗了两轮
  // 推理都没定位（排除压缩、排除"抛了没打出来"），所以把判据直接做成读数打出来。
  let frozenSrcSets = 0;
  let frozenSrcProbe = null;
  // 模拟微信基础库的 Image 形态：`src` 是**原型上的** class 访问器（实例上没有 own 描述符）。
  // 只看 own 描述符的适配层会静默退化成 `image._src = value`，宿主永远不开始加载 →
  // 启动卡死 + 黑屏 + 0 error（这正是实测踩到的开发者工具黑屏）。
  let prototypeImageSrc = false;
  // 模拟基础库 2.32.3 的 `k$` 包装类形态：`src`、`onload`、`onerror` **全在原型上**，
  // 而且真实 image 的回调是**构造时**接成 `this.__onload` 的（宿主的 setter 把回调存进私有字段）。
  // 只看"能不能写 src"是不够的：回调桥接在私有字段上时，用 own property 盖住 `onload`
  // 就等于把桥拆了 —— 贴图加载成功也传不回运行时，症状同样是"卡死 + 0 错误 + 全黑"。
  let imageCallbackBridge = false;
  // 模拟"宿主收下了 src 却永远不回调"的基础库：src 写进去了（连 pending 都记了），
  // 但既没有 onload 也没有 onerror。运行时的贴图 Promise 于是永不 settle——
  // 这正是启动看门狗要覆盖的场景（无此形态时看门狗自己也无法被验证）。
  let silentImageSrc = false;
  // 期望"启动卡死"是**预期行为**：此时断言适配层的看门狗确实报了警并画到了屏幕上。
  let expectBootStall = false;
  // 看门狗超时（毫秒），通过存储注入给适配层（见 wechat-adapter.js 的 rustlua_boot_timeout_ms）。
  let bootTimeoutMsOverride = 0;
  // harness 自己的启动等待上限，默认 30s；卡死用例要把它压到几秒，否则一条用例跑 30 秒进不了质量门。
  let bootDeadlineOverride = 0;
  // 模拟微信开发者工具的壳：它自带半套 DOM，`document` 已被占用且**不可写**——
  // 这正是 "TypeError: document.getElementById is not a function" 的现场（实测报错）。
  //   stub    = 不可写的残缺 document（缺 getElementById/createElement/body/fonts）
  //   frozen  = 不可写**且冻结**的 document（补不齐 → 适配层必须响亮失败）
  // --host-window separate = 宿主另有一个独立 window 对象（不是 globalThis）
  let hostDocument = '';
  let hostWindowMode = '';
  // 上屏画布与 wx.createCanvas() 返回值不一致的宿主形态（见下面的 offscreenCanvas 说明）。
  // --debug-overlay：开启适配层的屏幕自证覆盖层（走 wx.getStorageSync('rustlua_debug_overlay')）。
  let hostCanvasMode = '';
  let debugOverlay = false;
  // 期望"贴图拿不到 → 屏幕上出现红色警示条"（配合 --remote down 使用）。
  let expectImageBand = false;
  // 走**玩家的真实路径**：在标题界面按确认（空格）→ `title_menu.update()` →
  // `on_click('BtnStart')` → `scene.load("manor")`。只跑标题界面的用例（默认）永远
  // 走不到这条路径，所以"600 帧全绿但点开始新游戏就崩"曾经是覆盖盲区：
  // 引擎里 `scene.load` 是**排队的场景切换**（switch 后重跑 on_create），
  // 而 web 运行时若不换场景数据，`update()` 会立刻按"已在玩法地图"分支执行。
  let driveNewGame = false;
  let driveFrame = 3; // 第几帧按下确认键（前面留几帧让标题界面完成首帧绘制）
  // 断言"运行期生成了实体"（alive > 场景声明数）：敌人/NPC 这类不在场景里写死的角色
  // 全靠 entity.spawn + sprite.set + animation.attach 这条链路，它坏了画面"不报错但没人"。
  let expectRuntimeSpawns = false;
  // 世界确认之后，按住**运行时自己从触摸摇杆派发出来的键**若干帧，断言主角坐标真的变了。
  // 这条覆盖的是整条宿主契约链路：输入 → 游戏 → physics.set_position/transform.set →
  // 回写通道 → 渲染器。游戏把摇杆键解释成什么动作是游戏的事，所以按哪个键由运行时产出，
  // 不由用例硬编码。
  let driveMove = 0;
  let touchStickMove = 0;
  let attackFrames = 0;
  let bagFrames = 0;
  // 「更多」键 + 动作盘端到端（触摸 → JS 适配层 → virtual_pad → 注入物理键 → 动作层）。
  let actionDiskFrames = 0;
  // 帮助页的操作说明按平台分叉：这台宿主是触屏 ⇒ 必须自己选出"屏上控件"那一支并画出来。
  let checkHelpPage = false;
  // 角色遮挡跟脚位 Y（M35）：web 是引擎的第二份实现，排序键与合批都是重写的，
  // 原生门全绿不代表这边也绿 ⇒ 在真实宿主上直接看 drawImage 的先后。
  let checkDepthOrder = false;
  // 前景遮断与投影贴片这两条**层带**（foreground / world+负 order）在这台宿主上到底生不生效
  // （M72-06）。与上面那条同理：web 的排序键与绘制循环是另写的一份，只能看 drawImage 的先后。
  let checkForegroundOrder = false;
  let checkUiLayerOrder = false;
  let checkSavePersist = false;
  // 分包挂载行为——新发布形态（主包 + 单分包）的核心**宿主语义**，与 `--wx-path-style` 正交：
  //   auto      = 默认。game.json 真的声明了 pack 分包时按"未挂载则读不到 pack/"模拟，并成功挂载
  //   off       = 关掉分包模拟（声明了分包也当普通目录读）——用来把"方言"这一轴单独隔离出来
  //   ok        = 显式要求"声明了分包 + 成功挂载"（分包包上等价于 auto，便于用例自述意图）
  //   never     = 永不挂载（fail），pack/ 从头到尾读不到 → 断言首屏照常 + 失败可见且响亮
  //   delay     = 第 N 帧才挂载（N = --subpackage-delay-frames），用来证明"首屏不等分包"
  //   fail-once = 首次失败、冷却后重试成功（验证失败不会变成永久瘫痪）
  let subpackageMode = 'auto';
  let subpackageDelayFrames = 0;
  let expectPackFailure = false;
  // `--no-wasm`：**不**暴露 WXWebAssembly，模拟"wasm 桥不可用"的宿主形态（微信开发者工具/
  // 极旧基础库）。契约：wasm 失败不得影响 Lua 启动——clock 走 Lua 兜底（web-runtime 的
  // genericCompat）、boot 照常成功、适配层必须显式报告 __RUSTLUA_HOST_API 未接线。
  let noWasm = false;
  // `--wasm-tag-polyfill-probe`：把"WXWebAssembly 收到 JS 伪造的 tag 时接不接受"这个
  // 决定性问题做成机检守卫（见 wasm-bridge.js:91 的"关键验证点"）。用一份只导入单个 tag
  // 的极小 wasm 走宿主那条**路径式 instantiate**，分别喂 PolyfillTag（JS 对象）与真
  // WebAssembly.Tag，打印 `polyfill_tag_probe=` / `real_tag_probe=` 两个读数。
  let wasmTagPolyfillProbe = false;
  // L3 行为契约对拍（可选，默认关）：把桌面基线那份 `lua_api_contract.lua` 经 bridge
  // 注进**这个已打完补丁的活体 Lua 状态**跑一遍，与 PC transcript 逐行对拍。
  // 判据是返回值形状，不是名字——名字两边都在（L2 清单 54 个覆盖点，
  // `node scripts/check-web-api-overrides.mjs（已随 B8 退休）` 给数），所以只有跑同一份用例
  // 才能抓到"补丁版 clock.now() 少三个字段"这类分叉。非默认开：微信侧与 webgl 侧共用
  // 同一份补丁层，当前已知 3 条残留分叉（见任务 #9），默认开会红掉整条 harness。
  let checkApiContract = false;
  // 模拟"宿主不给读代码包里的某个文件"——**真机实测**：
  //   readFileSync('game.json') 一律 permission denied（平台配置不向 FileSystemManager 开放，
  //   与小程序侧 app.json 同理）。这条必须能复现，否则"适配层拿它当判据"这类缺陷在无头测试里全绿。
  // 逗号分隔的路径列表（相对代码包根，如 `game.json` 或 `mainpack/project.toml`）。
  const denyCodeFiles = [];
  // `--expect-no-read X`：拒绝读 X，并**要求适配层一次都没读它**。用来钉死"适配层不得再把某个
  // 文件当判据"——实测踩过：拿 `game.json` 当"要不要挂分包"的判据，而它在真机上读不到，
  // 于是分包静默不挂。这个方向与 `--deny-code-file` 相反（那个要求"确实挡住过"，证明用例非空转）。
  const expectNoReadFiles = [];
  // `--deny-code-dir <前缀>`：**真机实测规则**——代码包里只有"根目录文件"与"已声明的分包 root 下"
  // 的可读，其余子目录一律 `permission denied`（文件明明在项目里、也不在 ignore 列表里）。
  // 与 `--deny-code-file` 的区别：这个是**按目录前缀**拒绝，用来复现真机的整体行为，不是单点。
  // 校准依据（同一份日志）：`remote-assets.json`（磁盘上也没有）报 `not found`，
  // 而 `mainpack/project.toml`（磁盘上有）报 `permission denied` —— 两种报错必须分开建模，
  // 否则"读不到"这件事在无头测试里永远含糊。
  const denyCodeDirs = [];
  // `--probe-host-api a,b,c`：拿活体 Lua 状态问这几条宿主 API 到底实没实现（rawget 下钻，
  // 不碰缺失代理），只打证据行、不判定。维护豁免白名单时用它判断"这条还缺吗"。
  const probeHostApi = [];
  // `--dump-diag`：跑完后把适配层的 `__RUSTLUA_DIAG()`（即 `__RustLuaWechat.diag()`）整个
  // 以 `RUSTLUA_DIAG <json>` 打到 stdout，供人工核对 shim 补齐状态（document_shim 的
  // replaced/patched/blocked/missing/hostKeys）、wasm 段等。默认关，不影响任何门读数。
  let dumpDiag = false;
  // `--gpu-probe`：打开适配层的引擎画布探针（`globalThis.__RUSTLUA_GPU_PROBE = true`，
  // 见 wechat-adapter.js 的 probeEngineCanvas）。默认关 ⇒ 自报里 `engine_probe=off`，
  // 与生产口径一致；打开后才有 `unavailable`（内核没编 GPU 路径）/`ok`/`failed`。
  let gpuProbe = false;
  // `--engine-host`：打开适配层的**引擎宿主**（`globalThis.__RUSTLUA_ENGINE_HOST = true`，见
  // wechat-adapter.js 的 engineHostStart）。与探针分开：探针只回答"能不能起渲染栈"，宿主是
  // "真的起一个并按帧出帧"。
  //
  // **注意（P1 第二片之后）**：Rust 宿主的原子模式已经是**生产默认**，所以"不带开关 = 宿主关"
  // 这条口径不再成立——不带开关时宿主是**开着**的（自报 `engine_host_source=main-canvas(visible-takeover)`）。
  // 这个旧开关仍然可用（打开它不改变"宿主开着"这个事实），保留是为了不动既有用例的调用面。
  let engineHost = false;
  // `--rust-scene-host-off`：显式关掉**Rust 宿主原子模式**（`globalThis.__RUSTLUA_RUST_SCENE_HOST = false`）。
  // 它是那条逃生门的守门用例：关掉之后自报必须逐字回到翻转前的旧形态（`engine_host=off` +
  // `reason=switch-off`），证明"显式关还能用"，而不是"默认还是关"。
  // （B8：`--rust-scene-host-off` 已退休 —— 旧世界删除后，关掉原子宿主没有可回退的形态。）
  // `--host-direct-boot`：**宿主直启**（B8 第一步，默认关）—— 不加载旧世界 `web-runtime.js`，
  // 启动编排由适配层 + 宿主完成（`globalThis.__RUSTLUA_HOST_DIRECT_BOOT = true`，见
  // `wechat-adapter.js` 的 `hostDirectBoot`）。开它是为了**在删掉 414 KB 之前**把"补丁特有的行为"
  // 暴露出来，而不是删完才发现。
  // （B8：`--host-direct-boot` 已退休 —— 宿主直启现在是**唯一路径**，不再是开关。）
  // `--engine-host-tick`：让**宿主**接管 Lua 固定步（`tick: "lua"`）。默认关 —— 老 JS 世界每帧
  // 也在跑固定步，两边同时跑就是把世界推进两次。打开它才能验"宿主推进模拟"这条路。
  let engineHostTick = false;
let engineHostOffAt = 0; // WP7-94：第 N 帧把"谁推进世界"的标记还回运行时（0 = 不还）
let rafFrameCount = 0; // WP7-94：路径无关的帧计数（每帧都经过 rAF 垫片）
  const hostStubs = {};
  for (let i = 1; i < argv.length; i++) {
    if (argv[i] === '--frames' && argv[i + 1]) frames = Number(argv[++i]) || 12;
if (argv[i] === '--no-frames') noFrames = true;
    else if (argv[i] === '--gpu-probe') gpuProbe = true;
    else if (argv[i] === '--engine-host') engineHost = true;
    // （B8：`--rust-scene-host-off` 的解析已删，见上面声明处的说明。）
    // （B8：`--host-direct-boot` 的解析已删。）
    else if (argv[i] === '--engine-host-tick') { engineHost = true; engineHostTick = true; }
    // WP7-94：接管→交还往返用例。只改那个全局标记，**不碰** engineHostFinish（宿主收尾语义不动）。
    else if (argv[i] === '--engine-host-off-at' && argv[i + 1]) { engineHost = true; engineHostTick = true; engineHostOffAt = Math.max(0, Number(argv[++i]) || 0); }
    else if (argv[i] === '--wx-path-style' && argv[i + 1]) { wxPathStyle = String(argv[++i]); wxPathStyleGiven = true; }
    else if (argv[i] === '--wx-platform' && argv[i + 1]) wxPlatform = String(argv[++i]);
    else if (argv[i] === '--remote' && argv[i + 1]) remoteMode = String(argv[++i]);
    else if (argv[i] === '--remote-root' && argv[i + 1]) remoteRoot = path.resolve(String(argv[++i]));
    else if (argv[i] === '--image-src-frozen') frozenImageSrc = true;
    else if (argv[i] === '--image-src-prototype') prototypeImageSrc = true;
    else if (argv[i] === '--image-callback-bridge') imageCallbackBridge = true;
    else if (argv[i] === '--image-src-silent') silentImageSrc = true;
    else if (argv[i] === '--expect-boot-stall') expectBootStall = true;
    else if (argv[i] === '--boot-timeout-ms' && argv[i + 1]) bootTimeoutMsOverride = Number(argv[++i]) || 0;
    else if (argv[i] === '--boot-deadline-ms' && argv[i + 1]) bootDeadlineOverride = Number(argv[++i]) || 0;
    else if (argv[i] === '--host-document' && argv[i + 1]) hostDocument = String(argv[++i]);
    else if (argv[i] === '--host-window' && argv[i + 1]) hostWindowMode = String(argv[++i]);
    else if (argv[i] === '--host-canvas' && argv[i + 1]) hostCanvasMode = String(argv[++i]);
    else if (argv[i] === '--debug-overlay') debugOverlay = true;
    else if (argv[i] === '--expect-image-band') expectImageBand = true;
    else if (argv[i] === '--drive-new-game') driveNewGame = true;
    else if (argv[i] === '--expect-runtime-spawns') expectRuntimeSpawns = true;
    else if (argv[i] === '--drive-move' && argv[i + 1]) driveMove = Math.max(0, Number(argv[++i]) || 0);
    else if (argv[i] === '--touch-stick-move' && argv[i + 1]) touchStickMove = Math.max(0, Number(argv[++i]) || 0);
    else if (argv[i] === '--attack' && argv[i + 1]) attackFrames = Math.max(0, Number(argv[++i]) || 0);
    else if (argv[i] === '--bag' && argv[i + 1]) bagFrames = Math.max(0, Number(argv[++i]) || 0);
    else if (argv[i] === '--action-disk' && argv[i + 1]) actionDiskFrames = Math.max(0, Number(argv[++i]) || 0);
    else if (argv[i] === '--check-help-page') checkHelpPage = true;
    else if (argv[i] === '--check-depth-order') checkDepthOrder = true;
    else if (argv[i] === '--check-foreground-order') checkForegroundOrder = true;
    else if (argv[i] === '--check-ui-layer-order') checkUiLayerOrder = true;
    else if (argv[i] === '--check-save-persist') checkSavePersist = true;
    else if (argv[i] === '--drive-frame' && argv[i + 1]) driveFrame = Math.max(0, Number(argv[++i]) || 0);
    else if (argv[i] === '--subpackage' && argv[i + 1]) subpackageMode = String(argv[++i]);
    else if (argv[i] === '--subpackage-delay-frames' && argv[i + 1]) subpackageDelayFrames = Math.max(0, Number(argv[++i]) || 0);
    else if (argv[i] === '--expect-pack-failure') expectPackFailure = true;
    else if (argv[i] === '--no-wasm') noWasm = true;
    else if (argv[i] === '--wasm-tag-polyfill-probe') wasmTagPolyfillProbe = true;
    else if (argv[i] === '--check-api-contract') checkApiContract = true;
    else if (argv[i] === '--dump-diag') dumpDiag = true;
    else if (argv[i] === '--probe-host-api' && argv[i + 1]) {
      for (const item of String(argv[++i]).split(',')) {
        const trimmed = item.trim();
        if (!trimmed) continue;
        // 路径要原样嵌进 Lua 字符串字面量，非法字符在这里就挡掉（否则错误会延迟成
        // 一句看不懂的 chunk 语法错，而这条通道本来就是给人查表用的）。
        if (!/^[A-Za-z_][A-Za-z0-9_.]*$/.test(trimmed)) {
          fail(`--probe-host-api 只接受 全局.字段 形式的路径，收到: ${trimmed}`);
        }
        probeHostApi.push(trimmed);
      }
    }
    else if (argv[i] === '--deny-code-file' && argv[i + 1]) {
      // 可重复给，也可一次给逗号分隔的多个
      for (const item of String(argv[++i]).split(',')) {
        const trimmed = item.trim();
        if (trimmed) denyCodeFiles.push(trimmed);
      }
    }
    else if (argv[i] === '--expect-no-read' && argv[i + 1]) {
      for (const item of String(argv[++i]).split(',')) {
        const trimmed = item.trim();
        if (trimmed) { denyCodeFiles.push(trimmed); expectNoReadFiles.push(trimmed); }
      }
    }
    else if (argv[i] === '--deny-code-dir' && argv[i + 1]) {
      for (const item of String(argv[++i]).split(',')) {
        const trimmed = item.trim().replace(/^\/+/, '');
        if (trimmed) denyCodeDirs.push(trimmed.endsWith('/') ? trimmed : trimmed + '/');
      }
    }
  }
  // `--dump-diag`：注册在退出前打诊断。放在所有 case 分支之前注册，因为每条用例都各自
  // `return 0` 提前退出；用 process 'exit' 钩子统一兜住，读的是退出时刻的全局适配层对象
  // （`globalThis.__RustLuaWechat`），哪条分支跑过都能拿到它装好的 diag。
  if (dumpDiag) {
    process.on('exit', () => {
      try {
        const diagAdapter = globalThis.__RustLuaWechat;
        const diag = (diagAdapter && typeof diagAdapter.diag === 'function') ? diagAdapter.diag() : null;
        process.stdout.write('RUSTLUA_DIAG ' + JSON.stringify(diag) + '\n');
      } catch (error) {
        process.stdout.write('RUSTLUA_DIAG_ERROR ' + String((error && error.message) || error) + '\n');
      }
    });
  }
  if (!['root', 'slash', 'sub-root', 'no-utf8', 'missing-pack'].includes(wxPathStyle)) {
    fail(`未知的 --wx-path-style: ${wxPathStyle}`);
  }
  if (!['off', 'auto', 'thin', 'corrupt', 'down', 'png-fail', 'silent'].includes(remoteMode)) {
    fail(`未知的 --remote: ${remoteMode}（可选 off / auto / thin / corrupt / down / png-fail / silent）`);
  }
  if (!['', 'stub', 'frozen', 'locked'].includes(hostDocument)) {
    fail(`未知的 --host-document: ${hostDocument}（可选 stub / frozen / locked）`);
  }
  if (!['', 'separate'].includes(hostWindowMode)) {
    fail(`未知的 --host-window: ${hostWindowMode}（可选 separate）`);
  }
  if (!['', 'offscreen'].includes(hostCanvasMode)) {
    fail(`未知的 --host-canvas: ${hostCanvasMode}（可选 offscreen）`);
  }
  if (!['auto', 'off', 'ok', 'never', 'delay', 'fail-once', 'silent'].includes(subpackageMode)) {
    fail(`未知的 --subpackage: ${subpackageMode}（可选 auto / off / ok / never / delay / fail-once / silent）`);
  }
  // 分包声明：直接读发布包里的 game.json，判据与适配层的 hasPackSubpackage 一致。
  // 多根布局下声明不止一个 root；挂载门必须按**每个 root** 分别挡，不能只看 pack/。
  const declaredSubpackageRoots = (() => {
    try {
      const config = JSON.parse(fs.readFileSync(path.join(root, 'game.json'), 'utf8'));
      const list = config.subpackages || config.subPackages || [];
      return list
        .map((item) => String((item && item.root) || '').replace(/\/$/, ''))
        .filter(Boolean);
    } catch (error) { return []; }
  })();
  const declaredPackSubpackage = declaredSubpackageRoots.includes('pack-sub');
  // never / delay / fail-once / expect-pack-failure 都是在**声明了分包**的包上才有意义的宿主行为；
  // 在 full/remote 形态的包上跑它们只会得到一条"什么都没发生"的绿用例（假绿比红危险）。
  if (subpackageMode !== 'auto' && subpackageMode !== 'off' && !declaredPackSubpackage) {
    fail(`--subpackage ${subpackageMode} 需要发布包声明 pack 分包（当前 game.json 未声明）：${root}`);
  }
  if (expectPackFailure && !declaredPackSubpackage) {
    fail(`--expect-pack-failure 需要发布包声明 pack 分包（当前 game.json 未声明）：${root}`);
  }
  if ((touchStickMove > 0 || attackFrames > 0 || bagFrames > 0 || actionDiskFrames > 0) && !driveNewGame) {
    fail('--touch-stick-move 需要配合 --drive-new-game：可见虚拟摇杆只在玩法地图里接管移动');
  }
  // 遮挡用例的探针要挂进玩法场景（标题界面没有主角、也没有世界实体在画），
  // 而且断言看的是**世界精灵那一轮**的 drawImage 先后。
  if (checkDepthOrder && !driveNewGame) {
    fail('--check-depth-order 需要配合 --drive-new-game：actor 层探针只在玩法地图里挂得上，'
      + '标题界面画的是菜单，量不到遮挡');
  }
  if (checkForegroundOrder && !driveNewGame) {
    fail('--check-foreground-order 需要配合 --drive-new-game：层带读数比的是**主角**与盘上贴片、'
      + '遮断物的绘制先后，标题界面里三样都没有');
  }
  // UI 分层序量的就是**玩法 HUD**：卡底是 hud.prefab 的实体图、招式图标是动态层
  // `ui.image`，两者只在进图之后同帧共存（标题界面的对应_pair 是按钮底 vs hover，同一不变式）。
  if (checkUiLayerOrder && !driveNewGame) {
    fail('--check-ui-layer-order 需要配合 --drive-new-game：不进玩法地图就没有 hud.prefab 卡底'
      + '与动态招式图标的同帧序列，量不到分层');
  }
  // 存档探针要读的是**真实游戏状态**：save_manager 的 provider 只在进玩法图后才注册，
  // 标题界面上 sm.save() 存的是空快照——那样"往返一致"可以靠两边都空来假绿。
  if (checkSavePersist && !driveNewGame) {
    fail('--check-save-persist 需要配合 --drive-new-game：端到端半段要往 save_manager 的 '
      + 'provider 注册表里抓真状态，标题界面上快照恒空，往返一致也证明不了落盘');
  }
  // wasm 内核此刻在**主包**还是**分包**：分包形态下发布脚本把它放进 pack/（主包 4 MB 装不下
  // 2.5 MB 内核 + 2 MB 内容，见 package.ps1 那次搬运与 docs/52 的主包构成），其余形态仍在 pkg/。
  // 判据取**磁盘位置**而不是 game.json：这几条不变式要保护的正是"启动次序跟着内核位置变"，
  // 位置判错就会拿旧语义去验新产物（或反过来），两边都是假绿。
  // 定义位置在 fail-once 那条 guard 之前：它的"重试由谁触发"跟着内核位置变。
  const packWasmSplit = fs.existsSync(path.join(root, 'pack-wasm', 'game_web_bg.wasm'));
const wasmInPack = fs.existsSync(path.join(root, 'pack', 'game_web_bg.wasm')) || packWasmSplit;
  // 第四形态（`package.ps1 -WasmInSubpackage`）：**内核在分包 + 重资源在远端**。它故意让两种资源
  // 来源共存（内核/骨架在分包里，重资源在 CDN），所以下面几条"首屏必须全在主包"的旧不变式对它
  // 都不成立，必须换成这一形态的等价物（否则好产物会被自己的回归门判红——第 53 轮就撞在这上面）。
  // 判据全部取**产物自带的标记**，不猜：远端配置存在 + pack.json 的 entries 为空 + 内核在 pack/。
  let mainpackEntriesForForm = null;
  try {
    mainpackEntriesForForm = JSON.parse(fs.readFileSync(path.join(root, 'pack.json'), 'utf8')).entries;
  } catch (error) {
    mainpackEntriesForForm = null;
  }
  const hasRemoteConfigForForm = fs.existsSync(path.join(root, 'remote-assets.json'));
  const wasmInPackRemote = wasmInPack && hasRemoteConfigForForm &&
    Array.isArray(mainpackEntriesForForm) && mainpackEntriesForForm.length === 0;
  const isWasmKernelPath = (value) => String(value || '').replace(/^\/+/, '') === 'pack/game_web_bg.wasm';
  // fail-once 的第二次尝试由谁触发，两种形态不同：
  //   · 内核在主包（旧语义）：boot 不等分包，重试只能由"进玩法场景后的下一次 pack/ 读取"发起，
  //     所以必须配合 --drive-new-game，否则永远不会有第二次尝试，用例假绿；
  //   · 内核在分包：boot 自己就排在挂载之后，适配层在实例化前带一次自动重试（见 wechat-adapter 的
  //     ensurePackForBoot），标题界面就足以把两次尝试跑完。
  if (subpackageMode === 'fail-once' && !wasmInPack && !driveNewGame) {
    fail('--subpackage fail-once 需要配合 --drive-new-game：内核在主包时重试由"进玩法场景时的 ' +
      'pack/ 读取"触发，只跑标题界面的话第二次尝试根本不会发生，这条用例会假绿');
  }
  // **挂载门**：声明了分包、且没被 --subpackage off 关掉时，未挂载就一律读不到 pack/。
  // 必须由宿主侧强制，而不是靠被测代码自觉——否则"忘了 loadSubpackage 也照样全绿"，
  // 而真机上那就是"标题能出、一进玩法全黑"。
  const subpackageGate = subpackageMode !== 'off' && declaredSubpackageRoots.length > 0;
  let packMounted = false;
  const mountedRootSet = new Set();
  let packMountAttempts = 0;
  // 未挂载期间的拒绝次数，分两段记——这两段说明的问题完全不同：
  //   boot 段（启动 Promise settle 之前）：那一刻屏幕上是标题画面，**所有** pack/ 读取都是
  //   "首屏要用的东西"，被门挡住就意味着首屏清单漏列了。这是清单漏列唯一能在本机被抓的位置。
  //   mount 段（启动之后到挂载前）：玩法场景/预加载要用的非首屏资源，被挡是正常的。
  let packDeniedBeforeBoot = 0;
  let packDeniedBeforeMount = 0;
  // boot 之前读**内核**（`pack/game_web_bg.wasm`）被挂载门挡下的次数。单独记：它既是
  // "适配层没等分包"的牙齿（正常形态下应为 0），又不该污染上面那条首屏清单判据。
  let wasmDeniedBeforeMount = 0;
  // `--deny-code-file` 命中次数（按路径），用来证明"这条用例真的把那个文件挡住了"。
  const deniedCodeReads = new Map();
  // `--deny-code-dir` 命中次数（按前缀）。
  const deniedDirReads = new Map();
  let packMountFrame = -1;
  let bootSettledAt = -1;
  // 启动 Promise settle 的那一刻分包挂上了没有。"首屏不等分包"最直接的证据就是它 = false：
  // 标题画面是在分包还**没挂上**的时候画出来的。
  let packMountedAtBootSettle = null;
  if (!fs.existsSync(path.join(root, 'game.js'))) {
    fail(`发布目录缺少 game.js: ${root}`);
  }
  // 远端模式下包内**读不到** pack/：这正是回落要覆盖的场景。显式传了方言则以传入为准。
  // thin 模式**不能**禁用包内读取——它要验证的正是"包内骨架优先、重资源才走远端"。
  // silent 同理（第 78 轮）：它模拟的就是"包内骨架在、重资源那一次下载挂起"，所以也不能
  // 把包内读取整体禁掉，否则挂起会发生在骨架那一步，验的就不是"重资源远端"这条链了。
  if (remoteMode !== 'off' && remoteMode !== 'thin' && remoteMode !== 'png-fail' && remoteMode !== 'silent' && !wxPathStyleGiven) wxPathStyle = 'missing-pack';
  if (remoteMode === 'thin' && !remoteRoot) {
    fail('--remote thin 需要 --remote-root <资源包目录>（内含 pack/，即导出的 CDN 目录）');
  }
  // 资源服务根目录：显式 --remote-root 时用它（auto 模式也可以从别处取完整资源包），否则用发布目录。
  let remoteServeRoot = remoteRoot || root;
  if (remoteMode === 'thin') {
    // 资源包的物理形状有两种，都认（判据取**内容标记**，不猜目录名）：
    //   ① 老布局：`<root>/pack/…`（导出目录外面还套了一层 pack/）；
    //   ② 现布局（2026-10-20 实测）：`<root>/…`，即 `assets/pack-sub/` 里直接就是
    //      `manifest.txt` / `bundles/` / `assets/`——**这一层的内容**会上传成 CDN 上的 `pack/`。
    // 旧实现只认 ①，于是每一份真实瘦首包都在这里被判"没有 pack/"。
    if (fs.existsSync(path.join(remoteServeRoot, 'pack', 'manifest.txt'))) {
      remoteServeRoot = path.join(remoteServeRoot, 'pack');
    }
    else if (!fs.existsSync(path.join(remoteServeRoot, 'manifest.txt'))) {
      fail(`--remote-root 下找不到资源包内容（manifest.txt 或 pack/manifest.txt）：${remoteServeRoot}` +
        '（瘦首包应传 <发布根>/assets/<pack 目录名>）');
    }
  }

  const userRoot = fs.mkdtempSync(path.join(os.tmpdir(), 'rustlua-wx-user-'));
  const downloadTmpDir = fs.mkdtempSync(path.join(os.tmpdir(), 'rustlua-wx-dl-'));
  let downloadSeq = 0;
  const pendingImageSrcs = new Set();
const stats = { packReads: 0, subpackageLoads: 0, subpackageNames: [], imagesLoaded: 0, imageFailures: 0, brandingImageFailures: 0, imageFailureSamples: [], keyEvents: [], drawOps: 0, frames: 0, storage: new Map(), remoteRequests: 0, remoteAttempts: 0, cacheWrites: 0, fontLoaded: 0, fontMissing: 0, fontBadMagic: 0, audioPlayed: 0, audioCreated: 0, audioSrcs: [] };

  // 真 HTTP GET（远端回落必须走真实网络路径，否则"远端可用"没被验证过）。
  function httpGet(url) {
    return new Promise((resolve, reject) => {
      const request = http.get(url, (response) => {
        const chunks = [];
        response.on('data', (chunk) => chunks.push(chunk));
        response.on('end', () => resolve({ statusCode: response.statusCode, body: Buffer.concat(chunks) }));
      });
      request.on('error', reject);
      request.setTimeout(4000, () => { request.destroy(new Error('harness http timeout')); });
    });
  }

  function toArrayBuffer(buffer) {
    return buffer.buffer.slice(buffer.byteOffset, buffer.byteOffset + buffer.byteLength);
  }

  // --- 远端模式：起本地静态服务（复用 scripts/dev/pack-server.js，与手工测试同一份实现），
  //     把 remote-assets.json 写进发布目录（用完恢复），让适配层按真实配置走远端回落。
  const remote = { baseUrl: null, server: null, configPath: path.join(root, 'remote-assets.json'), originalConfig: null, hadConfig: false };
  if (remoteMode !== 'off') {
    remote.hadConfig = fs.existsSync(remote.configPath);
    remote.originalConfig = remote.hadConfig ? fs.readFileSync(remote.configPath) : null;
    if (remoteMode === 'down') {
      // 127.0.0.1:1 无人监听 → 连接立即被拒，用来验证"失败要快、且要大声"。
      remote.baseUrl = 'http://127.0.0.1:1/pack/';
    } else if (remoteMode === 'silent') {
      // silent（第 78 轮）：**CDN 挂起** —— 宿主收下 request/downloadFile 却永不回调
      // （onProgressUpdate 也不投递）。既不起本地服务（请求根本到不了那一步），也不需要
      // 真的网络：两个 mock 在发起前就返回 task。
      // 关键细节：`remote-assets.json` 里的 `timeoutMs` 必须**大于用例的截止时间**，
      // 否则"挂起"会被客户端自己的超时终结（默认配置写的是 3000ms）—— 那就不叫挂起了。
      // 这里给 120s，配合用例的 `--boot-timeout-ms 1000` 正好是"看门狗先响、客户端还没放弃"。
      remote.baseUrl = 'http://127.0.0.1:1/pack/';
      remote.silentTimeoutMs = 120000;
    } else {
      const { createPackServer } = require(path.join(__dirname, '..', 'dev', 'pack-server.js'));
      const corruptPath = 'pack/project.toml';
      remote.server = createPackServer({
        root: remoteServeRoot,
        log: null,
        // 只翻转一个字节、**保持长度不变**：确保拦住它的是校验和，而不是大小检查。
        transform: remoteMode === 'corrupt'
          ? (rel, buffer) => (rel === corruptPath ? Buffer.from(buffer.map((b, i) => (i === 0 ? b ^ 0xff : b))) : buffer)
          : null,
        // 局部 CDN 故障：文本资源照常、PNG 一律 500 —— 贴图必然失败，用来验证
        // "素材拿不到时屏幕必须自证"，而不是静默黑屏（--expect-image-band 用这个模式）。
        failFor: remoteMode === 'png-fail' ? (rel) => (/\.png$/i.test(rel) ? '500 for ' + rel : null) : null
      });
    }
  }

  async function startRemoteServer() {
    if (!remote.server) return;
    const address = await remote.server.listen(0, '127.0.0.1');
    remote.baseUrl = `http://127.0.0.1:${address.port}/pack/`;
  }

  function configureRemote() {
    if (!remote.baseUrl) return;
    const timeoutMs = remote.silentTimeoutMs || 3000;
    fs.writeFileSync(remote.configPath, JSON.stringify({ packBaseUrl: remote.baseUrl, verifyChecksum: true, timeoutMs }, null, 2));
  }

  function restoreRemoteConfig() {
    if (remoteMode === 'off') return;
    try {
      if (remote.hadConfig) fs.writeFileSync(remote.configPath, remote.originalConfig);
      else if (fs.existsSync(remote.configPath)) fs.unlinkSync(remote.configPath);
    } catch { /* 清理失败不影响结论，但会在下面断言里暴露 */ }
  }

  // --- 伪造 2D 上下文：记录绘制调用。`fillRect` 会被**真的记到像素上**，
  const noop = () => {};
  //     这样适配层的"像素回读自证"（画一块 #ff00ff 再 getImageData 读回来）是**真验证**，
  //     而不是被一句 "只要有绘制就返回砖红色" 糊弄过去。`clearRect` 按真实语义清空。
  const painted = [];
  // 画到屏幕上的**文本**（fillText）。适配层的看门狗自证全靠它：光有 console.error 还不够，
  // "启动超时"必须真的出现在画布上——否则玩家看到的还是一片黑（--expect-boot-stall 用这个）。
  const drawnTexts = [];
  // 画到屏幕上的**贴图**（drawImage 的 src + 当时帧号）。遮挡顺序（M35）在 web 上不存在
  // 别的可读出口：`entitySortKey` 排完就直接 drawImage，谁后画只有在这里留得下证据。
  // 只记 src 字符串（不是 image 对象），免得长用例把整个位图对象留在数组里。
  const drawnImages = [];
  function parseColor(style) {
    const text = String(style == null ? '' : style).trim();
    let match = /^#([0-9a-f]{6})$/i.exec(text);
    if (match) {
      const value = parseInt(match[1], 16);
      return [(value >> 16) & 255, (value >> 8) & 255, value & 255, 255];
    }
    match = /^#([0-9a-f]{3})$/i.exec(text);
    if (match) {
      const parts = match[1].split('').map((ch) => parseInt(ch + ch, 16));
      return [parts[0], parts[1], parts[2], 255];
    }
    match = /^rgba?\(([^)]+)\)$/i.exec(text);
    if (match) {
      const parts = match[1].split(',').map((part) => Number(part.trim()));
      if (parts.length >= 3 && parts.slice(0, 3).every((value) => !Number.isNaN(value))) {
        return [parts[0] | 0, parts[1] | 0, parts[2] | 0, parts.length > 3 ? Math.round((parts[3] || 0) * 255) : 255];
      }
    }
    return null;
  }
  // 适配层自绘（进度条 / 警示条 / 覆盖层 / 像素自检）会把 `ctx.__rustluaAdapterDraw` 置真
  // （见 wechat-adapter.js 的 withAdapterDraw）。这些笔数**不计入** stats.drawOps：
  // "每帧绘制数严格递增"这条断言要证明的是**游戏**在画，而适配层的笔数随自身状态增减
  // （分包一开始下载每帧多画几笔，挂载完成后又少画几笔）→ 递减 → 假红。
  // 口径是把适配层的笔**排除**，不是放宽断言：游戏自己不画了，这条依然会红。
  function countDraw(ctx) {
    if (ctx && ctx.__rustluaAdapterDraw) return;
    stats.drawOps++;
    if (ctx) ctx.__ops++;
  }

  function createRecordingContext() {
    // 仿射变换栈（真 ctx 的 a,b,c,d,e,f 矩阵）。运行时每帧在 drawScene 里做
    // `translate(fitOx,fitOy); scale(fitS,fitS)` 的 contain 适配（web-runtime.js 的 fitS =
    // min(canvas.width/1280, canvas.height/720)），于是**绘制参数在设计空间（1280×720）、
    // 而 getImageData 永远在设备空间**。原先这里全是 noop ⇒ painted 记的是设计坐标、
    // sampleDrawnPixels 按设备坐标采样 ⇒ 标题屏（元素全在设计 x≥378，设备画布只有 375 宽）
    // 恒读 drawn=0，而真浏览器同一份产物读 251。假红之外还有反方向：真机被 letterbox
    // 裁掉的内容会被算成"有画面"（假绿）。所以补的是**真矩阵**，不是放宽那条断言。
    let xform = { a: 1, b: 0, c: 0, d: 1, e: 0, f: 0 };
    const xformStack = [];
    const num = (value, fallback) => {
      const n = Number(value);
      return Number.isFinite(n) ? n : fallback;
    };
    // new = current ∘ arg（CanvasRenderingContext2D.transform 的语义：先套当前再套参数）
    const xformMul = (m, n) => ({
      a: m.a * n.a + m.c * n.b,
      b: m.b * n.a + m.d * n.b,
      c: m.a * n.c + m.c * n.d,
      d: m.b * n.c + m.d * n.d,
      e: m.a * n.e + m.c * n.f + m.e,
      f: m.b * n.e + m.d * n.f + m.f,
    });
    // 把设计空间的矩形映成设备空间的轴对齐包围盒（四角变换取 min/max；纯缩放/平移下精确）
    const mapRect = (x, y, w, h) => {
      const px = (cx, cy) => ({ x: xform.a * cx + xform.c * cy + xform.e, y: xform.b * cx + xform.d * cy + xform.f });
      const corners = [px(x, y), px(x + w, y), px(x, y + h), px(x + w, y + h)];
      const xs = corners.map((p) => p.x);
      const ys = corners.map((p) => p.y);
      return {
        x: Math.min.apply(null, xs), y: Math.min.apply(null, ys),
        w: Math.max.apply(null, xs) - Math.min.apply(null, xs),
        h: Math.max.apply(null, ys) - Math.min.apply(null, ys),
      };
    };
    const ctx = {
      canvas: null,
      __ops: 0,
      fillStyle: '#000', strokeStyle: '#000', lineWidth: 1, font: '10px sans-serif',
      textAlign: 'left', textBaseline: 'alphabetic', globalAlpha: 1,
      save: () => { xformStack.push({ a: xform.a, b: xform.b, c: xform.c, d: xform.d, e: xform.e, f: xform.f }); },
      restore: () => { const popped = xformStack.pop(); if (popped) xform = popped; },
      translate: (tx, ty) => { xform = xformMul(xform, { a: 1, b: 0, c: 0, d: 1, e: num(tx, 0), f: num(ty, 0) }); },
      scale: (sx, sy) => {
        const x = num(sx, 1);
        xform = xformMul(xform, { a: x, b: 0, c: 0, d: num(sy, x), e: 0, f: 0 });
      },
      rotate: noop,
      setTransform: (a, b, c, d, e, f) => {
        xform = { a: num(a, 1), b: num(b, 0), c: num(c, 0), d: num(d, 1), e: num(e, 0), f: num(f, 0) };
      },
      transform: (a, b, c, d, e, f) => {
        xform = xformMul(xform, { a: num(a, 1), b: num(b, 0), c: num(c, 0), d: num(d, 1), e: num(e, 0), f: num(f, 0) });
      },
      resetTransform: () => { xform = { a: 1, b: 0, c: 0, d: 1, e: 0, f: 0 }; },
      clip: noop,
      beginPath: noop, closePath: noop, moveTo: noop, lineTo: noop, arc: noop, rect: noop,
      fill: noop, stroke: noop,
      fillText: (text) => { drawnTexts.push(String(text)); },
      strokeText: (text) => { drawnTexts.push(String(text)); },
      setLineDash: noop,
      createLinearGradient: () => ({ addColorStop: noop }),
      createRadialGradient: () => ({ addColorStop: noop }),
      measureText: (text) => ({ width: String(text).length * 6 }),
      getImageData: (x, y, w, h) => {
        const startX = Math.floor(Number(x) || 0);
        const startY = Math.floor(Number(y) || 0);
        const width = Math.max(1, Math.floor(w) || 1);
        const height = Math.max(1, Math.floor(h) || 1);
        const data = new Uint8ClampedArray(width * height * 4);
        for (let row = 0; row < height; row++) {
          for (let col = 0; col < width; col++) {
            const px = startX + col;
            const py = startY + row;
            let color = null;
            for (let i = painted.length - 1; i >= 0; i--) {
              const rect = painted[i];
              if (px >= rect.x && px < rect.x + rect.w && py >= rect.y && py < rect.y + rect.h) { color = rect.color; break; }
            }
            if (!color) continue;
            const offset = (row * width + col) * 4;
            data[offset] = color[0]; data[offset + 1] = color[1]; data[offset + 2] = color[2]; data[offset + 3] = color[3];
          }
        }
        return { data, width, height };
      }
    };
    ctx.fillRect = function (x, y, w, h) {
      countDraw(ctx);
      const color = parseColor(this && this.fillStyle !== undefined ? this.fillStyle : ctx.fillStyle);
      if (color) {
        const r = mapRect(Number(x) || 0, Number(y) || 0, Number(w) || 0, Number(h) || 0);
        painted.push({ x: r.x, y: r.y, w: r.w, h: r.h, color });
        if (painted.length > 1024) painted.shift();
      }
    };
    ctx.strokeRect = function () { countDraw(ctx); };
    // 贴图也要落到像素上：运行时的画面自检（web-runtime.js 的 sampleDrawnPixels）是**真的**
    // 采样 canvas 像素来回答"启动了但有没有画出东西"。假 ctx 若不记录 drawImage 的落点，
    // 这条断言就退化成"只有 fillRect 才算数"，`data-rustlua-drawn` 会凭空变小。
    ctx.drawImage = function (image) {
      countDraw(ctx);
      drawnImages.push({ frame: stats.frames, src: String((image && (image._src || image.src)) || '') });
      if (drawnImages.length > 20000) drawnImages.splice(0, drawnImages.length - 20000);
      const rest = Array.prototype.slice.call(arguments, 1).map((value) => Number(value) || 0);
      let dx = 0, dy = 0, dw = 0, dh = 0;
      if (rest.length >= 8) { dx = rest[4]; dy = rest[5]; dw = rest[6]; dh = rest[7]; }
      else if (rest.length >= 4) { dx = rest[0]; dy = rest[1]; dw = rest[2]; dh = rest[3]; }
      else {
        dx = rest[0] || 0; dy = rest[1] || 0;
        dw = Number(image && image.width) || 32; dh = Number(image && image.height) || 32;
      }
      if (dw > 0 && dh > 0) {
        const r = mapRect(dx, dy, dw, dh);
        drawnImages[drawnImages.length - 1].rect = r;
        painted.push({ x: r.x, y: r.y, w: r.w, h: r.h, color: [200, 120, 60, 255] });
        if (painted.length > 1024) painted.shift();
      }
    };
    // clearRect 在真实 canvas 上会把已画内容清掉：这里照做，否则"覆盖层画完又被清掉"会被测成通过。
    ctx.clearRect = function () { countDraw(ctx); painted.length = 0; };
    return ctx;
  }

  const canvas = {
    width: 0, height: 0,
    getContext(kind, attributes) {
      if (kind !== '2d') return null;
      if (!this.__ctx) { this.__ctx = createRecordingContext(); this.__ctx.canvas = this; }
      // 记住最后一次的属性参数：适配层接管 getContext 时必须把 `{ willReadFrequently: true }`
      // 转给宿主，否则真机开发者工具会因频繁回读像素刷性能警告。
      this.__ctx.__getContextAttrs = attributes || null;
      return this.__ctx;
    },
    loadFont: hostLoadFont
  };
  // `--host-canvas offscreen`：模拟"上屏画布挂在全局、而 wx.createCanvas() 返回的是另一个
  // （离屏）对象"——开发者工具/真机上引导代码先调过一次 createCanvas 就会这样。适配层必须
  // 选择**上屏画布**，否则一切正常却全黑（正是本次要覆盖的故障类）。
  const offscreenCanvas = {
    width: 0, height: 0,
    getContext(kind) {
      if (kind !== '2d') return null;
      if (!this.__ctx) { this.__ctx = createRecordingContext(); this.__ctx.canvas = this; }
      return this.__ctx;
    }
  };

  function readBinary(filePath) {
    const resolved = resolvePath(filePath);
    return resolved ? fs.readFileSync(resolved) : null;
  }
  // 按 `--wx-path-style` 模拟宿主对代码包/分包路径的接受规则：
  //   root    : 只接受根相对路径（pack/x.png）
  //   slash   : 只接受前导斜杠（/pack/x.png）
  //   sub-root: 只接受分包根相对路径（x.png → <root>/pack/x.png）
  //   no-utf8 : 同 root，但对带 encoding 的 readFileSync 抛错（迫使适配层走字节解码）
  function resolveHostPathUnrestricted(filePath) {
    const p = String(filePath == null ? '' : filePath);
    // 平台下发的临时文件（wx.downloadFile 的 tempFilePath）在真机上可以直接读，
    // 不属于代码包路径规则管辖——否则"下载成功却读不回字节"会变成假故障。
    if (downloadTmpDir && p.startsWith(downloadTmpDir)) {
      return fs.existsSync(p) ? p : null;
    }
    if (userRoot && p.startsWith(userRoot)) {
      const rel = p.slice(userRoot.length).replace(/^[\\/]+/, '');
      const abs = path.join(userRoot, rel);
      return fs.existsSync(abs) ? abs : null;
    }
    const rootRelative = !p.startsWith('/') && !p.startsWith('./');
    const rel = p.replace(/^\.\//, '').replace(/^\/+/, '');
    // **挂载门**（与上面的方言分支正交的另一轴）：分包未挂载时该 root 下的文件一律读不到。
    // 多根布局要按**每个 root** 分别挡（pack/、pack-audio/…），不能只认 pack/——否则具名根
    // 在没挂载时也能读，懒加载用例会假绿。
    if (subpackageGate) {
      const first = rel.split('/')[0];
      const isSubRoot = first === 'pack-sub' || first.indexOf('pack-') === 0;
      if (isSubRoot && !mountedRootSet.has(first)) {
        if (!probeOnlyMode) {
          packDeniedBeforeMount++;
          if (bootSettledAt < 0) packDeniedBeforeBoot++;
        }
        return null;
      }
    }
    // 宿主不给读的文件（`--deny-code-file`）：**所有**代码包方言一律拒绝，与真机上那串
    // `permission denied` 一模一样（真机对 user-data 给的是 no such file，这里也保留那个区别，
    // 因为"两个来源的报错不同"正是当初判断"代码包这条路根本没通"的线索之一）。
    if (denyCodeFiles.length && denyCodeFiles.includes(rel)) {
      if (!probeOnlyMode) deniedCodeReads.set(rel, (deniedCodeReads.get(rel) || 0) + 1);
      return null;
    }
    // 整个子目录被拒（真机对"未声明的子目录"就是这个行为）。**必须排在分包挂载门之后**：
    // 已声明的分包 root 在挂载后是可读的，这正是它与 `mainpack/` 的区别所在。
    for (const dir of denyCodeDirs) {
      if (rel.startsWith(dir)) {
        if (!probeOnlyMode) deniedDirReads.set(dir, (deniedDirReads.get(dir) || 0) + 1);
        return null;
      }
    }
    // missing-pack：模拟"文件确实没进包"（例如宿主过滤了扩展名）——任何路径形式都读不到，
    // 用于反向验证"读不到资源时 harness 必须失败并打印宿主原始错误"，而不是静默照常通过。
    if (wxPathStyle === 'missing-pack' && rel.startsWith('pack/')) return null;
    if (wxPathStyle === 'slash') {
      if (!p.startsWith('/')) return null;
      const abs = path.join(root, rel);
      return fs.existsSync(abs) ? abs : null;
    }
    if (wxPathStyle === 'sub-root') {
      // 宿主把"已加载的分包"挂成独立根：主包根（pack/）仍是主包目录，可读；
      // 分包根（pack-sub/、pack-*）不在主包，带这些前缀的路径一律读不到。
      if (!rootRelative || rel.startsWith('pack-sub/') || rel.startsWith('pack-wasm/')) return null;
      const main = path.join(root, rel);
      if (fs.existsSync(main)) return main;
      const inPack = path.join(root, 'pack-sub', rel);
      return fs.existsSync(inPack) ? inPack : null;
    }
    if (!rootRelative) return null;
    const abs = path.join(root, rel);
    return fs.existsSync(abs) ? abs : null;
  }

  // 解析结果的**拒绝原因**（供 FSM 的错误文案区分两种宿主语义；默认重置）。
  let lastDenyReason = null;

  // 真机模型外壳：任何代码包路径的读取都必须落在"会被上传且读得到"的集合内。
  // 只加这一层就覆盖了全部收口点——因为 FSM、`Image.src`、`wx.loadFont` 三条通道最终都走它。
  function resolveHostPath(filePath) {
    lastDenyReason = null;
    const abs = resolveHostPathUnrestricted(filePath);
    if (!abs) return null;
    if (uploadSetBypass) return abs;
    const reason = codePackageDenyReason(abs);
    if (reason) {
      lastDenyReason = reason;
      codeReadDenied += 1;
      return null;
    }
    return abs;
  }

  // 少数场景需要绕过真机模型（例如 harness 自己校验"磁盘上到底有什么"），
  // 让"模型"与"磁盘事实"能分开断言，而不是把两者混成一个结论。
  let uploadSetBypass = false;
  function withoutUploadModel(fn) {
    uploadSetBypass = true;
    try { return fn(); }
    finally { uploadSetBypass = false; }
  }
  // 存在性探测模式（accessSync）：web-runtime.js 的音频后端用它判断 InnerAudioContext.src
  // 是否可达。探测失败 = 调用方自行降级（文件在分包里、分包还没挂载等），**不算**「代码包
  // 读取被拒」——那是资源读取（readFileSync/fetch）的语义；若计入，音频在分包挂载前的合理
  // 探测失败会被误报成「首屏清单漏列」（denied_before_boot>0）。
  let probeOnlyMode = false;

  // 写入/建目录的路径解析：**不做存在性检查**（目标本来就不存在），
  // 且只有 USER_DATA_PATH 下可写——与真实宿主一致（代码包只读）。
  function resolveWritePath(filePath) {
    const p = String(filePath == null ? '' : filePath);
    if (downloadTmpDir && p.startsWith(downloadTmpDir)) return p;
    if (userRoot && p.startsWith(userRoot)) {
      return path.join(userRoot, p.slice(userRoot.length).replace(/^[\\/]+/, ''));
    }
    return null;
  }

  // 脚本自身的磁盘读取（校验基准）：不受 --wx-path-style 限制——受限的是"被测代码能读到什么"。
  function resolvePath(filePath) {
    const p = String(filePath == null ? '' : filePath);
    if (userRoot && p.startsWith(userRoot)) {
      const rel = p.slice(userRoot.length).replace(/^[\\/]+/, '');
      const abs = path.join(userRoot, rel);
      return fs.existsSync(abs) ? abs : null;
    }
    const rel = p.replace(/^\.\//, '').replace(/^\/+/, '');
    const direct = path.join(root, rel);
    if (fs.existsSync(direct)) return direct;
    const inPack = path.join(root, 'pack', rel);
    return fs.existsSync(inPack) ? inPack : null;
  }

  function pngSize(buffer) {
    if (!buffer || buffer.length < 24) return null;
    const isPng = buffer[0] === 0x89 && buffer[1] === 0x50 && buffer[2] === 0x4e && buffer[3] === 0x47;
    if (!isPng) return null;
    return { width: buffer.readUInt32BE(16), height: buffer.readUInt32BE(20) };
  }

  // 在 pack/ 里找一个二进制资源（PNG），用于验证 arrayBuffer() 是否按真实字节读取。
  // 找一张 PNG 作为"二进制读取必须逐字节一致"的探针。
  // `searchRoot` 默认是发布目录：瘦首包里本地没有 PNG，这时要到**远端资源包**里挑，
  // 才能验证"下载回来的字节和 CDN 上那份完全一致"。
  function findPackBinary(searchRoot, baseForRelative) {
    const base = searchRoot || root;
    // 发布包内是 pack/，远端资源包（CDN 导出）仍是 pack/。
    const dirName = 'pack-sub';
    const packRoot = path.join(base, dirName);
    const stack = [packRoot];
    while (stack.length) {
      const dir = stack.pop();
      let entries = [];
      try { entries = fs.readdirSync(dir, { withFileTypes: true }); } catch { continue; }
      for (const entry of entries) {
        const full = path.join(dir, entry.name);
        if (entry.isDirectory()) { stack.push(full); continue; }
        // **容器形态没有 PNG**（`--bundle grouped` 之后 pack/ 里只有 `bundles/*.rlb`）：
        // 二进制读取要验的是"fetch().arrayBuffer() 与磁盘字节逐字节一致"，`.rlb` 同样成立，
        // 而且是更严格的样本（内嵌 zstd 块，接近随机字节，文本近似会立刻现形）。
        // 只认 PNG 会让容器形态永远报"无法验证二进制读取"，把整条用例判死。
        if (/\.(png|rlb|rltex)(\.txt)?$/i.test(entry.name)) {
          return path.relative(baseForRelative || root, full).replace(/\\/g, '/');
        }
      }
    }
    return null;
  }

  // "运行时读了一个 pack 素材"——满足任一即算：请求路径带 pack/（含缓存路径），
  // 或解析后落在发布包的 pack/ 目录里（subpackage-relative 方言会把 pack/ 前缀去掉，
  // 单看请求路径会漏计）。
  function isPackRequest(filePath, abs) {
    const p = String(filePath == null ? '' : filePath).replace(/\\/g, '/');
    const rel = p.replace(/^\.?\//, '');
    if (rel.startsWith('pack/') || rel.includes('/pack/')) return true;
    if (abs && abs.startsWith(path.join(root, 'pack') + path.sep)) return true;
    if (abs && userRoot && abs.startsWith(path.join(userRoot, 'pack') + path.sep)) return true;
    return false;
  }

  // ---------------------------------------------------------------- 真机代码包模型
  // **本机假绿的总根源**：以前的 `resolveHostPath` 直接从磁盘读，于是"真机上根本读不到的文件"
  // 在本机全部读得到——91 个 `.lua`/`.toml` 因为后缀不在微信上传白名单里而从未被上传，
  // 本机却一路全绿，直到真机启动失败（`pack/project.toml HTTP 404`）。
  //
  // 现在**默认常开**这套模型（不是可选开关）：先把磁盘上的产物换算成"真机上会被上传且读得到的
  // 文件集合"，此后所有代码包路径的读取都必须落在这个集合内。判据全部来自
  // scripts/lib/code-package-rules.js（与构建期同一份规则），并额外减去产物里 `project.config.json`
  // 的 `packOptions.ignore`（配置即真相：被 ignore 的文件不会进包）。
  let uploadedSet = null;
  let ignoredMatchers = null;

  function loadPackOptionsIgnore() {
    if (ignoredMatchers) return ignoredMatchers;
    ignoredMatchers = [];
    const configPath = path.join(root, 'project.config.json');
    if (!fs.existsSync(configPath)) return ignoredMatchers;
    let config = null;
    try { config = JSON.parse(fs.readFileSync(configPath, 'utf8')); } catch (error) { return ignoredMatchers; }
    const list = (config && config.packOptions && config.packOptions.ignore) || [];
    for (const item of list) {
      if (!item || item.value === undefined) continue;
      const value = String(item.value).replace(/^\/+/, '').replace(/\\/g, '/');
      if (item.type === 'file') ignoredMatchers.push((rel) => rel === value);
      else if (item.type === 'folder') ignoredMatchers.push((rel) => rel === value || rel.startsWith(value + '/'));
      else if (item.type === 'suffix') ignoredMatchers.push((rel) => rel.toLowerCase().endsWith(value.toLowerCase()));
      else if (item.type === 'prefix') ignoredMatchers.push((rel) => rel.startsWith(value));
      // regexp / glob 不建模：本仓库的产物只用 file/folder/suffix/prefix，
      // 出现别的类型时下面的输出行会报"未建模的 ignore 规则"，不静默。
      else ignoredMatchers.push(() => false);
    }
    return ignoredMatchers;
  }

  function isIgnoredPath(rel) {
    return loadPackOptionsIgnore().some((match) => match(rel));
  }

  // 会被上传且上传后**读得到**的代码包文件（精确大小写，`/` 分隔）。
  // 注意 key 用精确大小写的相对路径而不是文件系统查询：真机（iOS/Android）区分大小写，
  // 而 Windows 上 `fs.existsSync` 不区分——用集合查询才能让本机拥有真机的语义。
  function loadUploadedSet() {
    if (uploadedSet) return uploadedSet;
    uploadedSet = new Set();
    const walk = (dir) => {
      let entries = [];
      try { entries = fs.readdirSync(dir, { withFileTypes: true }); } catch (error) { return; }
      for (const entry of entries) {
        const full = path.join(dir, entry.name);
        if (entry.isDirectory()) { walk(full); continue; }
        if (!entry.isFile()) continue;
        const rel = path.relative(root, full).split(path.sep).join('/');
        if (isIgnoredPath(rel)) continue;
        if (rules.isReadableInPackage(rel)) uploadedSet.add(rel);
      }
    };
    walk(root);
    return uploadedSet;
  }

  function uploadedStats() {
    return { uploaded: loadUploadedSet().size, unuploadable: unuploadableHits.size, deniedReads: codeReadDenied };
  }

  // 逻辑路径 → 产物里实际的宿主文件名（查产物根的 code-package.json）。
  // 只有"核实磁盘事实"的断言才该用它；经过真机模型的那条读取路径由适配层自己查表。
  let hostNameTable = null;
  function hostNameOfLogical(logical) {
    if (!hostNameTable) {
      hostNameTable = Object.create(null);
      const mapPath = path.join(root, 'code-package.json');
      if (fs.existsSync(mapPath)) {
        try {
          const parsed = JSON.parse(fs.readFileSync(mapPath, 'utf8'));
          for (const key of Object.keys(parsed.renamed || {})) hostNameTable[key] = String(parsed.renamed[key]);
        } catch (error) { /* 读不出来就按逻辑名处理，下面的断言会因此报出来 */ }
      }
    }
    return hostNameTable[logical] || logical;
  }

  const unuploadableHits = new Set();
  let codeReadDenied = 0;

  // 这个绝对路径在真机上读得到吗？（代码包路径：不在上传集合内就是读不到）
  // 返回 null = 允许读；返回 'permission denied' = 文件在项目里但不在包的可读集合内
  // （真机对这种情况给的就是 permission denied，与"磁盘上也没有"的 not found 分开——
  //  两种报错的差别正是当初判断"代码包这条路根本没通"的线索）。
  function codePackageDenyReason(abs) {
    const rel = path.relative(root, abs).split(path.sep).join('/');
    // `path.isAbsolute(rel)` 是 Windows 上的另一条"不在产物里"：跨盘时 `path.relative`
    // 不会给 `..` 前缀，而是**直接返回绝对路径**（E: 上的产物 + C: 上的临时目录 = 常态）。
    // 少了这一半，`wx.downloadFile` 落进系统临时目录的字节会被当成产物内的代码包路径，
    // 后缀（.toml/.png/.ttf/.scene）不在上传白名单 ⇒ 'permission denied' ⇒ 适配层报
    // `pack/project.toml HTTP 404`，而本地服务其实给的是 200（实测：把 TEMP 指到发布目录
    // 同盘就绿、指到别的盘必红——故障与产物内容无关，纯是这台机器的盘符）。
    if (rel.startsWith('..') || path.isAbsolute(rel)) return null; // 不在产物里，交给调用方
    const uploaded = loadUploadedSet();
    if (uploaded.has(rel)) return null;
    if (fs.existsSync(abs)) {
      if (rules.isWhitelistedExtension(rel) && rules.isCompiledName(rel)) return 'compiled';
      if (isIgnoredPath(rel)) return 'ignored';
      unuploadableHits.add(rel);
      return 'permission denied';
    }
    return null; // 磁盘上也没有 → 让既有的 not found 语义处理
  }

  // ---------------------------------------------------------------- 字体
  // `wx.loadFont` / `canvas.loadFont` 是**由宿主加载**的接口：以前 harness 直接返回一个常量，
  // 完全不看路径——于是"字体文件读不到"在本机永远绿（真机上只是中文变系统字体，很难发现）。
  // 现在真去读一遍并校验 TTF 魔数，读不到就返回 null（适配层会据此降级并打日志）。
  function looksLikeTtf(buffer) {
    if (!buffer || buffer.length < 4) return false;
    const magic = buffer.readUInt32BE(0);
    return magic === 0x00010000 || magic === 0x74727565 /* true */ || magic === 0x4f54544f /* OTTO */ || magic === 0x74746366 /* ttcf */;
  }

  function hostLoadFont(filePath) {
    const abs = resolveHostPath(filePath);
    if (!abs) { stats.fontMissing++; return null; }
    try {
      if (!looksLikeTtf(fs.readFileSync(abs))) { stats.fontBadMagic++; return null; }
    } catch (error) { stats.fontMissing++; return null; }
    stats.fontLoaded++;
    return 'WeChatHarnessFont';
  }

  // 适配层对 FSM 的用法是 `typeof fs.x === 'function'` 守卫 + 静默降级。harness 只实现它真正
  // 用到的那几个；一旦适配层将来去探一个没实现的方法，本机会"看起来支持、实际什么都不做"，
  // 而这正是最危险的一类假绿。这里把**未实现的名字记下来**，由断言报出来——
  // 保持返回 undefined（不能返回假函数，那会把适配层的守卫骗过去）。
  const fsmUnknownProbes = new Set();
  const FSM_IMPLEMENTED = new Set(['readFileSync', 'writeFileSync', 'mkdirSync', 'unlinkSync', 'readdirSync', 'readFile', 'accessSync']);

  function recordFsmProbes(target) {
    return new Proxy(target, {
      get(obj, name) {
        if (typeof name === 'string' && !FSM_IMPLEMENTED.has(name) && !(name in obj) && name !== 'then') {
          fsmUnknownProbes.add(name);
        }
        return obj[name];
      }
    });
  }

  const rafQueue = [];
  // 人工泵帧用的**虚拟时钟**：每泵一帧推进恰好一个 60Hz 帧。
  //
  // 为什么不能再用 `Date.now()`：运行时的帧循环自 2026-10-08 起按真实流逝时间决定
  // 本帧跑几个固定步（修掉"逻辑速度绑死刷新率"），而这里的泵帧循环每轮只等一个
  // `setTimeout(0)`（实测间隔 <1ms），真实墙钟根本攒不满一个固定步 —— 照旧传
  // `Date.now()` 会让逻辑饿死、全部驱动用例原地不动。测试本来就不该依赖墙钟：
  // 这里显式声明"一泵 = 一帧 60Hz"，运行时的累积器因此每泵恰好推进一步。
  const HARNESS_FRAME_MS = 1000 / 60;
  let harnessClockMs = 0;
  function nextFrameClockMs() {
    harnessClockMs += HARNESS_FRAME_MS;
    return harnessClockMs;
  }
  const wx = {
    env: { USER_DATA_PATH: userRoot },
    getSystemInfoSync: () => ({ windowWidth: 375, windowHeight: 667, pixelRatio: 1, platform: wxPlatform, system: 'node' }),
    createCanvas: () => (hostCanvasMode === 'offscreen' ? offscreenCanvas : canvas),
    // `--gpu-probe` / `--engine-host` 专用：真机上"离屏 GL 画布"的官方入口是
    // `wx.createOffscreenCanvas({type:'webgl'})`。只有带这两个开关的用例才提供它，好让适配层的
    // 引擎画布探针/引擎宿主各自拿到一张**专用**画布去问 wasm；不提供时适配层必须拒绝在主画布上
    // 试（一张画布只能有一个上下文），如实报 no-probe-canvas / no-host-canvas。
    // 既有用例（不带这两个开关）的 wx 表面与读数一字不动。
    ...(gpuProbe || engineHost ? {
      createOffscreenCanvas: (opts) => ({
        width: (opts && Number(opts.width)) || 1,
        height: (opts && Number(opts.height)) || 1,
        getContext(kind) {
          // 假宿主不给 GL：真实设备上这一条正是要回答的问题（`--gpu-probe` 的读数会如实写 failed）。
          if (kind !== '2d') return null;
          if (!this.__ctx) { this.__ctx = createRecordingContext(); this.__ctx.canvas = this; }
          return this.__ctx;
        }
      })
    } : {}),
    createImage: () => {
      const image = { onload: null, onerror: null, width: 0, height: 0, _src: '' };
      // `configurable: true`：真机上 wx.createImage() 返回的是 JS 层对象，适配层可以给它加一个
      // own property 来接管 src（这也是社区适配器的通行做法）。真机若不允许接管，适配层必须
      // **响亮失败**而不是静默丢贴图——用 --image-src-frozen 专门验证那条路径。
      const srcDescriptor = {
        configurable: !frozenImageSrc,
        get() { return image._src; },
        set(value) {
          if (frozenImageSrc) frozenSrcSets++;   // 冻结用例的自证：我们这份 setter 到底被调用了几次
          image._src = String(value);
          pendingImageSrcs.add(image._src);
          // **必须走宿主受限读取**（resolveHostPath），不能直接从磁盘捞：
          // 真机上 Image.src 只认代码包/用户目录里真实存在的文件，包内没有就会 onerror。
          // 早期这里用脚本级 resolvePath 直接从发布目录读文件，于是"包内没有的贴图"
          // 在无头测试里照样成功，把"瘦首包贴图全丢"这种真问题掩盖掉了（实测）。
          const abs = resolveHostPath(value);
          const buffer = abs ? fs.readFileSync(abs) : null;
          // 宿主收下 src 却永不回调（--image-src-silent）：src 确实进了 Image，但 onload/onerror
          // 一个都不来。此时 pending 会一直挂着 —— 这正是"启动看门狗"唯一能被验证的形态，
          // 也是弱网/CDN 挂起在真机上的样子（卡住但没有任何异常）。
          if (silentImageSrc) return;
          setTimeout(() => {
            pendingImageSrcs.delete(image._src);
            // **启动器品牌图不走引擎纹理路径，不计入"引擎贴图读取失败"**（`docs/67`）。
            //
            // `branding/icon.png` / `branding/splash.png` 是 index.html 里 `<img>` 与
            // `document` 的 DOM 图（启动画面/标题），由启动器自己 `Image.src` 取，**不是**
            // 引擎贴图管线读的条目。它们在无头假宿主里可能解析不到（host 的路径模型只覆盖
            // 代码包/用户目录的方言），把这种失败算进引擎的贴图账上会得到一个假红灯
            // （实测：容器形态与散文件形态**都**报这一条，与资源形态无关）。
            //
            // 仍然调用 `onerror`：应用侧该有的行为不变，这里只改**统计归属**，
            // 并且单独计数（`stats.brandingImageFailures`）——"放宽"不等于"看不见"。
            if (!buffer) {
              const logical = String(value == null ? '' : value).replace(/\\/g, '/').replace(/^\.?\//, '');
              if (/^branding\//i.test(logical)) {
                stats.brandingImageFailures = (stats.brandingImageFailures || 0) + 1;
                if (image.onerror) image.onerror({ errMsg: 'read fail: ' + value });
                return;
              }
              stats.imageFailures++; if (stats.imageFailureSamples.length < 4) stats.imageFailureSamples.push(String(value)); if (image.onerror) image.onerror({ errMsg: 'read fail: ' + value }); return;
            }
            const size = pngSize(buffer);
            if (size) { image.width = size.width; image.height = size.height; }
            else { image.width = 32; image.height = 32; }
            stats.imagesLoaded++;
            if (image.onload) image.onload();
          }, 0);
        }
      };
      if (imageCallbackBridge) {
        // 基础库 2.32.3 的 `class k$ { constructor(e){ e.onload = ()=>{ this.__onload && this.__onload() } }
        //   set src(v){...} set onload(v){ this.__onload = v } get onload(){ return this.__onload } }`
        // 1:1 复现：回调存在包装对象的**私有字段**里，真实 image 的回调在构造时就指向它。
        // `image.onload = fn` 若被 own property 接管，宿主的 setter 就不会执行 → 桥断。
        const real = image;
        const proto = Object.create(Object.prototype, {
          src: srcDescriptor,
          onload: { configurable: true, enumerable: true, get() { return this.__onload; }, set(fn) { this.__onload = fn; } },
          onerror: { configurable: true, enumerable: true, get() { return this.__onerror; }, set(fn) { this.__onerror = fn; } },
          width: { configurable: true, enumerable: true, get() { return real.width; } },
          height: { configurable: true, enumerable: true, get() { return real.height; } }
        });
        const wrapper = Object.create(proto);
        real.onload = () => { if (typeof wrapper.__onload === 'function') wrapper.__onload(); };
        real.onerror = () => { if (typeof wrapper.__onerror === 'function') wrapper.__onerror(); };
        return wrapper;
      }
      if (prototypeImageSrc) {
        // 微信基础库（2.25.3 实测）的形态：`class Image { setSrc(v){…} getSrc(){…} }`，
        // 对外的 `src` 是**原型上的** class 访问器，实例上**没有** own 的 `src`
        // —— `Object.getOwnPropertyDescriptor(image,'src')` 返回 undefined。
        // 只看 own 描述符的适配层会退化成写 `image._src`（基础库是在 setSrc 里发起加载的），
        // 宿主于是永远不开始加载：贴图 Promise 不 settle → 启动静默卡死、屏幕全黑、0 error。
        // 该形态由 --image-src-prototype 1:1 复现。
        Object.setPrototypeOf(image, Object.create(Object.prototype, { src: srcDescriptor }));
      } else {
        Object.defineProperty(image, 'src', srcDescriptor);
        // 冻结用例：留下第一个实例与**原始 setter** 的引用，供用例里比对"适配层有没有把它换掉"。
        if (frozenImageSrc && !frozenSrcProbe) {
          frozenSrcProbe = { image, originalSet: srcDescriptor.set, originalGet: srcDescriptor.get };
        }
      }
      return image;
    },
    getFileSystemManager: () => recordFsmProbes({
      accessSync(filePath) {
        probeOnlyMode = true;
        let abs = null;
        try { abs = resolveHostPathUnrestricted(filePath); }
        finally { probeOnlyMode = false; }
        if (!abs) throw new Error('accessSync:fail no such file or directory ' + filePath);
        return undefined;
      },
      readFileSync(filePath, encoding) {
        const abs = resolveHostPath(filePath);
        if (!abs) throw new Error('readFileSync:fail ' + (lastDenyReason ? 'permission denied, open ' : 'no such file or directory ') + filePath);
        if (encoding && wxPathStyle === 'no-utf8') {
          throw new Error('readFileSync:fail unsupported encoding ' + encoding);
        }
        if (isPackRequest(filePath, abs)) stats.packReads++;
        if (encoding) return fs.readFileSync(abs, 'utf8');
        return fs.readFileSync(abs);
      },
      writeFileSync(filePath, data) {
        const abs = resolveWritePath(filePath);
        if (!abs) throw new Error('writeFileSync:fail not writable (代码包只读) ' + filePath);
        const buffer = data instanceof ArrayBuffer ? Buffer.from(new Uint8Array(data)) : Buffer.from(data);
        fs.writeFileSync(abs, buffer);
        stats.cacheWrites++;
      },
      mkdirSync(dirPath) {
        const abs = resolveWritePath(dirPath);
        if (!abs) throw new Error('mkdirSync:fail not writable (代码包只读) ' + dirPath);
        fs.mkdirSync(abs, { recursive: true });
      },
      unlinkSync(filePath) {
        const abs = resolveWritePath(filePath);
        if (abs && fs.existsSync(abs)) fs.unlinkSync(abs);
      },
      // 容器增量缓存（`docs/67` 批 E）要数「缓存里已有几个、该清哪些」时用它。
      // 微信的 `readdirSync(dirPath)` 返回**名字数组**（不是 Dirent），这里保持同一形状。
      readdirSync(dirPath) {
        const abs = resolveHostPath(dirPath);
        if (!abs || !fs.existsSync(abs)) return [];
        return fs.readdirSync(abs);
      },
      readFile(options) {
        const { filePath, encoding, success, fail: onFail } = options || {};
        try {
          const abs = resolveHostPath(filePath);
          if (!abs) throw new Error('readFileSync:fail ' + (lastDenyReason ? 'permission denied, open ' : 'no such file or directory ') + filePath);
          if (isPackRequest(filePath, abs)) stats.packReads++;
          const data = encoding ? fs.readFileSync(abs, 'utf8') : fs.readFileSync(abs).buffer;
          if (success) success({ data });
        } catch (error) {
          if (onFail) onFail({ errMsg: String(error && error.message || error) });
        }
      }
    }),
    // 远端下载：**真发 HTTP 请求**打到本地服务（不是打桩返回假字节），
    // 否则"远端回落可用"就是个没有验证过的声明。
    downloadFile: (options) => {
      stats.remoteAttempts++;
      const task = { aborted: false, abort() { this.aborted = true; }, onProgressUpdate: noop };
      // `--remote silent`：收下调用、永不回调（CDN 挂起）。必须在发起前返回，
      // 否则连接被拒会立刻变成 fail —— 那就成了 `--remote down`。
      if (remoteMode === 'silent') return task;
      httpGet(options.url).then((result) => {
        if (task.aborted) return;
        if (result.statusCode !== 200) {
          if (options.fail) options.fail({ errMsg: 'downloadFile:fail HTTP ' + result.statusCode });
          return;
        }
        let target = options.filePath || null;
        try {
          if (!target) {
            target = path.join(downloadTmpDir, 'rustlua-dl-' + (downloadSeq++) + path.extname(String(options.url).split('?')[0]));
          } else {
            const abs = resolveWritePath(target);
            if (!abs) throw new Error('filePath 不在 USER_DATA_PATH 下（真机会拒绝）: ' + target);
            fs.mkdirSync(path.dirname(abs), { recursive: true });
            target = abs;
          }
          fs.writeFileSync(target, result.body);
        } catch (error) {
          if (options.fail) options.fail({ errMsg: 'downloadFile:fail write ' + String(error && error.message || error) });
          return;
        }
        stats.remoteRequests++;
        if (options.success) options.success({ statusCode: 200, tempFilePath: target, filePath: target });
      }).catch((error) => {
        if (options.fail) options.fail({ errMsg: 'downloadFile:fail ' + String(error && error.message || error) });
      });
      return task;
    },
    request: (options) => {
      stats.remoteAttempts++;
      const task = { aborted: false, abort() { this.aborted = true; } };
      // 同 downloadFile：`--remote silent` 下永不回调（远端骨架读取也一起挂起）。
      if (remoteMode === 'silent') return task;
      httpGet(options.url).then((result) => {
        if (task.aborted) return;
        if (result.statusCode !== 200) {
          if (options.fail) options.fail({ errMsg: 'request:fail HTTP ' + result.statusCode });
          return;
        }
        stats.remoteRequests++;
        const data = options.responseType === 'arraybuffer' ? toArrayBuffer(result.body) : result.body.toString('utf8');
        if (options.success) options.success({ statusCode: 200, data });
      }).catch((error) => {
        if (options.fail) options.fail({ errMsg: 'request:fail ' + String(error && error.message || error) });
      });
      return task;
    },
    loadSubpackage: (options) => {
      stats.subpackageLoads++;
      stats.subpackageNames.push(String((options && options.name) || 'pack').replace(/\/$/, ''));
      const attempt = ++packMountAttempts;
      const task = {
        aborted: false,
        abort() { this.aborted = true; },
        // 适配层的 attachPackProgress 会**同步**注册回调（就在 loadSubpackage 返回之后），
        // 所以这里只存起来、由帧循环按需投递。
        onProgressUpdate(cb) { this.__progress = typeof cb === 'function' ? cb : null; }
      };
      const pending = { task, options, atFrame: 0, progress: 10 };
      // never：永不挂载。fail-once：首次失败、冷却后重试成功（验证失败不会变成永久瘫痪）。
      if (subpackageMode === 'never' || (subpackageMode === 'fail-once' && attempt === 1)) {
        setTimeout(() => failPack(pending, 'mock(' + subpackageMode + ')'), 0);
        return task;
      }
      // silent（第 77 轮）：宿主收下 loadSubpackage 却**永不回调**——onProgressUpdate 也一次不投递。
      // 这是弱网/CDN 挂起在真机上的样子（卡住、但没有任何异常），也是 `--image-src-silent`
      // **已经造不出**的那种卡死：分包形态下内核就在 pack/ 里，boot 必须等这条下载，
      // 而贴图根本不在 boot 的等待集合里（实测：7 张贴图挂着，boot 照样 settle ⇒ 用例空转）。
      // 所以"让启动卡住"这件事在分包形态下只有一个可靠的着力点：这条下载。
      if (subpackageMode === 'silent') return task;
      // delay：交给帧循环在第 N 帧挂载（见 pumpSubpackage）。
  // 分包载入延迟要按帧算，而"帧"在 boot 期没有游戏帧可数（见上）。delay 的计数**从
  // `wx.loadSubpackage` 被调用的那一刻起算**（B8 修正）：以前它从 boot Promise 建好那刻起算，
  // 于是适配层前面的活（开屏品牌图、字体、wasm 实例化准备）一多，等到真正发起下载时计数早已
  // 越过阈值 ⇒ "延迟 N 帧"退化成"立即挂上"，进度条那条断言也就没有窗口可画（实测：105 tick 后
  // 才发起下载，而阈值是 6）。同样地，屏幕 tick 与游戏帧**不是一回事**，所以适配层记的
  // `mount_frame`（游戏帧）在"内核在分包"这一档期望是 0，判据见下面。
  if (subpackageMode === 'delay') {
    pending.atFrame = preBootTicks + subpackageDelayFrames;
    pendingMounts.push(pending);
    return task;
  }
      // auto/ok：像真机一样"很快但不同步"地挂上。
      setTimeout(() => mountPack(pending, mountTickNow()), 0);
      return task;
    },
    createInnerAudioContext: () => {
      // 音频后端 mock：记录 src/volume/loop，play 计入统计（web-runtime.js 的
      // installLuaAudioBridge 用它验证「真实创建了 InnerAudioContext 并播放」）。
      const ctx = {
        _src: '', loop: false, volume: 1, _destroyed: false, _ended: null, _error: null,
        set src(value) { this._src = String(value); },
        get src() { return this._src; },
        play() { stats.audioPlayed++; stats.audioSrcs.push(this._src); },
        stop() { },
        destroy() { this._destroyed = true; },
        onEnded(cb) { this._ended = typeof cb === 'function' ? cb : null; },
        onError(cb) { this._error = typeof cb === 'function' ? cb : null; },
        offEnded() { this._ended = null; },
        offError() { this._error = null; }
      };
      stats.audioCreated++;
      return ctx;
    },
    loadFont: hostLoadFont,
    requestAnimationFrame: (callback) => { rafQueue.push(callback); rafFrameCount++; if (engineHostOffAt > 0 && rafFrameCount === engineHostOffAt) { globalThis.__RUSTLUA_ENGINE_HOST_OWNS_TICK = false; console.log("wechat_minigame_harness_handback frame=" + rafFrameCount); } return rafQueue.length; },
    cancelAnimationFrame: (id) => { if (id > 0) rafQueue[id - 1] = null; },
    onTouchStart: noop, onTouchMove: noop, onTouchEnd: noop, onTouchCancel: noop,
    onKeyDown: noop, onKeyUp: noop, onShow: noop, onHide: noop, onMemoryWarning: noop,
    getStorageSync: (key) => (stats.storage.has(String(key)) ? stats.storage.get(String(key)) : ''),
    // stats.failStorage：宿主存储写失败的注入开关（--check-save-persist 的反面对照用）。
    // 真机上配额满/存储被禁用就是这里这一抛，而适配层的 setItem 会把它吞成 warn——
    // 运行时只有拿到"明确失败"才不许报 commit=true。
    setStorageSync: (key, value) => {
      if (stats.failStorage) throw new Error('simulated wx storage quota failure');
      stats.storage.set(String(key), value);
    },
    removeStorageSync: (key) => { stats.storage.delete(String(key)); },
    clearStorageSync: () => { stats.storage.clear(); }
  };

  // 触摸/键盘回调要能被测试驱动，这里覆写成可触发的注册器。
  const inputHandlers = {};
  ['onTouchStart', 'onTouchMove', 'onTouchEnd', 'onTouchCancel', 'onKeyDown', 'onKeyUp', 'onShow', 'onHide']
    .forEach((name) => {
      wx[name] = (handler) => { inputHandlers[name] = handler; };
    });

  // 分包挂载：宿主侧唯一能"让它成功/失败/晚一点"的地方。三种发布形态里只有 subpackage
  // 需要它；full/remote 形态的包不会声明分包，适配层也就不会调用它（那条反向断言在下面）。
  const pendingMounts = [];
  let packEntryExports = null;
  let packEntryError = null;

  function mountPack(pending, currentTick) {
    if (pending.task.aborted) return;
    const loadedRoot = String((pending.options && pending.options.name) || 'pack').replace(/\/$/, '');
    mountedRootSet.add(loadedRoot);
    if (!packMounted) {
      packMounted = true;
      packMountFrame = currentTick;
    }
    // 真机在挂载后会**执行** root 下的 game.js 入口。这里真的 require 一次：只检查"文件存在"
    // 测不出入口里写了非法语句，而那份文件是发布脚本生成的——模板漂移只能在这一步暴露。
    try {
      packEntryExports = require(path.join(root, loadedRoot, 'game.js'));
      packEntryError = null;
    } catch (error) {
      packEntryError = String((error && error.message) || error);
    }
    if (pending.options && pending.options.success) pending.options.success({});
  }

  function failPack(pending, reason) {
    if (pending.task.aborted) return;
    if (pending.options && pending.options.fail) pending.options.fail({ errMsg: 'loadSubpackage:fail ' + reason });
  }

  // delay 模式由帧循环驱动：这既是"首屏不等分包"的证据（前 N 帧里 pack/ 读不到，标题照常出），
  // 也是进度条唯一能被观察到的窗口（其余模式挂载得太快，一帧都画不到就结束了）。
  // **tick 的币种由调用方给**：内核搬进 pack/ 之后 boot 自己就在等挂载，而主帧循环（见下）要等
  // boot settle 才开始跑——挂载只由它驱动就成了死锁（实测：delay 用例 30 秒不 settle，最后撞
  // 20 秒挂载超时）。boot 悬着的那段由下面的 pumpSubpackageDuringBoot 按 16ms 一 tick 顶上，
  // 语义不变（"第 N 个屏幕 tick 才挂上"），只是那段没有游戏帧可数。
  function pumpSubpackage(currentTick) {
    if (!pendingMounts.length) return;
    const still = [];
    for (const pending of pendingMounts) {
      if (pending.task.aborted) continue;
      // 进度回调：真机在下载过程中持续回调，适配层的进度条靠它。没有这一步，
      // "进度条真的消费了 onProgressUpdate"这条断言就无从验证。
      if (pending.task.__progress) {
        pending.task.__progress({ progress: pending.progress, totalBytesWritten: pending.progress, totalBytesExpectedToWrite: 100 });
      }
      pending.progress = Math.min(100, pending.progress + 25);
      if (currentTick >= pending.atFrame) mountPack(pending, currentTick);
      else still.push(pending);
    }
    pendingMounts.length = 0;
    Array.prototype.push.apply(pendingMounts, still);
  }

  // boot 未结算期间的挂载驱动（见上）。它从"启动 Promise 建好"那一刻起按 16ms 一跳，
  // boot 一结算就自停，把节奏交回主帧循环。这里**不能**在 `pendingMounts` 为空时自停：
  // 适配层要到 `start()` 里才调 loadSubpackage，链条比它早起跑，中途停手就等于永不再挂。
  let preBootTicks = 0;
  function pumpSubpackageDuringBoot() {
    if (bootSettledAt >= 0) return;
    preBootTicks += 1;
    if (pendingMounts.length) pumpSubpackage(preBootTicks);
    setTimeout(pumpSubpackageDuringBoot, 16);
  }

  // 挂载时刻的**币种**：boot 结算前只有驱动 tick（游戏帧循环还没起跑，`stats.frames` 恒 0），
  // 结算后就是真实帧数。内核搬进 pack/ 之后挂载几乎都落在前一段，所以这里必须按段取值，
  // 不能像以前那样直接填 `stats.frames`（那会让 `mount_frame=0` 变成"第 0 帧就挂上"的假读数，
  // 而 delay 用例正是拿这个数判"有没有真的等到第 N 拍"）。
  function mountTickNow() {
    return bootSettledAt >= 0 ? stats.frames : preBootTicks;
  }

  globalThis.wx = wx;
  // WP10 微信侧接线：宿主暴露 WXWebAssembly。
  //
  // **必须复刻它的受限形态**，不能直接挂 Node 的 WebAssembly：微信文档里 WXWebAssembly 只有
  // 一个入口 `instantiate(path, imports) -> Promise`，且第一个参数**只接受代码包路径字符串**
  // （实测开发者工具对字节数组报 `WebAssembly.instantiate: first argument must be a string`）。
  // 早期这里写的是 `globalThis.WXWebAssembly = globalThis.WebAssembly`，于是本机验证走的是
  // 字节 initSync——那条通道在小游戏上根本不存在，结果"本机全绿、工具里起不来"。
  // 现在只给 instantiate（**不**给 Module/Instance 构造器），路径按代码包根解析。
  //
  // 同一类的第二个缺口（2026-10-03 开发者工具实测）：宿主**不给标准 `WebAssembly` 全局**，
  // 只有 `WXWebAssembly` 域名。而胶水的 `--target no-modules` 产物在**求值期**就写
  //   const __wbindgen_jstag_polyfill = new WebAssembly.Tag({ parameters: ['externref'] });
  // 那两条 tag 是 wasm 的导入（56 条导入 = 54 function + 2 tag），Node 有真全局所以本机不响，
  // 工具里塌成 `[wasm=glue-missing/WXWebAssembly detail=WebAssembly is not defined]`。
  // 所以这份假宿主也要**把标准全局摘掉**（下面 install 之后 delete），并按真机形态给出 Tag/Exception：
  // 有就转、没有就别造——伪造的 tag 在 instantiate 时必被宿主拒，那才是诚实的模拟。
  function makeWxWebAssembly(packageRoot) {
    const real = globalThis.WebAssembly;
    // 代码包路径通道的**挂载门**（与 readFileSync 那条同一语义、同一计数器）：真机上
    // `subpackages[i].root` 目录在挂载前根本不在沙箱里，`WXWebAssembly.instantiate` 拿到
    // `pack/…` 只会报 no such file。这一条是"wasm 内核搬进 pack/"之后本机唯一的牙齿：
    // 少了它，适配层就算**完全不 await** `wx.loadSubpackage` 也照样全绿——文件就在磁盘上，
    // 按代码包根解析读得到，于是"启动次序变了"这件事在质量门里等于没被验过。
    function rejectIfPackNotMounted(first, isKernel) {
      const rel = String(first).replace(/^\/+/, '');
      if (!(subpackageGate && !packMounted && rel.startsWith('pack/'))) return null;
      if (!probeOnlyMode) {
        packDeniedBeforeMount++;
        // **内核那一次不算"首屏清单漏列"的证据**：`packDeniedBeforeBoot` 的判据是"启动期间读的
        // pack/ 本该切进主包"，而 wasm 内核是这一次搬迁**故意**留在分包里的那个文件——boot 阶段
        // 读它被挡下是设计如此（那时还没有挂载），把它计进去会让 --subpackage never 这条用例
        // 在正确的产物上报出"清单漏列"，而这条断言一旦开始误报就没人敢信了。
        if (isKernel) wasmDeniedBeforeMount++;
        else if (bootSettledAt < 0) packDeniedBeforeBoot++;
      }
      return 'WebAssembly: no such file in the code package: ' + first
        + '（分包 ' + rel.split('/')[0] + '/ 尚未挂载；宿主必须先等 wx.loadSubpackage 兑现）';
    }
    return {
      instantiate: function (first, imports) {
        if (typeof first !== 'string') {
          return Promise.reject(new TypeError('WebAssembly.instantiate: first argument must be a string'));
        }
        const notMounted = rejectIfPackNotMounted(first, isWasmKernelPath(first));
        if (notMounted) return Promise.reject(new TypeError(notMounted));
        const file = path.join(packageRoot, first.replace(/^\/+/, ''));
        if (!fs.existsSync(file)) {
          return Promise.reject(new TypeError('WebAssembly.instantiate: no such file in the code package: ' + first));
        }
        return real.instantiate(fs.readFileSync(file), imports);
      },
      Memory: real.Memory,
      Table: real.Table,
      Global: real.Global,
      // 胶水的 tag 导入与 `wrapError` 要这两个；`real` 是摘掉标准全局**之前**抓下的 V8 实现。
      Tag: real.Tag,
      Exception: real.Exception
    };
  }
  // wasm-bridge 据此实例化 wasm 核心并导出 HostApi 构造器，适配层把实例挂到
  // window.__RUSTLUA_HOST_API——无头 harness 用上面这份受限复刻模拟这一环。
  // `--no-wasm` 时**不**暴露它，模拟"宿主没有可用 wasm"的形态：契约是响亮失败。
  // 注意：Node 自带 WebAssembly，而 wasm-bridge 的 resolveWebAssembly 在 WXWebAssembly
  // 缺失时会回退到宿主 WebAssembly（实测：只删 WXWebAssembly 时仍报 wasm=ok:ok）——
  // 要模拟"宿主真缺 wasm"，两个入口都必须清掉。
  //
  // 同一类"宿主能力面"的第三个缺口（2026-10-03 **真机** vconsole 实测）：`TextEncoder` /
  // `TextDecoder` 也缺席（读数 `WebAssembly=absent TextEncoder=absent TextDecoder=absent`），
  // 而胶水在 require 求值期就 `new TextDecoder('utf-8', …)`（game_web.js:1208）。
  // Node 两个都自带，不摘掉的话 wasm-bridge 的 UTF-8 polyfill 路径在 harness 里永远走不到——
  // 真机上那条 `glue-missing: TextDecoder is not defined` 本机同样不响（与 R12 同类假绿）。
  try { delete globalThis.TextDecoder; } catch (_) { }
  try { delete globalThis.TextEncoder; } catch (_) { }
  if (typeof globalThis.TextDecoder !== 'undefined' || typeof globalThis.TextEncoder !== 'undefined') {
    fail('无法从 globalThis 摘掉 TextDecoder/TextEncoder：harness 复刻不了真机"无文本编解码全局"的形态，'
      + 'wasm-bridge 的 UTF-8 polyfill 判据会失去牙齿');
  }
  if (!noWasm) {
    globalThis.WXWebAssembly = makeWxWebAssembly(root);
    // 复刻开发者工具的域名形态：只留 WXWebAssembly。判据在最后的 `wasm=` 证据字段里
    // （`facade=native=…+polyfilled=…` 只有标准全局确实缺席时才会出现）。
    try { delete globalThis.WebAssembly; } catch (_) { }
    if (typeof globalThis.WebAssembly !== 'undefined') {
      fail('无法从 globalThis 摘掉标准 WebAssembly：harness 复刻不了开发者工具"只有 WXWebAssembly 域名"的形态，'
        + '这条用例的判据会失去牙齿');
    }
  } else {
    try { delete globalThis.WXWebAssembly; } catch (_) { }
    try { delete globalThis.WebAssembly; } catch (_) { }
  }
  // Tag polyfill 探针（`--wasm-tag-polyfill-probe`）：把 wasm-bridge.js:91 记的那个"关键
  // 验证点"变成机检读数——宿主那条**路径式 instantiate** 收到 imports 里的 tag 值时，
  // 是接受 JS 伪造对象、还是要求真实的 WebAssembly.Tag？
  //   接受 ⇒ facade 转发就能救，不必剥 wasm 的 tag 导入段；
  //   拒绝 ⇒ 只能让 wasm 根本不导入 tag（剥二进制 / 源头消除），bridge 侧的 PolyfillTag 无解。
  // 用一份只导入单个 tag 的极小模块（下面这 56 字节，module './t.js' 的 '__t'）走真实宿主
  // 通道。同时给一条**真 tag 的正对照**：真 tag 必须能过，否则说明探针本身接错了、读数会撒谎。
  // 复刻要点：这里用的是 WXWebAssembly 域名（标准全局已被摘掉），与开发者工具同形。
  // 真机判定：把同一个包在开发者工具里跑一次，读这两行就知道设备引擎落在哪一侧——
  // 本机 V8 只是其中一个 spec 引擎，它的读数不等于微信引擎，但能证明"探针非空转"。
  if (wasmTagPolyfillProbe && !noWasm) {
    const TAG_PROBE_WASM = Buffer.from(
      '0061736d0100000001090260016f006000017f020f01062e2f742e6a73035f5f7404000003020101070601026f6b00000a0601040041010b',
      'hex');
    // 与 wasm-bridge.js 的 PolyfillTag 同形：一个带 parameter() 的普通 JS 对象，
    // 但**不是** WebAssembly.Tag 的实例——正是要问宿主认不认它。
    function ProbePolyfillTag(descriptor) { this._params = (descriptor && descriptor.parameters) || []; }
    ProbePolyfillTag.prototype.parameter = function (i) { return this._params[i] || null; };
    const probeRel = '__tag_probe.wasm';
    const probeAbs = path.join(root, probeRel);
    const tagProbeLine = async (importsFor) => {
      try {
        await globalThis.WXWebAssembly.instantiate(probeRel, importsFor);
        return 'accepted';
      } catch (error) {
        return 'rejected[' + String((error && error.message) || error).replace(/\s+/g, ' ').trim().slice(0, 120) + ']';
      }
    };
    try {
      fs.writeFileSync(probeAbs, TAG_PROBE_WASM);
      const realTagCtor = globalThis.WXWebAssembly.Tag;
      const polyfillVerdict = await tagProbeLine({ './t.js': { __t: new ProbePolyfillTag({ parameters: ['externref'] }) } });
      let realVerdict = 'unavailable';
      if (typeof realTagCtor === 'function') {
        realVerdict = await tagProbeLine({ './t.js': { __t: new realTagCtor({ parameters: ['externref'] }) } });
      }
      console.log(`polyfill_tag_probe=${polyfillVerdict} real_tag_probe=${realVerdict} (harness 复刻: 只给 WXWebAssembly 域名、路径式 instantiate)`);
    } catch (probeError) {
      console.log(`polyfill_tag_probe=probe-error[${String((probeError && probeError.message) || probeError).slice(0, 120)}]`);
    } finally {
      try { fs.unlinkSync(probeAbs); } catch (_) { }
    }
  }
  // EH 探针非空转检查：直接实例化随包的 pkg/eh-probe.wasm 并调用 f()；只有真跑过
  // throw→catch 才返回 7，挡住"不含 EH 的桩也能过 compile"的假绿。
  if (wasmTagPolyfillProbe && !noWasm) {
    try {
      const res = await globalThis.WXWebAssembly.instantiate('pkg/eh-probe.wasm', {});
      const instance = (res && res.instance) ? res.instance : res;
      const f = instance && instance.exports && instance.exports.f;
      console.log(`eh_probe_exec=${typeof f === 'function' ? f() : 'no-f-export'}`);
    } catch (execError) {
      console.log(`eh_probe_exec=error[${String((execError && execError.message) || execError).replace(/\s+/g, ' ').slice(0, 120)}]`);
    }
  }
  if (debugOverlay) stats.storage.set('rustlua_debug_overlay', '1');
  // 看门狗超时走存储注入（适配层读 rustlua_boot_timeout_ms）：默认 10s，卡死用例压到 1s 左右，
  // 否则"验证看门狗"本身要等 10 秒，进不了质量门。
  if (bootTimeoutMsOverride > 0) stats.storage.set('rustlua_boot_timeout_ms', bootTimeoutMsOverride);
  // fail-once 要验的是"失败之后能自愈"，而适配层的重试冷却是 10 秒（自动化等不起）。
  // 这里把冷却压到 0（与看门狗超时同一套注入手法），让重试在同一个用例里真的发生。
  if (subpackageMode === 'fail-once') stats.storage.set('rustlua_pack_retry_cooldown_ms', '0');
  // 上屏画布挂在全局（真机/开发者工具就是这样）：`--host-canvas offscreen` 时它与
  // wx.createCanvas() 的返回值**不是同一个对象**，适配层必须挑全局这个上屏画布。
  if (hostCanvasMode === 'offscreen') globalThis.GameGlobal = { canvas };
  const originalError = console.error;
  const consoleErrors = [];
  console.error = (...args) => { consoleErrors.push(args.map(String).join(' ')); };
  // 适配层用 console.warn 报告"宿主占用了全局/无法改写 Image.src"这类诊断，必须一起收上来
  // （否则"静默降级"和"处理过了"在日志里长得一样）。这个进程是一次性的，不还原 warn。
  const consoleWarns = [];
  console.warn = (...args) => { consoleWarns.push(args.map(String).join(' ')); };
  // 适配层的自证日志走 console.log，这里**旁路复制**一份（同时照常打印）：
  // 既能在断言里核对"真机上能复制现场"，又不改变 harness 现有的输出格式。
  const originalLog = console.log;
  const consoleLogs = [];
  console.log = (...args) => { consoleLogs.push(args.map(String).join(' ')); originalLog(...args); };

  // 画面自检（data-rustlua-drawn）走全画布像素回读，发布默认关闭（web-runtime.js 的
  // DIAGNOSTICS_ON）——那是给验收看的读数，玩家设备不该为它每 30 帧读一次像素。
  // harness 是验收方，显式打开；否则本文件里全部 `drawn > 0` 断言都会读到 0。
  globalThis.__RUSTLUA_DIAGNOSTICS = true;

  // 引擎画布探针（`--gpu-probe`）：必须在 require(game.js) **之前**置位，适配层在启动链里
  // 就要读它（`probeEngineCanvas` 的开关判定）。默认不置 ⇒ 与生产口径一致（探针不跑）。
  if (gpuProbe) globalThis.__RUSTLUA_GPU_PROBE = true;

  // 引擎宿主（`--engine-host`）：同样必须在这里（`require(game.js)` 之前）置位——适配层启动链
  // 里就判定开关。默认不置 ⇒ 生产口径（`engine_host=off`）。
  if (engineHost) globalThis.__RUSTLUA_ENGINE_HOST = true;
  // Rust 宿主原子模式**默认开**（P1 第二片）：要断言"旧形态还能走"就得在这里显式关掉它，
  // 而且必须在这里——适配层在模块加载时就定下"2d 要不要改道到离屏"，晚了就改不动了。
  // （B8：原 `if (rustSceneHostOff) globalThis.__RUSTLUA_RUST_SCENE_HOST = false;` 已删。）
  // 宿主直启同样必须在这里置位：`game.js` 就是在模块加载时按它决定"要不要 require 旧世界"。
  // （B8：原 `if (hostDirectBoot) globalThis.__RUSTLUA_HOST_DIRECT_BOOT = true;` 已删。）
  // 宿主接管固定步的开关必须**同时**置位（只在 --engine-host-tick 时）：单独打开它没有意义，
  // 而"宿主在跑 + 老世界也在跑"正是要避免的组合。
  if (engineHostTick) globalThis.__RUSTLUA_ENGINE_HOST_TICK = true;

  // 宿主自带残缺全局（微信开发者工具的壳）必须在 require(game.js) **之前**装好：
  // 适配层在模块加载时就会安装自己的 shim。
  if (hostDocument || hostWindowMode) {
    if (hostWindowMode === 'separate') {
      hostStubs.window = { __hostWindow: true };
      Object.defineProperty(globalThis, 'window', { value: hostStubs.window, writable: false, configurable: false });
    }
    if (hostDocument === 'locked' || hostDocument === 'stub' || hostDocument === 'frozen') {
      // `locked` = 开发者工具的真实形态（由实测日志反推）：`document` 全局**不可写/不可配置**，
      // 对象**不可扩展**，`Object.keys` 只有 `location`，另有三个不可枚举自有属性
      // （documentElement/querySelector/getElementById）且都不是函数——于是只有这三个还能被
      // 重定义，`body`/`createElement`/`fonts` 一律补不动。适配层必须在这种情况下**照样把游戏
      // 跑起来**（只要能补上 getElementById 就够），而不是在模块加载期抛错——抛出去会让
      // game.js 整个中止、`__RustLuaWechat` 都不存在，屏幕上只剩黑屏（真机实测踩过）。
      const locked = { location: { href: 'wxfile://harness/page.html' } };
      for (const name of ['documentElement', 'querySelector', 'getElementById']) {
        Object.defineProperty(locked, name, {
          value: name === 'documentElement' ? null : undefined,
          configurable: true,
          enumerable: false,
          writable: true
        });
      }
      // 开发者工具的 document 还带一套**原生 FontFaceSet**（必须在 preventExtensions 之前加）：
      // 它只认自己那个 FontFace，而全局 FontFace 已被适配层换成自造 shim →
      // `document.fonts.add(shim 造的对象)` 抛 "parameter 1 is not of type 'FontFace'"（真机控制台实测）。
      // 字体在小游戏里由 wx.loadFont 注册，运行时不该再走这条浏览器路。
      class HostFontFace {}
      Object.defineProperty(locked, 'fonts', {
        value: {
          status: 'loaded',
          add(face) {
            if (!(face instanceof HostFontFace)) {
              throw new TypeError("Failed to execute 'add' on 'FontFaceSet': parameter 1 is not of type 'FontFace'.");
            }
          },
          delete() {},
          load() { return Promise.reject(new TypeError('harness host fonts: not supported')); }
        },
        configurable: true,
        enumerable: false,
        writable: true
      });
      if (hostDocument === 'locked') Object.preventExtensions(locked);
      // 非 locked 的两个形态额外给一个**看着像 DOM、其实不能用**的 body（有 appendChild、
      // 没有 setAttribute）：它会让 data-rustlua-boot / data-rustlua-drawn 全都写不进去，
      // 也就是让**诊断自己撒谎**（画面画了却报 drawn=0）。
      if (hostDocument !== 'locked') locked.body = { appendChild: () => {}, style: {} };
      hostStubs.document = hostDocument === 'frozen' ? Object.freeze(locked) : locked;
      Object.defineProperty(globalThis, 'document', { value: hostStubs.document, writable: false, configurable: false });
    }
  }

  // 远端服务必须先起来、配置必须先落地，然后才允许 require(game.js) 触发启动。
  await startRemoteServer();
  configureRemote();
  const remoteStartedAt = Date.now();

  try {
    require(path.join(root, 'game.js'));
  } catch (error) {
    const loadMessage = String((error && error.message) || error);
    // 宿主把 document 冻结成一个补不齐的残缺对象时，适配层在**模块加载期**就应当失败
    // （安装 shim 是模块级动作）。这就是这个用例要的"响亮失败"，不是崩溃。
    if (hostDocument === 'frozen' && /被宿主占用且补不齐/.test(loadMessage)) {
      const loud = consoleWarns.some((line) => /宿主已占用全局/.test(String(line)));
      if (!loud) {
        restoreRemoteConfig();
        fail('适配层响亮失败了，但没有报告宿主占用了全局（诊断不完整）');
      }
      restoreRemoteConfig();
      console.log(`wechat_minigame_harness_negative_ok case=host-document-frozen boot=load-failed loud=yes frames=0 elapsed_ms=${Date.now() - remoteStartedAt}`);
      if (remote.server) await remote.server.close();
      return 0;
    }
    console.error = originalError;
    // 只报消息与首个栈帧：发布包里的 fengari-web.js 是压缩过的单行文件，
    // 打印完整 stack 会把几 MB 源码灌进日志。
    const firstFrame = String((error && error.stack) || '').split('\n')[1] || '';
    restoreRemoteConfig();
    fail(`加载 game.js 失败: ${loadMessage.slice(0, 600)}\n  ${firstFrame.trim()}`);
  }
  const bootPromise = globalThis.__RustLuaWechatBoot;
  if (!bootPromise || typeof bootPromise.then !== 'function') {
    console.error = originalError;
    restoreRemoteConfig();
    fail('game.js 未暴露启动 Promise（__RustLuaWechatBoot）');
  }

  const adapter = globalThis.__RustLuaWechat;
  const drawnEvents = [];

  // 启动 Promise 在失败时会 reject（适配层故意如此，便于宿主上报）。反向用例要的就是这个失败，
  // 所以这里先把它"接住"记录成 bootError，再在分支里各自断言——否则会先掉进 .catch 直接退出，
  // 反向用例的断言根本没机会跑（实测如此）。
  const bootOutcome = { error: null };
  const bootSettled = bootPromise.then(
    () => { },
    (error) => { bootOutcome.error = error; }
  ).then(() => { bootSettledAt = Date.now(); packMountedAtBootSettle = packMounted; bootRafPump = false; });
  // 分包的延迟挂载要在 boot 这段就有人驱动（内核在 pack/ 时 boot 自己正等它，主帧循环还没开跑）。
  if (subpackageGate) setTimeout(pumpSubpackageDuringBoot, 16);
  // **启动期的 rAF 驱动**（B8 补）：真机宿主在 boot 期间照常执行 rAF 回调——开屏品牌图
  // （`startup-branding.js` 的 `options.requestFrame(draw)`）就靠它上屏。B8 之后**没有任何游戏侧
  // 帧循环**会替宿主抽这个队列（旧 JS 世界已删除；引擎宿主还要等渲染栈建好，离线更是永远建不起来）
  // ⇒ 不抽它，开屏图那条 `requestFrame` 永远不回，只能等它自己的 3 秒看门狗放弃：离线每个用例
  // 白等 3 秒，而"开屏图真的画上去了"这条观测直接消失。
  // 与主帧循环的**唯一区别**：这里**不计入 `stats.frames`**（那是游戏帧计数，多条判据读它）。
  // boot 一结算就停手，把队列交回主帧循环（避免两个抽队列的人抢帧）。
  let bootRafPump = true;
  function pumpBootRaf() {
    if (!bootRafPump) return;
    const callback = rafQueue.shift();
    if (callback) {
      try { callback(nextFrameClockMs()); } catch (error) { /* 帧回调抛错由用例断言负责，不在这里吞掉结论 */ }
    }
    setTimeout(pumpBootRaf, 16);
  }
  pumpBootRaf();

  // **启动必须有截止时间**：启动 Promise 既不 resolve 也不 reject 时（例如某张贴图永远
  // 不触发 onload/onerror），早期实现会一直等下去——那既不是"通过"也不是"失败"，
  // 而是把整条验证链挂死（实测 600s 超时）。这里改成明确失败，并点名还没完成的贴图。
  const bootDeadlineMs = bootDeadlineOverride > 0 ? bootDeadlineOverride : Number(process.env.RUSTLUA_BOOT_TIMEOUT_MS || 30000);
  const bootWinner = await Promise.race([
    bootSettled.then(() => 'settled'),
    new Promise((resolve) => { setTimeout(() => resolve('timeout'), bootDeadlineMs); })
  ]);
  if (bootWinner === 'timeout') {
    const pending = Array.from(pendingImageSrcs).slice(0, 6);
    console.error = originalError;
    const logs = consoleErrors.slice(0, 12);
    restoreRemoteConfig();
    // --expect-boot-stall：卡死是**预期**行为（宿主收下 src 却永不回调）。这一刻要验的不是
    // "没卡死"，而是"卡死了有人管"：看门狗必须报警、而且必须**画到屏幕上**——
    // 真机/开发者工具里没有控制台，只 console.error 等于还是黑屏（这正是本次黑屏的教训）。
    if (expectBootStall) {
      const stallLog = logs.find((line) => line.includes('启动超时'));
      if (!stallLog) {
        fail(`--expect-boot-stall 下适配层的启动看门狗没有报警（${bootDeadlineMs}ms 内没有看到"启动超时"）` +
          `；适配层诊断 ${logs.length} 条:\n    ${logs.length ? logs.join('\n    ') : '（无）'}`);
      }
      const stallText = drawnTexts.find((text) => text.includes('启动超时'));
      if (!stallText) {
        fail(`--expect-boot-stall 下虽然报了警，但没有把"启动超时"画到画布上——玩家看到的仍是一片黑` +
          `；画到屏幕上的文本 ${drawnTexts.length} 条: ${drawnTexts.slice(0, 8).join(' | ') || '（无）'}`);
      }
      const stallDiag = adapter.diag ? adapter.diag() : {};
      console.log(`wechat_minigame_harness_negative_ok case=boot-stall boot=${globalThis.__RustLuaWechat && globalThis.__RustLuaWechat.getAttribute('data-rustlua-boot')}` +
        ` pending_images=${pendingImageSrcs.size} watchdog_ms=${bootTimeoutMsOverride || 'default'} on_screen=yes` +
        ` image_src_takeover=${stallDiag.image_src_takeover || 'n/a'} frames=${stats.frames} elapsed_ms=${Date.now() - remoteStartedAt}`);
      return 0;
    }
    fail(`启动 Promise 在 ${bootDeadlineMs}ms 内没有 settle（boot=${globalThis.__RustLuaWechat && globalThis.__RustLuaWechat.getAttribute('data-rustlua-boot')}）` +
      `；未完成加载的贴图 ${pendingImageSrcs.size} 张: ${pending.length ? pending.join(' | ') : '（无）'}` +
      `；统计 pack_reads=${stats.packReads} subpackage_loads=${stats.subpackageLoads} image_failures=${stats.imageFailures} remote_attempts=${stats.remoteAttempts}` +
      `；适配层诊断 ${logs.length} 条:\n    ${logs.length ? logs.join('\n    ') : '（无）'}`);
  }

  if (expectBootStall) {
    // 这次"卡死"根本没造出来：boot 在截止时间前就正常结算了。**必须显式说出来**，
    // 否则调用方只看得到"没有输出 negative_ok"，会把"用例空转"误判成"看门狗坏了"（本轮实测）。
    // 第四形态（重资源走远端、先落本地缓存）就是这样：宿主收下 src 却不回调时 boot 仍会结算。
    console.log('wechat_minigame_harness_negative_vacuous case=boot-stall reason=boot_settled_before_deadline' +
      ' pending_images=' + pendingImageSrcs.size + ' images_loaded=' + stats.imagesLoaded +
      ' image_failures=' + stats.imageFailures + ' branding_images=' + stats.brandingImageFailures + ' frames=' + stats.frames +
      ' boot=' + (globalThis.__RustLuaWechat && globalThis.__RustLuaWechat.getAttribute('data-rustlua-boot')));
  }

  // 键盘/触摸事件桥接自检（不依赖游戏语义）：注册监听后模拟触摸/键盘，确认事件真的到达运行时宿主。
  const windowTarget = globalThis.window;
  windowTarget.addEventListener('keydown', (event) => { drawnEvents.push(String(event.key)); });
  // 触摸不再注入键盘键：可见虚拟控件（Lua 侧 ui/virtual_pad）靠 canvas 的 mousedown/
  // mousemove 与 window 的 mouseup 驱动。这里收集的**鼠标事件契约**：
  // 触点按下 → 光标先落位再 mousedown；拖动 → mousemove；抬手 → mouseup 必须到达
  // window（运行时在那里监听，否则 mouse_just_released 永不触发，控件按了不释放）。
  const mouseBridgeEvents = [];
  // frozen/locked 宿主下 document.getElementById 可能缺失（适配层补不回来），
  // 自检代码自身必须先防御再调用，否则会把「宿主被冻结」误报成 harness 崩溃。
  const canvasTouchTarget = globalThis.document && typeof globalThis.document.getElementById === 'function' ? globalThis.document.getElementById('rustlua-canvas') : null;
  if (canvasTouchTarget && typeof canvasTouchTarget.addEventListener === 'function') {
    canvasTouchTarget.addEventListener('mousedown', (event) => { mouseBridgeEvents.push(`down:${Math.round(event.clientX)},${Math.round(event.clientY)}`); });
    canvasTouchTarget.addEventListener('mousemove', (event) => { mouseBridgeEvents.push(`move:${Math.round(event.clientX)},${Math.round(event.clientY)}`); });
  }
  windowTarget.addEventListener('mouseup', () => { mouseBridgeEvents.push('up'); });

  return bootSettled.then(async () => {
    // 多根懒加载：具名根在 boot 之后后台 loadSubpackage；给它最多 500ms 落地，
    // 否则 harness 会在补挂容器之前就收工，日志里看不到 `补挂 <root> 容器`。
    if ((fs.existsSync(path.join(root, 'bundle_plan.json')) ||
         fs.existsSync(path.join(root, 'pack-wasm', 'game_web_bg.wasm'))) &&
        (subpackageMode !== 'never')) {
      const deadline = Date.now() + 500;
      while (Date.now() < deadline &&
             !declaredSubpackageRoots.every((subRoot) => mountedRootSet.has(subRoot))) {
        await new Promise((resolve) => setTimeout(resolve, 10));
      }
    }
    // 触摸：落在**可见摇杆**（画布坐标 (150,585)；375×667 屏等比 contain 后 ≈ (44,399)）
    // 并向上拖动（设计 -93 → (150,492) ≈ 屏 (44,372)）。
    if (inputHandlers.onTouchStart) {
      inputHandlers.onTouchStart({ touches: [{ identifier: 1, clientX: 44, clientY: 399 }], changedTouches: [{ identifier: 1, clientX: 44, clientY: 399 }] });
      inputHandlers.onTouchMove({ touches: [{ identifier: 1, clientX: 44, clientY: 372 }], changedTouches: [{ identifier: 1, clientX: 44, clientY: 372 }] });
      inputHandlers.onTouchEnd({ touches: [], changedTouches: [{ identifier: 1, clientX: 44, clientY: 372 }] });
    }
    const stickKeys = drawnEvents.slice();
    const mouseBridge = mouseBridgeEvents.slice();

    // 键盘（微信 PC 端）：ArrowUp → 'ArrowUp'。drive-new-game 时**不在标题阶段按**：
    // 标题界面按方向键会把焦点从"开始新游戏"移走（焦点环真实生效后），随后空格确认
    // 会选中"退出江湖"→ app.quit → 启动路径断言全红。该用例的键盘桥证据改在主循环
    // 确认进入玩法地图之后再补（见下）。
    if (!driveNewGame && inputHandlers.onKeyDown) inputHandlers.onKeyDown({ key: 'ArrowUp', code: 'ArrowUp' });

    // 泵帧：运行时每帧会再次 requestAnimationFrame。逐帧记录绘制调用数，
    // 这样"只跑了第一帧就卡住"不会被误判为通过。
    // `--no-frames`：一帧都不泵（模拟"帧循环压根没起来"），用来断言覆盖层/自证图案
    // **不依赖帧循环**——真机上最常见的一种黑屏就是"启动流程走完了但一帧都没画"。
    const perFrameDraws = [];
    // `--drive-move N` 的移动驱动要在世界稳定之后单独占 N+1 帧（松键后还要一帧让自报值刷新）。
    // 这些帧从**总预算**里扣：`stats.frames !== frames` 这条断言仍然表示"帧预算跑满了"。
    // --bag 固定开销：打开 35 帧（等 ui-summary %30 刷新）+ 关闭 35 帧；选择阶段另占 bagFrames 帧。
    const bagBudget = bagFrames > 0 ? (35 + bagFrames + 35) : 0;
    // --action-disk 固定开销：展开盘 10 帧（点「更多」→ 下一帧才画得出九格）+ 点睡觉 + 等天数自报。
    const diskBudget = actionDiskFrames > 0 ? (13 + actionDiskFrames) : 0;
    // --check-depth-order 固定开销：正序/反序两段各泵 8 帧（等运行期挂上去的贴图按需加载完）。
    const depthBudget = checkDepthOrder ? 16 : 0;
    // --check-foreground-order 固定开销：正序/反面对照/还原三段各泵 8 帧（同 depth 那条的理由：
    // 探针贴图是运行期挂上去的，头几帧可能还没加载完，只看**最后一帧**的先后）。
    const foregroundBudget = checkForegroundOrder ? 24 : 0;
    // --check-ui-layer-order 固定开销：泵 8 帧等 hud.prefab 卡底与招式图标都真按需加载完，
    // 再看**最后一帧**的先后（这些贴图不在场景预加载清单里，头几帧可能只有卡底）。
    const uiLayerBudget = checkUiLayerOrder ? 8 : 0;
    const moveBudget = (driveMove > 0 ? driveMove + 1 : 0) + (touchStickMove > 0 ? touchStickMove + 1 : 0) + (attackFrames > 0 ? attackFrames : 0) + bagBudget + diskBudget + depthBudget + foregroundBudget + uiLayerBudget;
    const failures = [];
    // 标题单层断言的口径：drawnTexts 是**跨帧累计**数组（336 行声明后只 push 不重置），
    // 直接 count 会把历史帧的同一标签重复计数（实测 4 次 = 4 帧 × 1 次）。所以只看
    // **上一帧结束到断言时刻的新增**：单层 = 本帧恰好 1 条，场景层+脚本层重叠 = 2 条。
    let prevDrawnLen = drawnTexts.length;
    for (let i = 0; i < (noFrames ? 0 : Math.max(0, frames - moveBudget)); i++) {
      // 玩家真实路径：按一下确认（空格）触发「开始新游戏」。按下一帧、松开下一帧，
      // 这样 `just_pressed` 只在一帧内为真（与引擎的 just_pressed 语义一致）。
      if (driveNewGame) {
        if (i === driveFrame) {
          if (inputHandlers.onKeyDown) inputHandlers.onKeyDown({ key: ' ', code: 'Space' });
        }
        if (i === driveFrame + 1 && inputHandlers.onKeyUp) inputHandlers.onKeyUp({ key: ' ', code: 'Space' });
      }
      const callback = rafQueue.shift();
      if (!callback) break;
      callback(nextFrameClockMs());
      stats.frames++;
      // 标题断言放在 driveFrame-1 帧（标题最后完整帧）：确认帧（i===driveFrame）的 update
      // 已消费标题 UI（切场景隐藏标签），该帧新增"开始新游戏"为 0 条，断言会误报。
      if (driveNewGame && i === Math.max(0, driveFrame - 1)) {
        // 标题按钮文字断言（**本帧新增**口径：drawnTexts 跨帧累计，slice(prevDrawnLen)
        // 恰好是本帧画出的条目）。默认选中第 1 项 → hover 贴图会盖住场景文字；修复后
        // 场景 Text 实体（BtnStartLabel 等）隐藏、脚本统一绘制全部按钮标签——本帧
        // "开始新游戏"应恰好 1 条；2+ 即场景层与脚本层重叠（编辑器重叠文字根因）。
        const titleNew = drawnTexts.slice(prevDrawnLen);
        const titleTexts = drawnTexts.slice();
        if (!titleTexts.some((t) => String(t).includes('开始新游戏'))) {
          failures.push('[title] 选中按钮未重画标签文字：累计 drawnTexts 无 "开始新游戏"（hover 盖住场景文字且脚本未重画）');
        }
        if (!titleTexts.some((t) => String(t).includes('继续江湖'))) {
          failures.push('[title] 按钮文字未渲染：累计 drawnTexts 无 "继续江湖"');
        }
        const startNew = titleNew.filter((t) => String(t).includes('开始新游戏'));
        if (startNew.length !== 1) {
          failures.push('[title] 按钮文字单层校验失败：本帧"开始新游戏"渲染 ' + startNew.length + ' 条（应为 1，2+ 即场景 Text 实体未隐藏 + 脚本层重叠）');
        }
      }
      prevDrawnLen = drawnTexts.length;
      // 分包挂载/进度由帧循环驱动（只对 --subpackage delay 有效）：必须在 afterFrame 之后，
      // 这样"这一帧还没挂载"是真的没挂载，`denied_before_mount` 才有意义。
      pumpSubpackage(stats.frames);
      perFrameDraws.push(stats.drawOps);
      await new Promise((resolve) => setTimeout(resolve, 0));
    }

    // drive-new-game 的键盘桥证据：此时空格确认已完成、已进入玩法地图（再按方向键
    // 只是玩家移动输入，不干扰标题焦点环）。按下+立即释放，避免 keys['up'] 残留。
    if (driveNewGame && inputHandlers.onKeyDown) {
      inputHandlers.onKeyDown({ key: 'ArrowUp', code: 'ArrowUp' });
      if (inputHandlers.onKeyUp) inputHandlers.onKeyUp({ key: 'ArrowUp', code: 'ArrowUp' });
    }

    const bootState = adapter.getAttribute('data-rustlua-boot');
    const bootDetail = adapter.getAttribute('data-rustlua-boot-detail') || '';
    const drawn = Number(adapter.getAttribute('data-rustlua-drawn') || 0);
    const uiElements = adapter.getAttribute('data-rustlua-ui-elements');
    const fontFamily = adapter.fontFamily();

    // --- B8：离线假宿主**按设计不给 GL** ⇒ 这一档"没有帧所有者"（判据形状变了） -------------
    // 事实链（每条都能在源码里核对，不是推断）：
    //   · 旧 JS 世界（`web-runtime.js`）已随 B8 删除 ⇒ 唯一还会出帧/写 `data-rustlua-boot`、
    //     `data-rustlua-drawn`、`data-rustlua-world`、`data-rustlua-timing` 的是**引擎宿主**；
    //   · 引擎宿主在 begin 里就要建 wgpu surface（`host_runtime.rs` 没有"只跑模拟不建表面"的档），
    //     而本 harness 的假宿主只认 `getContext('2d')`（见上面 canvas/offscreenCanvas 的实现：
    //     非 2d 一律返回 null），`createOffscreenCanvas` 也只在 `--gpu-probe`/`--engine-host`
    //     时提供且同样不给 GL；
    //   · 于是宿主必然落在 `engine_host=failed` + `canvas_surface … webgl2 not available`，
    //     而**这不是产物回归**：同一份 wasm 在开发者工具/真机（有 WebGL2）里
    //     `host_status=running`（任务#27 的读数），在浏览器门里也跑绿。
    // 结论（判据换形状，不是放行）：这一档里"帧数 / 绘制 / 世界 / 输入泵"这几组**没有主体**，
    // 换成具名的 `env_limited=` 证据；而"到底有没有帧所有者"仍由 boot 分支判死
    // （内核没编 GPU 宿主 = 一个绘制者都没有 ⇒ 照旧红）。要真跑这几组，必须换一个**能给 GL 的
    // 宿主**（开发者工具 / 真机 / 浏览器门），这也正是 `verify-wechat-minigame.ps1 -RequireRuntimeHost`
    // 存在的意义。
    const hostDiagForEnv = (() => {
      try { return (adapter.diag ? adapter.diag() : null) || {}; } catch (error) { return {}; }
    })();
    const engineHostDiag = hostDiagForEnv.engine_host || {};
    const engineHostStatus = String(engineHostDiag.status || 'none');
    const engineHostReason = String(engineHostDiag.reason || '');
    const expectedBootFailure = noWasm || (expectPackFailure && wasmInPack);
    const engineHostNoGl = !expectedBootFailure
      && engineHostStatus === 'failed'
      && /canvas_surface|webgl2 not available|no-host-canvas/.test(engineHostReason);
    const engineHostMissingKernel = !expectedBootFailure
      && engineHostStatus === 'unavailable'
      && /kernel-without-gpu2d/.test(engineHostReason);
    const envLimitedEvidence = engineHostNoGl ? 'env_limited=no-webgl2-in-fake-host' : '';

    // 二进制读取验证：fetch(...).arrayBuffer() 必须与磁盘字节逐字节一致。
    // （只断言"图片数量 > 0"是不够的——文本近似同样能让计数通过，却会破坏真实贴图。）
    // 包内没有 PNG 时（瘦首包，或整个 pack/ 都从远端取）探针改从**资源包**里挑，
    // 比较基准也换成那一份——验证的是"下载回来的字节与 CDN 上的一致"，而不是自欺欺人地跳过。
    let binaryProbe = 'none';
    const localPng = findPackBinary();
    const probeFromPack = !localPng && remoteMode !== 'off';
    const binaryPath = probeFromPack ? findPackBinary(remoteServeRoot, remoteServeRoot) : localPng;
    const binaryDiskRoot = probeFromPack ? remoteServeRoot : root;
    if (packWasmSplit && !probeFromPack) {
      // 内核独立 pack-wasm 后，pack/ 是 boot 后后台挂载的非启动资源根；这个探针在 boot
      // 结算前执行，不能把"资源还没下载"当成"二进制读取失败"。
      binaryProbe = 'skipped(pack-lazy)';
    } else if (expectPackFailure) {
      // 分包永远挂不上：pack/ 里的二进制在这条用例里按设计就取不到（这正是被测的行为本身）。
      // 这里显式标注而不是静默跳过——否则输出行里 binary=none 会被读成"漏验了"。
      var binaryFailure = null;
      binaryProbe = 'skipped(pack-unreachable)';
    } else if (noWasm) {
      // 第 49 轮：`--no-wasm` 这条用例的**契约**是"宿主没有解释器 ⇒ 响亮失败且可归因"，
      // 游戏按设计根本不会启动（实测该用例 `boot=failed`、`frames=0`）。此时"包内/资源包里有没有
      // PNG"与被测契约无关；而瘦首包的 `pack/` 本来就只有骨架，于是它会退化成
      // `发布包 pack/ 里没有 PNG，无法验证二进制读取` 这条**假失败**把整个用例判死
      // （实测：驱动 `verify-wechat-minigame.ps1` 因此报 `wasm 缺失时未按契约响亮失败`，
      // 而同一个用例只要补上 `--remote thin --remote-root <资源包>` 就 exit 0 且 ok 行带
      // `wasm=no-webassembly`）。显式标注，而不是静默跳过。
      var binaryFailure = null;
      binaryProbe = 'skipped(no-wasm)';
    } else if (!binaryPath) {
      var binaryFailure = probeFromPack
        ? '资源包里没有 PNG，无法验证二进制读取'
        : '发布包 pack/ 里没有 PNG，无法验证二进制读取';
    } else {
      try {
        const response = await globalThis.fetch(binaryPath);
        if (!response || !response.ok) {
          var binaryFailure = `二进制资源 fetch 失败: ${binaryPath}`;
        } else {
          const got = Buffer.from(await response.arrayBuffer());
          const onDisk = fs.readFileSync(path.join(binaryDiskRoot, binaryPath));
          if (!got.equals(onDisk)) {
            var binaryFailure = `二进制读取与基准不一致: ${binaryPath}（${got.length} vs ${onDisk.length} 字节）`;
          } else if (probeFromPack && fs.existsSync(path.join(root, binaryPath))) {
            var binaryFailure = `包内不该有 ${binaryPath}（否则这个用例没验证远端路径）`;
          } else {
            binaryProbe = `${binaryPath}(${onDisk.length}B${probeFromPack ? ',remote' : ''})`;
          }
        }
      } catch (error) {
        var binaryFailure = `二进制读取抛错: ${binaryPath} — ${String((error && error.message) || error)}`;
      }
    }

    const remoteStats = adapter.remoteStats ? adapter.remoteStats() : null;
    const elapsedMs = Date.now() - remoteStartedAt;

    // --- 远端回落的**反向**用例：期望失败，且必须失败得"快而响"。
    // （--expect-image-band 交给下面的"警示条"用例：那里关心的是"屏幕有没有自证"。）
    if ((remoteMode === 'corrupt' || remoteMode === 'down') && !expectImageBand) {
      const negativeFailures = [];
      // 第 49 轮：`corrupt` 与 `down` 的"响亮失败"不是同一句话，不能共用一条断言。
      //   · `down`（远端不可达）：连 wasm 内核都取不到 ⇒ 适配层必须**中止启动**并上报失败。
      //     实测 `negative_ok case=remote-unreachable boot=failed download_attempts=2
      //     remote_failed=2 elapsed_ms=58`。
      //   · `corrupt`（字节被翻转、长度不变）：被测契约是"**校验和**必须把它拦下"。
      //     实测（同一产物、同一条用例）会出现两种结果：驱动那一跑 `boot=running`（脏字节被
      //     用上了），单跑那一跑 `boot=failed` 但 `checksumMismatch=0`——**两种都不是"拦下"**。
      //     所以这里只对 `down` 断言"必须启动失败"；`corrupt` 断言"必须被校验和拦下"，
      //     并且这个断言现在会如实变红（见下面 checksumMismatch 那条），而不是被
      //     "boot 必须失败"这条与之无关的断言掩盖过去。
      const caughtByChecksum = !!(remoteStats && Number(remoteStats.checksumMismatch) >= 1);
      if (remoteMode === 'down') {
        if (!bootOutcome.error && (bootState === 'running' || bootState === 'ok')) {
          negativeFailures.push(`期望启动失败，但 boot=${bootState}（启动 Promise 也未 reject）`);
        }
        if (!bootOutcome.error) negativeFailures.push('启动 Promise 没有 reject，无法确认失败被上报');
      } else if (!caughtByChecksum) {
        // 到了这里说明脏字节**没被**校验和拦下：要么被当成好文件用了（boot 继续跑），
        // 要么是因为别的原因失败（那是巧合，不是校验和生效）。两种情况都必须报出来。
        negativeFailures.push(`期望校验和不符被拦下（boot=${bootState}、启动是否 reject=${!!bootOutcome.error}），` +
          `实际 checksumMismatch=${remoteStats ? remoteStats.checksumMismatch : 'n/a'}`);
      } else {
        // **第 51 轮**：光有 `checksumMismatch>=1` 还不够——那只是适配层**内部**的计数。适配层用
        // `console.warn` 报"已丢弃这个文件"，而 harness 把 warn 收进 `consoleWarns` 数组后**只在几处
        // 定向断言里读**（不打印）⇒ 若没人断言这条告警，"拦下了"这件事在门里就没有第二份证据，
        // 告警哪天丢了也不会红。这里把它钉住：拦下必须伴随一条指名该文件的丢弃告警。
        const discardWarn = consoleWarns.find((line) => /远端文件未通过清单校验，已丢弃/.test(String(line)));
        if (!discardWarn) {
          negativeFailures.push('校验和计到了不符，但适配层没有报出"已丢弃该文件"的告警' +
            `（consoleWarns 里找不到；共收 ${consoleWarns.length} 条 warn）`);
        }
      }
      if (!remoteStats) {
        negativeFailures.push('适配层没有暴露远端统计');
      } else if (remoteMode === 'corrupt') {
        // 服务端只翻转 1 个字节且长度不变：能被拦下才说明校验和真的生效（而不是靠大小检查）。
        if (remoteStats.checksumMismatch < 1) {
          // 这里不再重复报"期望被拦下"（上面已经报过），只补上"未校验"的计数证据。
          // **第 50 轮**：`checksumUnverified` 与 `unverifiedSamples` 是关键——第 49 轮实测
          // 180 次下载里 4 次走的是"压根没请求校验"这条路（含被篡改的 `pack/project.toml`），
          // 当时这个区别在读数上不可见（`checksumMismatch` 只记"校验了但内容不符"）。
          // 现在把"次数 + 被点名的路径"一起打进消息，否则只会看到一句"没拦下"而不知道是谁。
          const unverified = Number(remoteStats.checksumUnverified || 0);
          const samples = Array.isArray(remoteStats.unverifiedSamples) && remoteStats.unverifiedSamples.length
            ? ` 未校验样本=${remoteStats.unverifiedSamples.join(',')}`
            : '';
          negativeFailures.push(`checksumMismatch=${remoteStats.checksumMismatch}（未拦下）；` +
            `remote_downloads=${remoteStats.remote} verified=${remoteStats.verified} ` +
            `checksumUnverified=${unverified}${samples}`);
        }
        // 关键：被拒绝的文件**不能留在缓存里**。早期实现让宿主直接下到缓存路径，
        // 结果"已丢弃"只是口头上的，后续读取照样命中脏文件。
        // 第 49 轮修：原检查只看 `userRoot/pack/project.toml`，而适配层的缓存实际落在
        // `userRoot/v-<发布标识>/pack/…`（实测日志里的 `…/v-f86ccb36fb1fa765/pack/…`）——
        // 也就是说这条断言在旧布局之后**永远不会命中**，是个空转的门。现在按
        // "缓存里的字节 vs 资源包里的真字节"逐字节判，两种布局都覆盖得到。
        const trueProjectToml = path.join(remoteServeRoot, 'pack', 'project.toml');
        const poisonedCandidates = [path.join(userRoot, 'pack', 'project.toml')];
        try {
          for (const name of fs.readdirSync(userRoot)) {
            if (/^v-/.test(name)) poisonedCandidates.push(path.join(userRoot, name, 'pack', 'project.toml'));
          }
        } catch (error) { /* userRoot 不可读就不加候选 */ }
        for (const candidate of poisonedCandidates) {
          if (!fs.existsSync(candidate)) continue;
          try {
            if (!fs.readFileSync(candidate).equals(fs.readFileSync(trueProjectToml))) {
              negativeFailures.push(`被篡改的文件仍留在缓存里: ${candidate}`);
            }
          } catch (error) { /* 任一侧读不到就不判 */ }
        }
      } else if (remoteStats.remoteFailed < 1) {
        negativeFailures.push(`期望远端下载失败被记录，实际 remoteFailed=${remoteStats.remoteFailed}`);
      }
      if (stats.remoteAttempts < 1) negativeFailures.push('远端模式下没有发起任何下载请求');
      if (elapsedMs > 20000) negativeFailures.push(`失败得太慢（${elapsedMs}ms），可能缺少超时保护`);
      console.error = originalError;
      restoreRemoteConfig();
      if (negativeFailures.length) {
        fail(`远端回落反向用例未按预期失败（--remote ${remoteMode}）:\n  - ${negativeFailures.join('\n  - ')}`);
      }
      // `discard_warns`：把"拦下必须伴随指名丢弃告警"这条断言**自证不空**——上一条断言只在
      // `checksumMismatch>=1` 时才有意义，光看它绿不能排除"断言写错了/永远为真"。这个计数直接打出来：
      // 被拦下时它必须 >=1，一旦适配层不再报这条告警，读数与断言会同时变红。
      const discardWarnCount = consoleWarns.filter((line) => /远端文件未通过清单校验，已丢弃/.test(String(line))).length;
      console.log(`wechat_minigame_harness_negative_ok case=${remoteMode === 'corrupt' ? 'checksum-corrupt' : 'remote-unreachable'} boot=${bootState} download_attempts=${stats.remoteAttempts} checksum_mismatch=${remoteStats ? remoteStats.checksumMismatch : 'n/a'} discard_warns=${discardWarnCount} remote_failed=${remoteStats ? remoteStats.remoteFailed : 'n/a'} elapsed_ms=${elapsedMs}`);
      if (remote.server) await remote.server.close();
      return 0;
    }

    // --- 上屏画布来源：`wx.createCanvas()` 只有首次调用返回上屏画布，之后返回离屏画布
    //   （引导代码先调过一次就会这样）。适配层必须挑全局那个上屏画布，否则"流程全绿、
    //   画面全黑"——这是本次真机/开发者工具故障里最可能的一类。这里用 --host-canvas offscreen
    //   让两者**不是同一个对象**，然后断言绘制真的落在上屏画布上、离屏那张一个绘制都没有。
    if (hostCanvasMode === 'offscreen') {
      const canvasFailures = [];
      const info = adapter.canvasInfo ? adapter.canvasInfo() : null;
      if (!info) canvasFailures.push('适配层没有暴露 canvasInfo()');
      else {
        if (info.source !== 'platform-global') canvasFailures.push(`没有选择全局上屏画布（source=${info.source}）`);
        if (!info.isMain) canvasFailures.push('canvas 不是全局上屏画布（isMain=false）');
      }
      if (adapter.canvas !== canvas) canvasFailures.push('适配层的 canvas 不是宿主的上屏画布');
      // 画布尺寸 = 窗口**物理**尺寸（windowWidth×windowHeight×dpr；本用例 mock 375×667@1）。
      // 设计画布 1280×720 由 web-runtime 等比 contain 适配（画布不再要求恰等于设计分辨率，
      // 否则微信按窗口比例 fill 会把画面非等比拉伸、文字发糊——开发者工具 1380×652 的实证）。
      if (canvas.width !== 375 || canvas.height !== 667) canvasFailures.push(`上屏画布尺寸未跟随窗口（${canvas.width}x${canvas.height}，期望 375x667 = windowWidth×windowHeight×dpr）`);
      const mainOps = canvas.__ctx ? canvas.__ctx.__ops : 0;
      const offscreenOps = offscreenCanvas.__ctx ? offscreenCanvas.__ctx.__ops : 0;
      if (mainOps <= 0) canvasFailures.push('上屏画布上没有任何绘制调用（画到看不见的地方去了）');
      if (offscreenOps > 0) canvasFailures.push(`离屏画布上有 ${offscreenOps} 次绘制（不该画在离屏画布上）`);
      if (stats.frames !== frames) canvasFailures.push(`只执行了 ${stats.frames}/${frames} 帧`);
      restoreRemoteConfig();
      if (canvasFailures.length) {
        fail(`上屏画布选择用例未按预期表现（--host-canvas offscreen）:\n  - ${canvasFailures.join('\n  - ')}`);
      }
      console.log(`wechat_minigame_harness_canvas_ok case=offscreen source=${info ? info.source : 'n/a'} main_ops=${mainOps} offscreen_ops=${offscreenOps} frames=${stats.frames} drawn=${drawn}`);
      if (remote.server) await remote.server.close();
      return 0;
    }

    // --- 屏幕自证覆盖层：小游戏宿主没有 DOM 控制台，"有没有东西真的画到屏幕上"必须能自证。
    //   `--debug-overlay` 打开覆盖层后断言三件事：像素回读命中（画上去的 #ff00ff 读回来了）、
    //   四角测试图案真的落在上屏画布的像素上、诊断快照里的字段是**实测值**而不是占位符。
    if (debugOverlay) {
      const overlayFailures = [];
      const diag = adapter.diag ? adapter.diag() : null;
      if (!diag) overlayFailures.push('适配层没有暴露 diag()');
      else {
        if (!diag.overlay) overlayFailures.push('覆盖层没有被开启（debug-overlay 开关没生效）');
        if (!/命中/.test(String(diag.pixel_probe))) overlayFailures.push(`像素回读没有命中上屏画布: ${diag.pixel_probe}`);
        if (diag.ctx !== '2d-ok' && !noFrames) overlayFailures.push(`ctx 自检异常: ${diag.ctx}`);
        if (!(Number(diag.frames) > 0) && !noFrames) overlayFailures.push(`帧计数为 ${diag.frames}`);
        if (diag.canvas_is_main) overlayFailures.push('本用例不该有全局主画布（前提不成立）');
        if (!String(diag.images).includes('ok=')) overlayFailures.push(`贴图统计缺失: ${diag.images}`);
        // 关键：自证绘制**不能依赖帧循环**。`--no-frames` 下一帧都没跑，四角图案仍须存在，
        // 否则"屏幕全黑"就永远分不清是没画还是画错了地方。
        if (noFrames && !diag.probe_at_start) overlayFailures.push('没有在帧循环之前先画一次覆盖层（无帧时屏幕上会什么都没有）');
        if (noFrames && Number(diag.frames) !== 0) overlayFailures.push(`--no-frames 下不该有帧（frames=${diag.frames}）`);
      }
      // 四角测试图案：覆盖层用的 #ff0055 必须真的留在像素上（证明"画在游戏画面之上"）。
      const corner = painted.some((rect) => rect.color[0] === 255 && rect.color[1] === 0 && rect.color[2] === 85 && rect.x === 0 && rect.y === 0);
      if (!corner) overlayFailures.push('没有在上屏画布上找到覆盖层的四角测试图案（#ff0055 @0,0）');
      const logs = consoleLogs.filter((line) => /渲染自证/.test(String(line)));
      if (!logs.length) overlayFailures.push('没有输出"渲染自证"日志（真机上无法复制现场）');
      // 现场导出通道：开发者工具控制台的"上下文"可能**看不到游戏全局**
      // （实测：`适配层已就绪` 打了、`__RUSTLUA_DIAG()` 却报 is not defined），所以"挂在 wx 上"
      // 和"写进 wx 存储"这两条不依赖全局作用域的通道必须真的可用。
      if (typeof globalThis.wx.__rustluaDiag !== 'function') overlayFailures.push('wx.__rustluaDiag 不可用（控制台看不到游戏全局时的现场通道）');
      let storedDiag = null;
      try { storedDiag = globalThis.wx.getStorageSync('rustlua_diag'); } catch (e) { storedDiag = null; }
      if (!storedDiag || !/"boot"/.test(String(storedDiag))) overlayFailures.push('wx 存储里没有 rustlua_diag 快照（存储面板看不到现场）');
      restoreRemoteConfig();
      if (overlayFailures.length) {
        fail(`渲染自证覆盖层用例未按预期表现（--debug-overlay）:\n  - ${overlayFailures.join('\n  - ')}`);
      }
      console.log(`wechat_minigame_harness_overlay_ok frames=${diag.frames} probe=${diag.pixel_probe.replace(/\s+/g, ' ')} ctx=${diag.ctx} corner=yes diag_logs=${logs.length} wx_channel=ok storage=ok images=${String(diag.images).replace(/\s+/g, '_')} boot=${diag.boot}`);
      if (remote.server) await remote.server.close();
      return 0;
    }

    // --- 远端不可达时"不许静默黑屏"：包内骨架读得到、重资源拿不到 → 贴图必然失败。
    //   屏幕必须出现红色警示条，而不是"少了一半素材却没有任何提示"（那就等于黑屏且无解释）。
    if (expectImageBand) {
      const bandFailures = [];
      const diag = adapter.diag ? adapter.diag() : null;
      if (remoteMode !== 'png-fail') bandFailures.push('--expect-image-band 需要配合 --remote png-fail');
      if (diag) {
        const missingMatch = /未供应=(\d+)/.exec(String(diag.images));
        const failMatch = /fail=(\d+)/.exec(String(diag.images));
        const missing = missingMatch ? Number(missingMatch[1]) : 0;
        const failed = failMatch ? Number(failMatch[1]) : 0;
        if (missing + failed < 1) bandFailures.push(`贴图没有被记为失败/未供应: ${diag.images}`);
      } else {
        bandFailures.push('适配层没有暴露 diag()');
      }
      const band = painted.find((rect) => rect.color[0] === 160 && rect.color[1] === 0 && rect.color[2] === 0 && rect.x === 0 && rect.y === 0);
      if (!band) bandFailures.push('屏幕上没有出现红色警示条（贴图静默丢失 = 黑屏且无解释）');
      // 启动失败时不会有游戏帧，警示条由启动失败画面负责画；启动成功则必须跑满帧。
      if (!bootOutcome.error && stats.frames !== frames) bandFailures.push(`只执行了 ${stats.frames}/${frames} 帧`);
      if (elapsedMs > 20000) bandFailures.push(`太慢（${elapsedMs}ms），缺少超时保护`);
      restoreRemoteConfig();
      if (bandFailures.length) {
        fail(`贴图失败警示条用例未按预期表现（--remote png-fail --expect-image-band）:\n  - ${bandFailures.join('\n  - ')}`);
      }
      const samples = (diag.image_samples && diag.image_samples.length)
        ? ' sample=' + String(diag.image_samples[0]).replace(/\s+/g, '_')
        : '';
      console.log(`wechat_minigame_harness_negative_ok case=image-failure-band band=yes boot=${bootState} images=${String(diag.images).replace(/\s+/g, '_')}${samples} frames=${stats.frames} elapsed_ms=${elapsedMs}`);
      if (remote.server) await remote.server.close();
      return 0;
    }

    // --- 宿主连 Image.src 都不让改写（旧基础库/某些真机）：
    //   远端模式必须**响亮失败**（贴图会静默丢失，绝不能当作成功）；
    //   包内完整时（未启用远端）不依赖改写，必须照常启动。
    if (frozenImageSrc) {
      const frozenFailures = [];
      // 需要改写 src 的形态都必须响亮失败：远端回落（重资源不在包内）与**分包形态**
      // （首屏贴图被切到 mainpack/，运行时要的是 pack/ 前缀）——不改写就是整批丢图。
      const expectFailure = remoteMode !== 'off' || (declaredPackSubpackage && fs.existsSync(path.join(root, 'pack.json')));
      const patchLog = consoleErrors.find((line) => /不允许改写 Image.src/.test(String(line)));
      // 自证读数（无论断言与否都打出来）：这条用例连续两轮"说不清到底发生了什么"，
      // 所以把"我们那份 setter 被调了几次 / own 描述符还在不在 / configurable 是多少"直接落成读数。
      if (frozenSrcProbe) {
        let probeDesc = null;
        try { probeDesc = Object.getOwnPropertyDescriptor(frozenSrcProbe.image, 'src'); } catch (error) { probeDesc = null; }
        const setterStillHarness = !!(probeDesc && probeDesc.set === frozenSrcProbe.originalSet);
        console.log('[harness] frozen-src 探针: sets=' + frozenSrcSets +
          ' own_descriptor=' + (probeDesc ? 'yes' : 'no') +
          ' setter_still_harness=' + (setterStillHarness ? 'yes' : 'no') +
          ' configurable=' + (probeDesc ? String(probeDesc.configurable) : 'n/a') +
          ' src_now=' + JSON.stringify(String(frozenSrcProbe.image.src || '')) +
          ' images_loaded=' + stats.imagesLoaded + ' image_failures=' + stats.imageFailures +
          ' boot=' + bootState +
          // 快照（上面那个 boot=）是启动结算那一刻读的；这里再读一次**实时**属性，
          // 否则"适配层后来把 boot 判失败了"与"根本没判"在读数上长得一样（第 54 轮的教训）。
          ' boot_live=' + String(adapter.getAttribute('data-rustlua-boot')) +
          ' detail_live=' + JSON.stringify(String(adapter.getAttribute('data-rustlua-boot-detail') || '').slice(0, 60)));
      } else {
        console.log('[harness] frozen-src 探针: 宿主没有走 wx.createImage（探针未挂上）');
      }
      if (expectFailure) {
        // B8：这一档"必须改写 src"的来源是**游戏贴图**（`pack/…` → `mainpack/…`）。B8 之后贴图由
        // 引擎宿主直接按字节上传（不走 `Image.src`），离线这一档更没有帧所有者 ⇒ 可能需要改写的
        // 加载一次都不会发生（实测 `frozen-src 探针: sets=0`，唯一加载的是开屏品牌图，它在主包根上、
        // 不需要改写）。这时把三条断言换成具名的环境限制，而不是把"触发条件不存在"报成红。
        // 判据要窄：必须**一次都没报过**那种响亮失败、且**没有任何贴图失败**——那时"需要改写的加载
        // 一次都没发生"才是真的（实测本档只加载了开屏品牌图，而它走的是适配层直接给的
        // `wx.createImage()`，根本不经过 `patchImageSrc`）。有任何贴图失败照旧走下面的真断言。
        const envLimitedFrozen = engineHostNoGl && !patchLog && stats.imageFailures === 0;
        if (envLimitedFrozen) {
          console.log('[harness] env-limited:no-webgl2-in-fake-host —— 本档没有"需要改写 Image.src"的加载'
            + '（游戏贴图不走 Image.src、离线无帧所有者）⇒ 冻结 src 的响亮失败契约本次未触发，记为环境限制');
        } else {
          if (!patchLog) frozenFailures.push('适配层没有报告"不允许改写 Image.src"，问题是静默的');
          if (!bootOutcome.error && (bootState === 'running' || bootState === 'ok')) {
            frozenFailures.push(`期望启动失败，但 boot=${bootState}（远端模式下贴图会静默丢失）`);
          }
          // 响亮失败必须发生在**丢图之前**：如果已经有贴图静默 onerror，说明失败太晚，
          // 画面已经少东西了（这正是"静默降级"最坏的样子）。
          if (stats.imageFailures > 0) frozenFailures.push(`失败得太晚：已有 ${stats.imageFailures} 张贴图静默失败`);
        }
      } else if (engineHostNoGl) {
        // 包内完整这一档本来只要求"照常启动 + 零贴图失败"。离线没有帧所有者 ⇒ `boot` 那一条没有主体；
        // **零贴图失败**这条仍然有牙齿，照旧断言（它才是这一档真正的判据）。
        console.log('[harness] env-limited:no-webgl2-in-fake-host —— 冻结 src 的"包内完整照常启动"档'
          + '本次只能验"零贴图失败"（boot 由引擎宿主写，离线无帧所有者）');
        if (stats.imageFailures > 0) frozenFailures.push(`包内完整时不该有贴图失败，实际 ${stats.imageFailures} 张`);
      } else {
        if (bootState !== 'running' && bootState !== 'ok') frozenFailures.push(`包内完整时不该失败，实际 boot=${bootState}`);
        if (bootOutcome.error) frozenFailures.push(`包内完整时启动了却被拒绝: ${String((bootOutcome.error && bootOutcome.error.message) || bootOutcome.error)}`);
        if (stats.imageFailures > 0) frozenFailures.push(`包内完整时不该有贴图失败，实际 ${stats.imageFailures} 张`);
      }
      console.error = originalError;
      restoreRemoteConfig();
      if (frozenFailures.length) {
        fail(`Image.src 冻结用例未按预期表现（--image-src-frozen, --remote ${remoteMode}）:\n  - ${frozenFailures.join('\n  - ')}`);
      }
      console.log(`wechat_minigame_harness_negative_ok case=image-src-frozen remote=${remoteMode} boot=${bootState} loud=${patchLog ? 'yes' : 'no'} image_failures=${stats.imageFailures} elapsed_ms=${elapsedMs}`);
      if (remote.server) await remote.server.close();
      return 0;
    }

    // --- 宿主自带残缺/不可写的全局（微信开发者工具的壳实测如此）：
    //   stub    → 适配层必须**就地补齐**宿主对象并照常启动（绝不能让 document.getElementById
    //             在运行时才变成 "is not a function"）；
    //   locked  → 更狠的一档：全局不可写 + 对象**不可扩展**（只有已存在的自有属性还能重定义）。
    //             适配层绝不能在加载期抛错——那会让 game.js 整体中止、连 __RustLuaWechat 都
    //             不存在，屏幕上只剩黑屏（真机实测踩过）。它必须把能补的补上（getElementById）、
    //             把补不动的**报出来**，然后照常把游戏跑起来。
    //   frozen  → 补不齐必须**响亮**：console.error 给出明确诊断（同时禁止在加载期抛错）。
    if (hostDocument || hostWindowMode) {
      const hostFailures = [];
      // 可补齐的宿主全局现在走 info（log）而不是 warn；仍要能证明"就地补齐"发生过。
      const patchLog = consoleWarns.find((line) => /宿主已占用全局/.test(String(line)))
        || consoleLogs.find((line) => /宿主已占用全局/.test(String(line)));
      const expectLoudFailure = hostDocument === 'frozen';
      if (expectLoudFailure) {
        // 冻结的宿主对象补不齐 getElementById → 运行时的 DOM 调用必然 TypeError。
        // 期望：加载期**不抛**（否则黑屏无线索），但 console.error 明确报出"补不齐"，
        // 并且启动以失败收场（失败原因上屏），一帧都不该跑。
        const diagnosable = consoleErrors.find((line) => /被宿主占用且补不齐/.test(String(line)));
        if (!diagnosable) hostFailures.push('适配层没有为"补不齐"给出明确诊断（console.error 里找不到）');
        if (engineHostNoGl) {
          // B8：原判据是"补不齐 getElementById ⇒ **启动必须失败**"。那个依赖属于已删除的旧 JS 世界
          // （它靠 `document.getElementById('rustlua-canvas')` 取画布）；引擎宿主直接用适配层挑好的
          // `canvas` 对象，所以冻结 document 今天不再必然致命。这一档剩下的义务是两条：**响亮报出
          // 补不齐**（上面那条）与**不继续跑帧**（下面那条）。启动是否失败不再是判据 —— 如实记环境限制，
          // 既不判红，也不假装它通过（真机/GL 宿主上这条断言照旧有牙齿：`engineHostNoGl` 为假）。
          console.log('[harness] env-limited:no-webgl2-in-fake-host —— 冻结宿主档只验"响亮报出补不齐 + 不跑帧"；'
            + '"启动必须失败"的前提（旧 JS 世界的 getElementById 依赖）已随 B8 删除，实际 boot=' + String(bootState));
        } else if (!bootOutcome.error && bootState !== 'failed') {
          hostFailures.push(`期望启动失败（getElementById 补不上），实际 boot=${bootState} 且启动未 reject`);
        }
        if (stats.frames > 0) hostFailures.push(`补不齐时不该继续跑帧（frames=${stats.frames}）`);
      } else {
        if (bootOutcome.error) hostFailures.push(`宿主提供可补齐的全局时不该失败: ${String((bootOutcome.error && bootOutcome.error.message) || bootOutcome.error).slice(0, 200)}`);
        // B8：`boot=running` / `drawn>0` 今天由**引擎宿主**写，而离线假宿主不给 GL ⇒ 这两个读数
        // 在没有帧所有者的档里必然缺席（见 `engineHostNoGl`）。这两条断言的本体是"宿主全局被就地
        // 补齐后游戏照常启动"，启动链本身由下面的 shim/字体/事件断言与 L3 契约守；画面那条在
        // 这一档换成环境限制的记录，不在这里判红。
        if (!engineHostNoGl && bootState !== 'running' && bootState !== 'ok') hostFailures.push(`data-rustlua-boot=${bootState}（期望 running/ok）`);
        if (!patchLog) hostFailures.push('适配层没有报告"就地补齐"（无法确认走的是补齐而不是替换/丢弃）');
        // 模块必须**加载完整**：开发者工具里 __RustLuaWechat is not defined 就是加载期中止的信号。
        if (!globalThis.__RustLuaWechat || typeof globalThis.__RustLuaWechat !== 'object') {
          hostFailures.push('适配层模块没有加载完（__RustLuaWechat 不存在/不是对象）');
        }
        // 必须是"就地补齐"：宿主对象本身要留在全局上，否则宿主自己的代码会拿到另一个对象。
        if (hostDocument && globalThis.document !== hostStubs.document) {
          hostFailures.push('适配层替换了宿主的 document（期望就地补齐同一个对象）');
        }
        if (typeof globalThis.document.getElementById !== 'function') {
          hostFailures.push('document.getElementById 仍不是函数（这正是开发者工具里报的 TypeError）');
        }
        const canvasFromDocument = globalThis.document.getElementById('rustlua-canvas');
        if (!canvasFromDocument || typeof canvasFromDocument.getContext !== 'function') {
          hostFailures.push('document.getElementById("rustlua-canvas") 没有返回可用的 canvas');
        }
        // 运行时的标记落在 `document.body || document.documentElement`：两者**至少一个**能写。
        const markHost = [globalThis.document.body, globalThis.document.documentElement]
          .filter((node) => node && typeof node.setAttribute === 'function');
        if (!markHost.length) {
          hostFailures.push('document.body 与 documentElement 都不能 setAttribute（运行时写启动标记会抛 TypeError）');
        }
        // 诊断不能撒谎：补齐后的标记宿主必须真的接住了运行时的标记（boot/drawn 是画面自证的依据）。
        const hostDiag = adapter.diag ? adapter.diag() : null;
        if (!hostDiag) hostFailures.push('适配层没有暴露 diag()');
        else {
          if (!engineHostNoGl && hostDiag.boot !== 'running' && hostDiag.boot !== 'ok') hostFailures.push(`补齐后 data-rustlua-boot=${hostDiag.boot}（标记没写进 body/documentElement）`);
          if (!engineHostNoGl && !(Number(hostDiag.drawn) > 0)) hostFailures.push(`补齐后 data-rustlua-drawn=${hostDiag.drawn}（画面自证读不到像素数）`);
          if (hostDiag.boot_marks === 'none') hostFailures.push('诊断报告"标记写于 none"（读不到运行时的标记）');
          if (hostDocument === 'locked') {
            // 不可扩展的宿主对象：补不动的成员必须被明确报出来，而不是假装补齐了。
            const blocked = (hostDiag.document_shim && hostDiag.document_shim.blocked) || [];
            if (!blocked.length) hostFailures.push('不可扩展的宿主 document 上没有任何"补不动"的记录（期望有）');
            if (!((hostDiag.document_shim && hostDiag.document_shim.patched) || []).includes('getElementById')) {
              hostFailures.push('getElementById 没有被记入"已就地补齐"');
            }
          }
        }
        if (hostWindowMode === 'separate') {
          if (globalThis.window !== hostStubs.window) hostFailures.push('适配层替换了宿主的 window（期望就地补齐）');
          if (typeof globalThis.window.addEventListener !== 'function') hostFailures.push('宿主 window 上没有事件通道（运行时注册监听会抛错）');
        }
        // 事件必须真的到达运行时：走的是上面已经跑过的触摸/键盘桥接证据。
        if (!drawnEvents.includes('ArrowUp')) hostFailures.push(`宿主全局下的键盘事件未桥接（实际: ${JSON.stringify(drawnEvents)}）`);
        if (!mouseBridge.some((entry) => entry.startsWith('down:'))) hostFailures.push(`宿主全局下的触摸未派发 canvas mousedown（实际: ${JSON.stringify(mouseBridge)}）`);
        if (!mouseBridge.some((entry) => entry.startsWith('move:'))) hostFailures.push(`宿主全局下的触摸未派发 canvas mousemove（实际: ${JSON.stringify(mouseBridge)}）`);
        if (!mouseBridge.includes('up')) hostFailures.push(`宿主全局下的触摸未把 mouseup 派发到 window（实际: ${JSON.stringify(mouseBridge)}）`);
        // 字体：宿主那个原生 document.fonts 会拒绝适配层的 FontFace（见上面 hostStubs 处的说明）。
        // 运行时必须认适配层的字体所有权标记、根本不注册；这条一红就是开发者工具里那行 TypeError。
        const fontWarning = consoleWarns.find((line) => /game font could not be loaded/.test(String(line)));
        if (fontWarning) hostFailures.push(`运行时仍去注册 FontFace，被宿主 FontFaceSet 拒绝: ${String(fontWarning).slice(0, 160)}`);
        if (stats.fontLoaded === 0) hostFailures.push('wx.loadFont 没有被调用（小游戏里字体只能由它注册）');
        // 像素回读：适配层接管 getContext 时不能把 `{ willReadFrequently: true }` 丢掉。
        // **B8 改判**：那个属性来自**旧 JS 世界的像素采样**（`sampleDrawnPixels` 的 getImageData）。
        // 它删除之后，离线这一档没有任何人以该属性请求 2d（读数是 `null`）——这不是"参数被吞了"，
        // 而是**没有请求方**。判据换成"要么有人带属性请求过、要么确实没有请求方"：
        const ctxAttrs = canvas.__ctx && canvas.__ctx.__getContextAttrs;
        if (!ctxAttrs && engineHostNoGl) {
          console.log('[harness] env-limited:no-webgl2-in-fake-host —— 没有带 '
            + '{willReadFrequently:true} 的 2d 请求（旧 JS 世界的像素采样已随 B8 删除）');
        } else if (!ctxAttrs || ctxAttrs.willReadFrequently !== true) {
          hostFailures.push(`canvas.getContext 的属性参数没有转发（实际: ${JSON.stringify(ctxAttrs)}）→ 真机每次回读像素都刷 Canvas2D 性能警告`);
        }
      }
      restoreRemoteConfig();
      if (hostFailures.length) {
        fail(`宿主全局用例未按预期表现（--host-document ${hostDocument || '-'}, --host-window ${hostWindowMode || '-'}）:\n  - ${hostFailures.join('\n  - ')}`);
      }
      if (expectLoudFailure) {
        const loud = consoleErrors.find((line) => /被宿主占用且补不齐/.test(String(line)));
        console.log(`wechat_minigame_harness_negative_ok case=host-document-frozen boot=${bootState} loud=${loud ? 'yes' : 'no'} frames=${stats.frames} elapsed_ms=${elapsedMs}`);
      } else {
        const hostDiagOk = adapter.diag ? adapter.diag() : {};
        const blocked = ((hostDiagOk.document_shim && hostDiagOk.document_shim.blocked) || []).length;
        console.log(`wechat_minigame_harness_host_globals_ok document=${hostDocument || 'none'} window=${hostWindowMode || 'none'} boot=${bootState} patched=yes getElementById=ok canvas=ok marks=${hostDiagOk.boot_marks || 'n/a'} blocked=${blocked} input=ok frames=${stats.frames} drawn=${drawn}`);
      }
      if (remote.server) await remote.server.close();
      return 0;
    }

    // `--no-wasm`（WP10 之后的契约）：wasm **就是** Lua 执行层，宿主没有 WXWebAssembly 时
    // 启动必须响亮失败，而不是"照常跑出画面"。fengari 时代那条"wasm 失败不影响 Lua 启动"
    // 的降级契约已经失效——没有 wasm 就没有解释器，能跑起来才是问题。
    // 这里要求的证据：boot=failed + 启动 Promise 被拒绝 + 拒绝原因指名 wasm 桥
    //（"静默装死"和"响亮报错"对使用者的代价完全不同，见 docs/52 R9b 同一思路）。
    if (noWasm) {
      if (bootState !== 'failed') {
        failures.push(`--no-wasm 下期望 data-rustlua-boot=failed（wasm 即 Lua 执行层，缺它必须失败），实际 ${bootState}`);
      }
      if (!bootOutcome.error) {
        failures.push('--no-wasm 下启动 Promise 没有 reject：缺失 Lua 执行层被静默吞掉了');
      } else if (!/wasm lua bridge|lua_execute_main/i.test(String((bootOutcome.error && bootOutcome.error.message) || bootOutcome.error))) {
        // B8：这条匹配式原来只认旧 JS 世界的 `wasm lua bridge not loaded`。那个写者已删除，
        // 今天缺解释器时的具名错误是适配层直启那条「宿主直启缺少 lua_execute_main（Lua 执行层
        // 未就绪…）」。判据不变：**失败原因必须点名"缺的是 Lua 执行层"**，不接受含糊的"没跑起来"。
        failures.push('--no-wasm 下启动失败的原因没有点名"缺 Lua 执行层"，说明错误来源不稳定或被包装掉了：'
          + String((bootOutcome.error && bootOutcome.error.message) || bootOutcome.error).slice(0, 200));
      }
      if (!consoleErrors.some((line) => /启动失败/.test(String(line)))) {
        failures.push('--no-wasm 下控制台没有"启动失败"这一行（屏幕之外的可见通道缺失）');
      }
    } else if (expectPackFailure && wasmInPack) {
      // 内核在 pack/ 而分包永远挂不上 ⇒ 没有解释器 ⇒ 启动必须判 failed，与上面 `--no-wasm`
      // 同一族"响亮失败"契约（0 帧/0 绘制在这里是期望结果，所以那组证据断言按同样条件跳过）。
      // 这里只判状态，不判"可见"：属性 + 控制台 + 屏幕那三重证据由下面 `--expect-pack-failure`
      // 那段统一负责，两处各说一半，合起来才是完整的一条降级链。
      if (bootState !== 'failed') {
        failures.push(`--expect-pack-failure 且 wasm 内核在 pack/ 下期望 data-rustlua-boot=failed（缺解释器不能报成功），实际 ${bootState}`);
      }
    } else if (engineHostNoGl) {
      // B8：离线假宿主不给 GL ⇒ **没有帧所有者**（见上面 `engineHostNoGl` 的说明：旧 JS 世界已删、
      // 引擎宿主 begin 建 surface 必然失败）。boot 标记今天由宿主写（B5 的归属交接），所以这里
      // `boot=null` 是**环境的结果**，不是"启动失败"。真正的产物缺陷是"内核里根本没有宿主"，
      // 那一条由下面的 `engineHostMissingKernel` 分支判死。
    } else if (engineHostMissingKernel) {
      failures.push('这份产物**没有帧所有者**：旧 JS 世界已随 B8 删除，内核又没编 GPU 宿主'
        + `（engine_host=unavailable reason=${engineHostReason}）⇒ 页面不会有任何绘制。`
        + '两个 web 平台今天必须用 package.ps1 打包带 GPU 宿主的产物（default features 已含 gpu2d）。');
    } else {
      if (bootState !== 'running' && bootState !== 'ok') failures.push(`data-rustlua-boot=${bootState}（期望 running/ok）`);
    }
    // --- 「点开始新游戏」这条用户真实路径的**世界状态**断言。
    // 只断言"帧循环没停"是不够的：进了图但世界里一个实体都没有、主角没被搬到落点，
    // 这些半死状态以前照样全绿（实测就是"停在标题后又进了 manor，实体 28 个里 NPC
    // 一个都没生成"）。运行时每帧自报 data-rustlua-world，这里逐项核对。
    // 断言的措辞保持平台通用：不认工程名，只核对宿主 API 的契约。
    // --- 「按住方向键主角会走」：世界起来之后的**运动**断言。
    // 前面所有断言只看"世界存在"（地图对、实体数对、主角在落点）。一个只存在于纸面上的
    // 世界也能全绿：physics.set_position / transform.set 只写日志不落位、或者回写通道的
    // T 行不生效时，画面上的主角钉死在出生点——"能进图但不能玩"就是这种半死状态。
    let moveEvidence = 'not-driven';
    if (driveMove > 0 && engineHostNoGl) {
      // B8：这一组读的是 `data-rustlua-world`（旧 JS 世界每帧自报）。写者已删除，离线又没有帧所有者
      // ⇒ 位移断言没有主体（详见 `engineHostNoGl` 处的说明）。具名标记，不静默通过。
      moveEvidence = 'env-limited:no-webgl2';
    } else if (driveMove > 0) {
      const readWorld = () => String(adapter.getAttribute('data-rustlua-world') || '');
      const readPlayer = (text) => {
        const match = text.match(/player=\S+?@(-?\d+),(-?\d+)/);
        return match ? { x: Number(match[1]), y: Number(match[2]) } : null;
      };
      const pump = async () => {
        const callback = rafQueue.shift();
        if (!callback) return false;
        callback(nextFrameClockMs());
        stats.frames++;
        perFrameDraws.push(stats.drawOps);
        await new Promise((resolve) => setTimeout(resolve, 0));
        return true;
      };
      const before = readPlayer(readWorld());
      // 按哪个键由**运行时自己产出**。旧的"触摸摇杆派发键盘键"已移除（可见虚拟控件走
      // 鼠标事件 + Lua 侧注入），这里回落到键盘桥接注入 'w' 作为运动驱动。
      const keys = stickKeys.length ? stickKeys : ['w'];
      if (!before) {
        failures.push(`--drive-move 前拿不到主角坐标（data-rustlua-world=${readWorld()}）`);
        moveEvidence = 'no-player';
      } else {
        for (const key of keys) if (inputHandlers.onKeyDown) inputHandlers.onKeyDown({ key, code: key });
        for (let i = 0; i < driveMove; i++) { if (!(await pump())) break; }
        for (const key of keys) if (inputHandlers.onKeyUp) inputHandlers.onKeyUp({ key, code: key });
        // 松键后再泵一帧：自报属性是每帧刷新的，最后一帧的位移要等这一帧才看得见。
        await pump();
        const after = readPlayer(readWorld());
        if (!after) {
          failures.push(`--drive-move 后拿不到主角坐标（data-rustlua-world=${readWorld()}）`);
          moveEvidence = 'no-player-after';
        } else {
          const dx = after.x - before.x;
          const dy = after.y - before.y;
          moveEvidence = `keys=${keys.join('+')} before=${before.x},${before.y} after=${after.x},${after.y} d=${dx},${dy}`;
          if (dx === 0 && dy === 0) {
            failures.push(`按住 ${keys.join('+')} 共 ${driveMove} 帧后主角一动没动（仍在 ${before.x},${before.y}）` +
              '（输入桥接 → physics.set_position/transform.set → 回写通道 这条链路没生效）');
          }
        }
      }
    }
    // --- 按住**可见虚拟摇杆**主角会走：端到端触摸链路断言。
    // drive-move 走的是键盘桥接；这条走完整触摸链路：触摸 → 适配层指针事件
    // （mousemove+mousedown）→ 运行时按下边沿/按下位置（press_cursor）→
    // ui/virtual_pad.lua 命中测试（按 press_position）→ 注入虚拟键（引擎键名
    // keyw，运行时翻译成动作键 'w'）→ 动作层 → 世界移动。它就是本次"微信端
    // 可见摇杆/按钮不生效"修复的端到端回归：摇杆链路断了这条必红。
    let touchStickEvidence = 'not-driven';
    if (touchStickMove > 0 && engineHostNoGl) {
      // 同 `--drive-move`：位移读数的写者（旧 JS 世界）已删除，离线没有帧所有者。
      touchStickEvidence = 'env-limited:no-webgl2';
    } else if (touchStickMove > 0) {
      const readWorld = () => String(adapter.getAttribute('data-rustlua-world') || '');
      const readPlayer = (text) => {
        const match = text.match(/player=\S+?@(-?\d+),(-?\d+)/);
        return match ? { x: Number(match[1]), y: Number(match[2]) } : null;
      };
      const pump = async () => {
        const callback = rafQueue.shift();
        if (!callback) return false;
        callback(nextFrameClockMs());
        stats.frames++;
        perFrameDraws.push(stats.drawOps);
        await new Promise((resolve) => setTimeout(resolve, 0));
        return true;
      };
      const before = readPlayer(readWorld());
      if (!before) {
        failures.push('--touch-stick-move 前拿不到主角坐标（data-rustlua-world=' + readWorld() + '）');
        touchStickEvidence = 'no-player';
      } else {
        // 可见摇杆底圆中心在画布 (150,585)（375×667 屏等比 contain 后 ≈ (44,399)），
        // 向上推到设计 (150,492) ≈ 屏 (44,372)，越过 base 半径后轴饱和（与旧 50 CSS px 一致）。
        const stickDown = { touches: [{ identifier: 9, clientX: 44, clientY: 399 }], changedTouches: [{ identifier: 9, clientX: 44, clientY: 399 }] };
        const stickUp = { touches: [{ identifier: 9, clientX: 44, clientY: 372 }], changedTouches: [{ identifier: 9, clientX: 44, clientY: 372 }] };
        if (inputHandlers.onTouchStart) inputHandlers.onTouchStart(stickDown);
        if (inputHandlers.onTouchMove) inputHandlers.onTouchMove(stickUp);
        for (let i = 0; i < touchStickMove; i++) { if (!(await pump())) break; }
        if (inputHandlers.onTouchEnd) inputHandlers.onTouchEnd({ touches: [], changedTouches: [{ identifier: 9, clientX: 44, clientY: 372 }] });
        await pump();
        const after = readPlayer(readWorld());
        if (!after) {
          failures.push('--touch-stick-move 后拿不到主角坐标');
          touchStickEvidence = 'no-player-after';
        } else {
          const dx = after.x - before.x;
          const dy = after.y - before.y;
          touchStickEvidence = 'stick before=' + before.x + ',' + before.y + ' after=' + after.x + ',' + after.y + ' d=' + dx + ',' + dy;
          if (dx === 0 && dy === 0) {
            failures.push('按住可见摇杆 ' + touchStickMove + ' 帧后主角一动没动（仍在 ' + before.x + ',' + before.y + '）' +
              '（触摸 → 指针事件 → virtual_pad 注入 → 动作层 这条链路没生效）');
          }
        }
      }
    }
    // 攻击按钮端到端：触摸攻击按钮（画布 (1165,480) ≈ 375×667 屏等比 contain 后 (341,369)）→ 适配层
    // 指针事件 → virtual_pad 命中测试（press_position）→ 注入 keyj → 运行时翻译成动作键
    // 'j' → 动作层 attack → combat.player_attack("strike")。此前 web 运行时没实现
    // physics.positions_in_radius：攻击判定窗内每帧调用它，每帧打一条 [lua missing-host-api]
    // （微信端实测点一次攻击后控制台刷屏 2.6 万条）。这条用例就是该刷屏的回归：
    // 实现被删掉时，missing-host-api 白名单断言（positions_in_radius 不在白名单）必红。
    let attackEvidence = 'not-driven';
    if (attackFrames > 0) {
      const pump = async () => {
        const callback = rafQueue.shift();
        if (!callback) return false;
        callback(nextFrameClockMs());
        stats.frames++;
        perFrameDraws.push(stats.drawOps);
        await new Promise((resolve) => setTimeout(resolve, 0));
        return true;
      };
      // 圆心 = `layout.TOUCH.buttons[2]`「攻击」(1204,445)，直径 68。
      // 这一格**必须跟着按钮簇重排走**：2026-10-05 之前写死的 (341,369) 对应设计 (1164,478)，
      // 按钮改成围绕交互键的左上弧之后那个点落到了「背包」(1134,464) 半径 34 的圈里
      // （圆心距 33.1）——用例照样绿，因为它只数"按了几次"和 missing-host-api，
      // 于是这条攻击用例实际一直在按背包。坐标换算口径见下面 --bag 那段注释。
      const attackDown = { touches: [{ identifier: 11, clientX: 353, clientY: 358 }], changedTouches: [{ identifier: 11, clientX: 353, clientY: 358 }] };
      const attackUp = { touches: [], changedTouches: [{ identifier: 11, clientX: 353, clientY: 358 }] };
      let presses = 0;
      for (let i = 0; i < attackFrames; i++) {
        if (i % 20 === 0) {
          if (inputHandlers.onTouchStart) inputHandlers.onTouchStart(attackDown);
          if (inputHandlers.onTouchEnd) inputHandlers.onTouchEnd(attackUp);
          presses++;
        }
        if (!(await pump())) break;
      }
      const missingPhysics = consoleLogs.concat(consoleWarns, consoleErrors)
        .filter((line) => /missing-host-api\] physics\.positions_in_radius/.test(String(line))).length;
      const combatHits = consoleLogs
        .filter((line) => /\[combat\] (hit|kill) /.test(String(line))).length;
      attackEvidence = 'pressed=' + presses + ' missing_physics=' + missingPhysics + ' combat_hits=' + combatHits;
      if (presses < 2) {
        failures.push('--attack 帧预算太少（' + attackFrames + '），连按不足 2 次，无法保证攻击判定窗被触发');
      }
      if (missingPhysics > 0) {
        failures.push('攻击后诊断通道出现 physics.positions_in_radius 缺失（' + missingPhysics +
          ' 条）：web 运行时必须实现它——缺失时判定窗每帧调用每帧刷屏 missing-host-api' +
          '（微信端"点击一次后疯狂打印"的根因）');
      }
    }
    // --- 背包按钮端到端 + 面板内十字键选择（用户报"点击背包按钮没有渲染背包UI"的回归）。
    // 背包按钮圆心 = `layout.TOUCH.buttons[3]`「背包」(1134,464)、直径 68；
    // 375×667 屏等比 contain 后 (332,364)（尺度 375/1280=0.29296875、x 偏移 0、
    // 上下黑边偏移 y=(667−720×尺度)/2=228.03；换算同 --attack 那段）。
    // 触摸 → 适配层指针事件 → virtual_pad
    // 命中（press_position）→ 注入 keyi → 运行时翻译动作键 'i' → 动作层 inventory →
    // inventory_ui.open() → render()（ui-summary 出现 X:bp:title = 背包面板真的渲染了）。
    // 打开后按钮簇隐藏、十字键（DPad）接管：触摸 DPad「下」（画布 (1160,675) ≈ 屏等比 contain 后 (340,426)）
    // → 注入 'down' → ui_step()/action_pressed("ui_down") → inventory_ui.move_dir("down") →
    // 高亮从第 1 行移到第 2 行（画布文本出现 "> 2."）。这条就是"微信端打开面板选不了工具"的
    // 端到端回归：背包按钮或 DPad 链路断了这条必红。
    let bagEvidence = 'not-driven';
    if (bagFrames > 0) {
      const pumpBag = async () => {
        const callback = rafQueue.shift();
        if (!callback) return false;
        callback(nextFrameClockMs());
        stats.frames++;
        perFrameDraws.push(stats.drawOps);
        await new Promise((resolve) => setTimeout(resolve, 0));
        return true;
      };
      const uiSummary = () => String(adapter.getAttribute('data-rustlua-ui-summary') || '');
      const bagDown = { touches: [{ identifier: 12, clientX: 332, clientY: 364 }], changedTouches: [{ identifier: 12, clientX: 332, clientY: 364 }] };
      const bagUp = { touches: [], changedTouches: [{ identifier: 12, clientX: 332, clientY: 364 }] };
      // ① 触摸背包按钮 → 打开背包（画布文本证据：bp:title "背包" + 行文本 "1. xxx xN [分类]"）
      const markOpen = drawnTexts.length;
      if (inputHandlers.onTouchStart) inputHandlers.onTouchStart(bagDown);
      if (inputHandlers.onTouchEnd) inputHandlers.onTouchEnd(bagUp);
      for (let i = 0; i < 35; i++) { if (!(await pumpBag())) break; }
      const openedNew = drawnTexts.slice(markOpen).some((t) => String(t).includes('背包'))
        && drawnTexts.slice(markOpen).some((t) => /^\d+\. .+ x\d+  \[/.test(String(t)));
      const opened = openedNew || uiSummary().includes('bp:title');
      if (!opened) {
        failures.push('[debug] newTexts=' + JSON.stringify(drawnTexts.slice(markOpen, markOpen + 12)) +
          ' ui-summary-tail=' + JSON.stringify(uiSummary().slice(-120)) +
          ' mouseBridge=' + JSON.stringify(mouseBridgeEvents.slice(-8)));
      }
      // ② 背包内十字键「下」→ 高亮移到第 2 行
      let dpadMoved = false;
      if (bagFrames > 0) {
        const mark = drawnTexts.length;
        const dpadDown = { touches: [{ identifier: 13, clientX: 340, clientY: 426 }], changedTouches: [{ identifier: 13, clientX: 340, clientY: 426 }] };
        const dpadUp = { touches: [], changedTouches: [{ identifier: 13, clientX: 340, clientY: 426 }] };
        if (inputHandlers.onTouchStart) inputHandlers.onTouchStart(dpadDown);
        if (inputHandlers.onTouchEnd) inputHandlers.onTouchEnd(dpadUp);
        for (let i = 0; i < bagFrames; i++) { if (!(await pumpBag())) break; }
        dpadMoved = drawnTexts.slice(mark).some((text) => /^> 2\./.test(String(text)));
      }
      // ③ 触摸关闭按钮（×，画布 (824,104) ≈ 屏等比 contain 后 (241,258)）→ 注入 cancel → 背包关闭。
      // 每个弹出面板在面板态右上角内侧显示 ×，命中走 virtual_pad 面板分支注入 cancel。
      const closeDown = { touches: [{ identifier: 14, clientX: 241, clientY: 258 }], changedTouches: [{ identifier: 14, clientX: 241, clientY: 258 }] };
      const closeUp = { touches: [], changedTouches: [{ identifier: 14, clientX: 241, clientY: 258 }] };
      if (inputHandlers.onTouchStart) inputHandlers.onTouchStart(closeDown);
      if (inputHandlers.onTouchEnd) inputHandlers.onTouchEnd(closeUp);
      for (let i = 0; i < 35; i++) { if (!(await pumpBag())) break; }
      const closed = !uiSummary().includes('bp:title');
      bagEvidence = 'pressed=2 opened=' + (opened ? 'y' : 'n') + ' dpad_moved=' + (dpadMoved ? 'y' : 'n') + ' closed=' + (closed ? 'y' : 'n');
      if (!opened) {
        failures.push('触摸背包按钮后背包面板没有渲染（ui-summary 无 bp:title）：动作层 inventory → inventory_ui.open/render 链路断了');
      }
      if (!dpadMoved) {
        failures.push('背包内触摸十字键「下」后高亮没有从第 1 行移到第 2 行（画布未出现 "> 2."）：DPad 注入 → ui_down → move_dir 链路没生效');
      }
      if (!closed) {
        failures.push('面板态触摸关闭按钮（×）后背包面板没有关闭（ui-summary 仍有 bp:title）');
      }
    }
    // --- 「更多」键 + 动作盘端到端（用户报"web/微信不能通过虚拟按钮睡觉"，2026-10-05）。
    // 「更多」键画布框 (1096,348) 边长 48 → 圆心 (1120,372) ≈ 375×667 屏等比 contain 后 (328,337)；
    // 盘第 1 格「睡觉」圆心 (782,445) ≈ (229,358)（contain 尺度 375/1280=0.29297，上下留黑边偏移 228.03）。
    // 触摸 → 适配层指针事件 → virtual_pad.handle_pointer 命中 → 读 `input.bindings('sleep')`
    // 拿到玩家当前绑的物理键（默认 keyt，**不是写死的**）→ virtual_pressed → 运行时翻译成
    // 动作 sleep → `ui/input.lua` 的玩法分支 day.sleep() → HUD 状态面板的「第N天」整点跳次日。
    // 这条是**宿主侧**证据：Rust 侧 jhyt_m19_ui 的 M34-06 只能证"Lua 里注入键能触发动作"，
    // 证不了发布包那份 JS 把触摸坐标喂给了 handle_pointer、也没把盘点成一击两吃。
    let actionDiskEvidence = 'not-driven';
    if (actionDiskFrames > 0) {
      const pumpDisk = async () => {
        const callback = rafQueue.shift();
        if (!callback) return false;
        callback(nextFrameClockMs());
        stats.frames++;
        perFrameDraws.push(stats.drawOps);
        await new Promise((resolve) => setTimeout(resolve, 0));
        return true;
      };
      // 「第N天」在**累计** drawnTexts 里从后往前找最后一处（每帧 HUD 都重画这行）。
      const dayOf = () => {
        for (let i = drawnTexts.length - 1; i >= 0; i--) {
          const match = String(drawnTexts[i]).match(/第(\d+)天/);
          if (match) return Number(match[1]);
        }
        return -1;
      };
      const dayBefore = dayOf();
      const moreDown = { touches: [{ identifier: 16, clientX: 328, clientY: 337 }], changedTouches: [{ identifier: 16, clientX: 328, clientY: 337 }] };
      const moreUp = { touches: [], changedTouches: [{ identifier: 16, clientX: 328, clientY: 337 }] };
      const sleepDown = { touches: [{ identifier: 17, clientX: 229, clientY: 358 }], changedTouches: [{ identifier: 17, clientX: 229, clientY: 358 }] };
      const sleepUp = { touches: [], changedTouches: [{ identifier: 17, clientX: 229, clientY: 358 }] };
      const markDisk = drawnTexts.length;
      if (inputHandlers.onTouchStart) inputHandlers.onTouchStart(moreDown);
      for (let i = 0; i < 3; i++) { if (!(await pumpDisk())) break; }
      if (inputHandlers.onTouchEnd) inputHandlers.onTouchEnd(moreUp);
      for (let i = 0; i < 7; i++) { if (!(await pumpDisk())) break; }
      // 盘展开的证据：九格标签**全部**出现在本窗口新增的画布文本里。
      // 为什么不是只认「睡觉」一条：`ui/hints.lua` 的帮助表里也有一行 label 就叫「睡觉」，
      // 单条精确匹配会被别处文案冒充（假绿）。九条一起要，冒充不动。
      const diskLabels = ['睡觉', '建造', '放置', '运气', '拆除', '升级', '送礼', '选种', '重开'];
      const diskWindow = () => drawnTexts.slice(markDisk);
      const diskOpen = diskLabels.every((label) => diskWindow().some((text) => String(text).trim() === label));
      if (inputHandlers.onTouchStart) inputHandlers.onTouchStart(sleepDown);
      for (let i = 0; i < 3; i++) { if (!(await pumpDisk())) break; }
      if (inputHandlers.onTouchEnd) inputHandlers.onTouchEnd(sleepUp);
      const markSleep = drawnTexts.length;
      for (let i = 0; i < actionDiskFrames; i++) { if (!(await pumpDisk())) break; }
      const dayAfter = dayOf();
      // 「睡觉」标签在**点击之后**的窗口里出现几次：一次 = 格子当场命中（盘收起、只留下
      // 收起前那一帧）；≈ 帧数 = 盘一直开着、命中测试根本没吃这一指。诊断读数，不参与断言。
      const sleepLabelAfter = drawnTexts.slice(markSleep).filter((t) => String(t).trim() === '睡觉').length;
      actionDiskEvidence = 'disk=' + (diskOpen ? 'y' : 'n') + ' day=' + dayBefore + '->' + dayAfter
        + ' sleep_lbl=' + sleepLabelAfter + '/' + (actionDiskFrames + 3);
      if (dayBefore < 0) {
        failures.push('--action-disk 前画布上没有「第N天」这行（HUD 状态面板没画？）：无法用天数当证据');
      } else if (!diskOpen) {
        failures.push('触摸「更多」键后动作盘没展开（本帧新增画布文本凑不齐九格标签）：'
          + '坐标换算或 handle_pointer 的 more 命中断了；缺的标签='
          + JSON.stringify(diskLabels.filter((label) => !diskWindow().some((text) => String(text).trim() === label)))
          + ' 新增文本=' + JSON.stringify(diskWindow().slice(-24)));
      } else if (dayAfter !== dayBefore + 1) {
        failures.push('触摸动作盘「睡觉」格后天数没有 +1（' + dayBefore + '->' + dayAfter + '）：'
          + '注入 → 动作 sleep → day.sleep 这条分发没生效（这就是用户报的"触屏睡不了觉"）'
          + '；' + actionDiskEvidence
          + ' 睡觉键窗口新增文本=' + JSON.stringify(drawnTexts.slice(markSleep).slice(-24)));
      }
    }
    const worldSummary = String(adapter.getAttribute('data-rustlua-world') || '');
    const worldField = (name) => {
      const match = worldSummary.match(new RegExp(name + '=([^\\s]*)'));
      return match ? match[1] : '';
    };
    // 瓦片层自对账：`tilemaps=画/声明` 两个读数来自两条独立代码路径（渲染循环实际遍历的层数
    // / Lua 注册表里的层数），所以它抓的是"overlay 层整层没进画面"这一类静默差异——山庄的
    // FarmGrid 种田层曾被"只取第一张 Tilemap"的老写法丢掉，PC 有、web/微信无（实机 2026-10-04）。
    // 字段缺失（产物是旧运行时或这条自报被删）同样算红，不降级成"没数据所以放行"。
    const tileLayers = worldSummary.match(/tilemaps=(\d+)\/(\d+)/);
    if (worldSummary && !tileLayers) {
      failures.push(`运行时没有自报瓦片层数（data-rustlua-world=${worldSummary}）`);
    } else if (tileLayers && Number(tileLayers[1]) !== Number(tileLayers[2])) {
      failures.push(`瓦片层只遍历了 ${tileLayers[1]} 层，Lua 侧声明 ${tileLayers[2]} 层` +
        '（有一整层 overlay 根本没进画面：种田/浇水会表现为"数据在动、画面不变"）');
    }
    // 预设文字自对账：`data-rustlua-prefab-text=画/应有` 每帧写，只数**运行期 prefab 实例**
    // 里带非空 Text 的实体。为什么微信也要盯这一条：`ui-elements`/`drawn` 都不计入屏幕 UI
    // 实体，所以"面板只剩暗底、正文整批不画"在旧读数上是静默的（webgl 侧实测 2026-10-07
    // 修复前后 drawn / ui-elements 逐位相同）。两个宿主共用同一份 web-runtime.js，
    // 换场景后 sceneTextSuppressed 误伤 prefab 实例这条对微信同样成立。
    // 字段缺失同样算红：产物是旧运行时或这条自报被删，不能降级成"没数据所以放行"。
    const prefabText = String(adapter.getAttribute('data-rustlua-prefab-text') || '').match(/^(\d+)\/(\d+)$/);
    if (worldSummary && !prefabText) {
      failures.push('运行时没有自报预设文字数（data-rustlua-prefab-text）');
    } else if (prefabText && Number(prefabText[1]) !== Number(prefabText[2])) {
      failures.push(`预设文字声明 ${prefabText[2]} 条、实际画了 ${prefabText[1]} 条` +
        '（prefab.set_text 返回 true 却上不了屏：面板只剩暗底，正文整批看不见）');
    } else if (driveNewGame && prefabText && !(Number(prefabText[2]) >= 1)) {
      failures.push('--drive-new-game 后玩法场景没有任何预设文字（prefab-text=' + prefabText[0] + '）' +
        '（HUD 预设每帧都在写 HudLine/目标/提示，应有数不可能是 0）');
    }
    // 预设九宫格自对账：`data-rustlua-prefab-slice=切片次数/该切实体数`。原生在 `mesh_ui.rs:727`
    // 起把 Image.nine_slice 拆成 3×3 格（角部固定纹理像素、边单向拉伸），web 侧此前解析完
    // （`web-runtime.js:246`）就没人读，整张拉进目标矩形：96×96 的面板块画进 720×640 时
    // 16 px 边框吹成约 120 px、128×64 的招式卡压进方卡底（实机 2026-10-07 的"面板黑底+卡黑方块"）。
    // 这条只断"切没切"，不断边距数值对不对（后者要靠 cells/entities 的倍数区间反推）。
    const prefabSlice = String(adapter.getAttribute('data-rustlua-prefab-slice') || '').match(/^(\d+)\/(\d+)$/);
    if (worldSummary && !prefabSlice) {
      failures.push('运行时没有自报预设九宫格数（data-rustlua-prefab-slice）');
    } else if (prefabSlice && Number(prefabSlice[2]) > 0 && Number(prefabSlice[1]) < Number(prefabSlice[2]) * 2) {
      failures.push(`声明 nine_slice 的预设贴图 ${prefabSlice[2]} 个只发了 ${prefabSlice[1]} 次 drawImage` +
        '（没走 3×3 切片、整张拉伸：面板边框糊成一大片、卡片被压扁，与原生不一致）');
    } else if (driveNewGame && prefabSlice && !(Number(prefabSlice[2]) >= 1)) {
      failures.push('--drive-new-game 后没有任何贴图走九宫格（prefab-slice=' + prefabSlice[0] + '）' +
        '（HUD 的 HudSkillCard1..8 声明了 nine_slice=8,8,8,8，应有数不可能是 0）');
    }
    if (driveNewGame && engineHostNoGl) {
      // B8：`--drive-new-game` 的全部断言都读旧 JS 世界写的 `data-rustlua-world`
      // （map/alive/scene/player）与 `data-rustlua-prefab-*`。写者已删、离线无帧所有者
      // ⇒ 这几条没有主体。要真跑它们必须换一个能给 GL 的宿主（开发者工具/真机/浏览器门）。
      // 这不是放行：产物到底有没有帧所有者由上面的 boot 分支判死。
    } else if (driveNewGame) {
      if (tileLayers && !(Number(tileLayers[2]) >= 1)) {
        failures.push(`玩法场景一张 Tilemap 都没有（tilemaps=${tileLayers[0]}）——地表/换图数据没进渲染侧`);
      }
      if (!worldSummary) {
        failures.push('--drive-new-game 后 data-rustlua-world 是空的（运行时没有自报世界状态）');
      } else {
        const mapName = worldField('map');
        if (!mapName || mapName === 'main') {
          failures.push(`--drive-new-game 后仍在启动场景（map=${mapName || '(空)'}）—— scene.load / map.goto 的排队切换没生效`);
        }
        const sceneCount = Number(worldField('scene') || 0);
        const aliveCount = Number(worldField('alive') || 0);
        if (!(aliveCount > 0)) {
          failures.push(`--drive-new-game 后没有任何存活实体（alive=${aliveCount}）`);
        } else if (aliveCount < sceneCount) {
          failures.push(`--drive-new-game 后存活实体 ${aliveCount} 少于场景声明的 ${sceneCount}（实体表在切换中丢了）`);
        }
        // 「运行期生成实体」这条路径（entity.spawn + sprite.set + animation.attach）：
        // 只有它能把敌人/NPC 这类不在场景里写死的角色变出来。
        if (expectRuntimeSpawns && !(aliveCount > sceneCount)) {
          failures.push(`期望运行期生成实体（alive > scene），实际 alive=${aliveCount} scene=${sceneCount}` +
            '（entity.spawn / find_id / sprite.set / animation.attach 这条链路没生效）');
        }
        // 主角必须落在**地图落点**上：physics.set_position 只打日志不搬人时，
        // 主角会留在场景声明的位置，画面看着"有个人"但玩法全错。
        const spawn = worldField('spawn');
        const player = worldSummary.match(/player=(\S+?)@(-?\d+),(-?\d+)/);
        if (!player) {
          failures.push(`--drive-new-game 后拿不到主角坐标（data-rustlua-world=${worldSummary}）`);
        } else if (spawn && spawn !== 'none') {
          const [spawnX, spawnY] = spawn.split(',').map(Number);
          if (Math.abs(Number(player[2]) - spawnX) > 2 || Math.abs(Number(player[3]) - spawnY) > 2) {
            failures.push(`主角没落在落点 (${spawnX},${spawnY})，实际 (${player[2]},${player[3]})` +
              '（physics.set_position 没有真的搬动刚体/ECS）');
          }
        }
        // 主角在**渲染器**那一侧的位置必须与 Lua 世界一致。两份数据是分开存的，靠回写
        // 通道（T 行）同步；只对 Lua 侧取样的话，"世界里在走、画面上主角不动"这类断链
        // 完全看不见（正是"能进图但玩不了"的典型症状）。
        const drawn = worldSummary.match(/drawn=(\S+?)@(-?\d+),(-?\d+)/);
        if (!drawn) {
          failures.push(`--drive-new-game 后没有渲染器侧的主角位置自报（data-rustlua-world=${worldSummary}）`);
        } else if (player && (Math.abs(Number(drawn[2]) - Number(player[2])) > 2 || Math.abs(Number(drawn[3]) - Number(player[3])) > 2)) {
          failures.push(`Lua 世界里的主角在 (${player[2]},${player[3]})，渲染器侧却在 (${drawn[2]},${drawn[3]})` +
            '（回写通道的 T 行没把位置同步给渲染器）');
        }
      }
    }
    // 缺失宿主 API 必须**只有已知可缺的那批**：新缺口一律失败。
    // 平台不实现的宿主 API（这里全是游戏用 type(x)=="function" 探测过、会静默降级的）
    // 记在白名单里；不在这张表里的缺失意味着"某条游戏行为被静默跳过了"。
    //
    // 2026-10-03 清过一轮：`ui.focus_open`/`focus_select`/`focus_index`/`focus_move`/
    // `focus_close`、`ui.scroll_close`、`input.action_repeat` 七条**早已在 web-runtime.js
    // 里实现**，却还留在表里（控制台永远抓不到它们，见下面的活体探测为什么必须存在）。
    //
    // 2026-10-04 再清一轮（第 76 轮）：`input.nav_settings` / `input.set_nav_settings` /
    // `input.last_device` 三条现在也**已经在 web-runtime.js 里实现**，是下面那段**活体探测**
    // 当场抓出来的（`stale=3`）——这正是它存在的意义：留在表里等于向读表的人宣布
    // "平台缺这些 API"，而事实不缺。注意 `input.last_device` 仍会走**降级**登记
    // （它给不出真实设备名），但"降级"（实现很弱）与"缺失"（根本没有）是两条读数，
    // 混在一张表里会让缺失清单失去意义。
    const MISSING_HOST_API_ALLOWED = new Set([
      // 注：`camera2d`（web / 微信运行时没有 2D 相机控制器）**不在**这张表里，也不需要——
      // 游戏侧 `scripts/world/camera_view.lua` 查宿主启动期算好的缺失全局清单
      // （`__rustlua_missing_globals`）判能力，命中就直接跳过整条相机逻辑，**不碰代理**，
      // 因此诊断通道里不会留下 `camera2d.*` 的缺口。这比"先调用再看报错"更强：
      // 代理是可调用/可索引的，调用永远"成功"，缺口反而会被延迟到读字段时才炸。
      // 这条断言因此同时守着"降级路径没有退化回碰代理"。
    ]);
    const collectMissingNames = () => {
      const names = new Set();
      for (const line of consoleLogs.concat(consoleWarns, consoleErrors)) {
        const match = String(line).match(/missing-host-api\] ([A-Za-z_][A-Za-z0-9_.]*)/);
        if (match) names.add(match[1]);
      }
      return names;
    };
    const reportedMissing = collectMissingNames();
    const unexpectedMissing = Array.from(reportedMissing).filter(name => !MISSING_HOST_API_ALLOWED.has(name));
    if (unexpectedMissing.length) {
      failures.push(`出现了未在白名单里的缺失宿主 API: ${unexpectedMissing.join(', ')}` +
        '（新增缺口要显式实现，或把它加进 MISSING_HOST_API_ALLOWED 并说明游戏侧如何降级）');
    }

    // 过期豁免必须红。豁免成立的条件是"**这条 API 现在依然没实现**"，而判据不能是
    // "这局有没有撞上它"——上面那七条就是这么烂在表里的：2026-10-03 实测
    // `--frames 120 --drive-new-game --expect-runtime-spawns` 一条 missing-host-api
    // 都没打，控制台证据对它们完全隐身，而 web-runtime.js 里函数早就躺着了。
    // 所以直接问活体 Lua 状态：`rawget` 逐级下钻，绕过缺失代理的 `__index`（代理表本身
    // 是空的，rawget 只会拿到 nil；真实实现才有值）。探测只在 Lua 活着时做
    // （`--no-wasm`、启动失败等形态没有 bridge，那是另外的用例契约，不构成这里的豁免证据），
    // 没做成就在结论行写 `exemption_probe=skipped:<原因>`——不放行，也不假装验过。
    const luaBridge = (typeof globalThis.window !== 'undefined' && globalThis.window)
      ? globalThis.window.__RUSTLUA_LUA_BRIDGE : null;
    let hostApiProbeError = '';
    const hostApiProbe = (paths) => {
      // Map(路径 -> 'present'|'absent')；**返回 null 表示"没有证据"**，调用方不能把 null
      // 当成"全都缺"（那等于让探测失败悄悄变成放行）。
      if (paths.length === 0) return new Map();
      if (noWasm || !luaBridge || typeof luaBridge.lua_do_string !== 'function'
        || typeof luaBridge.lua_call_global !== 'function') return null;
      const probeSource = [
        '__rustlua_harness_host_api_probe = {',
        paths.map((name) => '  "' + name + '",').join('\n'),
        '}',
        'function __rustlua_harness_host_api_check()',
        '  local rows = {}',
        '  for _, p in ipairs(__rustlua_harness_host_api_probe) do',
        '    local present = true',
        '    local node = _G',
        "    for seg in string.gmatch(p, '[^.]+') do",
        "      if type(node) ~= 'table' then present = false break end",
        '      node = rawget(node, seg)',
        '      if node == nil then present = false break end',
        '    end',
        "    rows[#rows + 1] = p .. '=' .. (present and 'present' or 'absent')",
        '  end',
        '  table.sort(rows)',
        "  return table.concat(rows, '\\n')",
        'end',
      ].join('\n');
      try {
        luaBridge.lua_do_string(probeSource, 'harness-host-api-probe.lua');
        const probeOut = luaBridge.lua_call_global('__rustlua_harness_host_api_check', '[]');
        if (typeof probeOut !== 'string') return null;
        const state = new Map();
        for (const row of probeOut.split('\n')) {
          const split = row.indexOf('=');
          if (split > 0) state.set(row.slice(0, split), row.slice(split + 1));
        }
        return state;
      } catch (error) {
        hostApiProbeError = 'probe-error:' + String((error && error.message) || error).slice(0, 80);
        return null;
      }
    };

    const allowedExemptions = Array.from(MISSING_HOST_API_ALLOWED);
    let exemptionProbe = 'empty';
    if (allowedExemptions.length) {
      const exemptionState = hostApiProbe(allowedExemptions);
      if (!exemptionState) {
        exemptionProbe = 'skipped:' + (noWasm ? 'no-wasm' : (hostApiProbeError || 'no-lua-bridge'));
      } else {
        const stale = allowedExemptions.filter((name) => exemptionState.get(name) === 'present');
        exemptionProbe = `checked=${exemptionState.size},absent=${exemptionState.size - stale.length},stale=${stale.length}`;
        if (stale.length) {
          failures.push(`豁免白名单里有 ${stale.length} 条**已经实现**的宿主 API: ${stale.join(', ')}` +
            '（活体 rawget 拿到的是函数，说明那条降级路径已经没人走。留着它等于向下一个读表的人' +
            '宣布"平台缺这些 API"而事实不缺——请删掉这一条，或在游戏侧改回直接调用）');
        }
      }
    }
    // 同一条通道也能单独问任意路径（`--probe-host-api ui.focus_open,input.nav_settings`）：
    // 维护这张表时要能问"这条到底实没实现"，而不是只有白名单里的才被问到。只出证据、不判定。
    if (probeHostApi.length) {
      const askedState = hostApiProbe(probeHostApi);
      const askedLine = !askedState
        ? 'host_api_probe=unavailable:' + (noWasm ? 'no-wasm' : (hostApiProbeError || 'no-lua-bridge'))
        : 'host_api_probe ' + probeHostApi.map((name) => name + '=' + (askedState.get(name) || 'unreported')).join(' ');
      console.log(askedLine);
    }

    // 帮助页按平台分叉的**活体**证据（`--check-help-page`）。桌面机器验收只能靠
    // `pause_menu.set_touch(true)` 旁路量到触屏那一支，而这里 `app.platform()` 真的是
    // `"webgl"`：分叉必须自己选对，而且文字要真的画出来（这一页曾在 web 上是**空白页**，
    // 起因是宿主 shim 的 `input.bindings()` 返回裸键名，`virtual_pad.available()` 一路
    // 走到 nil —— 形状不对不报错，只是静默什么都不画）。
    // 读回的来源是 `ui.ui_text` 的**Lua 侧登记表**，不是 `ui.text_get`：后者在 webgl 宿主
    // 上连 `.text` 字段都没有（实测读回 `<missing host API ui.text_get.text>`），而登记表
    // 记的是"这一帧真的调过 `ui.text_at`"+ 原始文案 ⇒ 顺带能查出触屏文案有没有被裁。
    let helpPageEvidence = 'not-requested';
    if (checkHelpPage) {
      if (noWasm || !luaBridge || typeof luaBridge.lua_do_string !== 'function'
        || typeof luaBridge.lua_call_global !== 'function') {
        helpPageEvidence = 'unavailable';
        failures.push('wechat_help_page_unavailable --check-help-page 要求活体 Lua 桥'
          + '（没有桥就没有任何证据说这一页画得出东西，不放行也不静默）');
      } else {
        const helpSource = [
          'function __rustlua_harness_help_page_check()',
          '  local pm = require("ui.pause_menu")',
          '  pm.open()',
          '  pm.open_help()',
          '  local keyrows, section = 0, ""',
          '  for _, row in ipairs(pm.help_rows() or {}) do',
          "    if row.kind == 'key' then keyrows = keyrows + 1",
          "    elseif row.kind == 'section' and section == '' then section = tostring(row.text) end",
          '  end',
          '  local rec = require("ui.ui_text").recorded().pse or {}',
          '  local row1, hint, clipped, drawn = rec["pse:h:row1"], rec["pse:h:hint"], 0, 0',
          '  for _, r in pairs(rec) do',
          '    drawn = drawn + 1',
          '    if r.raw and r.text ~= r.raw then clipped = clipped + 1 end',
          '  end',
          '  local out = string.format(',
          "    'platform=%s touch=%s keyrows=%d section=%s row1=%s hint=%s clipped=%d drawn=%d',",
          "    tostring(type(app) == 'table' and type(rawget(app, 'platform')) == 'function' and app.platform() or '?'),",
          '    tostring(pm.set_touch(nil)), keyrows, section,',
          "    tostring(row1 and row1.text or 'nil'),",
          "    tostring(hint and hint.text or 'nil'), clipped, drawn)",
          '  pm.help_close()',
          '  pm.close()',
          '  return out',
          'end',
        ].join('\n');
        let helpLine = '';
        try {
          luaBridge.lua_do_string(helpSource, 'harness-help-page-probe.lua');
          const helpOut = luaBridge.lua_call_global('__rustlua_harness_help_page_check', '[]');
          if (typeof helpOut === 'string') helpLine = helpOut;
        } catch (error) {
          helpLine = '';
        }
        const keyrows = Number((helpLine.match(/keyrows=(\d+)/) || [])[1] || 0);
        const clipped = Number((helpLine.match(/clipped=(\d+)/) || [])[1] || -1);
        const drawn = Number((helpLine.match(/drawn=(\d+)/) || [])[1] || 0);
        const problems = [];
        if (!helpLine) {
          problems.push('探针没返回字符串（这一页到底画没画出来，无从判断）');
        } else {
          if (!helpLine.includes('touch=true')) problems.push('触屏形态判定为假：这台宿主没有键盘，帮助页却按键鼠表显示');
          if (!helpLine.includes('section=触屏操作')) problems.push('小标题不是「触屏操作」：分叉没走到触屏那一支');
          if (keyrows < 7) problems.push(`触屏条目只有 ${keyrows} 行（应 ≥7：摇杆/圆钮/招式/更多/动作盘/面板/动作条）`);
          if (!helpLine.includes('row1=触屏操作')) problems.push('pse:h:row1 没登记（读回为空）：页面上是空白');
          if (!helpLine.includes('hint=右上关闭')) problems.push('底部提示不是触屏写法：还在教人按键盘键');
          if (drawn < 14) problems.push(`帮助页只登记了 ${drawn} 条文字（13 行 + 标题 + 提示）`);
          if (clipped > 0) problems.push(`触屏文案有 ${clipped} 条被裁成省略号（这台宿主的值列装不下）`);
        }
        helpPageEvidence = problems.length ? 'failed' : `ok,${helpLine}`;
        if (problems.length) {
          failures.push(`wechat_help_page_failed ${helpLine || '(no probe output)'}:\n  - ` +
            problems.join('\n  - ') +
            '\n（触屏说明由 layout.TOUCH 现推，条目名与画在屏上的控件同源；改坏了只有这条会在真宿主上报红）');
        }
      }
    }

    // 一帧的贴图序列：drawnImages 带着当时的帧号，取**最后一段同帧的**就是刚画完那一帧。
    // `lastFrameSegment` 给整条记录（src + 落点矩形），`lastFrameDraws` 只要 src 序列。
    // 两条序门共用（`--check-depth-order` 量世界精灵、`--check-ui-layer-order` 量 UI 分层）。
    const lastFrameSegment = () => {
      if (drawnImages.length === 0) return [];
      const frame = drawnImages[drawnImages.length - 1].frame;
      const segment = [];
      for (let i = drawnImages.length - 1; i >= 0; i--) {
        if (drawnImages[i].frame !== frame) break;
        segment.unshift(drawnImages[i]);
      }
      return segment;
    };
    const lastFrameDraws = () => lastFrameSegment().map((op) => op.src);

    // 角色遮挡跟脚位 Y 的**活体宿主**证据（`--check-depth-order`）。原生那条门
    // （jhyt_m35_depth_sort）读的是 wgpu 侧 `mesh.draws` 的提交序；web 是引擎的第二份实现
    // （排序键 `entitySortKey` 与绘制循环都是另写的一份），所以这里只能看**真的画上去的先后**：
    // 假 ctx 记下的 drawImage src 序列就是这台宿主的实际绘制顺序。
    // 探针经玩法用的同一条路挂上（`world/depth.lua` 的 attach/tick ⇒ sprite.set），
    // 只是把 Y 换成了已知值——断的是"Y 变了 ⇒ 画的先后跟着翻"，以及**翻的方向**
    // （这台引擎世界 +y 朝上 ⇒ y 越小越靠画面下方 = 越近 = 越要后画）。
    let depthOrderEvidence = 'not-requested';
    if (checkDepthOrder) {
      if (noWasm || !luaBridge || typeof luaBridge.lua_do_string !== 'function'
        || typeof luaBridge.lua_call_global !== 'function') {
        depthOrderEvidence = 'unavailable';
        failures.push('wechat_depth_order_unavailable --check-depth-order 要求活体 Lua 桥'
          + '（没有桥就没有任何证据说明遮挡排对了，不放行也不静默）');
      } else {
        const DEPTH_PROBE_SPECS = [
          'assets/art/characters/player_male/static_s.png',
          'assets/art/characters/shen_qingluo/static_s.png',
          'assets/art/characters/zhao_tiesuanpan/static_s.png',
        ];
        const depthSource = [
          'function __rustlua_harness_depth_setup(flip)',
          '  local depth = require("world.depth")',
          '  local specs = {',
          "    'texture=assets/art/characters/player_male/static_s.png;size=64x64;pivot=0.5,0.5;sorting_layer=actor',",
          "    'texture=assets/art/characters/shen_qingluo/static_s.png;size=64x64;pivot=0.5,0.5;sorting_layer=actor',",
          "    'texture=assets/art/characters/zhao_tiesuanpan/static_s.png;size=64x64;pivot=0.5,0.5;sorting_layer=actor',",
          '  }',
          '  local base = 300',
          '  local pid = entity.find("JianghuPlayer")',
          '  if pid then',
          '    local pos = transform.get(pid)',
          "    if type(pos) == 'table' then base = pos.y end",
          '  end',
          '  local ys = { base - 64, base, base + 64 }',
          '  if flip == 1 then ys = { base + 64, base, base - 64 } end',
          '  __rustlua_harness_depth_ids = __rustlua_harness_depth_ids or {}',
          '  local rows = {}',
          '  for i = 1, 3 do',
          '    local id = __rustlua_harness_depth_ids[i]',
          '    if not id or not entity.is_alive(id) then',
          "      id = entity.spawn('M35WebProbe' .. i, 'm35.web.probe.' .. i)",
          '      __rustlua_harness_depth_ids[i] = id',
          '    end',
          '    transform.set(id, 640, ys[i])',
          '    depth.attach(id, specs[i])',
          '    local got = sprite.get(id)',
          "    rows[#rows + 1] = string.format('i=%d,y=%.0f,order=%s,layer=%s,tex=%s',",
          "      i, ys[i], tostring(got and got.order or 'missing'),",
          "      tostring(got and got.sorting_layer or '?'), tostring(got and got.texture or '?'))",
          '  end',
          '  depth.tick()',
          "  return table.concat(rows, '\\n')",
          'end',
          'function __rustlua_harness_depth_cleanup()',
          '  __rustlua_harness_depth_ids = __rustlua_harness_depth_ids or {}',
          '  for i = 1, 3 do',
          '    local id = __rustlua_harness_depth_ids[i]',
          '    if id and entity.is_alive(id) then entity.destroy(id) end',
          '  end',
          '  return "destroyed=3"',
          'end',
        ].join('\n');
        // 探针贴图在这一帧的实际先后（找不到 = -1，由调用方判红）。
        const probePositions = (segment) => DEPTH_PROBE_SPECS
          .map((path) => segment.reduce((found, src, index) => (src.endsWith(path) ? index : found), -1));
        const runDepthPhase = async (flip) => {
          let out = '';
          try {
            out = luaBridge.lua_call_global('__rustlua_harness_depth_setup', `[${flip}]`);
          } catch (error) {
            return { out: '', error: String((error && error.message) || error).slice(0, 120) };
          }
          if (typeof out !== 'string') return { out: '', error: 'probe 没返回字符串' };
          // 运行期挂上去的贴图不在场景预加载清单里（ensureTexture 按需加载）⇒ 多泵几帧
          // 等它加载完，再看**最后那一帧**的绘制序。
          for (let i = 0; i < 8; i++) {
            const callback = rafQueue.shift();
            if (!callback) break;
            callback(nextFrameClockMs());
            stats.frames++;
            perFrameDraws.push(stats.drawOps);
            await new Promise((resolve) => setTimeout(resolve, 0));
          }
          return { out, positions: probePositions(lastFrameDraws()) };
        };
        const depthProblems = [];
        try {
          luaBridge.lua_do_string(depthSource, 'harness-depth-probe.lua');
        } catch (error) {
          depthProblems.push(`探针脚本没跑起来：${String((error && error.message) || error).slice(0, 120)}`);
        }
        let forward = { out: '', positions: null };
        let flipped = { out: '', positions: null };
        if (!depthProblems.length) {
          forward = await runDepthPhase(0);
          flipped = await runDepthPhase(1);
        }
        try {
          luaBridge.lua_call_global('__rustlua_harness_depth_cleanup', '[]');
        } catch (error) { /* 收尾失败不影响断言，探针实体下一张场景也会被 depth.tick 收掉 */ }
        const checkRows = (phase, rowsText, positions, wantAscending) => {
          if (!rowsText) {
            depthProblems.push(`${phase}：探针没有输出（${(forward.error || flipped.error || 'no output')}）`);
            return;
          }
          const rows = rowsText.split('\n');
          if (rows.length !== 3) {
            depthProblems.push(`${phase}：只读到 ${rows.length} 行探针读数（应为 3）`);
            return;
          }
          const orders = [];
          for (const [index, row] of rows.entries()) {
            const orderField = (row.match(/order=(-?\d+)/) || [])[1];
            const order = Number(orderField);
            const y = Number((row.match(/y=(-?\d+)/) || [])[1]);
            if (orderField === undefined || !Number.isFinite(order)) {
              depthProblems.push(`${phase} 探针 ${index + 1}：order 读不回来（${row}）——web 的 sprite.get 没有排序层回读，depth 写的东西没人看得见`);
              return;
            }
            if (!row.includes('layer=actor')) {
              depthProblems.push(`${phase} 探针 ${index + 1}：排序层不是 actor（${row}）`);
              return;
            }
            // 方向钉在这里：引擎的世界 +y 朝上（`screen.y = h/2 - view.y*zoom`），
            // y 越小 = 画面越靠下 = 越近 = order 越大 = 越后画。写成 +floor(y/2) 不报错，
            // 症状就是"主角站在 NPC 下方反而被 NPC 盖住"。
            if (order !== Math.max(-999, Math.min(999, -Math.floor(y / 2)))) {
              depthProblems.push(`${phase} 探针 ${index + 1}：order=${order} 与脚位 y=${y} 的桶不一致（world/depth.lua 的换算）`);
              return;
            }
            if (!String(row).endsWith(DEPTH_PROBE_SPECS[index])) {
              depthProblems.push(`${phase} 探针 ${index + 1}：读回的贴图不是它自己那张（${row}）`);
              return;
            }
            orders.push(order);
          }
          if (!positions || positions.some((value) => value < 0)) {
            depthProblems.push(`${phase}：探针贴图没出现在最后一帧的 drawImage 序列里（positions=${JSON.stringify(positions)}）——要么没被画，要么宿主把它们合掉了`);
            return;
          }
          const ascending = positions[0] < positions[1] && positions[1] < positions[2];
          if (ascending !== wantAscending) {
            depthProblems.push(`${phase}：实际绘制先后 ${JSON.stringify(positions)}，与"y 越小越靠画面下方、越要最后画"不符`
              + `（这一段 order 应${wantAscending ? '随探针编号递增' : '随探针编号递减'}、画的先后也必须同向）`
              + '——说明 web 的排序键没吃 order 或吃反了');
          }
        };
        // 正序段探针 y 递增（base-64 → base+64）= 画面由下往上 = 由近及远
        // ⇒ order 递减 ⇒ drawImage 里的先后也必须递减（探针 1 最后画）。反序段整个翻过来。
        checkRows('正序', forward.out, forward.positions, false);
        checkRows('反序', flipped.out, flipped.positions, true);
        const orderOf = (text) => String(text).replace(/\s+/g, ' ').slice(0, 160);
        depthOrderEvidence = depthProblems.length
          ? 'failed'
          : `ok,forward=${JSON.stringify(forward.positions)},flipped=${JSON.stringify(flipped.positions)}`;
        if (depthProblems.length) {
          failures.push(`wechat_depth_order_failed 正序读数=${orderOf(forward.out)} 反序读数=${orderOf(flipped.out)}:\n  - `
            + depthProblems.join('\n  - ')
            + '\n（两个宿主的排序键是两份实现：原生 SpriteSorting::effective_layer、web entitySortKey。'
            + '原生门全绿不代表这边也绿，这条就是钉"这一台宿主真的按 Y 排"）');
        }
      }
    }

    // 前景压人与投影落点的**活体宿主**证据（`--check-foreground-order`，M72-06）。
    // 原生那条门（`jhyt_m72_foreground_occlusion` §④⑥）读的是 wgpu 侧 `mesh.draws` 的下标；
    // web 的排序键 `entitySortKey`（= 层秩×1000 + 夹到 ±999 的 order）与绘制循环是另写的一份，
    // 所以"层带在这台宿主上到底生不生效"只能看**真的画上去的先后**。三段各钉一件事：
    //   1. 三件探针（world 投影带 / actor / foreground 遮断带）——两个 order 数值当场从玩法自己
    //      的事实源 `data/lighting.lua` 读，不在这里抄第二份（抄了就等于门与数据各说各话）；
    //   2. 场景里**真**的那 16 张投影贴片与 11 件遮断物——用 min/max 判"每一张贴片都排在主角之前、
    //      每一件遮断物都排在主角之后"；同 src 出现几件不影响，同带的实例必然同侧；
    //   3. 反面对照：把遮断带探针的 `sorting_layer` 从 foreground 改成 world、**order 一字节不动**
    //      ⇒ 它必须翻到主角之前。翻不过来就说明先后是 order 决定的、层带是死数据。
    // 探针贴图刻意挑 `village_*` 三张：manor 里一件实体都不用它们——同一个 src 出现两次就没法谈
    // "谁盖住谁"，所以每件探针的 src 在本帧**必须恰好出现一次**（多一条也算红，不静默取第一条）。
    let foregroundOrderEvidence = 'not-requested';
    if (checkForegroundOrder) {
      if (noWasm || !luaBridge || typeof luaBridge.lua_do_string !== 'function'
        || typeof luaBridge.lua_call_global !== 'function') {
        foregroundOrderEvidence = 'unavailable';
        failures.push('wechat_foreground_order_unavailable --check-foreground-order 要求活体 Lua 桥'
          + '（层带的读数要运行期 sprite.get 与真实绘制序列两边同时给，没桥就是零断言，不放行也不静默）');
      } else {
        const FOREGROUND_PROBES = [
          { name: 'shadow', tex: 'assets/art/buildings/village_shop.png' },
          { name: 'actor', tex: 'assets/art/buildings/village_clinic.png' },
          { name: 'occluder', tex: 'assets/art/buildings/village_forge.png' },
        ];
        // 盘上真贴片的 src 形状（`tools/set_cast_shadows.py` 的 `blob_<宽>x<高>`）与遮断物——
        // 遮断物按后缀认（`_roof` / `_canopy`），M72-07 把拆层推广到 7 栋建筑后已有 11 件，
        // 写死两张图名会让 min/max 只量到其中一部分。
        const CAST_TEXTURE = /\/art\/shadows\/blob_[0-9]+x[0-9]+\.png$/;
        const OCCLUDER_TEXTURE = /\/[a-z0-9_]+_(roof|canopy)\.png$/;
        const foregroundSource = [
          'function __rustlua_harness_foreground_setup(flip)',
          '  local lk = require("data.lighting")',
          '  local specs = {',
          "    shadow = 'texture=assets/art/buildings/village_shop.png;size=64x64;pivot=0,0;"
          + "sorting_layer=world;order=' .. lk.cast_shadow.order,",
          "    actor = 'texture=assets/art/buildings/village_clinic.png;size=64x64;pivot=0,0;"
          + "sorting_layer=actor;order=0',",
          "    occluder = 'texture=assets/art/buildings/village_forge.png;size=64x64;pivot=0,0;"
          + "sorting_layer=foreground;order=' .. lk.foreground_order.occluder,",
          '  }',
          '  if flip == 1 then',
          "    specs.occluder = specs.occluder:gsub('sorting_layer=foreground', 'sorting_layer=world')",
          '  end',
          '  __rustlua_harness_foreground_ids = __rustlua_harness_foreground_ids or {}',
          '  local rows = {}',
          '  -- Lua 不能直接给表构造器取下标（`{"a"}[1]` 是语法错），先落成局部表',
          '  local names = { "shadow", "actor", "occluder" }',
          '  for i = 1, 3 do',
          '    local name = names[i]',
          '    local id = __rustlua_harness_foreground_ids[name]',
          '    if not id or not entity.is_alive(id) then',
          "      id = entity.spawn('M72WebProbe' .. name, 'm72.web.probe.' .. name)",
          '      __rustlua_harness_foreground_ids[name] = id',
          '    end',
          '    transform.set(id, 4096, 4096)',
          '    sprite.set(id, specs[name])',
          '    local got = sprite.get(id)',
          "    rows[#rows + 1] = string.format('probe=%s,tex=%s,layer=%s,order=%s',",
          "      name, tostring(got and got.texture or '?'),",
          "      tostring(got and got.sorting_layer or '?'), tostring(got and got.order or '?'))",
          '  end',
          '  local pid = entity.find("JianghuPlayer")',
          '  if not pid then',
          "    return table.concat(rows, '\\n') .. '\\nplayer=missing'",
          '  end',
          '  local pgot = sprite.get(pid)',
          "  rows[#rows + 1] = string.format('player_tex=%s,player_layer=%s,player_order=%s',",
          "    tostring(pgot and pgot.texture or '?'),",
          "    tostring(pgot and pgot.sorting_layer or '?'), tostring(pgot and pgot.order or '?'))",
          '  -- 事实源自己那一行的读数也打出来：探针用的 order 必须与它同源，否则上面三段是在比两份数',
          "  rows[#rows + 1] = string.format('lighting=cast:%d,occluder:%d,effect:%d,reach:%s',",
          '    lk.cast_shadow.order, lk.foreground_order.occluder, lk.foreground_order.effect,',
          '    tostring(lk.shadow_reach))',
          "  return table.concat(rows, '\\n')",
          'end',
          'function __rustlua_harness_foreground_cleanup()',
          '  for _, id in pairs(__rustlua_harness_foreground_ids or {}) do',
          '    if id and entity.is_alive(id) then entity.destroy(id) end',
          '  end',
          '  __rustlua_harness_foreground_ids = {}',
          '  return "destroyed=3"',
          'end',
        ].join('\n');
        const foregroundProblems = [];
        try {
          luaBridge.lua_do_string(foregroundSource, 'harness-foreground-probe.lua');
        } catch (error) {
          foregroundProblems.push(`探针脚本没跑起来：${String((error && error.message) || error).slice(0, 160)}`);
        }
        // 跑一段：setup(flip) → 泵 8 帧（运行期挂上去的贴图走按需加载，头几帧可能只有别的）→ 取最后一帧。
        const runForegroundPhase = async (flip) => {
          let out = '';
          try {
            out = luaBridge.lua_call_global('__rustlua_harness_foreground_setup', `[${flip}]`);
          } catch (error) {
            return { out: '', error: String((error && error.message) || error).slice(0, 160) };
          }
          if (typeof out !== 'string') return { out: '', error: '探针没返回字符串' };
          for (let i = 0; i < 8; i++) {
            const callback = rafQueue.shift();
            if (!callback) break;
            callback(nextFrameClockMs());
            stats.frames++;
            perFrameDraws.push(stats.drawOps);
            await new Promise((resolve) => setTimeout(resolve, 0));
          }
          const segment = lastFrameDraws();
          const allIndices = (test) => segment
            .map((src, index) => (test(src) ? index : -1))
            .filter((index) => index >= 0);
          return {
            out,
            probes: FOREGROUND_PROBES.map((probe) => allIndices((src) => src.endsWith(probe.tex))),
            player: allIndices((src) => /\/characters\/player_male\//.test(src)),
            cast: allIndices((src) => CAST_TEXTURE.test(src)),
            occluder: allIndices((src) => OCCLUDER_TEXTURE.test(src)),
          };
        };
        let plain = { out: '', probes: null };
        let flipped = { out: '', probes: null };
        let restored = { out: '', probes: null };
        if (!foregroundProblems.length) {
          plain = await runForegroundPhase(0);
          flipped = await runForegroundPhase(1);
          restored = await runForegroundPhase(0);
        }
        try {
          luaBridge.lua_call_global('__rustlua_harness_foreground_cleanup', '[]');
        } catch (error) { /* 收尾失败不影响断言：探针实体下一张场景也会被 depth.tick 之外的存活检查收掉 */ }
        // 行数：3 探针 + 主角 + 事实源 = 5。少一行就是有一件探针没挂上或主角不在这个场景里。
        const probeRows = (phase) => {
          if (!phase.out) {
            foregroundProblems.push(`${phase.name}：探针没有输出（${phase.error || 'no output'}）`);
            return null;
          }
          const rows = phase.out.split('\n');
          if (rows.length !== 5) {
            foregroundProblems.push(`${phase.name}：只读到 ${rows.length} 行探针读数（应为 5：三件探针 + 主角 + 事实源）`);
            return null;
          }
          return rows;
        };
        const singleIndex = (list, label, phaseName) => {
          if (!list || list.length !== 1) {
            foregroundProblems.push(`${phaseName}：${label}在本帧出现 ${list ? list.length : 0} 次（必须恰好 1 次）`
              + '——0 次说明它根本没被画，多次说明 src 与场景实体撞了，两种情况下"谁先谁后"都无从谈起');
            return null;
          }
          return list[0];
        };
        const checkPhase = (name, phase, wantOccluderBefore) => {
          phase.name = name;
          const rows = probeRows(phase);
          if (!rows) return null;
          if (rows[4].includes('player=missing')) {
            foregroundProblems.push(`${name}：玩法场景里没有 JianghuPlayer（${rows[4]}）——主角不在场就没有"压住谁"这条参照`);
            return null;
          }
          // 探针的层与 order 必须与事实源同源，否则第 1 段比的是一份抄件。
          const lightingLine = rows[4];
          const castOrder = Number((lightingLine.match(/cast:(-?\d+)/) || [])[1]);
          const occluderOrder = Number((lightingLine.match(/occluder:(-?\d+)/) || [])[1]);
          if (!Number.isFinite(castOrder) || !Number.isFinite(occluderOrder)) {
            foregroundProblems.push(`${name}：读不到 data/lighting.lua 的分带数值（${lightingLine}）`);
            return null;
          }
          const readback = [rows[0], rows[1], rows[2]].map((row) => ({
            layer: (row.match(/layer=([^,]+)/) || [])[1],
            order: Number((row.match(/order=(-?\d+)/) || [])[1]),
          }));
          const band = [
            ['shadow', 'world', castOrder],
            ['actor', 'actor', 0],
            ['occluder', wantOccluderBefore ? 'world' : 'foreground', occluderOrder],
          ];
          for (const [index, expected] of band.entries()) {
            if (readback[index].layer !== expected[1] || readback[index].order !== expected[2]) {
              foregroundProblems.push(`${name}：${expected[0]} 探针读回 layer=${readback[index].layer}、`
                  + `order=${readback[index].order}，应为 ${expected[1]}、${expected[2]}`
                  + '（order 与 data/lighting.lua 同源；探针串写错了就没有任何东西在被检）');
              return null;
            }
          }
          const shadowIdx = singleIndex(phase.probes[0], '投影带探针', name);
          const actorIdx = singleIndex(phase.probes[1], 'actor 探针', name);
          const occluderIdx = singleIndex(phase.probes[2], '遮断带探针', name);
          const playerIdx = singleIndex(phase.player, '主角贴图', name);
          if ([shadowIdx, actorIdx, occluderIdx, playerIdx].some((value) => value === null)) return null;
          // 第 1 段：探针之间的先后必须与层秩一致。
          if (wantOccluderBefore) {
            if (!(occluderIdx < shadowIdx && shadowIdx < actorIdx)) {
              foregroundProblems.push(`${name}：改成 world 之后实际先后 occluder=${occluderIdx}、shadow=${shadowIdx}、`
                + `actor=${actorIdx}——两件都该在 actor 之前（同带内 order −100 < −20，所以 occluder 还该在 shadow 之前）`);
            }
          } else if (!(shadowIdx < actorIdx && actorIdx < occluderIdx)) {
            foregroundProblems.push(`${name}：探针先后 shadow=${shadowIdx}、actor=${actorIdx}、occluder=${occluderIdx}，`
              + '不按 world < actor < foreground ⇒ 这台宿主的 entitySortKey 没吃 sorting_layer，'
              + '前景压人与投影垫底在 web 上都不成立');
          }
          // 第 2 段：真实场景数据必须与第 1 段同向（探针只证明机制，这条证明机制吃的是盘上的东西）。
          if (!phase.cast.length || !phase.occluder.length) {
            foregroundProblems.push(`${name}：最后一帧里没有盘上的投影贴片（${phase.cast.length} 张）`
              + `或遮断物（${phase.occluder.length} 件）——manor 没进对的那张图，或贴片实体没被画`);
            return null;
          }
          const castMax = Math.max(...phase.cast);
          const occluderMin = Math.min(...phase.occluder);
          if (!(castMax < playerIdx && playerIdx < occluderMin)) {
            foregroundProblems.push(`${name}：真实读数 贴片最后一张=${castMax}、主角=${playerIdx}、`
              + `遮断物第一张=${occluderMin}，不是"贴片全在前、遮断物全在后"`);
            return null;
          }
          return { shadowIdx, actorIdx, occluderIdx, playerIdx, castMax, occluderMin };
        };
        const plainRead = checkPhase('正序', plain, false);
        const flippedRead = checkPhase('反面对照', flipped, true);
        const restoredRead = checkPhase('还原', restored, false);
        foregroundOrderEvidence = foregroundProblems.length
          ? 'failed'
          : `ok,probes=${JSON.stringify(plainRead)},flipped=${JSON.stringify(flippedRead)},`
            + `restored=${JSON.stringify(restoredRead)},cast_textures=${plain.cast.length}`;
        if (foregroundProblems.length) {
          failures.push(`wechat_foreground_order_failed:\n  - ${foregroundProblems.join('\n  - ')}`
            + '\n（两个宿主的排序键是两份实现：原生 SpriteSorting::effective_layer、web entitySortKey。'
            + '原生门 §④⑥ 全绿不代表这边也绿；这条钉的是"层带（sorting_layer）在这台宿主上真的决定先后"，'
            + '而反面对照只改层名、不改 order，所以它排除了"其实是 order 在起作用、层带是死数据"这一种假绿）');
        }
      }
    }

    // UI 两层的**活体宿主**绘制序证据（`--check-ui-layer-order`）。原生那条门
    // （jhyt_m70 的 submission_order）读的是 wgpu 侧 `mesh.draws` 的下标；web 的 drawUi
    // 是另写的一份循环，所以要单独钉"这台宿主也把预设骨架垫在动态层之下"。
    // 要防的故障（实机 2026-10-07）：卡底 `ui_skill_card_9s.png`（主体全不透明，九宫格 9 笔）
    // 画在动态招式图标（`ui_skill_*.png`，24×24）之后 ⇒ 图标整块被埋，两个宿主一起瞎，
    // 而状态层读数照样自报"图标存在"。这条只看真的先后，不看自报。
    let uiLayerOrderEvidence = 'not-requested';
    if (checkUiLayerOrder) {
      for (let i = 0; i < 8; i++) {
        const callback = rafQueue.shift();
        if (!callback) break;
        callback(nextFrameClockMs());
        stats.frames++;
        perFrameDraws.push(stats.drawOps);
      }
      const ops = lastFrameSegment();
      if (process.env.WECHAT_UI_ORDER_DUMP) {
        require('fs').writeFileSync(process.env.WECHAT_UI_ORDER_DUMP,
          ops.map((op, index) => `${index}\t${op.src}\t${op.rect ? `${op.rect.x},${op.rect.y},${op.rect.w},${op.rect.h}` : '-'}`
            + '\n').join('') + '\n');
      }
      const CARD = 'ui_skill_card_9s.png';
      const cards = ops.map((op, index) => ({ op, index })).filter((item) => String(item.op.src).endsWith(CARD));
      // 招式图标与卡底同在 skills/ 目录、前缀也一样，必须把卡底本身排除。
      const icons = ops.map((op, index) => ({ op, index })).filter((item) => /ui_skill_(?!card_9s)/.test(String(item.op.src)));
      const overlaps = (a, b) => a && b && a.x < b.x + b.w && b.x < a.x + a.w && a.y < b.y + b.h && b.y < a.y + a.h;
      // 只比**几何上真的压在卡里**的那几张图标：同一张 `ui_skill_card_9s.png` 还被触摸层的
      // 「更多」按钮当底用（layout.lua 的 more.art），那笔画在动态层末尾、与招式栏不相干，
      // 按"最后一笔卡 < 第一笔图标"去判会把它算进来 ⇒ 假红。遮挡判据是矩形，不是全局序号。
      const pairs = [];
      for (const icon of icons) {
        for (const card of cards) {
          if (overlaps(card.op.rect, icon.op.rect)) pairs.push({ card, icon });
        }
      }
      const problems = [];
      if (ops.length === 0) {
        problems.push('最后一帧没有任何 drawImage 记录（帧循环或贴图加载没起来，前置不成立）');
      } else if (cards.length === 0) {
        problems.push(`最后一帧（${ops.length} 笔）里找不到卡底 ${CARD}：hud.prefab 没生成或没进玩法图，前置不成立`);
      } else if (icons.length === 0) {
        problems.push('最后一帧里一张招式图标都没有：招式栏没解锁或 skin 的 skill_* 图标键没注册，前置不成立（不是绘制序）');
      } else if (pairs.length < icons.length) {
        problems.push(`${icons.length} 张招式图标里只有 ${pairs.length} 张与卡底矩形重叠：布局变了或卡底没生成，`
          + '这条门量不到遮挡（前置不成立，宁可判红也不要空过）');
      } else {
        const bad = pairs.filter((pair) => !(pair.card.index < pair.icon.index));
        if (bad.length) {
          const first = bad[0];
          problems.push(`${bad.length}/${pairs.length} 组"卡底压图标"：卡底 #${first.card.index} 画在图标 #${first.icon.index} **之后**`
            + ` ⇒ 图标被不透明卡底整块埋掉（卡底落点 ${JSON.stringify(first.card.op.rect)}、图标 ${JSON.stringify(first.icon.op.rect)}）。`
            + '预设骨架必须垫在动态层之下：web-runtime.js drawUi 的场景图趟要排在 panel/image/bar 之前');
        }
      }
      uiLayerOrderEvidence = problems.length
        ? 'failed'
        : `ok,card_ops=${cards.length},icon_ops=${icons.length},overlap_pairs=${pairs.length},last_card=${cards[cards.length - 1].index},first_icon=${icons[0].index}`;
      if (problems.length) {
        failures.push(`wechat_ui_layer_order_failed ${uiLayerOrderEvidence}:\n  - ` + problems.join('\n  - ')
          + '\n（两宿主的 UI 循环是两份实现：原生 frame_data.rs 的 push 次序、web drawUi 的循环次序。'
          + '原生门全绿不代表这边也绿，这条钉的就是"这一台宿主真的把骨架垫在下面"）');
      }
    }

    // web/微信存档**真的落盘**的活体证据（`--check-save-persist`）。
    // 要钉的故障：引擎版 save.commit/load 走 std::fs，wasm 侧没有写通道，于是这一层的
    // 宿主补丁早期只留了 `commit = function() return true end` 的占位，而缺的
    // blob_write/blob_read 会被 hostCompat 的缺失代理换成"可调用、返回真值"的替身——
    // save_manager.save() 照样打"[save] committed"，玩家重开却什么都没有。
    // 所以断言分三段：① 四个 API 的**形状**（type 必须是 function，缺失代理是 table）；
    // ② 值层往返（含制表符/换行/UTF-8 的字符串、整数与浮点的型、稀疏整数键）；
    // ③ commit 之后**清掉内存**再 load 回来必须与清之前一致——这一步才是"重开"本身，
    //    同进程里换不掉 Lua 状态，但重开无非就是"新状态读同一份存储"。
    // 端到端半段走游戏自己的 core/save_manager（provider 注册表抓真状态），
    // 反面对照三条：从没存过的槽=missing、坏档=corrupt 且内存不动、非法输入在写入点就拒。
    let savePersistEvidence = 'not-requested';
    if (checkSavePersist) {
      if (noWasm || !luaBridge || typeof luaBridge.lua_do_string !== 'function'
        || typeof luaBridge.lua_call_global !== 'function') {
        savePersistEvidence = 'unavailable';
        failures.push('wechat_save_persist_unavailable --check-save-persist 要求活体 Lua 桥'
          + '（没有桥就没有任何证据说明存档落了盘，不放行也不静默）');
      } else {
        const saveProbeSource = [
          'local function copy_table(t)',
          '  local out = {}',
          '  for k, v in pairs(t) do out[k] = v end',
          '  return out',
          'end',
          'local function mtype(v)',
          '  return math.type(v) or "nil"',
          'end',
          'local function same(a, b, path)',
          '  local at = path or "<root>"',
          '  if type(a) ~= type(b) then return nil, at .. ": type " .. type(a) .. " vs " .. type(b) end',
          '  if type(a) ~= "table" then',
          '    if a ~= b then return nil, at .. ": " .. tostring(a) .. " vs " .. tostring(b) end',
          '    return true',
          '  end',
          '  for k, v in pairs(a) do',
          '    local ok, why = same(v, b[k], at .. "/" .. tostring(k))',
          '    if not ok then return nil, why end',
          '  end',
          '  for k in pairs(b) do',
          '    if a[k] == nil then return nil, at .. "/" .. tostring(k) .. ": extra key" end',
          '  end',
          '  return true',
          'end',
          // 值层探针：跑在**独立槽位**上，玩家默认档一个字节都不动。
          'function __rustlua_harness_save_probe()',
          '  local rows = {}',
          '  local function add(fmt, ...) rows[#rows + 1] = string.format(fmt, ...) end',
          '  -- ① 形状。缺失代理也是"可调用"的（调用还返回真值替身），所以只试调用抓不到，',
          '  --    必须比 type()：代理是 table，真实现才是 function。',
          '  add("shape=%s,%s,%s,%s,%s", type(save.blob_write), type(save.blob_read),',
          '    type(save.commit), type(save.load), type(save.slot))',
          '  local snap = { copy_table(__rustlua_save), copy_table(__rustlua_map_state),',
          '    __rustlua_map_current, __rustlua_map_spawn }',
          '  save.slot("harness-probe")',
          '  add("slot_get=%s", tostring(save.slot_get()))',
          '  add("slot_key=%s", __rustlua_save_storage_key())',
          '  local function ok_or(reason)',
          '    return reason and tostring(reason) or "ok"',
          '  end',
          '  local KEY = "harness.state"',
          '  local sample = {',
          '    day = 3, hp = 72.5, flag = true, cleared = false,',
          '    name = "江湖有田" .. string.char(9) .. "第二行" .. string.char(10) .. "第三行",',
          '    plots = { { id = 1, wet = true }, { id = 2, wet = false } },',
          '    sparse = { [5] = "五号格" },',
          '    nested = { a = { b = { c = "deep" } } },',
          '  }',
          '  add("blob_write=%s", tostring(pcall(save.blob_write, KEY, sample)))',
          '  local back = save.blob_read(KEY)',
          '  local same_ok, same_why = same(sample, back, KEY)',
          '  add("roundtrip_memory=%s/%s", tostring(same_ok), ok_or(same_why))',
          '  add("numtypes=%s,%s", mtype(back and back.day), mtype(back and back.hp))',
          '  add("sparse_key=%s", back and back.sparse and mtype(next(back.sparse)) or "?")',
          '  map.state("harness_plots", { [1] = { wet = true }, [2] = { wet = false } })',
          '  map.set_spawn(1.25, -3.5)',
          '  add("map_current_before=%s", tostring(map.current()))',
          // 新游戏走的是 scene.load("manor") 而不是 map.goto，所以 __rustlua_map_current 本来
          // 就是 nil（引擎同理，游戏侧 main.lua 用 map.current() or scene.reload() 兜）。
          // 要钉 __map 这一行的往返，就直接写同名持久键——两边宿主下这条路径完全一致：
          // 它进 payload，load 之后落到活表而不留在 save 表里。
          '  save.write("__map", "manor")',
          '  local called, committed, commit_reason = pcall(save.commit)',
          '  add("commit=%s/%s/%s", tostring(called), tostring(committed), tostring(commit_reason))',
          '  -- "重开"：只清内存（save.clear 的引擎语义就是只清内存），再 load 回来。',
          '  save.clear()',
          '  add("after_clear=%s/%s", tostring(save.blob_read(KEY)), tostring(map.current()))',
          '  local lcalled, loaded, load_reason = pcall(save.load)',
          '  add("load=%s/%s/%s", tostring(lcalled), tostring(loaded), tostring(load_reason))',
          '  local back2 = save.blob_read(KEY)',
          '  local same2_ok, same2_why = same(sample, back2, KEY)',
          '  add("roundtrip_storage=%s/%s", tostring(same2_ok), ok_or(same2_why))',
          '  local plots_ok, plots_why = same({ [1] = { wet = true }, [2] = { wet = false } },',
          '    map.state("harness_plots"), "mapstate")',
          '  add("mapstate=%s/%s", tostring(plots_ok), ok_or(plots_why))',
          '  local spawn = map.spawn()',
          '  add("spawn=%s/%s", type(spawn),',
          '    spawn and string.format("%.3f,%.3f", spawn.x, spawn.y) or "nil")',
          '  add("map_current_after=%s", tostring(map.current()))',
          '  add("map_row_not_in_save=%s", tostring(save.read("__map") == nil))',
          '  -- 反面对照①：从没存过的槽必须是 missing（"从没存过"和"进度丢了"在 UI 上两回事）',
          '  save.slot("harness absent")',
          '  local mcalled, mloaded, mreason = pcall(save.load)',
          '  add("missing=%s/%s/%s", tostring(mcalled), tostring(mloaded), tostring(mreason))',
          '  -- 反面对照②：坏档必须 corrupt，而且**内存一点不许动**（引擎的原子写同判据）',
          '  save.slot("harness-corrupt")',
          '  local ckey = __rustlua_save_storage_key()',
          '  local TAB = string.char(9)',
          '  local LF = string.char(10)',
          '  __rustlua_storage_js_write(ckey, "save_version=2" .. LF .. "foo" .. TAB .. "bar" .. string.char(92) .. "q" .. LF)',
          '  local ccalled, cloaded, creason = pcall(save.load)',
          '  add("corrupt_escape=%s/%s", tostring(ccalled and cloaded), tostring(creason))',
          '  add("memory_intact=%s", tostring(__rustlua_map_state.harness_plots ~= nil))',
          '  __rustlua_storage_js_write(ckey, "not a save file at all")',
          '  local gcalled, gloaded, greason = pcall(save.load)',
          '  add("corrupt_garbage=%s/%s", tostring(gcalled and gloaded), tostring(greason))',
          '  __rustlua_storage_js_write(ckey, "foo" .. TAB .. "bar" .. LF)',
          '  local hcalled, hloaded, hreason = pcall(save.load)',
          '  add("corrupt_header=%s/%s", tostring(hcalled and hloaded), tostring(hreason))',
          '  __rustlua_storage_js_write(ckey, "save_version=9" .. LF .. "foo" .. TAB .. "bar" .. LF)',
          '  local vcalled, vloaded, vreason = pcall(save.load)',
          '  add("corrupt_version=%s/%s", tostring(vcalled and vloaded), tostring(vreason))',
          '  -- 反面对照③：非法输入在**写入点**就拒，不要留一个读不回来的档',
          '  add("empty_key=%s", tostring(not pcall(save.write, "", "x")))',
          '  add("empty_blob_key=%s", tostring(not pcall(save.blob_write, "", {})))',
          '  add("nan_rejected=%s", tostring(not pcall(save.blob_write, "harness.nan", { v = 0/0 })))',
          '  add("func_rejected=%s", tostring(not pcall(save.blob_write, "harness.fn", { v = print })))',
          '  -- 收尾：默认档 + 四张活表原样还回去（payload 留在各自槽位里，由 JS 侧断言后清掉）',
          '  save.slot(nil)',
          '  __rustlua_save, __rustlua_map_state = snap[1], snap[2]',
          '  __rustlua_map_current, __rustlua_map_spawn = snap[3], snap[4]',
          '  add("restored=%s/%s", tostring(map.current() == snap[3]),',
          '    tostring(map.state("harness_plots") == nil))',
          '  return table.concat(rows, "\\n")',
          'end',
          // 反面对照④：宿主存储**写失败**时 commit 必须是 false + 原因。真机上配额满就是这一条
          // （JS 侧把 stats.failStorage 置起来再调本函数）；写失败却报 true 就是本轮修的同一个病。
          // 两个探针都自己快照/还原那四张表：它们跑在主探针与端到端探针**之后**，
          // 临时槽位不能把游戏内存留在假档上（同一份状态后面还要用）。
          'function __rustlua_harness_save_fail_commit()',
          '  local snap = { copy_table(__rustlua_save), copy_table(__rustlua_map_state),',
          '    __rustlua_map_current, __rustlua_map_spawn }',
          '  save.slot("harness-fail")',
          '  local called, ok, reason = pcall(save.commit)',
          '  save.slot(nil)',
          '  __rustlua_save, __rustlua_map_state = snap[1], snap[2]',
          '  __rustlua_map_current, __rustlua_map_spawn = snap[3], snap[4]',
          '  return string.format("fail_commit=%s/%s/%s", tostring(called), tostring(ok), tostring(reason))',
          'end',
          // 对照④的后半：失败只是**那一次**没写进去，通道本身要还能写、还能按"重开"读回来。
          'function __rustlua_harness_save_recover()',
          '  local snap = { copy_table(__rustlua_save), copy_table(__rustlua_map_state),',
          '    __rustlua_map_current, __rustlua_map_spawn }',
          '  save.slot("harness-fail")',
          '  local called, ok, reason = pcall(save.commit)',
          '  save.clear()',
          '  local lcalled, loaded = pcall(save.load)',
          '  save.slot(nil)',
          '  __rustlua_save, __rustlua_map_state = snap[1], snap[2]',
          '  __rustlua_map_current, __rustlua_map_spawn = snap[3], snap[4]',
          '  return string.format("recovered=%s/%s/%s/%s", tostring(called), tostring(ok),',
          '    tostring(lcalled), tostring(loaded))',
          'end',
          // 端到端：走游戏自己的 save_manager（provider 抓的是真玩法状态）。
          'function __rustlua_harness_save_e2e()',
          '  local rows = {}',
          '  local function add(fmt, ...) rows[#rows + 1] = string.format(fmt, ...) end',
          '  local function copy_table(t)',
          '    local out = {}',
          '    for k, v in pairs(t) do out[k] = v end',
          '    return out',
          '  end',
          '  local snap = { copy_table(__rustlua_save), copy_table(__rustlua_map_state),',
          '    __rustlua_map_current, __rustlua_map_spawn }',
          '  local sm = require("core.save_manager")',
          '  local snapshot = sm.capture()',
          '  if type(snapshot) ~= "table" then return "capture=FAIL" end',
          '  local before = sm.summary(snapshot)',
          '  local sections = 0',
          '  for _ in pairs(snapshot.providers or {}) do sections = sections + 1 end',
          '  add("providers=%d", sections)',
          '  add("committed=%s", tostring(sm.save()))',
          '  add("slot_key=%s", __rustlua_save_storage_key())',
          '  save.clear()',
          '  local raw, reason = sm.load_raw()',
          '  add("load_raw=%s/%s", type(raw), tostring(reason))',
          '  if type(raw) == "table" then',
          '    local after = sm.summary(raw)',
          '    add("day=%d/%d", before.day, after.day)',
          '    add("minute=%d/%d", before.minute, after.minute)',
          '    add("farm_plots=%d/%d", before.farm_plots, after.farm_plots)',
          '    add("map_id=%s/%s", before.map, after.map)',
          '    add("peek_map=%s", tostring(sm.peek_map()))',
          '  end',
          '  __rustlua_save, __rustlua_map_state = snap[1], snap[2]',
          '  __rustlua_map_current, __rustlua_map_spawn = snap[3], snap[4]',
          '  add("recommitted=%s", tostring(sm.save()))',
          '  return table.concat(rows, "\\n")',
          'end',
        ].join('\n');
        const saveProblems = [];
        let probeEvidenceBytes = 0;
        let e2eEvidenceBytes = 0;
        const runProbe = (fn) => {
          try {
            const out = luaBridge.lua_call_global(fn, '[]');
            if (typeof out !== 'string') return { out: '', error: `${fn} 没返回字符串` };
            return { out, error: '' };
          } catch (error) {
            return { out: '', error: String((error && error.message) || error).slice(0, 200) };
          }
        };
        const readField = (text, name) => {
          const matched = String(text).match(new RegExp('^' + name + '=(.*)$', 'm'));
          return matched ? matched[1] : null;
        };
        let probeOut = '';
        let e2eOut = '';
        try {
          luaBridge.lua_do_string(saveProbeSource, 'harness-save-probe.lua');
        } catch (error) {
          saveProblems.push(`探针脚本没跑起来：${String((error && error.message) || error).slice(0, 200)}`);
        }
        if (!saveProblems.length) {
          probeOut = runProbe('__rustlua_harness_save_probe').out;
          if (!probeOut) {
            saveProblems.push(`值层探针没有输出（${runProbe('__rustlua_harness_save_probe').error || '空'}）`);
          }
          e2eOut = runProbe('__rustlua_harness_save_e2e').out;
          if (!e2eOut) {
            saveProblems.push('端到端探针没有输出（游戏侧 core/save_manager 没跑起来？）');
          }
        }
        const expect = (name, want) => {
          if (saveProblems.length && !probeOut) return;
          const got = readField(probeOut, name);
          if (got === null) {
            saveProblems.push(`${name}：探针没给出这一行`);
          } else if (want !== undefined && got !== want) {
            saveProblems.push(`${name}：读数 ${got}，应为 ${want}`);
          }
          return got;
        };
        const expectPattern = (name, pattern, why) => {
          const got = expect(name);
          if (got !== null && !pattern.test(got)) saveProblems.push(`${name}：${got} —— ${why}`);
          return got;
        };
        if (probeOut) {
          // ① 形状：四个名字必须是真的 function。table = 缺失代理（旧行为），
          //    它能被调用且返回真值，所以游戏侧只在日志里露一点痕迹，玩家看到的是"存了但没恢复"。
          expectPattern('shape', /^function,function,function,function,function$/,
            'save 表的形状不对（table 就是缺失代理顶上的坑，正是"存档静默失败"的根因）');
          // ② 值层往返 + 型
          expect('blob_write', 'true');
          expect('roundtrip_memory', 'true/ok');
          expect('numtypes', 'integer,float');
          expect('sparse_key', 'integer');
          // ③ 清内存 → load 回来（= 重开）
          expect('commit', 'true/true/nil');
          expect('after_clear', 'nil/nil');
          expect('map_current_before', 'nil');
          expectPattern('load', /^true\/true\/nil$/, 'load 必须返回 true 并带回复活的表');
          expect('roundtrip_storage', 'true/ok');
          expect('mapstate', 'true/ok');
          expect('spawn', 'table/1.250,-3.500');
          expect('map_current_after', 'manor');
          expect('map_row_not_in_save', 'true');
          expect('restored', 'true/true');
          // 反面对照
          expect('missing', 'true/false/missing');
          expectPattern('corrupt_escape', /^false\/corrupt: .*(escape|escaped)/,
            '未知转义必须整档拒绝（当字面量收下会把写的人骗过去）');
          expectPattern('corrupt_garbage', /^false\/corrupt: .*missing its separator/,
            '伪行必须 corrupt（引擎：row is not key<TAB>value）');
          expectPattern('corrupt_header', /^false\/corrupt: .*missing its version header/,
            '缺版本头必须 corrupt');
          expectPattern('corrupt_version', /^false\/corrupt: .*unsupported save version: 9/,
            '高于当前版本必须拒（引擎：不静默错读、不覆盖原文件）');
          for (const name of ['empty_key', 'empty_blob_key', 'nan_rejected', 'func_rejected']) {
            expect(name, 'true');
          }
          // 坏档判据的硬约束：四种坏档一律整档拒绝，内存里刚 load 回来的那张
          // map.state 表必须**还在**（引擎侧对应"原文件保留不覆盖"）。
          expect('memory_intact', 'true');
          // payload 侧证：Lua 报的 commit=true 只说明它以为写成了，这里看**宿主存储里真有什么**。
          const probeKey = readField(probeOut, 'slot_key');
          const payload = probeKey && stats.storage.get(probeKey);
          if (!payload || typeof payload !== 'string') {
            saveProblems.push(`commit 之后宿主存储里没有 ${probeKey} 这个键（值=${JSON.stringify(payload)}）`);
          } else {
            const header = 'save_version=2' + String.fromCharCode(10);
            if (!payload.startsWith(header)) {
              saveProblems.push(`payload 不以 ${JSON.stringify(header)} 开头（前 40 字节 = ${JSON.stringify(payload.slice(0, 40))}）`);
            }
            const rows = payload.slice(header.length).split(String.fromCharCode(10)).filter((row) => row !== '');
            const keys = rows.map((row) => row.split(String.fromCharCode(9))[0]);
            for (const needle of ['__blob:harness.state', '__map\t', '__mapstate:harness_plots', '__map:spawn:x']) {
              if (!payload.includes(needle)) {
                saveProblems.push(`payload 里缺 ${JSON.stringify(needle)} 这一行（键列表=${JSON.stringify(keys)}）`);
              }
            }
            const sorted = [...keys].sort();
            if (keys.join('|') !== sorted.join('|')) {
              saveProblems.push(`payload 行序不稳定（引擎侧是 BTreeMap，这里排过一次）：${JSON.stringify(keys)}`);
            }
            probeEvidenceBytes = payload.length;
          }
          // 反面对照④：宿主写失败必须**可见**。真机上 `wx.setStorageSync` 会因配额/被禁用而抛，
          // 而适配层的 localStorage.setItem 把它 warn 成一条日志——运行时只有拿到明确的"失败"
          // 才不许报 commit=true，否则症状又退回"玩家以为存上了"。
          const failKey = 'rustlua:save_harness-fail';
          stats.failStorage = true;
          const failOut = runProbe('__rustlua_harness_save_fail_commit').out;
          stats.failStorage = false;
          const failLine = readField(failOut, 'fail_commit');
          if (failLine === null) {
            saveProblems.push(`fail_commit：写失败探针没有输出（${runProbe('__rustlua_harness_save_fail_commit').error || '空'}）`);
          } else if (failLine !== 'true/false/storage write rejected by host shim') {
            saveProblems.push(`fail_commit：读数 ${failLine}，应为 true/false/storage write rejected by host shim`
              + '——宿主写失败却报成功，就是本轮修的"存档静默失败"本身');
          }
          if (stats.storage.has(failKey)) {
            saveProblems.push(`写失败时宿主存储里留下了 ${failKey}（半档比没档更糟）`);
          }
          const recoverOut = runProbe('__rustlua_harness_save_recover').out;
          const recoverLine = readField(recoverOut, 'recovered');
          if (recoverLine !== 'true/true/true/true') {
            saveProblems.push(`recovered：读数 ${recoverLine}，应为 true/true/true/true`
              + '（写失败只作废那一次：通道要还能写，且清内存后 load 读得回来）');
          }
          stats.storage.delete(failKey);
        }
        if (e2eOut) {
          const e2e = (name) => readField(e2eOut, name);
          const sections = Number(e2e('providers') || '0');
          if (!(sections > 0)) {
            saveProblems.push(`端到端：provider 注册表里一个都没抓到（providers=${e2e('providers')}）`
              + '——快照是空的，"往返一致"可以靠两边都空来假绿');
          }
          if (e2e('committed') !== 'true') {
            saveProblems.push(`端到端：save_manager.save() 返回 ${e2e('committed')}，应为 true`);
          }
          if (e2e('slot_key') !== 'rustlua:save') {
            saveProblems.push(`端到端：默认档存储键是 ${e2e('slot_key')}，应为 rustlua:save`);
          }
          if (e2e('load_raw') !== 'table/nil') {
            saveProblems.push(`端到端：清掉内存后 load_raw 读到 ${e2e('load_raw')}，应为 table/nil`
              + '——"存进去的东西重开读不回来"就是玩家报的那件事');
          }
          for (const name of ['day', 'minute', 'farm_plots', 'map_id']) {
            const pair = String(e2e(name) || '');
            const [before, after] = pair.split('/');
            if (before === undefined || after === undefined || before !== after) {
              saveProblems.push(`端到端：${name} 存前 ${before} / 读回 ${after} 不一致`);
            }
          }
          if (e2e('peek_map') !== 'manor') {
            saveProblems.push(`端到端：peek_map 给出 ${e2e('peek_map')}，应为 manor（门面「继续」靠它决定切哪张图）`);
          }
          if (e2e('recommitted') !== 'true') {
            saveProblems.push('端到端：收尾的 sm.save() 没成功，默认档可能被留在了坏状态');
          }
          const gamePayload = stats.storage.get('rustlua:save');
          const gameBytes = typeof gamePayload === 'string' ? gamePayload.length : 0;
          if (gameBytes < 1000) {
            saveProblems.push(`端到端：默认档 payload 只有 ${gameBytes} 字节（一局真玩法状态远不止）`);
          } else if (!gamePayload.includes('__blob:jianghu_youtian.state')) {
            saveProblems.push('端到端：默认档 payload 里没有游戏快照那一行');
          }
          e2eEvidenceBytes = gameBytes;
        } else if (!saveProblems.length) {
          saveProblems.push('端到端探针没有输出（游戏侧 core/save_manager 没跑起来？）');
        }
        // 探针写在独立槽位里，跑完把那几个键清掉：真浏览器上 localStorage 是跨用例留存的，
        // 留着 harness-corrupt 那种垃圾 payload 会让下一次启动读到假档。
        for (const [key, value] of [...stats.storage.entries()]) {
          if (key.startsWith('rustlua:save_harness')) stats.storage.delete(key);
          void value;
        }
        if (saveProblems.length) {
          savePersistEvidence = 'failed';
          failures.push(`wechat_save_persist_failed:\n  - ${saveProblems.join('\n  - ')}`
            + '\n（web/微信的 save 是 plugins/webgl/web-runtime.js 里 Lua 补丁自己实现的第三份后端：'
            + '引擎走 std::fs，wasm 只有只读 VFS。这条钉的是"commit 真的落到 localStorage / '
            + 'wx.setStorageSync，load 真的读得回来"，原生 jhyt_smoke 的存档段全绿管不到这里）');
        } else {
          savePersistEvidence = `ok,probe=${probeEvidenceBytes},game=${e2eEvidenceBytes}`;
        }
      }
    }

    // L3 行为契约对拍（`--check-api-contract`）。与 webgl 侧共用**同一个件、同一个表达式**
    // （scripts/lib/web-api-contract.js 的 pageExpression），差别只在送法：那边经 CDP
    // `Runtime.evaluate` 送进页面，这里用 `vm.runInThisContext` 在 node 的全局上跑**同一段**
    // JS。表达式里的 `typeof window !== "undefined"` 在 harness 里同样成立——宿主 window 是
    // 启动前就装好的 globalThis.window，适配层把 Lua 桥就地挂在它上面，所以两侧执行逐字节一致。
    // 契约 Lua **不在发布包里**（10 KB 验证资产会挤微信主包配额、一帧都不参与游戏），现读现注入。
    // 用例自己先把状态设成已知值再读（`clock.set(3,700)` 那一组），所以"游戏已经跑了几百帧"
    // 不影响对拍；反过来，跑完再扫一遍缺失清单——契约会碰一批游戏剧本不碰的 API，
    // 那批缺口正是只有它能暴露出来的。
    let contractEvidence = '';
    if (checkApiContract && noWasm) {
      // `--no-wasm` 的期望结果就是"没有 Lua 状态"，那里契约无从跑起，也**不该**算红
      // （那条用例的响亮失败契约由上面的 boot 断言负责）。如实标 skipped，不静默。
      contractEvidence = 'api_contract=skipped:no-wasm';
    } else if (checkApiContract) {
      const apiContract = require('../lib/web-api-contract.js');
      let payload = null;
      let contractReason = '';
      try {
        const evaluated = vm.runInThisContext(
          apiContract.pageExpression(apiContract.readContractSource()),
          { filename: 'harness-api-contract' }
        );
        payload = typeof evaluated === 'string' ? JSON.parse(evaluated) : null;
      } catch (error) {
        contractReason = 'evaluate threw: ' + String((error && error.message) || error).slice(0, 140);
      }
      if (payload && payload.error) contractReason = 'bridge: ' + payload.error;
      const webTranscript = (!contractReason && payload) ? payload.transcript : null;
      if (webTranscript == null) {
        // 拿不到 transcript 就是没有证据，不是通过（与 webgl 侧同一口径）。这里不需要
        // "启动本来就期望失败"的分支：`--host-document frozen`、`--expect-boot-stall`
        // 这些负面用例在到达本段之前就 `return 0` 了，`--no-wasm` 在上面单独标 skipped，
        // 所以能走到这里的就是"本该起来"的产物。
        contractEvidence = 'api_contract=unavailable';
        failures.push('wechat_api_contract_unavailable ' +
          (contractReason || 'bridge 未挂载') +
          '（boot=' + bootState + ' 却拿不到 transcript：--check-api-contract 要求契约真的被执行）');
      } else {
        const issues = apiContract.diffTranscript(webTranscript, apiContract.readBaselineTranscript());
        const cases = String(webTranscript).trim().split('\n').length;
        contractEvidence = issues.length === 0
          ? `api_contract=ok,cases=${cases}`
          : `api_contract=failed,mismatches=${issues.length}`;
        if (issues.length) {
          failures.push(`wechat_api_contract_failed mismatches=${issues.length}` +
            `（PC 基线与微信活体跑的是同一份 lua_api_contract.lua，逐行对；用例数 ${cases}）:\n  - ` +
            issues.slice(0, 12).join('\n  - ') +
            (issues.length > 12 ? `\n  -（共 ${issues.length} 处，只列前 12）` : '') +
            '\n修法只有"改实现"这一条：把期望改成 web 的现状等于承认分叉。');
        }
        const contractMissing = Array.from(collectMissingNames())
          .filter((name) => !reportedMissing.has(name) && !MISSING_HOST_API_ALLOWED.has(name));
        if (contractMissing.length) {
          failures.push('L3 契约探到游戏剧本没碰到的缺失宿主 API: ' + contractMissing.join(', ') +
            '（同上一张豁免表判，不另开标准）');
        }
      }
    }

    // 下面这组是"**启动成功**"路径的证据断言。`--no-wasm` 走的是响亮失败契约（见上），
    // 那里 0 帧、0 绘制、boot-detail 带 error 全都是**期望结果**，照跑只会把正确的失败
    // 报成用例子断言失败（实测：真错误 `wasm lua bridge not loaded` 被淹没在 6 条派生红字里）。
    // `--expect-pack-failure` + 内核在 pack/ 是同一类情形，而且更彻底：Lua 执行层本身就是要等
    // 的那个分包文件，它读不到时 0 帧、0 绘制、没有桥、0 像素全是**唯一正确的结局**。此时照跑
    // 这组会把"下载失败被如实报告"打成一串派生红字，把真正要看的因果淹掉。换掉的不是放行——
    // 上面那段已经按更强的要求验了失败必须三重可见（属性 + 控制台 + 屏幕）且 boot 不得是 running，
    // 下面 wasm 桥那段接着验"失败原因必须点名 pack/game_web_bg.wasm"。
    if (!noWasm && !(expectPackFailure && wasmInPack)) {
      if (bootOutcome.error) {
        failures.push(`启动 Promise 被拒绝: ${String((bootOutcome.error && bootOutcome.error.message) || bootOutcome.error).slice(0, 200)}`);
      }
      if (engineHostNoGl) {
        // B8：这一档**没有帧所有者**（离线假宿主不给 GL，旧 JS 世界已删，见上面 `engineHostNoGl`）。
        // 帧数/绘制/像素这几组的被测物不存在 ⇒ 换成具名证据行（`env_limited=`），而不是静默跳过。
        // **不是放行**：产物到底有没有帧所有者由上面的 boot 分支判死（`engineHostMissingKernel` 红）。
        // 要真跑这几组必须换一个能给 GL 的宿主：开发者工具/真机，或浏览器门（同一份 game_web 内核）。
        if (stats.frames > 1) {
          // 没有宿主却跑出多帧，说明"谁在推进"与诊断不一致，这比缺证据更可疑 —— 照旧红。
          failures.push(`没有帧所有者（engine_host=${engineHostStatus}: ${engineHostReason.slice(0, 160)}）却有 ${stats.frames} 帧被推进：`
            + '帧的来源不明（离线档的期望是 0～1 帧、且不产生绘制）');
        }
      } else {
        if (stats.frames < 1) failures.push(`未执行任何帧（raf 队列为空）`);
        if (stats.frames !== frames) failures.push(`只执行了 ${stats.frames}/${frames} 帧（帧循环中途停止，通常意味着 Lua 报错）`);
        if (stats.drawOps <= 0) failures.push('没有任何绘制调用（帧循环未真正绘制）');
        // 每一帧都必须继续产生绘制调用：证明 Lua update 循环在持续推进，而不是只渲染了首帧。
        const drawsEveryFrame = perFrameDraws.length > 0 && perFrameDraws.every((ops, index) => (index === 0 ? ops > 0 : ops > perFrameDraws[index - 1]));
        if (!drawsEveryFrame) failures.push(`并非每帧都在绘制（逐帧绘制调用: ${JSON.stringify(perFrameDraws.slice(0, 6))}）`);
        if (bootDetail && /fail|error|missing/i.test(bootDetail)) failures.push(`data-rustlua-boot-detail 报告失败: ${bootDetail}`);
        if (!(drawn > 0)) failures.push(`data-rustlua-drawn=${drawn}（期望 > 0，即画面上确有内容）`);
      }
    }
    // `--expect-pack-failure` 是**故意**让分包永远挂不上的用例：那时 pack/ 一个字节都读不到，
    // "没读 pack/ 就失败" 这条在这里无从满足（它由 `--remote` 系列用例负责）。跳过它的同时，
    // 上面那组"失败必须三重可见 + 首屏照常"的断言全部照跑——不是放行，是换一套更强的要求。
    //
    // `--no-wasm` 同理（第 76 轮补）：没有解释器时适配层按契约**响亮失败**、运行时根本没起来，
    // "读没读 pack/" 是那次失败的**后果**而不是缺陷。这个用例要的证据是 wasm 诊断可归因
    // （`wasm=no-webassembly` + boot 失败原因指名 wasm 桥），不是包读取。此前这里没排除
    // no-wasm ⇒ 用例从"响亮失败"变成"harness 自己红"，与验收脚本
    // （verify-wechat-minigame.ps1 第 454-466 行"要 exit 0 + 自报 no-webassembly"）的契约相反。
    if (stats.packReads <= 0 && !expectPackFailure && !noWasm && !packWasmSplit) failures.push('没有从 pack/ 读取任何文件');

    // --- 真机代码包模型的收口断言（这一组是"本机全绿、真机启动失败"的直接对症药）
    // ① 产物里不得有"会被上传白名单拒掉、又没被 packOptions.ignore 豁免"的文件。
    //    构建期已经断言过一次；这里再断言一次是因为 harness 面对的是**已存在的产物**
    //    （可能是别的形态/旧产物/手工改过的），而这一条正是真机读不到文件的根因。
    {
      const offenders = withoutUploadModel(() => rules.listUnuploadable(fs, path, root))
        .filter((rel) => !isIgnoredPath(rel));
      if (offenders.length > 0) {
        failures.push(`发布包里有 ${offenders.length} 个文件的后缀不在微信上传白名单内（真机根本读不到它们，` +
          `构建期应当已按 code-package.json 改名成 *.txt）: ${offenders.slice(0, 6).join(' | ')}`);
      }
    }
    // ② 适配层**实际尝试读**的代码包路径，必须全部落在"真机会上传"的集合内。
    //    任何一条落在集合外的读取，在真机上都是 permission denied —— 就是启动失败那一类。
    if (unuploadableHits.size > 0) {
      failures.push(`适配层读取了 ${unuploadableHits.size} 个真机上不存在的代码包路径（后缀不在白名单或应改名未改名）: ` +
        Array.from(unuploadableHits).slice(0, 6).join(' | '));
    }
    // ③ 字体是"宿主自己加载"的接口：必须真的按路径读到了 TTF（否则真机上中文静默变系统字体）。
    if (stats.fontMissing > 0) {
      failures.push(`wx.loadFont 拿到的字体路径读不到（${stats.fontMissing} 次）：真机上只会静默退回系统字体`);
    }
    if (stats.fontBadMagic > 0) {
      failures.push(`字体文件内容不是 TTF（${stats.fontBadMagic} 次）：路径读到了但字节不对`);
    }
    // ④ 适配层探了 harness 没实现的 FSM 方法 → 本机无法判断它是否真能用（可能是静默降级）。
    if (fsmUnknownProbes.size > 0) {
      failures.push(`适配层探测了 harness 未实现的 FileSystemManager 方法: ${Array.from(fsmUnknownProbes).join(', ')}` +
        '（要么在 harness 里实现它，要么明确它不影响行为——不能让它静默降级）');
    }
    // ⑤ 可选配置文件不该刷"读取失败"：包内自带完整资源时**根本没有** remote-assets.json，
    //    四种路径形式全空是常态——开发者工具控制台里那一长行是纯噪音，还会把真问题挤下去。
    //    （远端真启用却读不到时，loadRemoteConfig 会另报 packBaseUrl 缺失。）
    if (remoteMode === 'off') {
      const noisyOptional = consoleWarns.filter((line) => /读取失败\s+remote-assets\.json/.test(String(line)));
      if (noisyOptional.length) {
        failures.push(`读不到可选的 remote-assets.json 被报成 ${noisyOptional.length} 行"读取失败"警告（包内完整资源时本就没有这个文件）`);
      }
    }
    if (unhandledRejections.length) {
      failures.push(`出现了未处理的 Promise 拒绝 ${unhandledRejections.length} 条（小游戏里表现为彻底静默）: ` +
        unhandledRejections.slice(0, 3).join(' | '));
    }
    // 适配层必须自己探明"宿主接受哪种代码包路径形式"（实测开发者工具里 pack/project.toml
    // 读不到，而上层只报 HTTP 404，根因是路径形式/挂载差异）。探明失败 = 后续读资源必挂。
    // `missing-pack` 用例是**故意**让宿主拒绝一切 pack/ 路径（模拟整个 pack 都不在包内），
    // 此时本来就探不明——只有远端可走，所以那种用例下不要求探明结果。
    // `--no-wasm` 同理（第 76 轮补）：没有解释器时运行时按契约响亮失败，路径形式压根没走到
    // 探测那一步。这条与上面"没读 pack/"是一对，同一个原因、同一个修法。
    const strategies = adapter.readStrategies ? adapter.readStrategies() : { main: adapter.readStrategy(), pack: adapter.readStrategy() };
    const readStrategy = strategies.pack;
    if (!readStrategy && wxPathStyle !== 'missing-pack' && !expectPackFailure && !noWasm && !packWasmSplit) {
      failures.push(`未能探明可用的代码包路径形式（--wx-path-style ${wxPathStyle}）`);
    }
    // `Image.src` 的接管方式必须自证：基础库把它定义在**原型**上，只看 own 描述符的实现会
    // 静默退化成写 `_src`（基础库只在 setSrc 里发起加载）→ 贴图 Promise 永不 settle →
    // 启动卡死、屏幕全黑、0 error。这里断言"确实接管到了原型上的 setter"，而不是"看起来没报错"。
    if (prototypeImageSrc) {
      const takeover = (adapter.diag ? adapter.diag() : {}).image_src_takeover;
      // B8：这条自证的前提是"**有人**用 `new Image()` 加载贴图"——那条路是旧 JS 世界的 `loadImage`。
      // 它删除之后，离线这一档没有任何消费者会去改 Image.src（引擎宿主按字节自己上传），
      // 接管方式如实是 `none`。这不是"接管坏了"，而是**被测物没了**：记为环境限制，
      // 并把它作为一条产品侧问题登记（`Image.src` 接管 / 贴图失败警示条在 B8 之后没有消费者）。
      if (takeover !== 'prototype-accessor' && engineHostNoGl) {
        console.log('[harness] env-limited:no-webgl2-in-fake-host —— Image.src 接管方式=' + takeover
          + '：本档没有走 `new Image()` 的贴图加载（旧 JS 世界的 loadImage 已随 B8 删除）');
      } else {
        if (takeover !== 'prototype-accessor') {
          failures.push(`--image-src-prototype 下 Image.src 接管方式=${takeover}（期望 prototype-accessor）`);
        }
        if (stats.imagesLoaded <= 0) failures.push('--image-src-prototype 下贴图一张都没加载（宿主没收到 src）');
      }
    }
    // 回调接管同样必须自证：宿主把回调存在**私有字段**里（基础库 `k$` 包装类）时，
    // 用自己的 accessor 盖住 `onload` 会把宿主的桥拆掉——贴图加载成功也传不回运行时，
    // 症状与"src 没交到宿主"一模一样（卡死 + 0 错误 + 全黑）。断言走的是宿主的 setter。
    if (imageCallbackBridge) {
      const cbDiag = adapter.diag ? adapter.diag() : {};
      if (cbDiag.image_callback_takeover !== 'host-setter' && engineHostNoGl) {
        // 同上：没有 `new Image()` 的消费者，接管方式自然是 `none`（具名环境限制，不静默通过）。
        console.log('[harness] env-limited:no-webgl2-in-fake-host —— 回调接管方式='
          + cbDiag.image_callback_takeover + '：本档没有走 `new Image()` 的贴图加载');
      } else {
        if (cbDiag.image_callback_takeover !== 'host-setter') {
          failures.push(`--image-callback-bridge 下回调接管方式=${cbDiag.image_callback_takeover}（期望 host-setter，` +
            '用 own accessor 盖住 onload 会拆掉宿主的回调桥）');
        }
        if (stats.imagesLoaded <= 0) failures.push('--image-callback-bridge 下贴图一张都没加载');
      }
    }
    if (stats.imageFailures > 0) {
      // 把适配层自己关于贴图的诊断带出来：否则只剩"28 张失败"，无法判断是"没下载"还是"下载了但读不到"。
      const imageLogs = consoleErrors.filter((line) => /贴图/.test(String(line))).slice(0, 3);
      failures.push(`有 ${stats.imageFailures} 张贴图读取失败（例: ${stats.imageFailureSamples.join(' | ')}）` +
        (imageLogs.length ? `\n    适配层诊断: ${imageLogs.join(' | ')}` : '（适配层没有贴图相关诊断）'));
    }
    if (binaryFailure) failures.push(binaryFailure);
    // 分包声明与调用次数**按形态**断言——三种形态的期望完全相反，这里是最容易"反正都通过"
    // 的地方，所以两个方向都要显式断言，不能只留一条"没有分包声明就一切正常"。
    const gameJsonPath = path.join(root, 'game.json');
    const multiRootArtifact = fs.existsSync(path.join(root, 'bundle_plan.json')) ||
    fs.existsSync(path.join(root, 'pack-wasm', 'game_web_bg.wasm'));
    if (declaredPackSubpackage) {
      // subpackage 形态：必须**有且仅有 1 个**分包、root 规范化后是 pack、name 是 pack、
      // 入口 pack/game.js 存在且真的能被执行（挂载时已 require 过）。
      let gameJson = null;
      try { gameJson = JSON.parse(fs.readFileSync(gameJsonPath, 'utf8')); } catch (error) { gameJson = null; }
      if (!gameJson) {
        failures.push(`game.json 无法解析（分包形态的声明必须可读）: ${gameJsonPath}`);
      } else {
        const list = gameJson.subpackages || gameJson.subPackages || [];
        if (multiRootArtifact) {
          // 多根布局：game.json 可以有多条 subpackages；每个根都必须有入口 game.js，
          // 且启动前适配层必须把每个非主包根都 loadSubpackage 过（引擎一次性读全部容器）。
          if (list.length < 1) failures.push('多根布局的 game.json 没有 subpackages');
          const roots = list.map((item) => String((item && item.root) || '').replace(/\/$/, ''));
          const bootOk = adapter.isBootOk ? adapter.isBootOk() : false;
          for (const subRoot of roots) {
            if (!subRoot) { failures.push('多根布局的 subpackages 有空 root'); continue; }
            if (!fs.existsSync(path.join(root, subRoot, 'game.js'))) {
              failures.push(`多根布局的分包根 ${subRoot} 缺 game.js 入口`);
            }
            if (bootOk && (subpackageMode === 'ok' || subpackageMode === 'auto') &&
                !stats.subpackageNames.includes(subRoot)) {
              failures.push(`多根布局的 ${subRoot} 没有被 wx.loadSubpackage 挂载过`);
            }
          }
        } else {
          if (list.length !== 1) failures.push(`分包形态期望**有且仅有 1 个**分包，实际 ${list.length} 个: ${JSON.stringify(list)}`);
          const roots = list.map((item) => String((item && item.root) || '').replace(/\/$/, ''));
          if (roots[0] !== 'pack') failures.push(`分包 root 规范化后=${JSON.stringify(roots[0])}（期望 pack）`);
          const names = list.map((item) => String((item && item.name) || ''));
          if (names[0] !== 'pack') failures.push(`分包 name=${JSON.stringify(names[0])}（期望 pack）`);
        }
      }
      if (!multiRootArtifact && !fs.existsSync(path.join(root, 'pack-sub', 'game.js'))) {
        failures.push('分包形态缺少分包入口 pack-sub/game.js（微信要求 subpackages[0].root 目录下有 game.js，缺了开发者工具拒绝打开工程）');
      }
      if (packEntryError) failures.push(`分包入口 ${declaredSubpackageRoots[0] || 'pack-sub'}/game.js 不是可执行的 CommonJS: ${packEntryError}`);
      if (stats.subpackageLoads < 1) failures.push('分包形态没有调用过 wx.loadSubpackage（分包永远不会被挂载）');
      if (subpackageMode !== 'never' && subpackageMode !== 'silent' && !packMounted) {
        failures.push(`--subpackage ${subpackageMode} 下分包没有挂载成功（attempts=${packMountAttempts}）`);
      }
      // **首屏必须全在主包**：启动期间（标题画面上屏之前）的每一次 pack/ 读取都必须命中主包。
      // 被挂载门挡下的那几次就是"首屏清单漏列"的直接探针——漏了就是标题白屏 + 一片 onerror，
      // 而且这条是**本机唯一**抓得住漏列的地方（真机上表现为"首屏要等下载"）。
      if (packDeniedBeforeBoot > 0 && !wasmInPackRemote && !multiRootArtifact) {
        failures.push(`启动期间有 ${packDeniedBeforeBoot} 次 pack/ 读取被未挂载的分包挡下` +
          '（首屏清单 pack.json 漏列了首屏需要的资源——它本该被切到主包 mainpack/）');
      }
      else if (wasmInPackRemote && packDeniedBeforeBoot > packDeniedBeforeMount) {
        // 本形态**故意**让 boot 排在挂载之后（内核就在分包里），所以"启动期间被挡"是设计内的。
        // 这里改验它的等价物：被挡的读取必须**全部发生在挂载之前**——`denied_before_boot` 里若出现
        // 挂载之后的那部分，说明"等挂载"没有覆盖到某条路径，那才是真缺陷。
        failures.push(`挂载后仍有 ${packDeniedBeforeBoot - packDeniedBeforeMount} 次 pack/ 读取被挡下` +
          '（本形态要求"等分包"覆盖启动期的每一次 pack/ 读取）');
      }
      // 非首屏资源必须真的触发过挂载（否则"分包"只是个摆设，玩法场景的资源读不到）。
      if (driveNewGame && subpackageMode !== 'never' && stats.subpackageLoads < 1) {
        failures.push('--drive-new-game 进了玩法场景，却没有触发任何分包挂载');
      }
      // mainpack 路由必须真的生效：一次都没走主包 = 清单没读到或路由失效（那时首屏全靠分包）。
      // 多根布局（launcher 根有 bundle_plan.json）由计划表接管路由，form 变为 `bundle-roots`；
      // 这不代表清单没读到，所以两种形态都要接受。
      const firstScreenInfo = adapter.firstScreenInfo ? adapter.firstScreenInfo() : null;
      const planAtRoot = fs.existsSync(path.join(root, 'bundle_plan.json'));
      const multiRoot = !!planAtRoot && firstScreenInfo && firstScreenInfo.form === 'bundle-roots';
      if (!firstScreenInfo || (firstScreenInfo.form !== 'pack+pack-sub' && !multiRoot)) {
        failures.push(`适配层没有读到首屏清单 pack.json（form=${firstScreenInfo && firstScreenInfo.form}）`);
      } else if (multiRoot) {
        // 多根布局：路由依据是计划表，不再要求 pack.json 的 entries/主包读数。
        const bundleInfo = adapter.bundleInfo ? adapter.bundleInfo() : null;
        if (!bundleInfo || !bundleInfo.plan) {
          failures.push('多根布局没有读到 launcher 根的 bundle_plan.json');
        }
      } else {
        if (wasmInPackRemote) {
          // 第四形态：entries **按设计为空**（首屏资源在 CDN，包内没有 mainpack/ 可路由）。旧的
          // "首屏必须全在主包"换成这一形态的等价物：清单必须真的声明 pack 分包、且不许出现首屏条目
          // ——出现就说明打包脚本给错了清单（"半 remote 半分包"的产物正是要靠这几条抓出来）。
          // "首屏可用"本身仍由全局断言兜着（标题渲染、贴图零失败、帧数与像素读数）。
          const subpackageInfo = adapter.packInfo ? adapter.packInfo() : null;
          if (!subpackageInfo || !subpackageInfo.declared || subpackageInfo.name !== 'pack') {
            failures.push('本形态要求首屏清单声明 subpackage_root=pack（适配层必须据此去挂分包）' +
              `：declared=${subpackageInfo && subpackageInfo.declared} name=${JSON.stringify(subpackageInfo && subpackageInfo.name)}`);
          }
          if (firstScreenInfo.entries > 0) {
            failures.push(`本形态的 pack.json 不该有首屏条目（实际 ${firstScreenInfo.entries} 条：` +
              'remote 的首屏资源在 CDN，有条目就意味着本该走远端的资源被算进了包内路由）');
          }
        } else {
          if (!(firstScreenInfo.entries > 0)) failures.push('首屏清单是空的（首屏资源无从留在主包）');
          if (!(firstScreenInfo.mainpack_reads > 0)) {
            failures.push('没有任何一次读取走主包 mainpack/（首屏清单没生效，首屏会退化成等分包下载）');
          }
        }
      }
    } else {
      // full / remote 形态：pack/ 是主包里的普通目录，适配层**不应该**调用 wx.loadSubpackage
      // （调用只会在没有分包声明的包里产生假失败噪音）。game.json 里也不该残留 pack 分包声明
      // ——那会把微信的硬要求（root 下必须有入口 game.js）重新引进来。
      if (stats.subpackageLoads !== 0) failures.push(`pack 未声明为分包，但调用了 wx.loadSubpackage ${stats.subpackageLoads} 次（期望 0）`);
      try {
        const gameJson = JSON.parse(fs.readFileSync(gameJsonPath, 'utf8'));
        const declared = (gameJson.subpackages || gameJson.subPackages || []).map((item) => String(item && item.root || '').replace(/\/$/, ''));
        if (declared.includes('pack')) failures.push(`game.json 声明了 pack 分包但这一形态不该有（会引入分包入口要求）: ${gameJsonPath}`);
      } catch (error) {
        failures.push(`game.json 解析失败: ${String((error && error.message) || error)}`);
      }
    }
    // --- 分包状态机的行为断言（只对声明了分包的包有意义）。
    const packInfo = adapter.packInfo ? adapter.packInfo() : null;
    // 两个方向各自自证，缺一不可：
    //   --deny-code-file X  → 必须真的挡住过（否则用例空转，什么都没验证）；
    //   --expect-no-read X  → 必须**一次都没被读过**（否则说明适配层仍在依赖它，等于没修复）。
    for (const denied of denyCodeFiles) {
      const hits = deniedCodeReads.get(denied) || 0;
      if (expectNoReadFiles.includes(denied)) {
        if (hits > 0) {
          failures.push(`--expect-no-read ${denied}：适配层仍然读了它 ${hits} 次（这个文件在真机上是读不到的，` +
            '依赖它等于把功能绑在一个不可用的输入上）');
        }
      } else if (!hits) {
        failures.push(`--deny-code-file ${denied} 没有挡住任何一次读取（用例没有生效：适配层压根没读它）`);
      }
    }
    for (const name of expectNoReadFiles) {
      if (!denyCodeFiles.includes(name)) failures.push(`--expect-no-read ${name} 没有配套开启拒绝读（用例写错了）`);
    }
    if (declaredPackSubpackage && packInfo) {
      // **不变式**：宿主声明了 pack 分包 ⇒ 适配层必须真的去挂过。
      // declared && !attempted 是最危险的一种失败：判据说该挂、却一次都没挂，
      // 分包永远不会就绪，而屏幕/属性上都不会有提示（失败通道只挂在"挂载失败"上）。
      // 实测踩过：判据本身依赖了一个真机读不到的文件（game.json），于是这里静默为假。
      if (!packInfo.attempted) {
        failures.push('适配层判定声明了分包（declared=true）却一次都没调用 wx.loadSubpackage' +
          `（attempted=false, state=${packInfo.state}, name=${packInfo.name || '(空)'}）——分包永远不会就绪，且没有任何提示`);
      }
      if (!multiRootArtifact && packInfo.name !== 'pack') {
        failures.push(`适配层解析出的分包名=${JSON.stringify(packInfo.name)}（期望 pack，来自首屏清单 layout.subpackage_root）`);
      }
      if (subpackageMode === 'delay') {
        // 帧驱动的延迟挂载：挂载必须真的**等到**第 N 帧，而不是提前挂上。
        // 两个"挂载帧"读数不可直接对等，因为币种不同（内核搬进 pack/ 之后这一点才暴露）：
        //   · 宿主侧 `packMountFrame` 数的是**屏幕 tick**——内核在分包时挂载由 boot 之前那条
        //     独立驱动推进（主帧循环要等 boot settle 才起跑，见 pumpSubpackageDuringBoot）；
        //   · 适配侧 `packInfo.mount_frame` 取的是 `frameCount`，也就是**游戏帧**计数。
        // 内核在主包时两者同币种（挂载发生在跑帧期间），相等是有效证据；内核在分包时相等必然红，
        // 于是换成更直接的那一条：适配层记到的挂载帧必须是 0 —— 一帧游戏都还没跑分包就挂上了，
        // 这正好证明"boot 排在挂载之前"。要是它报 6，说明游戏循环在分包就绪前就起来了。
        if (wasmInPack) {
          if (packInfo.mount_frame !== 0) {
            failures.push(`--subpackage delay 且内核在 pack/ 下，适配层却把挂载记在第 ${packInfo.mount_frame} 游戏帧`
              + `（期望 0：那段时间游戏帧循环还没起跑，boot 正排在挂载后面）。宿主侧记的是第 ${packMountFrame} 个 tick。`);
          }
        } else if (packInfo.mount_frame !== packMountFrame) {
          failures.push(`挂载帧不一致：宿主记 ${packMountFrame}，适配层记 ${packInfo.mount_frame}`);
        }
        if (!(packMountFrame >= subpackageDelayFrames)) {
          failures.push(`--subpackage delay ${subpackageDelayFrames} 期望发起下载后至少过 ${subpackageDelayFrames} 个 tick 才挂载，实际第 ${packMountFrame} 个 tick`);
        }
        // 启动完成与挂载的**先后**，判据跟着 wasm 内核的位置变（两种形态验的是相反的一件事）：
        //   · 内核在主包（full / remote / 旧的分包形态）：验的是"首屏不等分包"——
        //     启动完成（标题画面已画出来）的那一刻，分包**还没挂上**；
        //   · 内核在分包（分包形态搬迁后）：验的是"boot 真的等了分包"——启动完成的那一刻
        //     分包**必须已经挂上**，否则 instantiate 读不到内核，实例化会撞上面那条代码包挂载门。
        // 两种情形下都刻意**不**用"挂载前有 pack/ 读取被门挡下"作证据：适配层的 fetchShim 与
        // Image.src 都会先 await 分包结算再去读，所以未挂载时根本不会发起读取——没有"被挡"
        // 恰恰说明等待逻辑生效了，反过来断言它反而是错的（第一版就写错了这条）。
        if (packMountedAtBootSettle === null) {
          failures.push('拿不到"启动完成时分包是否已挂载"的记录（启动 Promise 从未 settle）');
        } else if (wasmInPack) {
          if (!packMountedAtBootSettle) {
            failures.push(`--subpackage delay ${subpackageDelayFrames} 下启动在分包挂载之前就 settle 了，`
              + '而 wasm 内核就在 pack/ 里：那一步实例化读到的内核来自哪里？（适配层没有等分包）');
          }
        } else if (packMountedAtBootSettle) {
          failures.push(`--subpackage delay ${subpackageDelayFrames} 下分包在启动完成之前就挂上了` +
            '（首屏仍然在等分包，这条用例没有验证到"主包先出画面"）');
        }
        if (packDeniedBeforeBoot > 0 && !wasmInPackRemote && !multiRootArtifact) {
          failures.push(`启动期间有 ${packDeniedBeforeBoot} 次 pack/ 读取被未挂载的分包挡下（首屏清单漏列）`);
        }
        else if (wasmInPackRemote && packDeniedBeforeBoot > packDeniedBeforeMount) {
          // --subpackage delay + 第四形态：boot 本来就在等挂载，"启动期间被挡"是设计内的；
          // 该验的是"被挡的全部发生在挂载之前"（等分包必须覆盖启动期的每一次 pack/ 读取）。
          failures.push(`（--subpackage delay）挂载后仍有 ${packDeniedBeforeBoot - packDeniedBeforeMount} 次 ` +
            'pack/ 读取被挡下（本形态要求"等分包"覆盖启动期的每一次 pack/ 读取）');
        }
        // 进度条：真机上这是玩家唯一能看到的等待证据，必须真的消费了进度并画到画布上。
        if (!(packInfo.progress_events > 0)) {
          failures.push('--subpackage delay 下适配层没有消费任何 onProgressUpdate（进度条永远是 0%）');
        }
        const barText = drawnTexts.find((text) => text.includes('正在下载资源'));
        if (!barText) {
          failures.push(`--subpackage delay 下进度条文案没有画到画布上（画布上已有文本: ${drawnTexts.slice(0, 6).join(' | ') || '（无）'}`);
        }
      }
      if (packInfo.state === 'failed' || expectPackFailure) {
        // 失败必须**三重可见**，缺一条就等于"玩家看到黑屏、日志里什么都没有"：
        //   ① 属性（自动化/开发者工具可查）② 控制台 ③ 屏幕（真机上唯一可用的那条）。
        if (packInfo.state !== 'failed') failures.push(`--expect-pack-failure 下适配层分包状态=${packInfo.state}（期望 failed）`);
        if (adapter.getAttribute('data-rustlua-pack') !== 'failed') {
          failures.push(`分包失败没有落到 data-rustlua-pack 上（实际 ${adapter.getAttribute('data-rustlua-pack')}）`);
        }
        const packErrorLog = consoleErrors.find((line) => /分包/.test(String(line)));
        if (!packErrorLog) {
          failures.push(`分包失败没有 console.error（控制台上只有: ${consoleErrors.slice(0, 3).join(' | ') || '（无）'}）`);
        }
        const packBandText = drawnTexts.find((text) => text.includes('分包'));
        if (!packBandText) {
          failures.push(`分包失败没有画到屏幕上（真机上玩家只会看到画面缺素材却毫无提示）；画布上已有文本: ${drawnTexts.slice(0, 6).join(' | ') || '（无）'}`);
        }
        // 失败**能不能**掀翻启动，判据同样跟着 wasm 内核的位置变：
        //   · 内核在主包：分包只是"玩法场景的素材"，标题画面全在主包里，翻掉就等于把一次
        //     可自愈的下载失败变成黑屏 —— 必须 running/ok；
        //   · 内核在分包（分包形态搬迁后）：Lua 执行层就是没挂上的那个文件，boot **必然**失败，
        //     此时还期望 running 就是在要一个谎（实例化读不到内核，桥缺失会让 web-runtime 抛错）。
        //     这条用例改验"失败是可见且有解释的"：boot 判 failed + 上面那三条可见证据。
        if (wasmInPack) {
          if (bootState === 'running' || bootState === 'ok') {
            failures.push(`分包失败而 wasm 内核就在 pack/ 里，启动却报 ${bootState}：`
              + '实例化用的内核从哪来？（要么挂载门没挡住，要么适配层读的不是分包里那份）');
          }
        } else if (engineHostNoGl) {
          // B8：离线假宿主不给 GL ⇒ 没有帧所有者（旧 JS 世界已删），boot 标记不由任何人写。
          // 这一档的"标题必须照常出来"没有主体，如实记为环境限制（见 `engineHostNoGl` 处的说明）。
        } else if (bootState !== 'running' && bootState !== 'ok') {
          failures.push(`分包失败掀翻了启动（data-rustlua-boot=${bootState}）：首屏资源全在主包，标题必须照常出来`);
        }
        if (!wasmInPack && !engineHostNoGl) {
          if (!(drawn > 0)) failures.push(`分包失败下首屏没有画出任何内容（data-rustlua-drawn=${drawn}）`);
        }
      }
      if (subpackageMode === 'fail-once') {
        // 失败后必须能自愈：内核在主包时由下一次 pack/ 读取触发重试；内核在分包时由 boot 前那条
        // 自动重试触发（适配层的 ensurePackForBoot，用例里把冷却压到 0）。
        if (!(packMountAttempts >= 2)) {
          failures.push(`--subpackage fail-once 期望至少 2 次挂载尝试，实际 ${packMountAttempts} 次（失败变成了永久瘫痪）`);
        }
        if (!packMounted) failures.push('--subpackage fail-once 下重试没有成功挂载');
        // 内核在分包时这条用例真正的命题升级了：**首次下载失败不能把这一次启动打死**。
        // 重试挂上之后实例化才拿得到内核，启动必须照常进 running/ok；这里红就说明
        // boot 排在挂载之前这件事没成立（或重试没接上同一条 packReady）。
        if (wasmInPack && !engineHostNoGl && bootState !== 'running' && bootState !== 'ok') {
          failures.push(`--subpackage fail-once：分包第一次下载失败后重试已经挂上（mount_attempts=${packMountAttempts}），`
            + `启动却停在 ${bootState} —— 一次瞬时下载失败变成整局进不去，这条降级不能接受`);
        }
      }
      if (!expectPackFailure && subpackageMode !== 'never' && subpackageMode !== 'silent' && packMounted && packInfo.state !== 'ready') {
        failures.push(`分包已挂载但适配层状态=${packInfo.state}（期望 ready）`);
      }
      // 内核被分包挂载门挡下的次数，**成功用例里必须是 0**。这一条是"boot 排在挂载之后"的
      // 可机器检查形式：适配层要是没等分包就直接实例化，读取会在这里现形（并且拿一次假失败）。
      // 反过来，`--expect-pack-failure` / `never` 下它必然 > 0（那两个候选路径各撞一次门），
      // 那里它是期望结果，所以只在成功路径上断言。
      if (!expectPackFailure && subpackageMode !== 'never' && subpackageMode !== 'silent' && wasmDeniedBeforeMount > 0) {
        failures.push(`分包挂载前有 ${wasmDeniedBeforeMount} 次 wasm 内核读取被挡下：适配层在没有等分包结算` +
          '就去实例化内核（内核就在 pack/ 里，这一步在真机上只能失败）');
      }
    }
    // 包里每个 .js 都必须能按 **script（CommonJS）** 解析：小游戏运行时不支持 ES Module，
    // 顶层 `export` 会让启动直接失败（实测：WAGame.js:1 SyntaxError Unexpected token 'export'，
    // 来源是 wasm-bindgen --target web 的浏览器胶水）。用 vm.Script 而不是 require/import，
    // 因为它始终按脚本解析——`node --check` 会自动识别 ESM，反而检测不到这个问题。
    const scriptFiles = [];
    (function collect(dir) {
      for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
        const full = path.join(dir, entry.name);
        if (entry.isDirectory()) collect(full);
        else if (/\.js$/i.test(entry.name)) scriptFiles.push(full);
      }
    })(root);
    const nonCommonJs = [];
    for (const file of scriptFiles) {
      try {
        new vm.Script(fs.readFileSync(file, 'utf8'), { filename: file });
      } catch (error) {
        nonCommonJs.push(`${path.relative(root, file).replace(/\\/g, '/')} (${String((error && error.message) || error).split('\n')[0]})`);
      }
    }
    if (nonCommonJs.length) {
      failures.push(`以下脚本不是 CommonJS，微信运行时会在启动时报 Unexpected token 'export': ${nonCommonJs.join('; ')}`);
    }
    if (!mouseBridge.some((entry) => entry.startsWith('down:'))) failures.push(`触摸未派发 canvas mousedown（实际: ${JSON.stringify(mouseBridge)}）`);
    if (!mouseBridge.some((entry) => entry.startsWith('move:'))) failures.push(`触摸未派发 canvas mousemove（实际: ${JSON.stringify(mouseBridge)}）`);
    if (!mouseBridge.includes('up')) failures.push(`触摸未把 mouseup 派发到 window（实际: ${JSON.stringify(mouseBridge)}）`);
    if (!drawnEvents.includes('ArrowUp')) failures.push(`微信键盘事件未桥接（实际: ${JSON.stringify(drawnEvents)}）`);
    // 第 49 轮：字体注册要游戏真的启动去请求字体（瘦首包还必须先下到远端那一份）。
    // `--no-wasm` 下没有解释器、游戏不会启动，这条断言只会产出与契约无关的假失败
    // （实测 `字体未注册（fontFamily=null）`），所以整个跳过并在输出行里显式标注。
    if (!noWasm && !(expectPackFailure && packWasmSplit) && fontFamily !== 'WeChatHarnessFont') failures.push(`字体未注册（fontFamily=${fontFamily}）`);
    const fatalLogs = consoleErrors.filter((line) => /Lua runtime failed|startup failed|missing engine host API|traceback/i.test(String(line)));
    if (fatalLogs.length) failures.push(`运行期报错: ${fatalLogs.slice(0, 2).join(' | ')}`);

    // --- WP7-13：固定步时钟的权威必须**说清在哪一边** ---
    // 新产物：宿主 wasm 持有（`lua_bridge.rs`，内部是 `rustlua_infra::FixedTimeStep`）；
    // 旧产物：wasm 侧没有该导出，运行时退回 JS 累积器。**两种都允许**（旧产物仍要能跑），
    // 但"什么都不说"不允许——静默退回正是这次搬迁要消灭的东西，也是这类分叉最容易藏身的地方。
    const fixedClockLine = consoleLogs.concat(consoleWarns).find((line) =>
      /固定步时钟由宿主 wasm 持有|lua_fixed_frame 导出/.test(String(line)));
    // 只在宿主**真的跑起来**时才要求这条声明：`--no-wasm` 这类"预期启动失败"的用例
    // 根本走不到帧循环（wasm 都没有），也就没有"权威在哪一边"可言。
    const hostRanFrames = !bootOutcome.error && (bootState === 'running' || bootState === 'ok');
    if (hostRanFrames && !fixedClockLine) {
      failures.push('没有说明固定步时钟的权威在哪一边（既没有"由宿主 wasm 持有"，也没有"没有 lua_fixed_frame 导出"）');
    }

    // --- 远端证据：包内读不到（auto）或只留骨架（thin）时，重资源必须真的下载、校验、复用。
    if (remoteMode === 'auto' || remoteMode === 'thin') {
      const thin = remoteMode === 'thin';
      if (!remoteStats) {
        failures.push('适配层没有暴露远端统计');
      } else {
        if (remoteStats.remote < 1) failures.push(`没有从远端取得任何文件（remote=${remoteStats.remote}）`);
        if (remoteStats.remoteBytes < 1024) failures.push(`远端下载字节数异常偏小（remoteBytes=${remoteStats.remoteBytes}）`);
        if (remoteStats.checksumMismatch !== 0) failures.push(`校验和不符 ${remoteStats.checksumMismatch} 次`);
        // **第 51 轮**：远端形态下"下载了但**没校验**"必须是 0。钉这条不是锦上添花——第 49/50 轮实测过
        // 一整类缺陷：清单读取时机不对（读清单时远端配置还没加载 ⇒ latch）会让**所有**远端文件静默走
        // "未校验放行"（含被翻转一个字节的 `pack/project.toml`），而当时的读数上完全看不出来
        // （`checksumMismatch` 只记"校验了但内容不符"）。第 51 轮修掉根因后这里应为 0，且一旦回归必红。
        const unverifiedPositive = Number(remoteStats.checksumUnverified || 0);
        if (unverifiedPositive !== 0) {
          const samples = Array.isArray(remoteStats.unverifiedSamples) && remoteStats.unverifiedSamples.length
            ? `；样本=${remoteStats.unverifiedSamples.join(',')}`
            : '';
          failures.push(`有 ${unverifiedPositive} 个远端文件未校验就放行${samples}`);
        }
        if (remoteStats.verified < 1) failures.push('没有任何文件通过清单校验（校验没真正跑起来）');
        if (stats.cacheWrites < 1) failures.push('没有写入任何缓存文件');
        if (remoteStats.cache < 1) failures.push(`没有命中过缓存（cache=${remoteStats.cache}，说明每次读都重新下载）`);
        if (stats.remoteRequests !== remoteStats.remote) {
          failures.push(`HTTP 请求数(${stats.remoteRequests}) 与采用数(${remoteStats.remote}) 不一致（重复下载或统计失真）`);
        }
        if (remote.server && remote.server.requests.some((request) => request.status !== 200)) {
          failures.push('本地服务返回过非 200（请求路径不对）');
        }
        if (!thin && remoteStats.package !== 0) {
          failures.push(`包内读不到时不应记到包内来源（package=${remoteStats.package}）`);
        }
        if (thin) {
          // 瘦首包的核心契约：骨架走包内（证明"包内优先"不是口号），重资源才走远端。
          // 例外一：分包不可达的用例（`--subpackage never` / `--expect-pack-failure`）——骨架随
          // 分包一起取不到正是**被测的行为本身**；不加这个例外会让正确产物被判红（实测踩过）。
          // 例外二：内核入分包 + 重资源远端的第四形态（`wasmInPackRemote`）在 `never` 下同理。
          const packUnreachableByDesign = expectPackFailure || subpackageMode === 'never' || subpackageMode === 'silent';
          if (!packUnreachableByDesign && remoteStats.package < 1) {
            failures.push(`瘦首包应从包内读到骨架文件，实际 package=${remoteStats.package}`);
          }
          // 骨架在**代码包**里的名字要查改名映射：`.toml` 不在微信上传白名单内，构建期已改成
          // `project.toml.txt`（见 scripts/lib/code-package-rules.js）。这里刻意用磁盘事实去核实
          // "改名确实落地了"，所以查的是产物根目录，而不是经过真机模型的那条读取路径。
          for (const logical of ['project.toml', 'manifest.txt']) {
            const hosted = 'pack/' + hostNameOfLogical(logical);
            if (!fs.existsSync(path.join(root, hosted))) {
              failures.push(`瘦首包缺少骨架文件: ${hosted}（逻辑名 pack/${logical}）`);
            }
          }
          for (const heavy of ['pack/assets', 'pack/scenes', 'pack/scripts']) {
            if (fs.existsSync(path.join(root, heavy))) {
              failures.push(`瘦首包仍含重资源目录: ${heavy}（这个用例的前提不成立，等于没验证远端）`);
            }
          }
        }
      }
    }

    // WP10 微信侧接线门：wasm 核心必须实例化成功且 HostApi 已挂到 __RUSTLUA_HOST_API
    //（wasm-bridge 返回 glue → adapter new HostApi(...) → window.__RUSTLUA_HOST_API）。
    // 这是"批次 A 在微信侧落地"的直接证据：缺了它微信端 app/clock 等仍是 missing 代理。
    // `--no-wasm` 反转这条门，但**反转的是判据、不是方向**：宿主没有可用的 WXWebAssembly 时
    // 诊断必须如实报 `no-webassembly`，而启动必须失败（WP10 之后 wasm 就是 Lua 执行层，
    // fengari 时代"clock 走 Lua 兜底、boot 照常成功"那条降级契约已不存在——没有解释器就没有兜底）。
    // 曾经这里断言"boot 照常成功 + 适配层报告 __RUSTLUA_HOST_API 未接线"，前者与新现实相反、
    // 后者依赖 Lua 真的跑过（wasm 缺失时 Lua 一帧都没跑，那句警告无从产生）。
    const wasmDiag = (adapter && adapter.diag) ? adapter.diag().wasm : null;
    if (noWasm) {
      if (!wasmDiag || !wasmDiag.status || wasmDiag.status === 'ok') {
        failures.push('--no-wasm 下 wasm 不应实例化成功（status=' + (wasmDiag ? wasmDiag.status : 'no-diag')
          + '），"宿主桥不可用"的形态没被模拟出来');
      }
      if (wasmDiag && wasmDiag.luaBridge) {
        failures.push('--no-wasm 下 __RUSTLUA_LUA_BRIDGE 不该被挂上（实际 luaBridge=' + wasmDiag.luaBridge
          + '）：那意味着存在第二条 Lua 通道，本用例的"响亮失败"前提不成立');
      }
    } else if (expectPackFailure && wasmInPack) {
      // 这条门换向，但换的是**判据**不是方向：分包永远挂不上而内核就在 pack/ 里，实例化必须失败，
      // 而且必须失败在"读不到那个路径"上。只看 status 非 ok 是不够的——它可能因为完全无关的原因
      // 失败（桥没复制、facade 装歪了、上传白名单拒了后缀），那样这条用例就什么都没验证，还会把
      // 真bug 洗成"预期失败"。所以要求失败原因里点名 pack/game_web_bg.wasm。
      if (!wasmDiag || wasmDiag.status === 'ok') {
        failures.push('--expect-pack-failure 且 wasm 内核在 pack/ 下实例化却 status='
          + (wasmDiag ? wasmDiag.status : 'no-diag') + '（分包一个字节都没挂上，内核是从哪读到的？）');
      } else {
        const kernelReason = String(wasmDiag.detail || '') + ' ' + JSON.stringify(wasmDiag.attempts || []);
        if (!/pack(?:-wasm)?\/game_web_bg\.wasm/.test(kernelReason)) {
          failures.push(`分包失败用例里 wasm 实例化的失败原因没有点名 pack/game_web_bg.wasm（status=${wasmDiag.status}`
            + ` detail=${String(wasmDiag.detail || '').slice(0, 160)} attempts=${kernelReason.slice(0, 220)}）：`
            + '它失败在别处，这条用例的因果没成立');
        }
      }
    } else if (!wasmDiag || wasmDiag.status !== 'ok' || wasmDiag.hostApi !== 'ok') {
      failures.push('WP10 wasm 宿主桥未就绪（status=' + (wasmDiag ? wasmDiag.status : 'no-diag')
        + ' hostApi=' + (wasmDiag ? wasmDiag.hostApi : 'no-diag') + '）：微信侧 __RUSTLUA_HOST_API 接线未生效');
    } else if (wasmDiag.channel !== 'path-instantiate') {
      // 通道判据：宿主是 WXWebAssembly 时**必须**走代码包路径那条异步通道（小游戏文档里
      // 只有它）。走成 bytes-sync 只可能发生在 harness 的 WXWebAssembly 被换回完整
      // WebAssembly 之后——那正是"本机全绿、开发者工具里起不来"的成因，所以把它钉死。
      failures.push(`wasm 实例化用的通道是 ${wasmDiag.channel}（期望 path-instantiate）：`
        + '宿主只提供 instantiate(代码包路径, imports)，字节通道在真机上不存在');
    } else if (wasmDiag.facade === 'host-standard' || !wasmDiag.facade) {
      // 域名判据（与上面通道判据同一类）：harness 已把标准 `WebAssembly` 全局摘掉，所以胶水
      // 求值期读的必须是 wasm-bridge 转发出来的 facade。这里看到 `host-standard`（或缺失）
      // 只可能是"标准全局其实还在"——那条路径在开发者工具里必崩（实测 2026-10-03 的
      // `glue-missing / WebAssembly is not defined`），本机绿也就成了假绿。
      failures.push('wasm 的 WebAssembly 域名来自宿主标准全局（facade=' + (wasmDiag.facade || 'none')
        + '），但 harness 已把它摘掉以复刻开发者工具形态：说明 facade 转发这条路径没被真的走到');
    }

    console.error = originalError;
    if (failures.length) {
      stats.consoleErrors = consoleErrors;
      restoreRemoteConfig();
      if (remote.server) await remote.server.close();
      fail(`微信小游戏运行验证失败:\n  - ${failures.join('\n  - ')}\n控制台错误: ${consoleErrors.slice(0, 5).join(' | ') || '（无）'}`);
    }
    restoreRemoteConfig();
    if (remote.server) await remote.server.close();
    const remoteEvidence = (remoteMode === 'auto' || remoteMode === 'thin') && remoteStats
      ? ` remote_downloads=${remoteStats.remote} remote_bytes=${remoteStats.remoteBytes} verified=${remoteStats.verified} checksum_unverified=${remoteStats.checksumUnverified || 0} cache_hits=${remoteStats.cache} package_reads=${remoteStats.package} http_requests=${stats.remoteRequests}`
      : '';
    // 分包证据行：这几个数（挂载次数 / 挂载帧 / 挂载前被挡下的素材读取 / 挂载前被挡下的**内核**读取）
    // 是"主包 + 分包"这套形态在本机唯一可查的形态证据，缺了它们输出行就只剩一句"跑起来了"。
    // 内核那条单独计数：它量的是一句相反的话——"boot 有没有等分包"，而素材那条量的是
    // "首屏清单有没有漏列首屏资源"，混在一个计数器里两条判据就都读不出来了。
    const finalPackInfo = adapter.packInfo ? adapter.packInfo() : null;
    const uploadEvidence = ` upload=${uploadedStats().uploaded} upload_denied=${codeReadDenied}` +
      ` font=${noWasm ? 'skipped(no-wasm)' : (stats.fontLoaded ? 'ok' : (stats.fontMissing ? 'missing' : (stats.fontBadMagic ? 'bad-magic' : 'not-requested')))}`;
    const subpackageEvidence = declaredPackSubpackage && finalPackInfo
      ? ` subpackage=pack-sub subpackage_loads=${stats.subpackageLoads} pack_state=${finalPackInfo.state}` +
        ` mount_frame=${packMountFrame} denied_before_mount=${packDeniedBeforeMount} denied_before_boot=${packDeniedBeforeBoot}` +
        ` wasm_denied_before_mount=${wasmDeniedBeforeMount}` +
        ` progress_events=${finalPackInfo.progress_events} mainpack_reads=${(adapter.firstScreenInfo ? adapter.firstScreenInfo().mainpack_reads : 0)}` +
        ` entry=${packEntryError ? 'FAIL' : 'ok'}` +
        ` loading_bar=${drawnTexts.some((text) => text.includes('正在下载资源')) ? 'ok' : 'none'}`
      : ` subpackage=none subpackage_loads=${stats.subpackageLoads}`;
    // 引擎画布探针是**异步**落位的（适配层故意不 await 它，免得拖住启动）⇒ 打自报前等它一次，
    // 否则读数字段会停在 `off`/空，看起来像"没接线"。异常已在适配层转成 `failed`，这里不再抛。
    if (typeof globalThis.__RUSTLUA_ENGINE_PROBE === 'function') {
      try { await globalThis.__RUSTLUA_ENGINE_PROBE(); } catch (error) { /* 见适配层 failed 分支 */ }
    }
    // 引擎宿主同样异步落位（建 wgpu 栈），打自报前等它一次。离线假宿主没有 GL ⇒ 期望就是
    // `failed`（GPU 档）或 `unavailable`（默认档）；`running` 只能由真机/带 GL 的宿主给出。
    // **入口名必须与开关名不同**（开关 `__RUSTLUA_ENGINE_HOST`、入口 `…_READY`）：第一版复用同名，
    // 适配层加载时把开关置的 `true` 覆盖成函数 ⇒ 开关永远读成 off（差分实验抓到的那个现象）。
    if (typeof globalThis.__RUSTLUA_ENGINE_HOST_READY === 'function') {
      try { await globalThis.__RUSTLUA_ENGINE_HOST_READY(); } catch (error) { /* 见适配层 failed 分支 */ }
    }
    console.log(`wechat_minigame_harness_ok ${envLimitedEvidence ? envLimitedEvidence + ' ' : ''}path_style=${wxPathStyle} read_strategy=${readStrategy} frames=${stats.frames} draw_ops=${stats.drawOps} draws_per_frame=${perFrameDraws.length > 0 ? perFrameDraws[0] : 0} drawn=${drawn} ui_elements=${uiElements} prefab_text=${adapter.getAttribute('data-rustlua-prefab-text') || 'none'} prefab_slice=${adapter.getAttribute('data-rustlua-prefab-slice') || 'none'} pack_reads=${stats.packReads} images=${stats.imagesLoaded} branding_images=${stats.brandingImageFailures} binary=${binaryProbe} audio_ctx=${stats.audioCreated} audio_played=${stats.audioPlayed} audio_srcs=${JSON.stringify(stats.audioSrcs.slice(0, 8))}${uploadEvidence}${subpackageEvidence} read_strategies=main:${strategies.main || 'none'}/pack:${strategies.pack || 'none'} font=${fontFamily} boot=${bootState} world=${JSON.stringify(worldSummary.replace(/\s+/g, ' '))} move=${JSON.stringify(moveEvidence)} touch_stick=${JSON.stringify(touchStickEvidence)} attack=${JSON.stringify(attackEvidence)} bag=${JSON.stringify(bagEvidence)} action_disk=${JSON.stringify(actionDiskEvidence)} help_page=${JSON.stringify(helpPageEvidence)} depth_order=${JSON.stringify(depthOrderEvidence)} foreground_order=${JSON.stringify(foregroundOrderEvidence)} ui_layer_order=${JSON.stringify(uiLayerOrderEvidence)} save_persist=${JSON.stringify(savePersistEvidence)} stick_key=w key_bridge=ArrowUp exemption_probe=${exemptionProbe} engine_probe=${adapter.getAttribute('data-rustlua-engine-probe') || 'none'} engine_probe_reason=${JSON.stringify(String((((adapter.diag && adapter.diag()) || {}).engine_probe || {}).reason || '').slice(0, 200))} engine_host=${((adapter.diag && adapter.diag()) || {}).engine_host ? String((((adapter.diag() || {}).engine_host) || {}).status || 'none') : 'none'} timing=${JSON.stringify(String(adapter.getAttribute('data-rustlua-timing') || 'none'))} engine_host_source=${String((((adapter.diag && adapter.diag()) || {}).engine_host || {}).source || 'none')} engine_host_frames=${Number((((adapter.diag && adapter.diag()) || {}).engine_host || {}).frames || 0)} engine_host_presented=${Number((((adapter.diag && adapter.diag()) || {}).engine_host || {}).presented || 0)} engine_host_steps=${Number((((adapter.diag && adapter.diag()) || {}).engine_host || {}).steps || 0)} engine_host_reason=${JSON.stringify(String((((adapter.diag && adapter.diag()) || {}).engine_host || {}).reason || '').slice(0, 200))} engine_host_abi=${String((((adapter.diag && adapter.diag()) || {}).engine_host || {}).abi || 'none')} engine_host_tick=${String((((adapter.diag && adapter.diag()) || {}).engine_host || {}).tick || 'none')} engine_host_tick_conflict=${((((adapter.diag && adapter.diag()) || {}).engine_host || {}).tick_conflict) ? 'yes' : 'no'} engine_host_sim_steps=${Number((((adapter.diag && adapter.diag()) || {}).engine_host || {}).sim_steps || 0)} engine_host_runtime_fixed_frames=${Number((((adapter.diag && adapter.diag()) || {}).engine_host || {}).runtime_fixed_frames || 0)} engine_host_runtime_run_steps=${Number((((adapter.diag && adapter.diag()) || {}).engine_host || {}).runtime_run_steps || 0)} engine_host_runtime_input_frames=${Number((((adapter.diag && adapter.diag()) || {}).engine_host || {}).runtime_input_frames || 0)} export_readout=${JSON.stringify(String(adapter.getAttribute('data-rustlua-export') || 'none'))} engine_host_input_applied=${Number((((adapter.diag && adapter.diag()) || {}).engine_host || {}).input_applied || 0)} ${contractEvidence || 'api_contract=not-requested'} wasm=${wasmDiag ? (wasmDiag.status + ':' + wasmDiag.hostApi + ':' + (wasmDiag.channel || 'none') + ':' + (wasmDiag.facade || 'none')) : 'no-diag'} eh_probe=${wasmDiag && wasmDiag.ehProbe ? String(wasmDiag.ehProbe).replace(/^eh_probe=/, '').split(/[（[ ]/)[0] : 'not-attempted'}${remoteEvidence}`);
    return 0;
  }).catch((error) => {
    console.error = originalError;
    restoreRemoteConfig();
    fail(`启动失败: ${(error && error.stack) || error}\n控制台错误: ${consoleErrors.slice(0, 5).join(' | ') || '（无）'}`);
  });
}

function fail(message) {
  process.stderr.write(String(message) + '\n');
  process.exit(1);
}

Promise.resolve(main(process.argv.slice(2))).then((code) => {
  process.exit(typeof code === 'number' ? code : 0);
}).catch((error) => {
  fail(String((error && error.stack) || error));
});
