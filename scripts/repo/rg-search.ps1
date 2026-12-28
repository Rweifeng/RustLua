# rg-search.ps1 —— 全仓 ripgrep 检索入口（固定从仓库根跑，默认尊重 .gitignore）
#
# 为什么有这个脚本：POSIX grep -r 会递归进 engine/target（构建产物），全仓 2 分钟以上；
# rg 默认尊重 .gitignore，同样检索 0.2s 左右。全仓/跨目录检索一律走这里。
#
# 用法：
#   powershell -NoProfile -File scripts/repo/rg-search.ps1 -Pattern "push_dynamic_ui"
#   powershell -NoProfile -File scripts/repo/rg-search.ps1 "M92-11" -Files
#   powershell -NoProfile -File scripts/repo/rg-search.ps1 "spine.set_data" -Glob "*.rs"
#   powershell -NoProfile -File scripts/repo/rg-search.ps1 "fn main" -Type rust -Count
#   powershell -NoProfile -File scripts/repo/rg-search.ps1 -Pattern "foo" -Path engine/crates -Fixed
#   powershell -NoProfile -File scripts/repo/rg-search.ps1 -SelfTest
#
# 额外参数（如 -g/-t/--hidden/-u/相对路径）原样透传给 rg；用 -NoIgnore 搜被忽略的文件。
# 退出码透传 rg：0 = 有命中；1 = 无命中；2 = 参数/IO 错误或 rg 缺失。

[CmdletBinding()]
param(
    [Parameter(Position = 0)]
    [string]$Pattern = "",
    [Parameter(ValueFromRemainingArguments = $true)]
    [string[]]$ExtraArgs = @(),
    [switch]$Files,
    [switch]$Count,
    [switch]$Fixed,
    [switch]$IgnoreCase,
    [switch]$CaseSensitive,
    [switch]$NoIgnore,
    [switch]$Hidden,
    [string[]]$Glob = @(),
    [string]$Type = "",
    [string]$Path = "",
    [switch]$PrintCommand,
    [switch]$SelfTest
)

$ErrorActionPreference = "Stop"
$repoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..\..")).Path

function Resolve-Rg {
    $cmd = Get-Command rg -ErrorAction SilentlyContinue
    if ($cmd) { return $cmd.Source }
    $known = @((Join-Path $env:USERPROFILE "bin\rg.exe"))
    foreach ($candidate in $known) {
        if (Test-Path -LiteralPath $candidate) { return $candidate }
    }
    $versionsRoot = "C:\Program Files\WorkBuddy\versions"
    if (Test-Path -LiteralPath $versionsRoot) {
        $bundled = Get-ChildItem -LiteralPath $versionsRoot -Filter "rg.exe" -Recurse -ErrorAction SilentlyContinue |
            Where-Object { $_.FullName -like "*ripgrep*x64-win32*" } |
            Select-Object -First 1
        if ($bundled) { return $bundled.FullName }
    }
    return $null
}

$rg = Resolve-Rg
if (-not $rg) {
    [Console]::Error.WriteLine("rg-search: rg (ripgrep) not found; install it into PATH or ~\bin\rg.exe")
    exit 2
}

function Build-ArgList {
    param(
        [string]$Pat,
        [string[]]$Extra,
        [bool]$AsFiles,
        [bool]$AsCount,
        [bool]$AsFixed,
        [bool]$AsIgnoreCase,
        [bool]$AsCaseSensitive,
        [bool]$AsNoIgnore,
        [bool]$AsHidden,
        [string[]]$AsGlob,
        [string]$AsType,
        [string]$SearchPath
    )
    $list = New-Object "System.Collections.Generic.List[string]"
    if (-not $AsFiles -and -not $AsCount) { [void]$list.Add("-n") }
    if ($AsFiles) { [void]$list.Add("-l") }
    if ($AsCount) { [void]$list.Add("-c") }
    if ($AsFixed) { [void]$list.Add("-F") }
    if ($AsIgnoreCase) { [void]$list.Add("-i") }
    if ($AsCaseSensitive) { [void]$list.Add("-s") }
    if ($AsNoIgnore) { [void]$list.Add("--no-ignore") }
    if ($AsHidden) { [void]$list.Add("--hidden") }
    foreach ($g in $AsGlob) {
        if ($g) { [void]$list.Add("-g"); [void]$list.Add($g) }
    }
    if ($AsType) { [void]$list.Add("-t"); [void]$list.Add($AsType) }

    [void]$list.Add($Pat)

    if ($Extra) {
        foreach ($a in $Extra) { [void]$list.Add($a) }
    }
    if ($SearchPath) {
        $resolved = if ([System.IO.Path]::IsPathRooted($SearchPath)) {
            $SearchPath
        } else {
            Join-Path $repoRoot $SearchPath
        }
        if (-not (Test-Path -LiteralPath $resolved)) {
            [Console]::Error.WriteLine("rg-search: path not found: $resolved")
            exit 2
        }
        [void]$list.Add($resolved)
    } else {
        [void]$list.Add($repoRoot)
    }
    return $list
}

if ($SelfTest) {
    $cases = 0
    $probe = "check_docs_ok"
    $absent = "__rg_search_absent_" + [guid]::NewGuid().ToString("N")

    $a1 = Build-ArgList -Pat $probe -Extra @() -AsFiles $false -AsCount $false -AsFixed $true `
        -AsIgnoreCase $false -AsCaseSensitive $false -AsNoIgnore $false -AsHidden $false `
        -AsGlob @() -AsType "" -SearchPath ""
    $out1 = & $rg @a1
    $c1 = $LASTEXITCODE
    if ($c1 -ne 0 -or -not $out1) { throw "selftest 1 failed: full-repo fixed hit ($c1)" }
    $cases++

    $a2 = Build-ArgList -Pat $absent -Extra @() -AsFiles $false -AsCount $false -AsFixed $true `
        -AsIgnoreCase $false -AsCaseSensitive $false -AsNoIgnore $false -AsHidden $false `
        -AsGlob @() -AsType "" -SearchPath ""
    [void](& $rg @a2)
    $c2 = $LASTEXITCODE
    if ($c2 -ne 1) { throw "selftest 2 failed: absent token should exit 1, got $c2" }
    $cases++

    $a3 = Build-ArgList -Pat $probe -Extra @() -AsFiles $true -AsCount $false -AsFixed $true `
        -AsIgnoreCase $false -AsCaseSensitive $false -AsNoIgnore $false -AsHidden $false `
        -AsGlob @() -AsType "" -SearchPath ""
    $out3 = & $rg @a3
    $c3 = $LASTEXITCODE
    if ($c3 -ne 0 -or -not ($out3 -match "check-docs\.ps1")) {
        throw "selftest 3 failed: -Files should list check-docs.ps1 ($c3)"
    }
    $cases++

    Write-Host "rg_search_selftest_ok cases=$cases root=$repoRoot"
    exit 0
}

if ([string]::IsNullOrEmpty($Pattern)) {
    [Console]::Error.WriteLine("rg-search: missing PATTERN; see header of scripts/repo/rg-search.ps1 for usage")
    exit 2
}

$argsToRun = Build-ArgList -Pat $Pattern -Extra $ExtraArgs -AsFiles ([bool]$Files) -AsCount ([bool]$Count) `
    -AsFixed ([bool]$Fixed) -AsIgnoreCase ([bool]$IgnoreCase) -AsCaseSensitive ([bool]$CaseSensitive) `
    -AsNoIgnore ([bool]$NoIgnore) -AsHidden ([bool]$Hidden) -AsGlob $Glob -AsType $Type -SearchPath $Path

$display = "$rg $($argsToRun -join ' ')"
if ($PrintCommand) {
    Write-Host $display
    exit 0
}

$sw = [System.Diagnostics.Stopwatch]::StartNew()
& $rg @argsToRun
$exitCode = $LASTEXITCODE
$sw.Stop()
[Console]::Error.WriteLine("rg_search_done exit=$exitCode elapsed_ms=$($sw.ElapsedMilliseconds) root=$repoRoot")
exit $exitCode
