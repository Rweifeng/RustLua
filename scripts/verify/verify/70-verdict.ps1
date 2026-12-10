# 70-verdict.ps1 —— verify.ps1 的「结论」阶段：按模式打印 Quick / 证据 / 受限 / 通过的人读结论。
# 由 scripts/verify/verify.ps1 点源（同一作用域）。本文件是「完整语句的顺序表」：不带 if/try 外壳，
# 不写 exit、不用 $PSScriptRoot（原因与替代写法见入口头部）。原 verify.ps1 第 1682–1711 行原样搬入，
# 整体去缩进到顶格（纯空白；来源清单 manifest.json 逐行可核）。2026-12-10 拆分。

if ($quick) {
    # 「跳过绝不等于通过」：`-Quick` 的绿灯必须与「跑过全部」区分开——措辞与清单两处一起区分。
    $quickCompleted = $true
    Write-Host "`nQuick gate passed (PARTIAL). Log: $logPath" -ForegroundColor Green
}
elseif ($evidenceOnly) {
    # 证据模式的绿灯只证明这一段证据，不证明主门/预检；措辞上必须与"门全绿"区分。
    Write-Host "`nEvidence run completed (selected mode only; NOT a full quality-gate pass). Log: $logPath" -ForegroundColor Yellow
}
elseif ($securityBlocked) {
    # 环境受限不是通过：措辞与退出码都要与"全绿"区分。
    Write-Host "`nQuality gate PARTIAL: supply-chain security was BLOCKED (tools/advisory DB unavailable). Log: $logPath" -ForegroundColor Yellow
    Stop-VerifyBlocked -Reason "security_blocked"
}
else {
    # M85-04（2026-11-26）：全量门的"绿"里也可能含 [SKIP] 与 blocked 段落（如缺本地基线的
    # 对外符号面门、-Web 的环境受限 BLOCKED）。把数量写进结论行，避免 "Quality gate passed"
    # 被读成"所有东西都被验证了"——跳过/受限不是通过，这是本仓库一贯口径。
    $skippedTotal = 0
    $blockedTotal = 0
    if (Test-Path -LiteralPath $logPath) {
        $skippedTotal = @(Select-String -LiteralPath $logPath -Pattern '\[SKIP\]').Count
        $blockedTotal = Get-VerifyBlockedLineCount -LogPath $logPath
    }
    if ($skippedTotal -gt 0 -or $blockedTotal -gt 0) {
        Write-Host "`nQuality gate passed（unverified: skipped=$skippedTotal blocked_lines=$blockedTotal —— 'passed' 只覆盖真正跑过的步骤；SKIP/BLOCKED 不是通过）. Log: $logPath" -ForegroundColor Yellow
    } else {
        Write-Host "`nQuality gate passed. Log: $logPath" -ForegroundColor Green
    }
}
