# check-verify-stages.ps1 —— verify.ps1 阶段化之后的结构守卫 + 结论行自测（入口在预检之前调用）。
#
# 为什么需要它（2026-12-10 拆分时在 Windows PowerShell 5.1 上实测）：verify.ps1 拆成「入口 + 点源的
# 阶段文件」之后，有三件事从「写错就报错」变成了「写错也照跑」：
#   ① 阶段文件里写 `exit 3`：点源文件里的 exit **只结束那个文件**，入口会接着往下跑——BLOCKED 变假绿；
#   ② 阶段文件里用 `$PSScriptRoot`：它是「所在文件的目录」，指向 verify/ 而不是 scripts/verify/；
#   ③ 新增阶段文件忘了在入口点源，或入口点源了一个不存在的文件。
# 这三条只靠人记守不住，所以钉成门。另带结论行（Write-VerifyResult）的自测：字段格式、一次运行只出
# 一行、受限路径的原因传递、日志里确实写进去了。
#
# 用法：
#   powershell -NoProfile -ExecutionPolicy Bypass -File scripts/verify/check-verify-stages.ps1
#
# 退出码：0 = 通过；1 = 任一项不符（逐条打印）。只读文件、只解析，不执行任何阶段，秒级完成。
# 本脚本由 verify.ps1 入口以 Windows PowerShell 5.1 调用，勿使用 pwsh 7 专属语法。

[CmdletBinding()]
param()

$ErrorActionPreference = "Stop"
$verifyRoot = $PSScriptRoot
$entryPath = Join-Path $verifyRoot "verify.ps1"
$stageRoot = Join-Path $verifyRoot "verify"
$script:failCount = 0
$script:checkCount = 0

function Assert-That([bool]$Condition, [string]$Message) {
    $script:checkCount++
    if (-not $Condition) {
        Write-Host "[FAIL] $Message" -ForegroundColor Red
        $script:failCount++
    }
}

# ---- 1) 阶段文件：BOM、可单独解析、无 exit、无 $PSScriptRoot、无 param() --------------------
$stages = @(Get-ChildItem -LiteralPath $stageRoot -Filter "*.ps1" -File | Sort-Object Name)
Assert-That ($stages.Count -gt 0) "阶段目录里没有 .ps1：$stageRoot"
foreach ($stage in $stages) {
    $bytes = [IO.File]::ReadAllBytes($stage.FullName)
    Assert-That ($bytes.Length -ge 3 -and $bytes[0] -eq 0xEF -and $bytes[1] -eq 0xBB -and $bytes[2] -eq 0xBF) "$($stage.Name) 缺 UTF-8 BOM"
    $text = [IO.File]::ReadAllText($stage.FullName)
    $tokens = $null
    $errors = $null
    $ast = [System.Management.Automation.Language.Parser]::ParseFile($stage.FullName, [ref]$tokens, [ref]$errors)
    if ($errors.Count -gt 0) {
        Assert-That $false "$($stage.Name) 不能单独解析（$($errors.Count) 处；首处：第 $($errors[0].Extent.StartLineNumber) 行 $($errors[0].Message)）"
        continue
    }
    $exits = @($ast.FindAll({ param($node) $node -is [System.Management.Automation.Language.ExitStatementAst] }, $true))
    if ($exits.Count -gt 0) {
        $lines = @($exits | ForEach-Object { $_.Extent.StartLineNumber }) -join ","
        Assert-That $false "$($stage.Name) 含 exit 语句（第 $lines 行）：点源文件里的 exit 只结束该文件，BLOCKED 会变假绿；改用 Stop-VerifyBlocked"
    }
    # 按变量引用节点判断，不看文本：文件头注释里就写着「不要用 $PSScriptRoot」，按文本搜会误中。
    $rootRefs = @($ast.FindAll({ param($node) $node -is [System.Management.Automation.Language.VariableExpressionAst] -and $node.VariablePath.UserPath -eq "PSScriptRoot" }, $true))
    if ($rootRefs.Count -gt 0) {
        $lines = @($rootRefs | ForEach-Object { $_.Extent.StartLineNumber }) -join ","
        Assert-That $false "$($stage.Name) 引用了 `$PSScriptRoot（第 $lines 行）：那是阶段目录，不是入口目录；改用 `$verifyScriptRoot"
    }
    Assert-That ($null -eq $ast.ParamBlock) "$($stage.Name) 带 param() 块：参数与开关只在入口声明一次"
}

# ---- 2) 入口：阶段文件各被点源一次、顺序与文件名一致；入口自己不带阶段逻辑 ------------------
$entryLines = [IO.File]::ReadAllLines($entryPath)
$dotPattern = '^\s*\. \(Join-Path \$verifyStageRoot "([^"]+)"\)\s*$'
$dotted = @(foreach ($line in $entryLines) { if ($line -match $dotPattern) { $Matches[1] } })
$expected = @($stages | ForEach-Object { $_.Name })
Assert-That (($dotted -join "|") -eq ($expected -join "|")) "入口点源的阶段与顺序和阶段目录不一致：入口=[$($dotted -join ', ')] 目录=[$($expected -join ', ')]"
$entryText = [IO.File]::ReadAllLines($entryPath) -join "`n"
Assert-That ($entryText.Contains('$verifyScriptRoot = $PSScriptRoot')) "入口没有定义 `$verifyScriptRoot（阶段文件靠它定位 scripts/verify/）"
Assert-That ($entryText.Contains('Write-VerifyResult -Verdict "fail"') -and $entryText.Contains('Write-VerifyResult -Verdict "blocked"')) "入口的 catch 不再给 fail / blocked 出结论行"
$entryTokens = $null
$entryErrors = $null
[void][System.Management.Automation.Language.Parser]::ParseFile($entryPath, [ref]$entryTokens, [ref]$entryErrors)
Assert-That ($entryErrors.Count -eq 0) "入口 verify.ps1 解析错误 $($entryErrors.Count) 处"

# ---- 3) 结论行自测：用真实的 10-helpers.ps1，在一个临时目录里跑一遍各条路径 ----------------
# 自测用的上下文全部是本脚本作用域里的变量——Write-VerifyResult 与阶段文件一样按动态作用域读它们。
$tempRoot = Join-Path ([IO.Path]::GetTempPath()) ("rustlua-verify-stages-" + [guid]::NewGuid().ToString("N"))
try {
    New-Item -ItemType Directory -Force -Path $tempRoot | Out-Null
    $logPath = Join-Path $tempRoot "verify-selftest.log"
    $projectRoot = $tempRoot
    $verifyStartedAt = Get-Date
    $verifySteps = [System.Collections.Generic.List[string]]::new()
    $verifySteps.Add('Self test step "quoted"')
    $skippedByQuick = [System.Collections.Generic.List[string]]::new()
    $quick = $false
    $Mvp = $false
    $MvpOnly = $false
    $Benchmarks = $false
    $Web = $false
    $WasmLua = $false
    $Security = $false
    $Coverage = $false
    $Metrics = $false
    $OverlayBench = $false
    $script:verifyResultEmitted = $false
    $script:verifyBlockedReason = $null
    . (Join-Path $stageRoot "10-helpers.ps1")

    $emitted = @(Write-VerifyResult -Verdict "pass" -ExitCode 0 6>&1 | ForEach-Object { "$_" })
    Assert-That ($emitted.Count -eq 1) "结论行应恰好输出 1 行，实际 $($emitted.Count) 行"
    $line = if ($emitted.Count -gt 0) { $emitted[0] } else { "" }
    Assert-That ($line.StartsWith("verify_result verdict=pass exit=0 mode=full steps=1 ")) "结论行开头不符：$line"
    $fields = @{}
    foreach ($m in [regex]::Matches($line, '(\w+)=(?:"([^"]*)"|(\S+))')) {
        $fields[$m.Groups[1].Value] = if ($m.Groups[2].Success) { $m.Groups[2].Value } else { $m.Groups[3].Value }
    }
    Assert-That ($fields["last_step"] -eq "Self test step 'quoted'") "last_step 应带引号并把内层引号换成单引号：[$($fields['last_step'])]"
    Assert-That ($fields["quick_skipped"] -eq "0" -and $fields["blocked_lines"] -eq "0") "quick_skipped / blocked_lines 应为 0：[$($fields['quick_skipped']) / $($fields['blocked_lines'])]"
    Assert-That ($fields["head"] -eq "unknown" -and $fields["tree"] -eq "unknown") "非 git 目录应如实写 unknown：[$($fields['head']) / $($fields['tree'])]"
    Assert-That ($fields["log"] -eq "verify-selftest.log") "log 应是相对仓库根的路径：[$($fields['log'])]"
    Assert-That ($line -notmatch '\sreason=') "通过路径不应带 reason 字段：$line"

    $again = @(Write-VerifyResult -Verdict "pass" -ExitCode 0 6>&1 | ForEach-Object { "$_" })
    Assert-That ($again.Count -eq 0) "一次运行只应出一行结论（第二次调用仍有输出）"
    Assert-That ((Test-Path -LiteralPath $logPath) -and @(Get-Content -LiteralPath $logPath -Encoding UTF8).Count -eq 1) "结论行应恰好写进质量日志 1 次"
    Assert-That ((Get-Content -LiteralPath $logPath -Encoding UTF8 -TotalCount 1) -eq $line) "日志里的结论行与控制台不一致"

    $script:verifyBlockedReason = $null
    $threw = $false
    try {
        Stop-VerifyBlocked -Reason "tree_busy"
    }
    catch {
        $threw = $true
        Assert-That ($_.Exception.Message -eq "verify_blocked reason=tree_busy") "Stop-VerifyBlocked 的错误文本不符：$($_.Exception.Message)"
    }
    Assert-That ($threw -and $script:verifyBlockedReason -eq "tree_busy") "Stop-VerifyBlocked 应抛出并记下原因"

    $countLog = Join-Path $tempRoot "blocked-count.log"
    Set-Content -LiteralPath $countLog -Encoding UTF8 -Value @(
        "test migration_tests::empty_project_is_blocked ... ok",
        "test tests::flow_field_reports_a_blocked_or_out_of_bounds_goal ... ok",
        "Compiling foo v0.1.0",
        "web_evidence_policy status=blocked since=2026-11-16 review_by=2027-03-31 reason=x",
        "hardware_evidence_policy android=blocked since=2026-12-10 review_by=2027-03-31",
        "git_hooks_skipped reason=missing_sh exit=3",
        "webgl_bundle_skipped reason=environment_limited_or_no_bundle exit=3",
        "ok   blocked_expired_is_red",
        "ok   web_blocked_expired_is_red",
        "wechat 真机运行时证据仍 BLOCKED，且已过评审日 review_by=2026-12-09：self-test。",
        "verify_result verdict=partial exit=0 blocked_lines=4 quick_skipped=2",
        "  句子中间出现 blocked 这个词不算"
    )
    $blocked = Get-VerifyBlockedLineCount -LogPath $countLog
    Assert-That ($blocked -eq 4) "受限事件计数应为 4（用例名、各门自测输出、上一行结论行、句中的 blocked 都不算），实际 $blocked"
    Assert-That ((Get-VerifyBlockedLineCount -LogPath (Join-Path $tempRoot "missing.log")) -eq 0) "日志不存在时计数应为 0"
    Assert-That ((Format-VerifyResultValue "plain-token_1.2:x") -eq "plain-token_1.2:x") "不含空白的值不应加引号"
    Assert-That ((Format-VerifyResultValue "a  b `"q`"") -eq '"a b ''q''"') "含空白的值应加引号、折叠空白并替换内层引号"
}
finally {
    if (Test-Path -LiteralPath $tempRoot) { Remove-Item -LiteralPath $tempRoot -Recurse -Force }
}

if ($script:failCount -gt 0) {
    Write-Host "verify_stages FAILED: $($script:failCount) 项 / $($script:checkCount) 条断言" -ForegroundColor Red
    exit 1
}
Write-Host "verify_stages_ok stages=$($stages.Count) checks=$($script:checkCount) result_selftest=ok"
# 必须显式 exit 0：绿的时候也要把退出码写实，调用方（verify.ps1 入口）按退出码判定。
exit 0
