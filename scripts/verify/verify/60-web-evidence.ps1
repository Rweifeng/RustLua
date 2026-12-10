# 60-web-evidence.ps1 —— verify.ps1 的「Web 证据（一）」阶段：证据根目录、超时预算、进度与子进程封装。
# 由 scripts/verify/verify.ps1 点源（同一作用域）。本文件是「完整语句的顺序表」：不带 if/try 外壳，
# 不写 exit、不用 $PSScriptRoot（原因与替代写法见入口头部）。原 verify.ps1 第 1077–1213 行原样搬入，
# 整体去缩进到顶格（纯空白；来源清单 manifest.json 逐行可核）。2026-12-10 拆分。

Write-Step "Web platform evidence"
$webEvidenceRoot = Join-Path $projectRoot "artifacts\logs\webgl"
New-Item -ItemType Directory -Force -Path $webEvidenceRoot | Out-Null
# 子进程 + **独立日志文件**：这两个脚本内部会起 node 静态服务器与无头浏览器（长命孙进程），
# 把它们的 stdout 接进本进程的管道会让质量门永远等不到 EOF（本轮实际踩到）。因此让子进程
# 自己写文件、只取退出码，再把要点抄进质量日志。
# 进度标记：CI 上发成 `::warning::` annotation（job 日志要认证才能读，annotation 不要），
# 本机只打一行普通输出。用途是把"卡住"和"在编译"区分开——2026-11-03 实测这一步在 CI 上
# 一个多小时没有任何输出，只能干等。
# **阶段流水账**：每一步都记一行到文件。CI 的 annotation 只在**步骤结束时**才刷新，
# 于是"步骤被 job 的 timeout 掐掉"这种收场**一条注解都读不到**（2026-11-03 实测：
# web-evidence 跑满 150 分钟被 cancel，annotations=0）。所以留一份文件，失败时把它
# 的尾巴一起倒出来——它不受 annotation 刷新时机影响。
$webPhaseLog = Join-Path $webEvidenceRoot "phases-$timestamp.log"
$emitProgress = {
    param([string]$Message)
    $line = "web evidence: $Message"
    Write-Host $line
    try { Write-VerifyLog -Path $webPhaseLog -Lines @("{0} web evidence: {1}" -f (Get-Date -Format "HH:mm:ss"), $Message) } catch { }
    if ($env:GITHUB_ACTIONS -eq 'true') { Write-Host "::warning::$line" }
}
$publishLimitMin = 75
if ($env:RUSTLUA_PUBLISH_TIMEOUT_MIN -match '^\d+$') { $publishLimitMin = [int]$env:RUSTLUA_PUBLISH_TIMEOUT_MIN }
# **整段证据的总预算**：单个阶段有界不代表整段有界——6 个阶段各烧满 10 分钟 + 发布 75 分钟
# 正好能把 150 分钟的 job 撑爆，而"被掐掉"比"判红"更糟：连注解都没有。默认 100 分钟，
# $env:RUSTLUA_WEB_EVIDENCE_TIMEOUT_MIN 可覆盖；超预算时**带着流水账判红**。
$webEvidenceLimitMin = 100
if ($env:RUSTLUA_WEB_EVIDENCE_TIMEOUT_MIN -match '^\d+$') { $webEvidenceLimitMin = [int]$env:RUSTLUA_WEB_EVIDENCE_TIMEOUT_MIN }
$webEvidenceStart = Get-Date
# 阶段子进程用**和本进程同一个宿主**：CI 的步骤跑在 pwsh 7 上，若这里固定写 powershell(5.1)，
# 子进程会继承 7 的 `PSModulePath` 却按 5.1 的 `$PSHOME` 找模块 ⇒ 用到才自动加载的命令
# 直接 CommandNotFoundException（2026-11-03 在发布子进程里实测过同一条）。本机只有 5.1，
# 父与子同宿主，故退回 powershell。
$childHostExe = (Get-Command pwsh -ErrorAction SilentlyContinue | Select-Object -First 1).Source
if (-not $childHostExe) { $childHostExe = (Get-Command pwsh -ErrorAction SilentlyContinue | Select-Object -First 1).Path }
if (-not $childHostExe) { $childHostExe = "powershell" }

$runWebEvidence = {
    param([string]$Script, [string]$Label, [string[]]$ExtraArgs = @())
    $logFile = Join-Path $webEvidenceRoot ("gate-" + $Label + "-$timestamp.log")
    $statusFile = "$logFile.status"
    # **有界等待**，不用 `-Wait`：`-Wait` 会等到整个进程树结束，而无头浏览器偶尔不自行退出，
    # 于是质量门会一直挂在那里（本轮实际踩到）。这里自己轮询 + 超时即杀，并把它当失败
    # ——宁可判红，也不要"卡住"。
    # 单个阶段的上限：900 秒（15 分钟）。**不要往下调**——这些阶段里有 `gpu-probe` /
    # `render-probe` 那种要在 CI 上冷编 wasm32 probe 的，本机秒级不代表 CI 秒级；
    # 真正的"整段有界"由下面的总预算（默认 100 分钟）负责，它到点会带着阶段流水账判红，
    # 既能给出文件名，也不会把"慢"误判成"红"。2026-11-03 的教训是"6×600 秒 + 发布 75 分钟
    # 正好撑爆 150 分钟的 job 并被无声掐掉"，解法是总预算 + 流水账，不是把单阶段掐到很短。
    $timeoutSeconds = 900
    # 总预算到点就判红（见上面 $webEvidenceLimitMin 的说明），并带上流水账尾巴。
    $spentMin = [int]((Get-Date) - $webEvidenceStart).TotalMinutes
    if ($spentMin -ge $webEvidenceLimitMin) {
        $phaseTail = "(no phases)"
        if (Test-Path -LiteralPath $webPhaseLog) { $phaseTail = ((Get-Content -LiteralPath $webPhaseLog -Tail 20) -join "`n") }
        throw "web evidence 总预算 ${webEvidenceLimitMin} 分钟用尽（停在阶段 '$Label' 之前）。阶段流水账：`n$phaseTail"
    }
    $startedAt = Get-Date
    $argumentList = @("-NoProfile", "-ExecutionPolicy", "Bypass", "-File", $Script, "-StatusFile", $statusFile) + $ExtraArgs
    & $emitProgress ("{0}_start timeout={1}s" -f $Label, $timeoutSeconds)
    $process = Start-Process -FilePath $childHostExe `
        -ArgumentList $argumentList `
        -PassThru -RedirectStandardOutput $logFile -RedirectStandardError "$logFile.err"
    if (-not $process.WaitForExit($timeoutSeconds * 1000)) {
        Write-Host "web evidence '$Label' timed out after ${timeoutSeconds}s; killing it" -ForegroundColor Yellow
        & $emitProgress ("{0}_timeout after={1}s" -f $Label, $timeoutSeconds)
        Stop-Process -Id $process.Id -Force -ErrorAction SilentlyContinue
        # 无头浏览器/静态服务器可能是**孙进程**：父进程被杀后仍会占着端口与文件句柄。
        # 只杀**本脚本那一类**进程（本轮的浏览器 + 只跑 `serve-static.js` 的 node），绝不按
        # 进程名一网打尽——开发机上还有别的 node（曾把 agent 自己的 node 也杀掉过）。
        Get-Process msedge, chrome -ErrorAction SilentlyContinue |
            Where-Object { $_.StartTime -gt (Get-Date).AddMinutes(-15) } |
            Stop-Process -Force -ErrorAction SilentlyContinue
        Get-CimInstance Win32_Process -Filter "Name = 'node.exe'" -ErrorAction SilentlyContinue |
            Where-Object { $_.CommandLine -and $_.CommandLine -like "*serve-static.js*" } |
            ForEach-Object { Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue }
        return [pscustomobject]@{ ExitCode = 1; StartedAt = $startedAt }
    }
    $lines = if (Test-Path -LiteralPath $logFile) { Get-Content -LiteralPath $logFile } else { @() }
    $lines | Select-Object -Last 12 | ForEach-Object { Write-Host $_ }
    # 失败时把子脚本日志的尾 40 行**逐行发成注解**：CI 上 job 日志要认证才能读，
    # 而"失败原因在子脚本的 stdout 里、只抄了 12 行"已经害过好几轮（2026-11-04：
    # bundle 阶段 0 个候选，否决理由就在被截掉的那几行里）。
    if ($env:GITHUB_ACTIONS -eq 'true') {
        $childExit = 1
        if (Test-Path -LiteralPath $statusFile) {
            $raw2 = (Get-Content -LiteralPath $statusFile -Raw).Trim() -replace '^exit=', ''
            [int]$p2 = 1
            if ([int]::TryParse($raw2, [ref]$p2)) { $childExit = $p2 }
        }
        if ($childExit -ne 0) {
            # **stderr 优先**：这套子脚本里真正的死因（编译错误、panic）几乎都在 stderr。
            # 2026-11-04 的 gpu-probe 就是：stdout 只有一行 `==> cargo build ...`，而
            # `mlua-sys: cannot locate zig` 的 panic 全在 stderr 里，于是注解只给出了
            # "它开始构建了"，看不出为什么没构建完。
            $errFile = "$logFile.err"
            if (Test-Path -LiteralPath $errFile) {
                foreach ($row in (Get-Content -LiteralPath $errFile -Tail 10)) {
                    $line2 = ("{0}" -f $row).TrimEnd()
                    if ($line2) { Write-Host "::error::web evidence $Label stderr: $line2" }
                }
            }
            foreach ($row in ($lines | Select-Object -Last 3)) {
                $line2 = ("{0}" -f $row).TrimEnd()
                if ($line2) { Write-Host "::error::web evidence $Label log: $line2" }
            }
        }
    }
    Write-VerifyLog -Path $logPath -Lines @($lines | ForEach-Object { $_.ToString() })
    if (Test-Path -LiteralPath "$logFile.err") {
        $errLines = Get-Content -LiteralPath "$logFile.err" -ErrorAction SilentlyContinue
        if ($errLines) {
            # 子脚本的错误写在 stderr：**必须**抄进门日志。本轮实际踩到："子脚本自己没 BOM、
            # WinPS 按 GBK 解码后把字符串终止符吃掉"→ 解析失败、stdout 空、若只看退出码与
            # 目录里最新摘要，就会读到上一轮的陈旧证据。
            Write-Host "web evidence '$Label' stderr:" -ForegroundColor Yellow
            $errLines | Select-Object -First 8 | ForEach-Object { Write-Host "  $_" }
            Write-VerifyLog -Path $logPath -Lines @($errLines | Select-Object -First 8 | ForEach-Object { "  $_" })
        }
    }
    # 退出码**只**认子进程自己写的状态文件：`Start-Process -PassThru -RedirectStandardOutput`
    # 返回的进程对象上 `ExitCode` 是 `$null`（本轮实测），`[int]$null` 静默变 0，于是"子进程
    # 失败"会被当成"通过"——本轮的陈旧摘要事件就是这么发生的。缺失状态文件即判失败。
    $exitCode = 1
    if (Test-Path -LiteralPath $statusFile) {
        $raw = (Get-Content -LiteralPath $statusFile -Raw).Trim()
        $parsed = 0
        if ([int]::TryParse(($raw -replace '^exit=', ''), [ref]$parsed)) {
            $exitCode = $parsed
        }
    }
    else {
        Write-Host "web evidence '$Label' wrote no status file (treated as failure)" -ForegroundColor Yellow
    }
    & $emitProgress ("{0}_done exit={1} elapsed={2}s" -f $Label, $exitCode, [int]((Get-Date) - $startedAt).TotalSeconds)
    return [pscustomobject]@{ ExitCode = $exitCode; StartedAt = $startedAt }
}
