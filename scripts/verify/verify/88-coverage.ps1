# 88-coverage.ps1 —— verify.ps1 的「覆盖率门」阶段：覆盖率采集 + 棘轮（-Coverage）。
# 由 scripts/verify/verify.ps1 点源（同一作用域）。本文件是「完整语句的顺序表」：不带 if/try 外壳，
# 不写 exit、不用 $PSScriptRoot（原因与替代写法见入口头部）。原 verify.ps1 第 2791–2804 行原样搬入，
# 整体去缩进到顶格（纯空白；来源清单 manifest.json 逐行可核）。2026-12-10 拆分。

Write-Step "Coverage gate (P4-01)"
$coverageScript = Join-Path $projectRoot "scripts/verify/check-coverage.ps1"
if (-not (Test-Path -LiteralPath $coverageScript)) {
    Write-Host "coverage_blocked reason=missing_script path=$coverageScript（P4-01 未落地）" -ForegroundColor Yellow
    Stop-VerifyBlocked -Reason "missing_script"
}
& powershell -NoProfile -ExecutionPolicy Bypass -File $coverageScript -RequireTool
if ($LASTEXITCODE -eq 3) {
    Write-Host "coverage_blocked reason=missing_tool_or_baseline（缺 cargo-llvm-cov / llvm-tools-preview / 基线；先跑 install-metrics-tools.ps1，见 metrics/README.md）" -ForegroundColor Yellow
    Stop-VerifyBlocked -Reason "missing_tool_or_baseline"
}
if ($LASTEXITCODE -ne 0) {
    throw "coverage gate failed (check-coverage.ps1 exit $LASTEXITCODE)"
}
