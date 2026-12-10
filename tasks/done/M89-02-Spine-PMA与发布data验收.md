# 任务：Spine PMA 与发布 data 正确性

- 任务 ID：M89-02
- 状态：代码、完整仓库门与静态发布链已验收；微信真机 runtime 与硬件 WebGL2 证据单列未验
- 关联里程碑：M89（生产缺口收口）
- 创建日期：2026-12-09

## 目标

解决真实项目已经登记的两项发布阻塞：Spine PMA 绘制不能被静默跳过，以及发布包缺少工程声明的 `data/` 目录。

## 方案声明

先做两个可独立验收的最小切片：

1. Spine：沿用现有 `SpineDraw` blend 信息，先补 PMA 的 `One / OneMinusSrcAlpha` 管线状态；Multiply/Screen 保持单独能力边界，不在同一修改里伪装支持。用已有 spike 素材和离屏像素门证明 draw 不再进入 `dropped_draws`。
2. 发布：确认 `data/` 是只读发布资源还是玩家数据目录，选择一个契约并同步 `assetc`、发布脚本、docs/26/50；加入 `data.load` 的干净目录冒烟，覆盖普通 PC 包和 Web/微信清单行为。

## 影响文件

- `engine/crates/rustlua-gpu/src/renderer/world_sprite.rs` 及 Spine blend/pipeline 相关模块
- `engine/crates/rustlua-gpu/src/renderer/tests/`、`tools/spine-spike/` 的既有 golden 入口
- `engine/crates/assetc/src/package.rs`
- `scripts/build/package/`、`docs/26-assetc-and-publish.md`、`docs/50-发布包与用户数据目录.md`
- `examples/game_api/data/` 或对应 fixture、发布验收脚本

## 风险

- PMA 混合公式会改变既有 Spine 素材像素，必须以 PMA/straight alpha golden 分开对照。
- `data/` 契约若与玩家存档目录混淆会造成发布包写入错误；先查现有 `data.load`、`data.save` 和用户数据根实现，再决定目录归属。
- Web/微信有独立资源路由；PC 验收通过不代表三宿主都通过。

## 验收方式

- PMA/straight alpha 离屏 golden；`dropped_draws=0`；wasm32 编译。
- `package.ps1 -ProjectRoot examples/game_api -SelfTest` 在干净目录读取 `data/`。
- WebGL/微信静态清单检查，不能把受限浏览器 GPU 证据写成通过。
- `cargo fmt --all -- --check`、相关测试、`cargo clippy`、文档门。

## 实现记录

- 新增 PMA `One / OneMinusSrcAlpha` 混合状态及原生/HDR 世界 Sprite 管线；Spine PMA draw 不再静默 dropped。
- 热重载同步重建 PMA 管线，保证覆盖 shader 后构造路径一致。
- `assetc package` 将 `data/` 作为只读工程数据复制到目录形态发布包；分组形态复用该入口，manifest 也包含 `data/*`。
- 示例工程已存在 `data/cache_demo.json` / `data/demo_items.json`，文档补充 `data/` 发布契约。

## 验收证据

- [x] `cargo test -p rustlua-gpu --lib pma_spine_frame_matches_straight_alpha_and_executes_world_sprite_pass -- --test-threads=1` 通过（PMA 离屏提交 1 个 draw，`dropped_draws=0`；与等价 straight-alpha 路径中心像素相差 ≤2 LSB，错误套用 straight blend 的负对照红通道至少低 16）
- [x] `cargo test -p rustlua-gpu --lib fixed_builtin_shaders_match_construction_after_preprocessing` 通过
- [x] `cargo test -p assetc package_copies_data_directory_into_release_output` 通过
- [x] `cargo test -p assetc bundle_report_matches_container` 通过，单容器可读回 `data/cache_demo.json`
- [x] `cargo check -p rustlua-gpu -p assetc` 通过
- [x] workspace Clippy 与文档门通过
- [x] `package.ps1 -ProjectRoot examples/game_api -SelfTest` 通过：grouped 包 117 entries，干净目录 `game --check` 通过，data 进入 core 容器
- [x] WebGL 与微信静态产物重新构建；WebGL `verify-webgl-bundle` 闭环通过、浏览器契约 `webgl2=true`（ANGLE Basic Render Driver），微信 `verify-wechat-minigame -SkipRuntime` 闭环通过；两者新计划均将 data 文件归入 core
- [x] 最新 `verify.ps1 -Quick` 退出 0（PARTIAL，日志 `verify-20261209-210653.log`）；文档门与 `git diff --check` 通过
- [x] `RUSTLUA_REQUIRE_GPU=1 cargo test -p rustlua-gpu --lib -- --test-threads=1` 通过，337 passed / 0 failed / 0 ignored，WARP 用时 4937.32 s（进程码 0）；PMA 像素 golden 包含在全量 suite
- [x] 完整 `scripts/verify/verify.ps1` 退出 0；workspace 测试、debug build、GUI smoke 43/43、性能基线 37/37 均通过；总门报告 `unverified: skipped=0 blocked_lines=5`，本地 hooks 因缺 `sh` 明确 BLOCKED

## 未完成项 / 已知限制

- PMA + Additive 需要独立的 `One / One` 混合变体，当前明确拒绝并计入 dropped；Multiply/Screen 同样不支持。不在本切片伪装实现。
- PMA 真机与浏览器像素证据需独立记录。
- 发布脚本干净目录冒烟已通过（grouped 包含 117 条目，PC `game --check` 通过）。
- 完整 GPU suite 在单线程 + `RUSTLUA_REQUIRE_GPU=1` 下 337/337 通过；默认并行执行曾因 WARP 进程码 2173 异常退出，建议后续在总门里将此 GPU suite 单线程化或设定受控线程上限，避免 CI/本机资源争用。
- WebGL 与微信新包已重建；微信 runtime harness 按 `-SkipRuntime` 未跑，真机证据缺失。WebGL bundle 在 headless Edge/ANGLE 软件适配器验证 WASM boot、API、页面身份与静态闭包通过；出现 `glTexStorage3D` 能力不足，且 JS 世界专属场景读数因引擎宿主接管而按设计跳过，不据此宣称真硬件 GPU/完整玩法通过。
- Multiply/Screen 仍不支持；PMA 尚无真机/浏览器逐像素 golden。

## 归档记录

- 2026-12-10：代码、完整仓库门与 PC/WebGL/微信静态发布链均已验收，移入 `tasks/done/`。
- 保留限制：微信真机 runtime、硬件 WebGL2 与 PMA 真机/浏览器像素证据继续由 M90 平台证据任务跟踪。
