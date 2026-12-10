# 89-metrics.ps1 —— verify.ps1 的「度量门」阶段：尺寸采集、cfg 门与趋势检查（-Metrics）。
# 由 scripts/verify/verify.ps1 点源（同一作用域）。本文件是「完整语句的顺序表」：不带 if/try 外壳，
# 不写 exit、不用 $PSScriptRoot（原因与替代写法见入口头部）。原 verify.ps1 第 2810–2850 行原样搬入，
# 整体去缩进到顶格（纯空白；来源清单 manifest.json 逐行可核）。2026-12-10 拆分。

Write-Step "Metrics gate (P4-04/06/07)"
$cfgScript = Join-Path $projectRoot "scripts/verify/check-cfg-coverage.ps1"
if (-not (Test-Path -LiteralPath $cfgScript)) {
    Write-Host "metrics_blocked reason=missing_script path=$cfgScript（P4-02 未落地）" -ForegroundColor Yellow
    Stop-VerifyBlocked -Reason "missing_script"
}
& powershell -NoProfile -ExecutionPolicy Bypass -File $cfgScript
if ($LASTEXITCODE -ne 0) {
    throw "cfg coverage gate failed (check-cfg-coverage.ps1 exit $LASTEXITCODE)"
}
$measureScript = Join-Path $projectRoot "scripts/metrics/measure-artifacts.mjs"
if (-not (Test-Path -LiteralPath $measureScript)) {
    Write-Host "metrics_blocked reason=missing_script path=$measureScript（P4-06/07 未落地）" -ForegroundColor Yellow
    Stop-VerifyBlocked -Reason "missing_script"
}
$metricsArtifacts = Join-Path $projectRoot "artifacts\metrics"
New-Item -ItemType Directory -Force -Path $metricsArtifacts | Out-Null
node $measureScript --kind binary --out (Join-Path $metricsArtifacts "binaries.json")
if ($LASTEXITCODE -ne 0) {
    throw "binary size collection failed (exit $LASTEXITCODE)"
}
node $measureScript --kind package --project $defaultGameProject --out (Join-Path $metricsArtifacts "packages.json")
if ($LASTEXITCODE -ne 0) {
    throw "package size collection failed (exit $LASTEXITCODE)"
}
$checkMetrics = Join-Path $projectRoot "scripts/verify/check-metrics.ps1"
if (-not (Test-Path -LiteralPath $checkMetrics)) {
    Write-Host "metrics_blocked reason=missing_script path=$checkMetrics（P4-04 未落地）" -ForegroundColor Yellow
    Stop-VerifyBlocked -Reason "missing_script"
}
# 刚采集的两份产物必须**入库**再比对，否则趋势库永远只有旧样本（旧行为：这里不带 -DoCollect，
# check-metrics 又从不 ingest ⇒ 干净树上结构性 BLOCKED；2026-11-26 修复）。
& powershell -NoProfile -ExecutionPolicy Bypass -File $checkMetrics -DoCollect
if ($LASTEXITCODE -eq 3) {
    Write-Host "metrics_blocked reason=insufficient_history（缺同指纹历史样本；先入库，见 docs/70 §3.4/§8）" -ForegroundColor Yellow
    Stop-VerifyBlocked -Reason "insufficient_history"
}
if ($LASTEXITCODE -ne 0) {
    throw "metrics trend check failed (check-metrics.ps1 exit $LASTEXITCODE)"
}
Write-Host "metrics_gate_passed" -ForegroundColor Green
