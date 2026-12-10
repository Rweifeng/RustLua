# 55-editor-evidence.ps1 —— verify.ps1 的「编辑器实机证据」阶段：空间迁移报告、编辑器性能基线、GUI smoke。
# 由 scripts/verify/verify.ps1 点源（同一作用域）。本文件是「完整语句的顺序表」：不带 if/try 外壳，
# 不写 exit、不用 $PSScriptRoot（原因与替代写法见入口头部）。原 verify.ps1 第 952–1066 行原样搬入，
# 整体去缩进到顶格（纯空白；来源清单 manifest.json 逐行可核）。2026-12-10 拆分。

# -Quick 跳过：以下三步都是「跑起编辑器进程」的重活（空间迁移报告 / 性能基线 / GUI smoke），
# 都要完整构建编辑器。它们量的是能力与性能，不是这棵树当下红不红。
if (-not (Test-QuickSkip "Spatial migration report + Editor performance baseline + Editor GUI smoke")) {
    # docs/54 §8-⑧：空间迁移命令必须**每次**都给出可归档的报告 artifact，并且示例工程里
    # 一个实体都不该被拒（refused=0）、一处旧设计都不该命中（removed=0）。把报告落盘后逐条断言，
    # 因此"迁移干净"是每次 verify 重新证明的事实，而不是一次性的手工检查。
    Write-Step "Spatial migration report"
    Push-Location $projectRoot
    try {
        $migrationReportPath = Join-Path $baselinesRoot "spatial-migration-report.txt"
        $migration = Invoke-Captured cargo @("run", "--quiet", "--manifest-path", "engine/Cargo.toml", "-p", "editor", "--", "--project", $defaultGameProject, "--migrate-spatial", "--migrate-report", $migrationReportPath)
        $migrationOutput = $migration.Output
        $migrationExit = $migration.ExitCode
        $migrationOutput | ForEach-Object { Write-Host $_ }
        if ($migrationExit -ne 0) {
            throw "spatial migration dry-run failed (exit code $migrationExit)"
        }
        if (-not (Test-Path -LiteralPath $migrationReportPath)) {
            throw "spatial migration report was not written: $migrationReportPath"
        }
        $migrationText = Get-Content -Raw -LiteralPath $migrationReportPath
        if ($migrationText -notmatch "spatial_migration_ok") {
            throw "spatial migration report has no spatial_migration_ok summary line"
        }
        if ($migrationText -notmatch "refused=0") {
            throw "spatial migration report lists refused entities (not losslessly migratable)"
        }
        if ($migrationText -notmatch "removed=0") {
            throw "spatial migration report lists removed legacy designs (docs/30 compatibility table)"
        }
    }
    finally {
        Pop-Location
    }

    # docs/55 阶段 0 / ER-01：编辑器自身的性能基线必须**每次**给出可归档报告，并且每个场景的
    # 不变量（10k 实体扁平化、100k 日志有界、历史预算、后台扫描、保存/加载往返一致）都要通过。
    # 命令在有场景不达标时以退出码 2 结束，因此这里既拿到数字也拿到判定。
    Write-Step "Editor performance baseline"
    Push-Location $projectRoot
    try {
        $editorBaselinePath = Join-Path $baselinesRoot "editor-baseline.txt"
        $editorBaseline = Invoke-Captured cargo @("run", "--quiet", "--manifest-path", "engine/Cargo.toml", "-p", "editor", "--", "--perf-baseline", "--perf-report", $editorBaselinePath)
        $editorBaselineOutput = $editorBaseline.Output
        $editorBaselineExit = $editorBaseline.ExitCode
        $editorBaselineOutput | ForEach-Object { Write-Host $_ }
        if ($editorBaselineExit -ne 0) {
            throw "editor performance baseline failed (exit code $editorBaselineExit); report: $editorBaselinePath"
        }
        if (-not (Test-Path -LiteralPath $editorBaselinePath)) {
            throw "editor performance baseline report was not written: $editorBaselinePath"
        }
        $editorBaselineText = Get-Content -Raw -LiteralPath $editorBaselinePath
        if ($editorBaselineText -notmatch "result=ok") {
            throw "editor performance baseline report has no result=ok summary line"
        }
        if ($editorBaselineText -notmatch "failed=0") {
            throw "editor performance baseline report lists failed scenarios"
        }
        # 上面的检查只证明场景自报的不变量通过，**不约束耗时**。这里把每个场景的 p95 与
        # `metrics/editor-perf-budgets.json` 的硬上限比较：超预算、报告里出现没有预算的场景、
        # 预算里的场景从报告消失，三者都判红（新增/删除慢场景不能悄悄绕过门）。
        # 同机同比仍由趋势库（`trend_db.py check`）负责，两层互补。
        $editorPerfGate = Join-Path $projectRoot "scripts/verify/check-editor-perf.ps1"
        $editorPerfBudget = Join-Path $projectRoot "metrics/editor-perf-budgets.json"
        if (-not (Test-Path -LiteralPath $editorPerfGate)) {
            throw "editor performance budget gate missing: $editorPerfGate"
        }
        $budgetSelfTest = & powershell -NoProfile -ExecutionPolicy Bypass -File $editorPerfGate -SelfTest
        $budgetSelfExit = $LASTEXITCODE
        $budgetSelfTest | ForEach-Object { Write-Host $_ }
        if ($budgetSelfExit -ne 0) {
            throw "editor performance budget gate self-test failed (exit code $budgetSelfExit)"
        }
        $budgetOutput = & powershell -NoProfile -ExecutionPolicy Bypass -File $editorPerfGate -Report $editorBaselinePath -Budget $editorPerfBudget
        $budgetExit = $LASTEXITCODE
        $budgetOutput | ForEach-Object { Write-Host $_ }
        if ($budgetExit -ne 0) {
            throw "editor performance budget gate failed (exit code $budgetExit); report: $editorBaselinePath"
        }
    }
    finally {
        Pop-Location
    }

    # docs/55 阶段 0「GUI smoke 清单落地」：无窗口的**合成输入整帧**用例（层级点击/多选/范围选、
    # 键盘快捷键、Scene View 真实指针拖动、未保存保护弹窗、DPI×resize 组合下的行高与画布几何）。
    # 它覆盖的是"整帧 + 真实 egui 事件路径"，与下面的基线（`--perf-baseline`）互补：
    # 基线量性能与几何，这里量**交互语义**。有用例失败时退出码为 2。
    Write-Step "Editor GUI smoke (synthetic full frames)"
    Push-Location $projectRoot
    try {
        $guiSmokePath = Join-Path $baselinesRoot "editor-gui-smoke.txt"
        $guiSmoke = Invoke-Captured cargo @("run", "--quiet", "--manifest-path", "engine/Cargo.toml", "-p", "editor", "--", "--gui-smoke", "--gui-report", $guiSmokePath)
        $guiSmokeOutput = $guiSmoke.Output
        $guiSmokeExit = $guiSmoke.ExitCode
        $guiSmokeOutput | ForEach-Object { Write-Host $_ }
        if ($guiSmokeExit -ne 0) {
            throw "editor GUI smoke failed (exit code $guiSmokeExit); report: $guiSmokePath"
        }
        if (-not (Test-Path -LiteralPath $guiSmokePath)) {
            throw "editor GUI smoke report was not written: $guiSmokePath"
        }
        $guiSmokeText = Get-Content -Raw -LiteralPath $guiSmokePath
        if ($guiSmokeText -notmatch "result=ok") {
            throw "editor GUI smoke report has no result=ok summary line"
        }
        if ($guiSmokeText -notmatch "failed=0") {
            throw "editor GUI smoke report lists failed cases"
        }
    }
    finally {
        Pop-Location
    }
}
