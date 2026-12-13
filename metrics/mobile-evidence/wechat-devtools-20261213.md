# 微信开发者工具模拟器运行时证据（2026-12-13）

- 产物：`examples/game_api/builds/wechat-minigame/launcher`（subpackage 形态，主包 912 KB / 分包 10,267 KB / 总计 11,179 KB）
- 构建：`package.ps1 -ProjectRoot examples/game_api -Platform wechat-minigame -SkipBuild -WechatAppId wx7091f1cf872130bb`
  （`assetc` 容器 + `pack/` 首屏 + `pack-sub/` 分包 + `pack-wasm/` 内核）
- 静态/离线校验：`verify-wechat-minigame.ps1 -BundleRoot …\launcher` → `wechat_minigame_package_ok files=14 runtime=env-limited:no-webgl2 …`
- 发布清单：`release-manifest.json` 34 个产物逐文件 SHA256、`pack_manifest=present`、`sbom=present`、`licenses=present`

## 真实开发者工具

- 版本：微信开发者工具 **2.02.2608070**（Electron 36.6.0 / Chrome 136）
- AppID：`wx7091f1cf872130bb`（`-WechatAppId` 注入）
- 模拟器：iPhone 12/13 (Pro) 预设，libVersion 2.32.3
- 打开方式：`cli.bat open --project …\launcher --port 9420`（IDE 服务端口由本地 `enableServicePort=true` 开启）
- 编译日志：`…\WeappLog\logs\2026-12-13-19-51-11-390.log`
  - `[CompileBackendManager] getGameEntrance`（19:52:02）
  - `[CompileBackendManager] getGameSubpackage`（19:52:04）
  - 无编译错误；模拟器随后渲染游戏

## 读数

| 项 | 证据 |
|---|---|
| boot / 首屏 | 截图 `artifacts/logs/wechat/devtools-game-final3-20261213.png`（sha256 `33fac7…`），显示 `RustLua API Showcase` 17 场景 / 65 能力卡片 |
| 输入 + 场景切换 | 截图 `artifacts/logs/wechat/devtools-game-input-20261213-2000.png`（sha256 `cf560c…`）：点击模拟器后 `DOWN/DOWN/ENTER` 进入 `2D Core` 实验，显示 steps、sprite 网格、API 调用与 `transform` 读数 |
| 内核 | `pack-wasm/game_web_bg.wasm` sha256 `ac08f1afe26ba505928f8cc6e03fd07cf3329023a3298a0d8186e32dd5eb17d5`（重建前后未变） |
| 发布清单 | `release-manifest.json` sha256 `9941d9fa29885673a33b4ef05dffeb114c8b45ceb660894b1384527750849b73` |
| 聚合报告 | `artifacts/logs/wechat/devtools-runtime-20261213-195620.json` |

## 2026-12-13 23:12 收尾复验（同一份本机 DevTools）

- 入口：`cli open --project …\launcher --port 9420` 后 `cli auto --project … --port 9420`；模拟器为
  iPhone 12/13 (Pro) 预设、libVersion 2.32.3。
- boot：截图 `artifacts/logs/wechat/devtools-menu2-20261213-2305.png`
  （sha256 `46e18aa94fe31b49c0a37eb7943376cb8740de9b4134008aceff2ca92a27e28a`），
  显示 `RustLua API Showcase`（17 scenes / 15 labs / 65 capabilities）。
- 输入 + 场景切换：在模拟器里点击 `2D Core` 卡片后截图
  `artifacts/logs/wechat/devtools-verify-input-20261213-2312.png`
  （sha256 `7dd9ad656fb7e5f65914ef43eaa7e17153794eae44b933d47662f44e253d8f3b`），
  显示 10 条 STEP、sprite 网格、API/CALL/READ 与 `transform` 读数；同一份 wasm。
- Console：截图 `artifacts/logs/wechat/devtools-console-20261213-2325.png`
  （sha256 `ed5cba162e02818a9ee02d2cbfb0119d2c25ef02c3c5ff468b4469931e9e3989`），
  读数 `81 messages / 74 user messages / 0 errors / 8 warnings`。可见 warning 包括
  `WebGL INVALID_ENUM: bindTexture: invalid target` 与 `wechat-adapter` 读取
  `pack/resources.meta` 失败后的子包路由回落；它们未阻断 boot/场景切换/绘制，也不被写成已修复。
- 聚合报告：`artifacts/logs/wechat/devtools-runtime-20261213-2312.json`；
  wasm 仍为 `ac08f1afe26ba505928f8cc6e03fd07cf3329023a3298a0d8186e32dd5eb17d5`。
- 边界：这是 DevTools 模拟器 E2 复验，不是物理真机；触摸事件、真机存档/音频路由、设备 GPU/性能
  与真机分包配额仍未验证。

## 验收口径与边界

按用户 2026-12-13 的裁定，本项采用 **微信开发者工具模拟器**作为验收口径，因此
`metrics/mobile-evidence.json` 的 wechat 条目为：

- `status: ok`
- `scope: devtools-simulator`
- `device: WeChat DevTools 2.02.2608070 simulator (iPhone 12/13 Pro preset)`
- `wechat_version: 2.02.2608070 / 基础库 2.32.3`
- `bundle_sha256` 与 `runtime_report` 指向本轮 wasm 与聚合报告

**这不是物理真机证据**：触摸事件、真机存档/音频路由、设备 GPU/性能、真机分包加载配额
仍未验证，已写进 `known_limits`。若后续需要真机口径，用 DevTools 的“真机调试”生成二维码，
手机扫码后补 `device=真实机型` 与对应 `runtime_report` 即可，不需要改本条的机器门结构。
