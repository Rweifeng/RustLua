# scripts —— 仓库自动化脚本索引

本目录按功能分层。CI、根 README、`docs/` 与各 `*.bat` 双击入口使用的路径均已同步到新位置；
`docs/changelog/`（原 `CHANGELOG.md`）与 `tasks/done/` 是历史归档，保留旧路径不改，以本页为新口径。

| 目录 | 职责 |
|---|---|
| `build/` | 构建与打包 |
| `release/` | 发布资产、安全工具、SBOM、签名与 release notes |
| `verify/` | 质量门与验收 |
| `test/` | 回归测试与自测 |
| `dev/` | 本地运行、静态服务与探针 |
| `docgen/` | 文档与代码生成 |
| `repo/` | 仓库维护 |
| `ai/` | AI 客户端与 MCP 验收（一句话创建 UI 预设的确定性 smoke） |
| `lib/` | 跨类别公共件（被上面几类复用） |
| `metrics/` | P4 度量：覆盖率归一化、cfg 扫描、趋势库（Python stdlib sqlite3）、编译/二进制/包体测量 |

## build/ —— 构建与打包

| 脚本 | 作用 |
|---|---|
| `package.ps1` | 组装自包含发布包（PC / WebGL / 微信小游戏），`-SelfTest` 做目录隔离自测；**入口只留参数与编排**，各阶段在 [package/](package/) 下 |
| `package-android.ps1` | 使用 `plugins/android/` 模板构建 `arm64-v8a` NativeActivity APK，并原子发布到工程 `builds/android/` |
| `install-android-toolchain.ps1` | 下载并校验 JDK 17、Gradle 8.9、Android SDK/NDK，安装 Rust Android target 与 `cargo-ndk` |
| `package-engine.ps1` | 引擎绿色版/发布包组装 |
| `release-atomic.ps1` | 发布目录的临时 staging、原子替换与失败回滚（被 `package.ps1`、`test-release-atomic.ps1` 点源） |
| `package-branding.ps1` | 把启动品牌图（icon/splash）落到发布根的 `branding/` |
| `package-icon.ps1` | 把工程 `icon_image` 注入发布暂存目录的 `game.exe` |
| `first-screen-pack.js` | 首包/代码包清单、后缀白名单与分包体积检查 |
| `bundle-layout.js` | 把 `assetc layout` 的「单元 → 根」真正落到目录（`--apply` / `--verify`） |
| `apply-bundle-layout.ps1` | 微信多根布局一条龙：layout → apply → verify → mount/boot/容器内容三道闭包（`package.ps1 -MultiSub` 调用） |
| `check-bundle-mounts.js` | 以计划表为准查「根目录在、分包有 game.js、声明的容器文件在」（不打开容器）。计划表只认发布根那一份（`--plan` 可显式指定），容器改名只认产物自带的 `code-package.json`（规则模块兜底）——不再自己拼 `.rlb.txt`、也不再回落到 `pack/` 副本；`--remote <资源包根>` 支持瘦首包（容器只在 `<发布根>/assets/pack-sub/` 里）；`--self-test` 6 条断言 |
| `check-boot-closure.js` | 计划表的 boot 元数据与真实首屏目录/`pack.json` 清单一致；boot 条目可为散文件或被 main 组认领（内容由 `assetc closure` 证明），`--remote <资源包根>` 支持瘦首包（main 组容器在资源包里）；`--self-test` 钉两条通路（不打开容器） |
| `strip-lua-comments.mjs` | 发布产物 Lua 注释剥离 + manifest 重写 |
| `minify-toolchain.ps1` | binaryen（wasm-opt）与 terser 的定位/按需安装 |
| `zig-toolchain.ps1` | zig 的定位/按需下载 |
| `wasm-bindgen.ps1` | wasm-bindgen CLI 的版本解析与按需安装（版本必须与 `Cargo.lock` 一致） |

## release/ —— 发布与供应链安全

| 脚本 | 作用 |
|---|---|
| `tools.json` | 安全工具/工具链版本的单一事实源（Rust / Node / cargo-audit / cargo-deny / cargo-cyclonedx） |
| `install-security-tools.ps1` | 按 `tools.json` 安装固定版本到 `artifacts/tools/security`；`-Check` 只读校验 |
| `gen-sbom.mjs` | 生成/校验 CycloneDX 1.5 SBOM（整 workspace，含 fork 标记与 SHA-256） |
| `sign-windows.ps1` | Authenticode 签名/验证；`-SelfTest` 自签 + 篡改检测；无证书退 3，`-RequireSignature` 退 1 |
| `release-notes.ps1` | 从 CHANGELOG + 资产哈希 + 构建证据生成 GitHub Release 说明 |

## ai/ —— MCP 与 AI 客户端验收

| 脚本 | 作用 |
|---|---|
| `mcp-ui-preset-smoke.mjs` | 不经过 LLM 跑通 MCP 的 initialize → guide → `ui_create_preset` → `ui_export_spec` → 重复创建拒绝；成功打印 `MCP_UI_PRESET_OK`，用于 DSH/CI 的确定性验收入口 |

## verify/ —— 质量门与验收

| 脚本 | 作用 |
|---|---|
| `verify.ps1` | **唯一总门**：文档门、cargo 三件套、`game --check`/`editor --check`、headless 回归、发布闭包回归、微信产物静态验收、Web/基准门。入口只留参数、模式开关、编排骨架与结论行收口 |
| `verify/verify/*.ps1` | `verify.ps1` 的阶段文件（`00-context` … `89-metrics`，顺序即语义）：由入口按顺序点源、同一作用域；每个文件是「完整语句的顺序表」，不写 `exit`、不用 `$PSScriptRoot`（点源语义下会悄悄变义，见入口头部） |
| `check-verify-stages.ps1` | 阶段结构守卫 + 结论行自测（`verify.ps1` 预检第一步调用）：阶段文件可单独解析、无 `exit`/`$PSScriptRoot`/`param()`；入口点源齐全有序；`Write-VerifyResult` 的格式、单次输出、受限原因与日志落盘 |
| `check-gpu-suite.ps1` | GPU 套件串行门：本机 `RUSTLUA_REQUIRE_GPU=1`，CI 无 GPU 时按 `gpu_skipped` 语义显式跳过；避免并行 GPU 测试的进程级异常退出 |
| `check-hardware-evidence-paths.mjs` | 本地硬件证据路径/哈希审计：核对 Web bundle、截图与移动端环境探针实际存在，并复算 Web bundle/截图 SHA256；`--self-test` 2/2 反证；CI 不保留本地 artifacts，故不进默认门 |
| `verify-webgl.ps1` | WebGL 浏览器集成回归 |
| `verify-webgl-bundle.ps1` | 验证真实 WebGL 包的 wasm boot、引擎宿主身份、启动场景与 grouped 容器闭包；旧 JS 世界 scene-verify 已随 B8 退役 |
| `verify-webgl-eh.ps1` | wasm 异常处理（EH）探针门 |
| `verify-wechat-minigame.ps1` | 微信小游戏发布包静态布局/配额 + 容器内容闭包（`assetc closure`，`-CdnDir` 可核对远端组）+ 无头运行验证 |
| `verify-wasm-lua.ps1` | wasm Lua 运行期验证（no-modules 桥 + gpu2d 宿主画布探针） |
| `check-tree-quiet.ps1` | 树稳定性探针（`verify.ps1` 预检第一步）：源文件在最近 `QuietSeconds`（默认 60）秒内被写过就退 **3 = blocked**——半保存态会让 25–45 分钟的读数假红；扫不到任何文件退 1（配错的守卫不放行）；CI 与 `-TreeQuietSeconds 0` 显式跳过；`-SelfTest` 三例反证打印 `tree_quiet_selftest_ok cases=3` |
| `check-docs.ps1` | 文档一致性门（编号/H1/索引/链接/历史路径/BOM/解析） |
| `check-doc-claims.mjs` | 人写摘要数字 vs 机器事实：README/docs 的「N 个模块表 / M 个 Lua 函数 / K 个运行时组件」必须等于 Lua API 快照、`ComponentId::ALL` 与 `sample_project` 门数（`doc_claims_ok tables=… funcs=… components=… gates=… code_consts=… claims=…`；除了 API 计数/组件数/门数，还核对**文档里写的代码常量**与源码常量一致——`docs/64` 的 `DEFAULT_CALLBACK_ERROR_LIMIT` 就是第一例；`tasks/plan/` 的"当前只剩 Mxx"也要与目录里的里程碑集合双向一致；`--self-test` 的 12 例反证会红） |
| `check-flaky-skips.mjs` | `RUSTLUA_SKIP_CI_FLAKY` 跳过账本门：新增跳过未登记 / 登记过期（reader 里已无该 env 或用例名）/ 字段缺失都判红（`flaky_skip_gate_ok`，`--self-test` 打印 `flaky_skip_gate_selftest_ok`） |
| `flaky-skips.json` | 上一条门的账本数据：谁在跳、跳哪条、为什么、什么条件恢复、影响面 |
| `check-decoupling.ps1` | 分层解耦门：wasm 音频、scene 层、`lua_api` 同级依赖、engine↔GPU 的越边引用计数必须全为 0（`check_decoupling_ok wasm_audio=0 scene_layer=0 lua_api_peers=0 engine_gpu_normal=0 probe_engine_normal=0`） |
| `check-project-version.ps1` | 引擎与两个示例工程版本一致 + `header.rs` 模板不写死版本 + `build-info.txt` 指纹对账（`project_version_ok` / `build_info_ok`；`-SelfTest` 打印 `project_version_gate_selftest_ok`） |
| `check-silent-traces.ps1` | 静默失败"留痕"回归门 |
| `check-vendor-patches.ps1` | vendor 补丁基线自动校验 |
| `check-toolchain-lock.ps1` | 工具链/安全工具精确版本门（`rust-toolchain.toml` / workflows / `tools.json`） |
| `check-security.ps1` | 供应链安全门：cargo-audit / cargo-deny / registry wildcard / fork-sync / SBOM；三态退出 |
| `test-security-gates.ps1` | 安全门反例自测：SBOM 篡改、坏 advisory DB、签名篡改 |
| `check-input-abi-parity.mjs` | 输入线格式（`RLFI`）键表静态一致性门 |
| `check-upload-ecma.mjs` | 微信上传器代码包 JS 解析器兼容性门 |
| `engine-pub-surface.mjs` | engine crate 对外 Rust 符号面基线比对 |
| `compare-baseline.ps1` | 性能基线对账（p95/p99/内存红线） |
| `compare-golden.ps1` | 黄金报告/黄金表对账 |
| `compare-shots.ps1` | 两张页面截图的差异读数（不判红绿，供人判读） |
| `wechat-minigame-harness.js` | 微信发布包无头验证器（伪 `wx` 宿主，跑真实帧） |
| `gpu-web-probe.ps1` | GPU 后端能力探针与渲染器探针 |
| `gpu-web-probe/` | 探针页面（`index.html` / `render.html`） |
| `webgl-contract/` | WebGL 行为契约页面（`index.html` / `web-check.js`） |
| `check-coverage.ps1` | 覆盖率棘轮门（P4-01）：`-RequireTool` 缺工具退 3；测试失败退 1；总行 −0.5pp / 单 crate −2.0pp 判 2；`-Update -Reason` 且 git 干净才写基线 |
| `check-cfg-coverage.ps1` | wasm 条件编译覆盖门（P4-02）：cfg 清单漂移判 1；wasm 站点 crate ∈ wasm cell 直接包/闭包；`gpu-web-probe` 必须显式 check；豁免过期判 2 |
| `check-metrics.ps1` | 度量总检查（P4-04/06/07）：缺历史退 3；`-DoCollect` 时对已有尺寸产物采集入库；趋势回归判 2 |
| `check-matrix-policy.ps1` | 平台矩阵档位与到期裁定（P4-03）：`-List` 概要；`-Check` 到期判 2；`-Summarize <json>` 供 CI matrix-summary（对"绿+到期"也判 2）；`-SelfTest` 正反 6 例自测（matrix-summary 已接入） |

## metrics/ —— P4 度量

| 脚本 | 作用 |
|---|---|
| `coverage-summary.mjs` | llvm-cov JSON → `coverage-v1`（overall + per-crate，口径含测试代码），`--check` 防漂移 |
| `cfg-inventory.mjs` | cfg 站点扫描（剥离注释/字符串/字符字面量），稳定 key 不含行号；`--check` 与跟踪清单逐 key 比对 |
| `trend_db.py` | 趋势库（Python stdlib sqlite3）：`rebuild/ingest/report/check/query/prune`；6 类适配器（wp0 / m19 / editor-perf / coverage / compile / binary / package）；`run_id` 幂等去重；`git_dirty` 不能更新基线 |
| `measure-build.ps1` | 编译时间测量：`-Mode check|test|release`、`-Cold`（必须 `-Yes`）、`-Incremental <crate>`；专用 `CARGO_TARGET_DIR`，≥3 次 min/median/max |
| `parse-cargo-timings.mjs` | 解析 `cargo-timing*.html` 的 UNIT_DATA/CONCURRENCY_DATA → wall/critical/parallelism/per-crate |
| `measure-artifacts.mjs` | `--kind binary`（exe/wasm/js 的 raw/gzip9/brotli11/sha256/分节）与 `--kind package`（PC/引擎/WebGL/微信分包/`.rlb`，配额余量）；缺文件标 `missing`、`partial=true` 不更新基线 |

## test/ —— 回归测试与自测

| 脚本 | 作用 |
|---|---|
| `test.ps1` | 质量门快捷入口（`-NoClippy`） |
| `test-bundle.ps1` | 本地试玩一个 web 平台发布产物（验证 + 静态服务） |
| `test-webgl.bat` | 双击入口：验证 WebGL 包并起本地服务 |
| `test-wechat-minigame.bat` | 双击入口：验证微信包并起资源服务 |
| `test-analyze-soak.ps1` | `lib/analyze-soak.ps1` 的自测 |
| `test-compare-baseline.ps1` | `verify/compare-baseline.ps1` 的红线回归 |
| `test-release-atomic.ps1` | 原子发布交换与回滚的独立回归 |
| `test-git-hooks.ps1` | pre-commit 门自身的回归（临时 git 仓库真实提交） |
| `web-fixed-step-test.js` | Web 运行时固定时间步回归 |
| `wasm-bridge-fallback-test.js` | wasm-bridge 通道组合的定点回归 |
| `wechat-asset-routing-test.js` | 微信适配层资源路由单元测试 |
| `asset-routing-golden-test.js` | 跨端路径黄金对拍（JS 侧）：与 `cargo test -p rustlua-infra --test asset_routing_golden` 读同一份 `fixtures/asset-routing-golden.json`，钉住 `rootOfUnit`/`rootForPath`/`rootsForPaths` |
| `wechat-startup-branding-test.js` | 启动品牌图确定性测试 |
| `test-wechat-multisub.ps1` | 微信多分包根端到端（audio → `pack-audio`，boot 前预挂 + 容器读取） |
| `test-release-closure.ps1` | 发布闭包回归（9 条）：`assetc closure` 正例 + 改坏/删/多容器三个反例 + 黄金表路径落地 + **平台形态**（真拆分真改名 → 多根闭包 `roots=2`）+ 多根缺件反例 + **keep**（`--keep` 文件必须留在目录里，删掉判红）+ **cdn**（不给 `--cdn` 判红、给了逐组核对、远端缺件点名 `<cdn>`）；`verify.ps1` 与 CI 都跑 |
| `test-coverage-gate.ps1` | 覆盖率门自测（P4-01，5 用例）：持平 / 总 −0.6pp / 单 crate −2.1pp / 缺基线退 3 / 坏 schema 退 1 |
| `test-cfg-coverage.ps1` | cfg 覆盖门自测（P4-02，基座 + 4 反例）：删 cell 包 / 删 gpu-web-probe / 未覆盖 cfg 站点 / 豁免过期 |
| `test-cargo-timings.mjs` | cargo timings 解析自测（P4-05）：UNIT_DATA、critical path、wall、per-crate、坏 JSON 退 1 |
| `test-package-metrics.mjs` | 包体测量自测（P4-07，5 用例）：主包/分包分账、配额余量、webgl 分账、缺 `game.json` → `partial=true` |
| `test-trend-db.py` | 趋势库自测（P4-04，6 用例）：+8% 判 2、样本不足退 3、重复 run_id 忽略、坏 schema 退 1、`git_dirty` 不能更新基线、trailing median 稳健 |

## dev/ —— 本地运行、静态服务与探针

| 脚本 | 作用 |
|---|---|
| `run-demo.ps1` | 运行默认 `examples` 工程桌面 Demo |
| `serve-static.js` | 零依赖静态文件服务器（WebGL 浏览器集成用） |
| `serve-pack.ps1` | 服务微信小游戏的资源包（供 DevTools 预览薄首包） |
| `serve-wechat-pack.bat` | 双击入口：`test-bundle.ps1 -NoVerify` 的薄封装 |
| `pack-server.js` | 本地静态资源服务器，作为远程 CDN 的测试替身（`--prefix /pack` 还原"导出目录没有 `pack/` 一层"的 key 映射） |
| `https-cert.ps1` | 给本地试玩服务出自签名证书（PFX） |
| `wechat-devtools-probe.js` | 微信开发者工具模拟器侧探针 |
| `wechat-thin-devtools-probe.js` | 在**真实微信开发者工具**里验瘦首包远端链路：临时工程副本 + 本地 CDN 替身 + 注入探针上报 `__RUSTLUA_DIAG()`；`--no-remote` 是"容器在代码包里"的回归形态，`--use-packaged-adapter` 验实际发出去的（terser 压过的）适配层。判据看运行证据（宿主 `running`、`presented>0`、远端真的取过 `.rlb`），不看 `data-rustlua-boot` 标记 |

## docgen/ —— 文档与代码生成

| 脚本 | 作用 |
|---|---|
| `gen-rustdoc.ps1` | rustdoc 站点构建与导航页生成 |
| `gen-lua-api-docs.js` | Lua API 文档桩生成/一致性校验（`--check`） |
| `gen-api-showcase-index.ps1` | 从 `demos.lua` 重生成示例工程入口菜单场景 |

## repo/ —— 仓库维护

| 脚本 | 作用 |
|---|---|
| `install-git-hooks.ps1` | 安装/体检/卸载本地 pre-commit 门（`-Status`、`-Clippy`、`-Uninstall`） |
| `tag-release.ps1` | 校验版本/工作树/tag 后打 annotated tag；默认 dry-run，`-Apply` 打本地 tag，`-Push` 推送触发 `release.yml` |
| `fork-sync-report.mjs` | 读 `FORKS.json` + `Cargo.lock` + registry 源码，产出 fork 上游同步 Markdown/JSON；`--check` 判结构/漂移；`--fetch-missing` 给干净 CARGO_HOME 补上游 `.crate`（只供 diff） |
| `rg-search.ps1` | 全仓 ripgrep 检索入口（PowerShell）：固定从仓库根跑，默认尊重 `.gitignore`，自动跳过 `engine/target`；支持 `-Files`/`-Count`/`-Glob`/`-Type`/`-Fixed`/`-Path`/`-NoIgnore`，其余参数原样透传 rg；退出码透传 rg（0 命中 / 1 无命中 / 2 错误）；`-SelfTest` 三例自测（已挂进 `verify.ps1` 预检自动跑，缺 rg 时显式跳过不写成通过）、`-PrintCommand` 只打印命令行 |
| `rg-search.sh` | 同上口径的 bash 入口：自动 `cd` 到仓库根，默认 `-n`，`-SelfTest` 三例自测，其余参数原样透传 rg，耗时写 stderr |

## lib/ —— 跨类别公共件

| 脚本 | 作用 |
|---|---|
| `bundle-discovery.ps1` | 定位某个工程/平台的发布产物目录（被 verify/test 复用） |
| `project-image-key.ps1` | `project.toml` 的 `icon_image` / `splash_image` 唯一解析口径 |
| `code-package-rules.js` | 微信代码包上传规则（构建期与验收侧共用同一份） |
| `web-api-contract.js` | Web 侧行为契约执行器共用件（页面表达式 + 对拍） |
| `webgl-cdp-wait.js` | 通过 Chrome DevTools Protocol 轮询页面状态并 dump DOM |
| `analyze-soak.ps1` | soak 归档判据分析（窗口谷值/中位/峰值） |
| `wasm-lua/` | wasm Lua 探针与后处理：`downgrade-noextern`、`strip-wasm-globals`、`strip-wasm-tags`、`verify-wasm-host`、`measure-lua-boundary`、`verify-no-modules-bridge`、`verify-canvas-host-probe`、`eh-probe-*` |

## 调用关系

- `verify/verify.ps1` 是唯一总门，CI 的 `quality.yml`、`test/test.ps1` 都从它进入。
- `verify/verify.ps1` 点源 `verify/verify/*.ps1`（00-context … 89-metrics，顺序即语义；入口只留 `param()`、
  模式开关、编排骨架与结论行收口），并在预检之前调用 `verify/check-verify-stages.ps1` 守住这套结构
  （阶段文件不写 `exit`、不用 `$PSScriptRoot`；形态与结论行字段见 [docs/34](../docs/34-质量门与发布清单.md) §3.6）。
- `build/package.ps1` 点源 `build/package/*.ps1`（00-context … 90-selftest 共 15 个阶段文件，顺序即语义；
  入口只留 `param()` 与编排），这些阶段再点源 `build/release-atomic.ps1`、`build/zig-toolchain.ps1`、
  `build/wasm-bindgen.ps1`、`build/minify-toolchain.ps1` 与 `lib/project-image-key.ps1`。
- `test/test-bundle.ps1` 点源 `lib/bundle-discovery.ps1`，并调用 `verify/verify-*.ps1` 与 `dev/` 下的服务器。
- `lib/` 下的公共件不直接作为门入口；改它们等于同时改构建与验收两侧的口径。

## 常用命令

```powershell
# 总门（完整）
powershell -NoProfile -File scripts/verify/verify.ps1

# 发布（PC / WebGL / 微信小游戏）
powershell -NoProfile -File scripts/build/package.ps1 -Project examples/game_api -Platform pc

# Android 侧载 APK（需要 Android SDK/NDK、JDK、Gradle 与 cargo-ndk）
powershell -NoProfile -File scripts/build/package-android.ps1 -ProjectRoot examples/game_api -ApplicationId com.rustlua.game

# 本地试玩 WebGL 发布包
powershell -NoProfile -File scripts/test/test-bundle.ps1 -Platform webgl

# 只跑文档门
powershell -NoProfile -File scripts/verify/check-docs.ps1

# 供应链安全门（工具缺失/网络失败是 BLOCKED，不是通过）
powershell -NoProfile -File scripts/verify/check-security.ps1 -RequireTools

# 安全门反例自测（SBOM 篡改 / 坏 DB / 签名篡改）
powershell -NoProfile -File scripts/verify/test-security-gates.ps1

# 本地打 tag（默认 dry-run；-Push 才推送并触发 release.yml）
powershell -NoProfile -File scripts/repo/tag-release.ps1

# 安装本地 pre-commit 门
powershell -NoProfile -File scripts/repo/install-git-hooks.ps1

# 全仓检索（自动用 rg，默认尊重 .gitignore）
powershell -NoProfile -File scripts/repo/rg-search.ps1 "push_dynamic_ui" -Glob "*.rs"
# 或 bash 侧：scripts/repo/rg-search.sh "push_dynamic_ui" -g '*.rs'
```
