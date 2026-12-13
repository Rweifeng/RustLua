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

## 边界（为什么登记仍为 blocked）

这是 **DevTools 模拟器**，不是物理手机：触摸事件、真机存档/音频路由、设备 GPU/性能、
真机分包加载配额都没有在本轮验证。`metrics/mobile-evidence.json` 的 wechat 条目因此
保留 `status=blocked`，但 `reason` 与 `evidence` 已更新为“模拟器已过、真机待补”。
要翻成 `ok`，需要把 `required_evidence` 的 `device` 换成真实手机型号，并补
`os`/`wechat_version`/`bundle_sha256`/`runtime_report` 四项真机读数。
