# 85-wasm-lua.ps1 —— verify.ps1 的「wasm Lua 证据」阶段：no-modules 桥与 gpu2d 宿主画布的 Node 验证。
# 由 scripts/verify/verify.ps1 点源（同一作用域）。本文件是「完整语句的顺序表」：不带 if/try 外壳，
# 不写 exit、不用 $PSScriptRoot（原因与替代写法见入口头部）。原 verify.ps1 第 2730–2785 行原样搬入，
# 整体去缩进到顶格（纯空白；来源清单 manifest.json 逐行可核）。2026-12-10 拆分。

Write-Step "wasm Lua runtime evidence"
$wasmEvidenceRoot = Join-Path $projectRoot "artifacts\logs\wasm-lua"
New-Item -ItemType Directory -Force -Path $wasmEvidenceRoot | Out-Null
$wasmScript = Join-Path $projectRoot "scripts\verify\verify-wasm-lua.ps1"
if (-not (Test-Path -LiteralPath $wasmScript)) {
    throw "wasm-lua verification script not found: $wasmScript"
}
$logFile = Join-Path $wasmEvidenceRoot "gate-wasm-lua-$timestamp.log"
$statusFile = "$logFile.status"
$timeoutSeconds = 900
$process = Start-Process -FilePath "powershell" `
    -ArgumentList @("-NoProfile", "-ExecutionPolicy", "Bypass", "-File", $wasmScript, "-StatusFile", $statusFile) `
    -PassThru -RedirectStandardOutput $logFile -RedirectStandardError "$logFile.err"
if (-not $process.WaitForExit($timeoutSeconds * 1000)) {
    Write-Host "wasm-lua evidence timed out after ${timeoutSeconds}s; killing it" -ForegroundColor Yellow
    Stop-Process -Id $process.Id -Force -ErrorAction SilentlyContinue
    throw "wasm-lua verification timed out (treated as failure, not skip)"
}
$lines = if (Test-Path -LiteralPath $logFile) { Get-Content -LiteralPath $logFile } else { @() }
$lines | Select-Object -Last 20 | ForEach-Object { Write-Host $_ }
Write-VerifyLog -Path $logPath -Lines @($lines | ForEach-Object { $_.ToString() })
if (Test-Path -LiteralPath "$logFile.err") {
    $errLines = Get-Content -LiteralPath "$logFile.err" -ErrorAction SilentlyContinue
    if ($errLines) {
        Write-Host "wasm-lua evidence stderr:" -ForegroundColor Yellow
        $errLines | Select-Object -First 12 | ForEach-Object { Write-Host "  $_" }
        Write-VerifyLog -Path $logPath -Lines @($errLines | Select-Object -First 12 | ForEach-Object { "  $_" })
    }
}
$exitCode = 1
if (Test-Path -LiteralPath $statusFile) {
    $raw = (Get-Content -LiteralPath $statusFile -Raw).Trim()
    $parsed = 0
    if ([int]::TryParse(($raw -replace '^exit=', ''), [ref]$parsed)) {
        $exitCode = $parsed
    }
}
else {
    Write-Host "wasm-lua evidence wrote no status file (treated as failure)" -ForegroundColor Yellow
}
if ($exitCode -eq 1) {
    throw "wasm-lua verification FAILED (verify-wasm-lua.ps1 exit 1)"
}
if ($exitCode -eq 0) {
    # 成功必须是**本轮**的新鲜证据：wrapper 自己会在通过时打 wasm_lua_ok，日志里没有
    # 就说明读到的是陈旧/空输出——退出码 0 不足以证明"这一次真的跑过了"。
    $hasOk = $false
    foreach ($line in $lines) { if ($line -match 'wasm_lua_ok') { $hasOk = $true } }
    if (-not $hasOk) {
        throw "wasm-lua verification reported success but wrote no wasm_lua_ok line (stale evidence is not evidence)"
    }
    Write-Host "wasm_lua_ok (no-modules bridge + gpu2d host probe passed)" -ForegroundColor Green
}
else {
    Write-Host "wasm_lua_skipped reason=environment_limited exit=$exitCode (缺 node/wasm32 target/zig/wasm-bindgen)" -ForegroundColor Yellow
}
