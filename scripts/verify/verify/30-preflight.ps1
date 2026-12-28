# 30-preflight.ps1 —— verify.ps1 的「预检」阶段：树稳定性探针、文档一致性、文档声明数字、静默留痕、vendor 补丁、工具链锁定、版本一致、解耦、供应链安全（-Security）。
# 由 scripts/verify/verify.ps1 点源（同一作用域）。本文件是「完整语句的顺序表」：不带 if/try 外壳，
# 不写 exit、不用 $PSScriptRoot（原因与替代写法见入口头部）。原 verify.ps1 第 361–555 行原样搬入，
# 整体去缩进到顶格（纯空白；来源清单 manifest.json 逐行可核）。2026-12-10 拆分。


# 树稳定性探针（放在所有门之前，毫秒级）：源文件最近被写过就说明有人在边写边跑，
# 后续 25–45 分钟的编译/测试读数全部不可信——这里退 **3 = blocked**（与 GPU/wasm 的
# exit 3 同一语义），而不是跑完再交一份"看起来像回归"的日志。探针自己扫不到文件时判红
# （配错的守卫不能放行）。`-Quick` 跳过：它的定义就是"刚存完，现在红不红"。
# CI 上 checkout 把整棵树写在同一秒，wrapper 自己按 env:CI 显式跳过并打印原因。
if (-not $Quick) {
    Write-Step "Tree stability probe"
    $treeQuietScript = Join-Path $projectRoot "scripts/verify/check-tree-quiet.ps1"
    if (-not (Test-Path -LiteralPath $treeQuietScript)) {
        throw "check-tree-quiet.ps1 missing: $treeQuietScript"
    }
    $treeOutput = & powershell -NoProfile -ExecutionPolicy Bypass -File $treeQuietScript -QuietSeconds $TreeQuietSeconds
    $treeExit = $LASTEXITCODE
    $treeOutput | ForEach-Object { Write-Host $_ }
    if ($treeExit -eq 3) {
        Write-Host "quality_gate_blocked reason=tree_busy window_s=$TreeQuietSeconds（读数不可信，不是代码红；等保存停手后重跑）" -ForegroundColor Yellow
        Stop-VerifyBlocked -Reason "tree_busy"
    }
    if ($treeExit -ne 0) {
        throw "check-tree-quiet.ps1 failed (exit code $treeExit)"
    }
}

# M99：叠加层帧耗时 A/B（显式开关）。只产出读数，不参与默认红绿判定。
if ($OverlayBench) {
    Write-Step "Overlay frame-time A/B"
    $benchScript = Join-Path $projectRoot "scripts/verify/bench_overlay_ab.ps1"
    if (-not (Test-Path -LiteralPath $benchScript)) {
        throw "bench_overlay_ab.ps1 missing: $benchScript"
    }
    $benchOutput = & powershell -NoProfile -ExecutionPolicy Bypass -File $benchScript
    $benchExit = $LASTEXITCODE
    $benchOutput | ForEach-Object { Write-Host $_ }
    if ($benchExit -ne 0) {
        throw "bench_overlay_ab.ps1 failed (exit code $benchExit)"
    }
}

# 文档一致性门（P4）：编号唯一、H1、索引可达、相对链接、历史路径、UTF-8 可解码。
# 放在最前面：它只读文本、约 1 秒，且 `-MvpOnly` 也跑（文档失真不该被快速路径跳过）。
Write-Step "Documentation consistency"
$docsScript = Join-Path $projectRoot "scripts/verify/check-docs.ps1"
if (Test-Path $docsScript) {
    $docsOutput = & powershell -NoProfile -ExecutionPolicy Bypass -File $docsScript
    $docsExit = $LASTEXITCODE
    $docsOutput | ForEach-Object { Write-Host $_ }
    if ($docsExit -ne 0) {
        throw "check-docs.ps1 failed (exit code $docsExit)"
    }
}

# 全仓检索入口自测（rg-search.ps1 -SelfTest）：全仓/跨目录检索一律走 rg，默认尊重 .gitignore 跳过
# engine/target；自测退化会让检索重新变慢或误判，所以每次跑预检（含 -Quick / -MvpOnly）都自动执行。
# CI 若没有 rg 则显式跳过并注明未验证，绝不把跳过写成通过。
Write-Step "Repo search helper self-test"
$rgSearchScript = Join-Path $projectRoot "scripts/repo/rg-search.ps1"
if (-not (Test-Path -LiteralPath $rgSearchScript)) {
    throw "rg-search.ps1 missing: $rgSearchScript"
}
$searchSelfOutput = & powershell -NoProfile -ExecutionPolicy Bypass -File $rgSearchScript -SelfTest 2>&1
$searchSelfExit = $LASTEXITCODE
$searchSelfOutput | ForEach-Object { Write-Host $_ }
if ($searchSelfExit -eq 2 -and ($searchSelfOutput -join "`n") -match "not found") {
    Write-Host "repo_search_selftest_skipped reason=rg_missing (NOT verified)" -ForegroundColor Yellow
}
elseif ($searchSelfExit -ne 0) {
    throw "rg-search.ps1 -SelfTest failed (exit code $searchSelfExit)"
}

# 文档声明数字门：README/docs 里人写的「42 个模块表 / 313 个 Lua 函数」「29 个运行时组件」
# 必须等于机器事实（API 快照 + `ComponentId::ALL`）。`check-docs.ps1` 只查链接/编号/H1，
# 查不出摘要数字过期；`gen-lua-api-docs.js --check` 只查文档桩清单，同样不覆盖摘要。
# 纯文本 + 两个源文件，毫秒级，`-MvpOnly` 也跑。缺 node 时显式跳过并注明未验证，不写成通过。
Write-Step "Documentation claims"
$docClaimsScript = Join-Path $projectRoot "scripts/verify/check-doc-claims.mjs"
if (Test-Path -LiteralPath $docClaimsScript) {
    $nodeCommand = Get-Command node -ErrorAction SilentlyContinue
    if (-not $nodeCommand) {
        Write-Host "doc_claims_skipped reason=node_missing (NOT verified)" -ForegroundColor Yellow
    }
    else {
        $claimsOutput = & node $docClaimsScript 2>&1
        $claimsExit = $LASTEXITCODE
        $claimsOutput | ForEach-Object { Write-Host $_ }
        if ($claimsExit -ne 0) {
            throw "check-doc-claims.mjs failed (exit code $claimsExit)"
        }
        $claimsSelfTest = & node $docClaimsScript "--self-test" 2>&1
        $claimsSelfExit = $LASTEXITCODE
        $claimsSelfTest | ForEach-Object { Write-Host $_ }
        if ($claimsSelfExit -ne 0) {
            throw "check-doc-claims.mjs --self-test failed (exit code $claimsSelfExit)"
        }
    }
}
else {
    throw "check-doc-claims.mjs missing: $docClaimsScript"
}

# 静默留痕门：把"已经决定要留痕的点"钉住。测试门守不住"只缺留痕"这类缺陷——见 docs/60 §10.7 的
# 反面对照（把已修的静默点合并回旧写法，全量测试照样全绿）。纯文件检查、毫秒级，与文档门同段：
# 放在最前面，`-MvpOnly` 也跑，留痕约定不该被快速路径跳过。
Write-Step "Silent-failure traces"
$tracesScript = Join-Path $projectRoot "scripts/verify/check-silent-traces.ps1"
if (Test-Path $tracesScript) {
    $tracesOutput = & powershell -NoProfile -ExecutionPolicy Bypass -File $tracesScript
    $tracesExit = $LASTEXITCODE
    $tracesOutput | ForEach-Object { Write-Host $_ }
    if ($tracesExit -ne 0) {
        throw "check-silent-traces.ps1 failed (exit code $tracesExit)"
    }
}

# vendor 补丁基线门：`[patch.crates-io]` 的 5 个 fork 携带 wasm32 必需补丁，升级上游后
# 极易被覆盖丢失（extern "C-unwind" 回归会令 wasm 上宿主函数返回 Err 的 pcall 崩溃，
# 而 boot 依旧全绿）。纯文件检查、约 1 秒，与文档门同段：`-MvpOnly` 也跑，
# 补丁丢失不该被快速路径跳过。明细见 engine/vendor/README.md。
Write-Step "Vendor patch baseline"
$vendorGateScript = Join-Path $projectRoot "scripts/verify/check-vendor-patches.ps1"
if (Test-Path $vendorGateScript) {
    $vendorOutput = & powershell -NoProfile -ExecutionPolicy Bypass -File $vendorGateScript
    $vendorExit = $LASTEXITCODE
    $vendorOutput | ForEach-Object { Write-Host $_ }
    if ($vendorExit -ne 0) {
        throw "check-vendor-patches.ps1 failed (exit code $vendorExit)"
    }
}

# 工具链锁定门：`stable` 漂移会让"本地能过、CI 不能过"变成不可复现的口水仗。
# 纯文件检查、约 1 秒，`-MvpOnly` 也跑；安全工具/网络相关的门不放这里。
Write-Step "Toolchain lock"
$toolchainLockScript = Join-Path $projectRoot "scripts/verify/check-toolchain-lock.ps1"
if (Test-Path -LiteralPath $toolchainLockScript) {
    $lockOutput = & powershell -NoProfile -ExecutionPolicy Bypass -File $toolchainLockScript
    $lockExit = $LASTEXITCODE
    $lockOutput | ForEach-Object { Write-Host $_ }
    if ($lockExit -ne 0) {
        throw "check-toolchain-lock.ps1 failed (exit code $lockExit)"
    }
}
else {
    throw "check-toolchain-lock.ps1 missing: $toolchainLockScript"
}

# 版本一致性门（P0-02）：引擎 workspace 版本与样板工程 `examples/game_api` 的 project.toml 版本必须一致，
# 且编辑器新建工程模板不再写死字面量版本（历史漂移：header.rs 写死 0.1.0 而引擎已 0.1.1）。
# 纯文件检查、约 1 秒，与文档门同段：`-MvpOnly` 也跑，版本漂移不该被快速路径跳过。
Write-Step "Project version consistency"
$versionGateScript = Join-Path $projectRoot "scripts/verify/check-project-version.ps1"
if (Test-Path -LiteralPath $versionGateScript) {
    $versionOutput = & powershell -NoProfile -ExecutionPolicy Bypass -File $versionGateScript
    $versionExit = $LASTEXITCODE
    $versionOutput | ForEach-Object { Write-Host $_ }
    if ($versionExit -ne 0) {
        throw "check-project-version.ps1 failed (exit code $versionExit)"
    }
}
else {
    throw "check-project-version.ps1 missing: $versionGateScript"
}
# 降耦合门（`docs/62` P1 ③④⑤）：wasm 图里的音频后端、`rustlua-scene` 图里的渲染/UI 层、
# 契约层 `rustlua-lua-api` 的本仓依赖，三条都必须为 0。跑三次 `cargo tree`（已编译时约 1-2 秒），
# 放在编译之前——它只看依赖图，不改产物；退化时能直接指到"哪一层又被拖回来了"。
Write-Step "Decoupling gate"
$decouplingScript = Join-Path $projectRoot "scripts/verify/check-decoupling.ps1"
if (Test-Path -LiteralPath $decouplingScript) {
    $decoupleOutput = & powershell -NoProfile -ExecutionPolicy Bypass -File $decouplingScript
    $decoupleExit = $LASTEXITCODE
    $decoupleOutput | ForEach-Object { Write-Host $_ }
    if ($decoupleExit -ne 0) {
        throw "check-decoupling.ps1 failed (exit code $decoupleExit)"
    }
}
else {
    throw "check-decoupling.ps1 missing: $decouplingScript"
}


# 供应链安全门：放编译之前。缺工具/DB 时 check-security 退 3（环境受限），
# 这里保留该读数并在结尾把总门降级为 PARTIAL，而不是 throw 成"代码红了"。
if ($Security) {
    Write-Step "Supply-chain security"
    $securityScript = Join-Path $projectRoot "scripts/verify/check-security.ps1"
    if (-not (Test-Path -LiteralPath $securityScript)) {
        throw "check-security.ps1 missing: $securityScript"
    }
    $securityArgs = @("-NoProfile", "-ExecutionPolicy", "Bypass", "-File", $securityScript, "-FetchForkUpstream")
    $sbomCandidate = Join-Path $projectRoot "artifacts\reports\rustlua.cdx.json"
    # M78 §26.3-30：缺 SBOM 不再静默跳过——先生成再比。gen-sbom.mjs 离线可跑
    # （输入只有 cargo metadata + engine/Cargo.lock，不联网、不重新解析依赖）；
    # 生成失败判红，杜绝"缺文件就把跳过态读成通过"。
    if (-not (Test-Path -LiteralPath $sbomCandidate)) {
        Write-Host "==> Generating SBOM (missing): $sbomCandidate" -ForegroundColor Cyan
        $genOutput = & node (Join-Path $projectRoot "scripts/release/gen-sbom.mjs") "--output" $sbomCandidate 2>&1
        $genExit = $LASTEXITCODE
        $genOutput | ForEach-Object { Write-Host $_ }
        if ($genExit -ne 0 -or -not (Test-Path -LiteralPath $sbomCandidate)) {
            throw "SBOM generation failed (exit code $genExit): $sbomCandidate"
        }
    }
    $securityArgs += @("-SbomPath", $sbomCandidate)
    $securityOutput = & powershell @securityArgs 2>&1
    $securityExit = $LASTEXITCODE
    $securityOutput | ForEach-Object { Write-Host $_ }
    if ($securityExit -eq 1) {
        throw "check-security.ps1 failed (exit code 1); see $securityOutput"
    }
    if ($securityExit -eq 3) {
        Write-Host "security_blocked: tools or advisory database unavailable (not a pass)" -ForegroundColor Yellow
        $securityBlocked = $true
    }
}
