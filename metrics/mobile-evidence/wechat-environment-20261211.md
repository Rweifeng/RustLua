# 微信运行时证据环境探针（2026-12-11）

- 微信开发者工具常见安装路径：`C:\Program Files (x86)\Tencent\微信web开发者工具` = 不存在；`C:\Program Files\Tencent\微信web开发者工具` = 不存在。
- 当前可用证据：`examples/game_api/builds/wechat-minigame/launcher` 的静态发布闭包与 Node harness；完整门日志见 `artifacts/logs/quality/verify-20261210-234430.log`。
- 未取得：真机/开发者工具上的 boot、场景切换、输入、绘制与存档运行时报告。
- 结论：`metrics/mobile-evidence.json` 的 wechat 保持 `blocked`，复核期 2027-03-31。
