# 46-clippy-wasm.ps1 —— verify.ps1 的「编译门」阶段：Clippy、wasm32 平台编译、CI 矩阵与本地门的 wasm 命令一致性。
# 由 scripts/verify/verify.ps1 点源（同一作用域）。本文件是「完整语句的顺序表」：不带 if/try 外壳，
# 不写 exit、不用 $PSScriptRoot（原因与替代写法见入口头部）。原 verify.ps1 第 732–777 行原样搬入，
# 整体去缩进到顶格（纯空白；来源清单 manifest.json 逐行可核）。2026-12-10 拆分。

if (-not $SkipClippy) {
    Write-Step "Clippy"
    Invoke-Checked cargo @("clippy", "--workspace", "--all-targets", "--all-features", "--", "-D", "warnings")
}

# wasm 平台编译（P0 回归门，2026-11-02）：`game_web` 是 WebGL 与微信小游戏两条发布链的
# 共同入口，而这条命令此前只出现在 opt-in 的 `-WasmLua`/`-Web` 与 CI matrix 里。代价是
# `rustlua-gameplay/src/net_lua.rs` 的 `#[cfg(target_arch = "wasm32")] let stats = None;`
# 推不出类型（E0282），HEAD 上 WebGL/微信产物**根本编不出来**，本机 -Quick 却全绿。
# 热缓存实测（2026-11-02）：两条命令 1.3 s + 0.5 s（无改动时近乎空跑），改过
# game_web/gameplay 之后约 10 s；整个 `-Quick` 端到端 233 s。因此不登记进 -Quick 跳过
# 清单：它不是重活，而"这棵树红不红"必须包含平台分支。
# 缺 wasm32 目标时打印原因跳过（跳过不等于通过），不判红。
# 口径说明：这里用的是仓库默认工具链（与 CI matrix 的 wasm cell 同一口径，1.97.1）；
# 发布链另有自己的 wasm 工具链（package.ps1 固定 1.88.0，见其 WP10 的 EH 口径），
# 两者不互相替代——这一步只回答"代码还编不编得过"，产物由 package.ps1/verify-webgl-bundle 证明。
Write-Step "WASM platform compile (game_web -> wasm32-unknown-unknown)"
$installedRustTargets = @()
if (Get-Command rustup -ErrorAction SilentlyContinue) {
    $installedRustTargets = @(& rustup target list --installed 2>$null)
}
if ($installedRustTargets -contains "wasm32-unknown-unknown") {
    # 包集与 CI 的 wasm cell **逐字对齐**（2026-11-02）：此前这里只查 `-p game_web`，
    # 而 matrix.yml 的 blocking cell 查的是 `-p game_web -p gpu-web-probe`，另有
    # `-p game_web --no-default-features` 一格。两条命令的漂移由
    # `check-platform-parity.ps1` 当场判红，所以这里改包集必须同步改 matrix.yml。
    #
    # `rustlua-ui-host-harness`（2026-11-20）：Web/微信 UI 证据 harness 的 cdylib 入口，
    # 是独立 wasm 包（不在 game_web 闭包里）。它的 4 个 wasm 分支此前**没有任何门编译过**
    # ——`check-cfg-coverage.ps1` 因此判红。补进本 cell 与 `metrics/wasm-cells.json`
    # 的 `wasm-default`，让它真的被编译。
    Invoke-Checked cargo @("check", "-p", "game_web", "-p", "gpu-web-probe", "-p", "rustlua-ui-host-harness", "--target", "wasm32-unknown-unknown", "--locked")
    Invoke-Checked cargo @("check", "-p", "game_web", "--no-default-features", "--target", "wasm32-unknown-unknown", "--locked")
} else {
    Write-Host "  [SKIP] 未安装 wasm32-unknown-unknown 目标：WebGL/微信平台编译未运行（不是通过；先 rustup target add wasm32-unknown-unknown）" -ForegroundColor Yellow
}

# 本地门与 CI cell 的命令集漂移检查（P4-03）：HEAD `7d951c84` 上 CI 的 4 个 wasm cell 全红、
# 而本地门只查了 `-p game_web` 的那一段——"两边各写一条命令"才是根因。这份脚本只比命令文本
# （忽略空白与 `--locked`），毫秒级，因此放在 -Quick 里也不占成本。
Write-Step "Platform cell parity (matrix.yml vs verify.ps1)"
& (Join-Path $verifyScriptRoot "check-platform-parity.ps1")
if ($LASTEXITCODE -ne 0) {
    throw "Platform cell parity failed (exit $LASTEXITCODE)：本地门与 CI 的 wasm 命令集不一致"
}
