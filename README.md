# RustLua

> **项目定位**：AI 驱动开发的游戏引擎——① AI 驱动完善引擎底座；② 编辑器中由 AI 驱动实现从 0 到 1 的游戏内容生产。两条主线以可证伪探针与确定性质量门闭环，详见 [docs/92](docs/92-AI驱动开发定位与两条主线.md)。

Rust 写的游戏引擎 + Lua 玩法脚本运行时，配套一个可视化编辑器、一个资源打包器（assetc）、
一个 Windows 桌面 / Android 游戏运行器，以及引擎 API 活文档（`examples/game_api`）。

- **引擎**：Rust 负责渲染（wgpu）、ECS、物理（rapier）、输入、音频、字体与资源；玩法规则全部用 Lua。
- **编辑**：`editor` 提供场景/层级/Inspector、Tilemap 与 2D Animation 编辑、Play 预览、资源面板与发布；
  场景里的变换与相机各只有**一个**组件名——`Transform` 与 `Camera`。
- **发布**：`scripts/build/package.ps1` 产 PC / WebGL / 微信小游戏，`scripts/build/package-android.ps1` 产 Android APK；`scripts/build/package-engine.ps1`
  产免安装的编辑器绿色版（含便携模式，不写 `%APPDATA%`）。PC 与引擎包由 `v*` tag 触发
  `.github/workflows/release.yml` 构建、签名（有证书时）、生成 SBOM 与 `SHA256SUMS.txt` 并上传 Release；
  tag 不干净/版本不一致即阻断，见 [docs/69](docs/69-发布与供应链安全.md)。
- **验证**：`scripts/verify/verify.ps1` 是唯一总门——文档门、工具链锁定、cargo 三件套、
  `game --check`/`editor --check`、编辑器性能基线（含 p95 毫秒预算门）与 GUI smoke
  （`-Mvp` 只追加干净目录发布自测；jhyt 的 81 个 headless 样例已随工程迁出删除）；
  `-Security` 追加 `cargo-audit`/`cargo-deny`/fork 同步/SBOM 供应链门（工具或网络缺失是 BLOCKED，不是通过）。

## 仓库布局

| 目录 | 内容 |
|---|---|
| `engine/` | Rust workspace：`crates/engine`（运行时）、`editor`、`game`（桌面运行器）、`assetc`（打包/校验）、`game_web`（WebGL 宿主） |
| `examples/game_api` | 仓库唯一的样板工程（引擎 API 活文档）：每个 Lua API 都有一处**可运行**演示，另有 64 条能力的能力图谱（[docs/81](docs/81-game_api-3.0-能力图谱.md)），覆盖度由 `host::sample_project` 的 16 条门守 |
| `plugins/` | 平台模板：`webgl/`（共用 `web-runtime.js` + 契约页）、`wechat-minigame/`（适配层与分包路由）、`android/`（NativeActivity 与 Gradle 模板） |
| `scripts/` | 质量门与发布脚本，按功能分层：`verify/verify.ps1`（总门）、`verify/check-docs.ps1`（文档门）、`verify/check-security.ps1`（供应链门）、`build/package.ps1`（发布）、`build/package-engine.ps1`（绿色版）、`release/`（SBOM/签名/notes/工具版本）、`metrics/`（覆盖率/cfg/趋势/编译/体积测量）、`test/test-bundle.ps1`（本地试玩产物）；完整索引见 [scripts/README.md](scripts/README.md) |
| `tasks/` | 任务生命周期：`plan/`（在途工作包，含 P2 发布与安全工程）、`done/`（已归档） |
| `docs/` | 引擎能力、技术决策、质量门与发布契约（索引见 [docs/README.md](docs/README.md)） |
| `metrics/` | P4 度量底座：`policy.json`（阈值）、`allowlist.json`（到期制豁免）、`inventory/cfg-sites.json`（cfg 清单）、`wasm-cells.json`/`wasm-evidence.json`（wasm 覆盖声明）、`promotion.json`（平台矩阵档位）、`baselines/`（人工确认基线）、`history/`（事实源 JSONL）；派生库在 `artifacts/metrics/`（忽略） |
| `artifacts/` | 生成物：发布包、质量门日志（`artifacts/logs/`），已被 `.gitignore` 忽略 |
| `baselines/` | 本地基线快照（WP0 性能阶梯、engine 对外符号面基准），整体被 `.gitignore` 忽略，供 `verify.ps1 -Benchmarks` 做"这一次 vs 上一次"的对比；位置可用 `RUSTLUA_BASELINES_DIR` 改，可比性裁定见 `baselines/README.md` |

## 快速开始

```powershell
# 构建
cd engine
cargo build --workspace

# 跑 Demo（编辑器 / 桌面运行器）
cargo run -p editor -- --project ..\examples\game_api
cargo run -p game   -- --project ..\examples\game_api

# 只做数据与工程校验（无需 GPU，适合 CI）
cargo run -p game   -- --project ..\examples\game_api --check
cargo run -p editor -- --project ..\examples\game_api --check
```

## 平台与发布

下表命令省略公共前缀 `powershell -NoProfile -ExecutionPolicy Bypass -File`：

| 平台 | 命令 | 现状 |
|---|---|---|
| PC | `scripts\build\package.ps1 -ProjectRoot examples/game_api` | 干净目录可运行、`pack/` 只读、存档与设置写用户数据目录（`-SelfTest` 每次复核） |
| WebGL | 加 `-Platform webgl` | **产物层 + 浏览器契约门（2026-11-02 复测）**：`verify-webgl-bundle.ps1` 在无头 Edge 里起 `game_api` 的发布包，`boot=ok`、`missing_host_api=0`、`draws=3 tris=2582`；`verify-webgl.ps1` 的浏览器契约检查 `webgl2=true`（ANGLE 软件光栅）、manifest 105 项、缺件 404。**边界**：页面自报 `legacy JS world skipped`，那段"完整玩法剧本"门自 B8 起**没有写者**；旧的 `-DriveJhyt` 证据随 jhyt 迁出仓库失效——README 不再据此宣称"浏览器内跑完整玩法" |
| 微信小游戏 | 加 `-Platform wechat-minigame`（默认主包 + 单分包） | **真机验收是历史证据**（2026-09-27、Android：进山庄 / 摇杆 / 按钮全通）；**产物层每天可复核**：2026-11-03 复测 `wechat_minigame_package_ok`（主包 16.6% / 分包 42.0% / 合计 45.3%，9,280 KB）、`l3_api_contract=ok`、`eh_probe=accepted`、`subpackage_case=ok,delay,delay-move,never,fail-once,no-game-json`、字体 `NotoSansSC-VF.ttf` 真加载（2026-11-02 同口径读数为主包 16.6% / 分包 41.9% / 合计 45.3%，可复现）；harness 明确 `runtime=env-limited:no-webgl2`（假宿主拿不到 WebGL2 ⇒ `frames=0`，**帧与像素未证**，不是通过） |
| Android APK | `scripts\build\package-android.ps1 -ProjectRoot examples/game_api` | NativeActivity、`arm64-v8a`、默认 `com.rustlua.game`；需要 JDK 17、Android SDK/NDK、Gradle、`cargo-ndk`。当前机器缺少 Android 工具链，未验证 APK 或真机运行；debug key 签名仅用于侧载测试 |
| 编辑器绿色版 | `scripts\build\package-engine.ps1 -Zip` | 免安装包：release 三件套 + 字体 + 样例工程 + 双击即用的 bat |
| GitHub Release（PC + 引擎包） | `scripts\repo\tag-release.ps1 -Push`（先跑默认 dry-run 复核；或 Actions 手动 `dry_run`） | tag 触发 `release.yml`：构建 → 安全门/SBOM → 可选 Authenticode 签名 → zip + `SHA256SUMS.txt` + notes；WebGL/微信仍手工，见 [docs/69](docs/69-发布与供应链安全.md) |

平台契约、体积账与已知边界分别见 [docs/32](docs/32-webgl-浏览器平台验收.md)、
[docs/52](docs/52-微信小游戏分包发布.md)、[docs/50](docs/50-发布包与用户数据目录.md)。

## 质量门

表内命令省略公共前缀 `powershell -NoProfile -ExecutionPolicy Bypass -File`：

| 目的 | 命令 |
|---|---|
| 总门（含 MVP 回归与发布自测） | `scripts\verify\verify.ps1`（快速路径 `-MvpOnly`；`-SkipBuild -SkipClippy` 复用已有构建） |
| **快速读数：这棵树现在红不红** | `scripts\verify\verify.ps1 -Quick`（文档门 + vendor 门 + fmt + `git diff --check` + **wasm32 平台编译（`game_web`）** + `game --check` + `editor --check`（样板工程）；跳过 clippy/rustdoc/测试/原生构建/基准/GUI smoke，**跳过的每一步都在结尾逐个打印**——绿灯只读作「数据级、格式与平台编译门通过」） |
| 提交前门禁（**只对本次提交负责**） | `git-hooks/pre-commit`（装：`scripts\repo\install-git-hooks.ps1`；体检：`scripts\repo\install-git-hooks.ps1 -Status`）。CI 的 lint job 看的是**这个提交**，所以门禁也只看提交内容：`rustlua.scope` 默认 `commit`（提交之外的失败只点名、按 `PARTIAL` 报告），`= worktree` 恢复"整棵树任何一处失败都拦"的旧口径。细则见 [docs/34](docs/34-质量门与发布清单.md) §3.5 |
| 格式 / 静态检查 / 测试 | `cargo fmt --all -- --check`、`cargo clippy --workspace --all-targets --all-features -- -D warnings`、`cargo test --workspace --all-features` |
| 文档一致性（编号/索引/链接/历史路径/编码） | `scripts\verify\check-docs.ps1` |
| 工具链锁定（Rust/Node/安全工具精确版本） | `scripts\verify\check-toolchain-lock.ps1`（`verify.ps1` 默认段已包含） |
| 供应链安全门（audit / deny / wildcard / fork / SBOM） | `scripts\verify\check-security.ps1 -RequireTools`；`verify.ps1 -Security` 可并入总门 |
| 安全门反例自测（SBOM 篡改/坏 DB/签名篡改） | `scripts\verify\test-security-gates.ps1` |
| vendor 补丁基线（wasm 必需补丁逐文件在位 + 版本耦合） | `scripts\verify\check-vendor-patches.ps1` |
| fork 上游同步报告 | `node scripts\repo\fork-sync-report.mjs --check`；`--write artifacts/reports/fork-sync.md` |
| SBOM 生成/校验 | `node scripts\release\gen-sbom.mjs --output artifacts/reports/rustlua.cdx.json`；`--check` 复核 |
| Windows 签名自测（无需真实证书） | `scripts\release\sign-windows.ps1 -SelfTest` |
| 编辑器整帧 smoke（合成输入的 DPI/resize/拖放/停靠/多选/弹窗） | `cargo run -p editor -- --gui-smoke`（`--gui-report <文件>` 落报告） |
| 干净目录发布自测 | `scripts\build\package.ps1 -ProjectRoot examples/game_api -SelfTest` |
| WebGL 产物层启动验收 | `scripts\verify\verify-webgl-bundle.ps1` |
| 微信小游戏产物层验收 | `scripts\verify\verify-wechat-minigame.ps1`（默认取 `examples/game_api/builds/wechat-minigame`，`-BundleRoot` 可指定） |
| 本地试玩某个 web 平台产物（自动发现 + 验收 + 起服务） | `scripts\test\test-bundle.ps1`（`-Platform wechat-minigame` 切平台） |
| 覆盖率棘轮（P4-01；缺 cargo-llvm-cov / 基线退 3） | `scripts\verify\check-coverage.ps1 -RequireTool`；`verify.ps1 -Coverage` 可并入总门 |
| 度量总检查（cfg 条件编译覆盖 + 尺寸采集 + 趋势库回归，P4-02/04/06/07） | `scripts\verify\check-metrics.ps1`；`verify.ps1 -Metrics`（缺历史样本退 3） |
| 平台矩阵档位与到期裁定（P4-03） | `scripts\verify\check-matrix-policy.ps1 -List/-Check`（blocking 7 / advisory 0；Linux/macOS 四格已于 2026-11-26 升档，见 `metrics/promotion.json`） |

门全绿的含义与逐项通过标准见 [docs/34-质量门与发布清单.md](docs/34-质量门与发布清单.md)；
`verify.ps1` 会依次跑文档门、工具链锁定、cargo 门、`game --check`/`editor --check`、编辑器性能基线与
p95 毫秒预算门、GUI smoke、发布隔离自测（`-Mvp`；jhyt 的 81 项 headless 样例已随工程迁出删除）。供应链门（audit/deny/SBOM/fork）因需要外部工具与
advisory DB，默认不进全量门；用 `verify.ps1 -Security` 或 CI 的 `security` job 跑，缺工具/网络失败时
明确打印 BLOCKED 并以 3 退出，绝不写成通过。

总门自 2026-12-10 起是「入口 + 阶段文件」：`scripts/verify/verify.ps1` 只留参数、模式开关、编排骨架与结论行收口，
各阶段在 `scripts/verify/verify/*.ps1`（按顺序点源，同一作用域，范式同 `package.ps1`）。每次运行以一行机器可读的
结论收尾——`verify_result verdict=pass|partial|evidence|blocked|fail exit=0|1|3 …`——控制台与质量日志各一份，
事后翻日志能直接回答"这次到底是 pass 还是 blocked"；阶段结构与字段含义见 [docs/34](docs/34-质量门与发布清单.md) §3.6。

## 文档入口

- 项目章程与协作规则：[docs/00-project-charter.md](docs/00-project-charter.md)（含路径换算：历史文档里的旧检出路径等价于当前 `E:\Codex\RustLua`）
- 全部文档索引与编号约定：[docs/README.md](docs/README.md)
- 变更记录（能力增量与版本段）：[docs/changelog/](docs/changelog/README.md)——原根文件 `CHANGELOG.md` 已于 2026-10-25 迁入
- Lua API 参考：[docs/18-lua-api.md](docs/18-lua-api.md)；编辑器指南：[docs/25-editor-guide.md](docs/25-editor-guide.md)
- game_api 3.0 能力图谱与渲染/UI 展廊：[docs/81-game_api-3.0-能力图谱.md](docs/81-game_api-3.0-能力图谱.md)
- 发布包与用户数据目录：[docs/50-发布包与用户数据目录.md](docs/50-发布包与用户数据目录.md)
- 性能与测试度量（覆盖率/cfg/矩阵/趋势/编译/体积，schema 与命令）：[docs/70-性能与测试度量.md](docs/70-性能与测试度量.md)
- 引擎改进台账：[docs/37-引擎与游戏工程复核及优化完善计划.md](docs/37-引擎与游戏工程复核及优化完善计划.md) 与
  [tasks/done/RustLua-game_jhyt-执行计划.md](tasks/done/RustLua-game_jhyt-执行计划.md)（历史档案；jhyt 工程本身已迁出仓库）；
  引擎全面重构见 [docs/40](docs/40-引擎全面重构计划.md) 与 [docs/54](docs/54-2D3D统一优化方案与现状对比.md)

## 当前状态

> 本节最近一次核对：**2026-11-02**（当时 HEAD `7d951c84`）。**这一节的规矩**：只写能一条命令复核的事实，或直接
> 指向权威来源；**不复述会变动的读数**。本节此前停在「M32」而项目已到 M6x——根因就是复述了会变的数字
> （里程碑号、测试条数），复述一次就过期一次。里程碑与在途工作以 `tasks/plan/` + `git log` 为准，
> 门禁读数以 `artifacts/logs/quality/` 的日志为准。

- **在途工作**：UI 预设化收口（M65–M71，《江湖有田》运行时 UI 从「Lua 动态层手绘」收口到 `.prefab` 预设，
  逐屏迁移 + 每屏一份黄金对账门）已于 2026-10-07 归档 `tasks/done/M65-UI预设化收口-工作包.md`。
  **这份 README 不追在途进度**——`tasks/plan/` 里现在有什么**以目录为准**（本文不复述，复述一次就过期一次），
  进度看目录与 `git log`。
- **PC 发行已验收**（M31）：干净目录运行、`pack/` 只读、存档与设置写 `<用户数据目录>`
  （`%APPDATA%\<应用名>`，`RUSTLUA_USER_DIR` 可覆盖）、日志写 `<用户数据目录>/logs/`；
  `package.ps1 -SelfTest` 断言隔离目录内无玩家数据。窗口尺寸改由工程声明
  （`project.toml` 的 `window_width/height`），不再写死。
- **样板工程只保留 `game_api`**（2026-11）：《江湖有田》连同其 81 个 `jhyt_*` headless 回归、
  专用 Python 门与 MVP 清单整体迁出仓库（现在在 `E:\Qoder\game_jhyt`），本仓库的
  `verify.ps1` 默认工程、打包、CI 与文档一律指向 `examples/game_api`。引擎侧被 jhyt 证明过的
  能力（相机 bounds 换图重绑 `scene_camera_sync`、设计尺寸三方校验等）仍由 crate 内测试守着。
- **编辑器重构阶段 0-3 收口**（[docs/55](docs/55-编辑器商业引擎对标重构计划.md) /
  [docs/58](docs/58-编辑器重构阶段0-3收口与验收.md)）：整帧 GUI smoke 自动化已进总门（用例数不在本文复述——
  权威读数是总门日志里的 `cases=… failed=0`）；
  保存路径检测到**外部改动就拒绝写入**（不是提示，是真不写）；**没有强制覆盖的 UI 出口**，
  被拒绝时按状态栏提示走（外部还原，或在资源面板重开场景采用磁盘版本——后者丢弃未保存改动）；
  补丁历史原型把 1000 次字段编辑的保留内存从约 398 MB 降到 216 KB（比值 0.054%，且撤销/重做等价）。
- **示例工程 `game_api` 重建**（[docs/59](docs/59-示例工程game_api与API覆盖率门.md)、
  [docs/74](docs/74-game_api演示工程2.0.md) → [docs/81](docs/81-game_api-3.0-能力图谱.md)）：
**53 个模块表 / 486 个 Lua 函数**（这个数由 `scripts/docgen/gen-lua-api-docs.js --check`、
  `scripts/verify/check-doc-claims.mjs` 与覆盖率门自动守，不靠人记；1.3 版核对时把 README 里过期的
  40/270 改正，2026-10-27 又把 283 校正为 313，2026-10-28 随 `nav` 模块校正为 319，
  2026-10-29 随 `net.now()` 校正为 328）/ 38 个运行时组件全部有演示；引擎新增一个
  Lua 函数，示例工程不补演示就会被覆盖率门判红。
  3.0（2026-11-17）在 2.0 的分步 Lab 上补**能力图谱**（`scripts/capabilities.lua`，64 条能力 /
  8 个分组，按 A 在入口菜单打开）与**渲染/UI 展廊**（地形/水面/PBR/体素、Shader Graph
  叠加层、文本排版与状态过渡），并新增 3 条能力门把"能力 → 场景/步骤"钉住。
- **组件统一**（第 57 轮）：场景/Prefab 里变换与相机各只有**一个**组件名——`Transform`
  （载荷 `position/rotation/scale`）与 `Camera`（判别字段 `projection=orthographic|perspective`）。
  旧名 `Transform3D`/`Camera2D`/`Camera3D` 与自动迁移逻辑都已删除。**外部老工程需要先跑一次
  一次性迁移工具**：`cd engine && cargo run -p editor --example migrate_project -- --write <项目根>`
  （默认 dry-run）。细节与验收证据见 [docs/56](docs/56-编辑器重构阶段0-1基线与验收.md) §3.52。
- **健康度**：**不在这里写数字**（此前写"1328 项通过"时是 M32，早已过期且没人更新）。权威读数是
  最近一次全量 `verify.ps1` 的日志（`artifacts/logs/quality/verify-*.log`，只保留最近 10 份）。
  想现在就复核：`scripts\verify\verify.ps1 -Quick`（热缓存几十秒，含一次 `game_web` 的 wasm32 编译，
  回答"这棵树现在红不红"，并**逐个打印它跳过了什么**）。

## 约定

- 文档与注释用中文；文本文件统一 UTF-8。PowerShell 脚本**必须带 UTF-8 BOM**（Windows PowerShell 5.1 在
  CP936 环境会按 ANSI 读取，无 BOM 的中文会导致解析错误），改动 `.ps1` 后需重新核对首三字节 `239,187,191`。
- 给玩家双击的 `.bat` 反过来：必须 **CRLF + 纯 ASCII + 无 BOM**（cmd.exe 按 CR 找行尾，LF-only 的 bat
  遇到 GBK 注释行会被切碎成待执行命令；见 [docs/50](docs/50-发布包与用户数据目录.md) §8）。
- 不要手工编辑 `examples/**/builds/`、`**/.cache/`、`**/.data/`、`**/.temp/`、`engine/target/` 下的内容：
  都是生成物（已被 `.gitignore` 忽略）。
- 认领任务前先读 [tasks/README.md](tasks/README.md) 与章程 §9 的任务生命周期。
