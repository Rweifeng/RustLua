# 48-rustdoc-hooks.ps1 —— verify.ps1 的「文档面与门自身回归」阶段：rustdoc（警告即错误）、对外 Rust 符号面门、本地 pre-commit hook 回归。
# 由 scripts/verify/verify.ps1 点源（同一作用域）。本文件是「完整语句的顺序表」：不带 if/try 外壳，
# 不写 exit、不用 $PSScriptRoot（原因与替代写法见入口头部）。原 verify.ps1 第 778–862 行原样搬入，
# 整体去缩进到顶格（纯空白；来源清单 manifest.json 逐行可核）。2026-12-10 拆分。

# -Quick 跳过：`cargo doc --workspace` 是编译重活，而紧跟的对外符号面门**依赖它刚生成的产物**
# （见上面的 WP12 注释）。跳过 doc 却照跑符号面门，等于拿上一次的旧产物当证据——陈旧证据不算证据。
if (-not (Test-QuickSkip "Rustdoc (workspace, warnings are errors) + 对外 Rust 符号面门")) {
    # 优化项 10：rustdoc 必须是**零告警**的——失效的 intra-doc 链接是文档站点里点不开的按钮，
    # 而 `-D warnings` 让"新增一条断链"当场判红（存量已在本批清零）。
    # `$env.RUSTDOCFLAGS` 只在这一步生效，用 try/finally 复原，避免污染后面的 build/test。
    Write-Step "Rustdoc (workspace, warnings are errors)"
    $previousDocFlags = $env:RUSTDOCFLAGS
    try {
        $env:RUSTDOCFLAGS = "-D warnings"
        Invoke-Checked cargo @("doc", "--no-deps", "--workspace", "--lib")
    } finally {
        $env:RUSTDOCFLAGS = $previousDocFlags
    }

    # WP12 阶段 0：crate 对外 Rust 符号面的基线门。它读的就是上面 `cargo doc` 刚生成的产物
    # （`engine/target/doc/<crate>`），所以必须紧跟在那一步之后；判据是"路径 + 项的种类 + 方法还挂在
    # 哪个类型上"逐项与本地基线相同。
    # 抓的是模块拆分这一类事故：`impl` 块搬进 `pub mod` 子模块、`pub use` 漏了一项，都会多/少一条路径。
    # 缺 node 时按本仓库口径打印原因后跳过，绝不把"跳过"写成通过。
    # `baselines/` 在 .gitignore 里（本地基线不入库），干净 CI 必然没有这份 JSON；
    # 没有基线就显式跳过并说明，而不是让每个 push 都红在"baseline_missing"。
    # M77-01：渲染器搬进 `rustlua-gpu` 之后这条门盯**两份**基线（`engine` + `rustlua-gpu`），
    # 少任何一份都算"未运行"——只比对 engine 会漏掉整套 GPU 符号面。
    Write-Step "Crate public Rust surface"
    $baselinesDir = if ($env:RUSTLUA_BASELINES_DIR) { $env:RUSTLUA_BASELINES_DIR } else { Join-Path $projectRoot "baselines" }
    # M85-04（2026-11-26）：把两份基线入库到 `metrics/baselines/pub-surface/`（约 337 KB），
    # 本地 `baselines/` 缺失时回退到入库副本。旧行为是"干净检出/CI 必然 SKIP"——那条门
    # 于是永远不运行，等于没有符号面守卫。
    $committedPubDir = Join-Path $projectRoot "metrics\baselines\pub-surface"
    $pubSurfaceFiles = @("engine-pub-surface.json", "rustlua-gpu-pub-surface.json")
    $pubSurfaceBaselines = @($pubSurfaceFiles | ForEach-Object { Join-Path $baselinesDir $_ })
    $missingBaselines = @($pubSurfaceBaselines | Where-Object { -not (Test-Path -LiteralPath $_) })
    $committedBaselines = @($pubSurfaceFiles | ForEach-Object { Join-Path $committedPubDir $_ })
    $missingCommitted = @($committedBaselines | Where-Object { -not (Test-Path -LiteralPath $_) })
    if (Get-Command node -ErrorAction SilentlyContinue) {
        $pubSurfaceScript = Join-Path $projectRoot "scripts/verify/engine-pub-surface.mjs"
        if ($missingBaselines.Count -eq 0) {
            Invoke-Checked node @($pubSurfaceScript, "--check")
        } elseif ($missingCommitted.Count -eq 0) {
            Write-Host "  using committed baselines: $committedPubDir（本地 baselines/ 缺失）"
            $previousBaselinesDir = $env:RUSTLUA_BASELINES_DIR
            try {
                $env:RUSTLUA_BASELINES_DIR = $committedPubDir
                Invoke-Checked node @($pubSurfaceScript, "--check")
            } finally {
                $env:RUSTLUA_BASELINES_DIR = $previousBaselinesDir
            }
        } else {
            Write-Host "  [SKIP] 缺少本地与入库基线（$($missingBaselines -join '、')）：对外 Rust 符号面基线门未运行（不是通过）" -ForegroundColor Yellow
        }
    } else {
        Write-Host "  [SKIP] 未找到 node：对外 Rust 符号面基线门未运行（不是通过）" -ForegroundColor Yellow
    }
}

# -Quick 跳过：这一步量的是 pre-commit hook 自己的选路逻辑，不是这棵树的状态；它会另起临时
# git 仓库跑 cargo fmt，与「树是不是红的」无关，故不进快速读数。
if (-not (Test-QuickSkip "Local pre-commit hook regression")) {
    # 优化项 11：本地 pre-commit 门自身的回归。fmt/clippy 步查的是代码，这一步查的是
    # "提交前到底会不会有人被挡住"——hook 的选路、拦截与逃生门逻辑回归了，前面所有步都发现不了。
    # 它只用临时 git 仓库 + cargo fmt（零依赖、秒级）。退出码沿用本仓库口径：
    # 0=通过；3=环境受限（缺 git/cargo/sh）打印原因后跳过，绝不把"跳过"说成"通过"；其余=判红。
    Write-Step "Local pre-commit hook regression"
    $hookGateScript = Join-Path $projectRoot "scripts/test/test-git-hooks.ps1"
    $previousPreference = $ErrorActionPreference
    $ErrorActionPreference = "Continue"
    $hookGateOutput = & powershell -NoProfile -ExecutionPolicy Bypass -File $hookGateScript 2>&1
    $hookGateCode = $LASTEXITCODE
    $ErrorActionPreference = $previousPreference
    $hookLogLines = @()
    $hookGateOutput | ForEach-Object {
        $line = $_.ToString()
        Write-Host $line
        $hookLogLines += $line
    }
    Write-VerifyLog -Path $logPath -Lines $hookLogLines
    if ($hookGateCode -eq 3) {
        Write-Host "git_hooks_skipped reason=environment_limited exit=3（缺 git/cargo/sh；见上面一行原因）" -ForegroundColor Yellow
    }
    elseif ($hookGateCode -ne 0) {
        throw "Command failed (exit code $hookGateCode): powershell -File $hookGateScript"
    }
}
