# 10-helpers.ps1 —— verify.ps1 的「工具函数」阶段：Write-Step / Invoke-Checked / Invoke-Captured，以及结构化结论行用到的函数。
# 由 scripts/verify/verify.ps1 点源（同一作用域）。本文件是「完整语句的顺序表」：不带 if/try 外壳，
# 不写 exit、不用 $PSScriptRoot（原因与替代写法见入口头部）。原 verify.ps1 第 165–215 行原样搬入，
# 整体去缩进到顶格（纯空白；来源清单 manifest.json 逐行可核）。2026-12-10 拆分。

function Write-Step([string]$Message) {
    Write-Host "`n==> $Message" -ForegroundColor Cyan
    # 结论行用：记下本步名字（判红时 last_step 指向出事的那一步）。
    [void]$verifySteps.Add($Message)
}

function Invoke-Checked([string]$File, [string[]]$Arguments, [switch]$QuietOutput) {
    $command = "$File $($Arguments -join ' ')"
    Write-Host "> $command" -ForegroundColor DarkGray

    $previousPreference = $ErrorActionPreference
    $ErrorActionPreference = "Continue"
    $output = & $File @Arguments 2>&1
    $exitCode = $LASTEXITCODE
    $ErrorActionPreference = $previousPreference

    # `-QuietOutput`：成功时**不**进 stdout/日志的步骤（目前只有 `cargo metadata`——它往 stdout
    # 倒的是整份 workspace JSON，几十 KB 机器可读噪音，人读质量日志时只会把真正的红淹掉）。
    # 判红时照样把捕获到的输出原样打出来：不能出现"失败了却看不到原因"。
    if ($QuietOutput -and $exitCode -eq 0) {
        Write-VerifyLog -Path $logPath -Lines @("> $command (ok; $($output.Count) 行输出按 -QuietOutput 抑制)")
        return
    }

    $logLines = @()
    $output | ForEach-Object {
        $line = $_.ToString()
        Write-Host $line
        $logLines += $line
    }
    Write-VerifyLog -Path $logPath -Lines $logLines

    if ($exitCode -ne 0) {
        throw "Command failed (exit code $exitCode): $command"
    }
}

# 捕获输出但**不**让原生命令的 stderr 变成终止错误。
# PS 5.1 在 `$ErrorActionPreference = "Stop"` 下会把 `cargo` 的 linker warning 当成
# NativeCommandError，命令还没跑完就抛——`editor --check` 曾因此在“构建成功”时被误判红。
function Invoke-Captured([string]$File, [string[]]$Arguments) {
    Write-Host "> $File $($Arguments -join ' ')" -ForegroundColor DarkGray
    $previousPreference = $ErrorActionPreference
    $ErrorActionPreference = "Continue"
    try {
        $output = & $File @Arguments 2>&1
        $exitCode = $LASTEXITCODE
    }
    finally {
        $ErrorActionPreference = $previousPreference
    }
    [pscustomobject]@{ Output = $output; ExitCode = $exitCode }
}

# ── 结构化结论行（2026-12-10 随阶段拆分新增）──────────────────────────────────────────
# 为什么要它：此前结论只经 Write-Host 打到控制台，**不进质量日志**，事后翻日志看不到这次到底是
# pass / partial / blocked / fail；「unverified」计数靠正则扫日志，还会把 cargo test 的用例名
# （`test x::y::…_is_blocked … ok`）数成受限事件。结论行是唯一出口：一行 key=value，
# 控制台与质量日志各写一份，字段逐个可核对。

# 结论行里的值默认是「不含空白的 token」；带空格/等号/引号的（步骤名、失败原因）加引号、
# 折叠空白并截到 200 字符，保证整行仍是「空格分隔的 key=value」。
function Format-VerifyResultValue([string]$Value) {
    $clean = (($Value -replace '[\r\n]+', ' ') -replace '\s+', ' ').Trim()
    if ($clean.Length -gt 200) { $clean = $clean.Substring(0, 200) + "..." }
    if ($clean -match '[\s="]') { return '"' + ($clean -replace '"', "'") + '"' }
    return $clean
}

# 日志里的「受限事件」行数：只数**门自己打的状态行**——锚定行首、区分大小写、按已知的状态行前缀匹配。
# 不能用 "BLOCKED" 这类裸词：Select-String 默认不区分大小写，裸词会把 cargo test 的用例名、
# 各门 --self-test 打印的用例名与模拟提示、乃至上一行结论行里的 `blocked_lines=` 都数进来
# （2026-12-10 实测：同一份完整门日志旧口径 5 条里 4 条是用例名；一次 -Quick 日志 9 条里 5 条是自测输出）。
function Get-VerifyBlockedLineCount([string]$LogPath) {
    if (-not $LogPath -or -not (Test-Path -LiteralPath $LogPath)) { return 0 }
    $pattern = '^\s*(quality_gate_blocked|security_blocked|git_hooks_skipped|coverage_blocked|metrics_blocked|web_evidence_blocked|wasm_lua_(skipped|blocked)|webgl_[a-z0-9_]+_skipped|gpu_probe_skipped|render_probe_skipped|web_evidence_policy status=blocked|hardware_evidence_policy [a-z0-9_]+=blocked)'
    $hits = @(Select-String -LiteralPath $LogPath -CaseSensitive -Pattern $pattern)
    return $hits.Count
}

# 写结构化结论行：一次运行只出一行，**先进控制台再进日志**（日志写失败只告警，不吞结论）。
#   verdict   pass=全量门通过 / partial=-Quick / evidence=单一证据模式 / blocked=环境受限(退 3) / fail=判红(退 1)
#   mode      本次开启的开关（多个用 + 连接；一个都没开就是 full）
#   steps / last_step   走到了第几步、最后开始的是哪一步（判红时定位用）
#   quick_skipped       -Quick 登记的跳过数（Test-QuickSkip 的清单，精确）
#   blocked_lines       质量日志里的受限事件行数（见 Get-VerifyBlockedLineCount）
#   head / tree         被测的提交与工作树状态（dirty 说明读数不对应任何一个提交）
#   started / duration_s / log   起跑时间、耗时、质量日志（仓库根相对路径）
function Write-VerifyResult([string]$Verdict, [int]$ExitCode, [string]$Reason = "") {
    if ($script:verifyResultEmitted) { return }
    $script:verifyResultEmitted = $true
    $modes = [System.Collections.Generic.List[string]]::new()
    if ($quick) { $modes.Add("quick") }
    if ($Mvp) { $modes.Add("mvp") }
    if ($MvpOnly) { $modes.Add("mvp_only") }
    if ($Benchmarks) { $modes.Add("benchmarks") }
    if ($Web) { $modes.Add("web") }
    if ($WasmLua) { $modes.Add("wasm_lua") }
    if ($Security) { $modes.Add("security") }
    if ($Coverage) { $modes.Add("coverage") }
    if ($Metrics) { $modes.Add("metrics") }
    if ($OverlayBench) { $modes.Add("overlay_bench") }
    if ($modes.Count -eq 0) { $modes.Add("full") }

    $lastStep = "-"
    if ($verifySteps.Count -gt 0) { $lastStep = $verifySteps[$verifySteps.Count - 1] }
    $blockedLines = Get-VerifyBlockedLineCount -LogPath $logPath

    # git 读不到（不是仓库、index 被锁、没装 git）就如实写 unknown，不让结论行把门带红。
    $head = "unknown"
    $tree = "unknown"
    $previousPreference = $ErrorActionPreference
    $ErrorActionPreference = "Continue"
    try {
        $headText = (& git -C $projectRoot rev-parse --short HEAD 2>$null) -join ""
        if ($LASTEXITCODE -eq 0 -and $headText.Trim()) { $head = $headText.Trim() }
        $statusLines = @(& git -C $projectRoot status --porcelain 2>$null)
        if ($LASTEXITCODE -eq 0) {
            if ($statusLines.Count -gt 0) { $tree = "dirty" } else { $tree = "clean" }
        }
    }
    catch {
        $head = "unknown"
        $tree = "unknown"
    }
    finally {
        $ErrorActionPreference = $previousPreference
    }

    $relativeLog = "$logPath"
    if ($projectRoot -and $logPath -and $logPath.StartsWith($projectRoot, [System.StringComparison]::OrdinalIgnoreCase)) {
        $relativeLog = ($logPath.Substring($projectRoot.Length).TrimStart('\', '/') -replace '\\', '/')
    }

    $fields = [System.Collections.Generic.List[string]]::new()
    $fields.Add("verdict=$Verdict")
    $fields.Add("exit=$ExitCode")
    $fields.Add("mode=$($modes -join '+')")
    $fields.Add("steps=$($verifySteps.Count)")
    $fields.Add("last_step=$(Format-VerifyResultValue $lastStep)")
    $fields.Add("quick_skipped=$($skippedByQuick.Count)")
    $fields.Add("blocked_lines=$blockedLines")
    if ($Reason) { $fields.Add("reason=$(Format-VerifyResultValue $Reason)") }
    $fields.Add("head=$head")
    $fields.Add("tree=$tree")
    $fields.Add("started=$($verifyStartedAt.ToString('yyyy-MM-ddTHH:mm:sszzz'))")
    $fields.Add("duration_s=$([int]((Get-Date) - $verifyStartedAt).TotalSeconds)")
    $fields.Add("log=$(Format-VerifyResultValue $relativeLog)")
    $line = "verify_result " + ($fields -join ' ')

    $color = "Red"
    if ($ExitCode -eq 0) { $color = "Green" } elseif ($ExitCode -eq 3) { $color = "Yellow" }
    Write-Host $line -ForegroundColor $color
    if (-not $logPath) { return }
    try {
        if (Get-Command Write-VerifyLog -ErrorAction SilentlyContinue) { Write-VerifyLog -Path $logPath -Lines @($line) }
        else { Add-Content -Path $logPath -Value $line -Encoding UTF8 }
    }
    catch {
        Write-Host "verify_result_log_write_failed reason=$($_.Exception.Message)（结论行已打到控制台，日志里缺这一行）" -ForegroundColor Yellow
    }
}

# 环境受限（BLOCKED = 退 3）。阶段文件里不能写 `exit 3`，所以统一改成「记下原因 + 抛出」，
# 由入口的 catch 打结论行并以 3 退出。调用点的 Write-Host 提示行保持原样，人读的措辞不变。
function Stop-VerifyBlocked([string]$Reason) {
    $script:verifyBlockedReason = $Reason
    throw "verify_blocked reason=$Reason"
}
