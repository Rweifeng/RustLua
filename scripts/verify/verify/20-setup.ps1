# 20-setup.ps1 —— verify.ps1 的「准备与清理」阶段：资源上限读数、发布自测封装、cargo 存在性检查、过期产物清理。
# 由 scripts/verify/verify.ps1 点源（同一作用域）。本文件是「完整语句的顺序表」：不带 if/try 外壳，
# 不写 exit、不用 $PSScriptRoot（原因与替代写法见入口头部）。原 verify.ps1 第 216–353 行原样搬入，
# 整体去缩进到顶格（纯空白；来源清单 manifest.json 逐行可核）。2026-12-10 拆分。


Write-Step "Resource limits"
Write-Host "  cargo build jobs = $MaxJobs (env:CARGO_BUILD_JOBS)"
Write-Host "  rayon  threads   = $MaxJobs (env:RAYON_NUM_THREADS)"
Write-Host "  override with -MaxJobs <N>"

# package.ps1 必须用**具名参数**调用：PowerShell 的数组 splat（`@array`）是按位置传参，
# 数组里的 `-SelfTest` 会被当作 `-Platform` 的值而触发 ValidateSet 失败
# （`Cannot validate argument on parameter 'Platform'`）。
function Invoke-PackageSelfTest([string]$ProjectRootPath) {
    $packageScript = Join-Path $verifyScriptRoot "..\build\package.ps1"
    Write-Host "> powershell -NoProfile -ExecutionPolicy Bypass -File $packageScript -ProjectRoot $ProjectRootPath -SelfTest" -ForegroundColor DarkGray

    $previousPreference = $ErrorActionPreference
    $ErrorActionPreference = "Continue"
    # 子进程执行：package.ps1 大量使用 Write-Host（不经过管道，管道里捕获不到），
    # 只有子进程的 stdout 才能完整写进质量日志。
    $output = & powershell -NoProfile -ExecutionPolicy Bypass -File $packageScript -ProjectRoot $ProjectRootPath -SelfTest 2>&1
    $exitCode = $LASTEXITCODE
    $ErrorActionPreference = $previousPreference

    $logLines = @()
    $output | ForEach-Object {
        $line = $_.ToString()
        Write-Host $line
        $logLines += $line
    }
    Write-VerifyLog -Path $logPath -Lines $logLines

    if ($exitCode -ne 0) {
        throw "Package self test failed (exit code $exitCode): $packageScript -ProjectRoot $ProjectRootPath -SelfTest"
    }
}

if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) {
    throw "cargo was not found. Install Rust stable and ensure cargo is on PATH."
}

# ── Stale artifact cleanup ────────────────────────────────────────────────────
# 回归测试会反复跑，磁盘上容易堆积：① package.ps1 -SelfTest 在 Windows 上因 AV/索引器锁文件
# 偶尔清理失败，%TEMP% 里留下完整的发行包副本（每个 ~50-100 MB）；② 编辑器/引擎测试每个用例
# 都会往 %TEMP% 建 `rustlua-{module}-{label}-{token}` 目录，一次 interaction-state 用例 5 MB，
# 100 次 MVP 就 500 MB 起步；③ quality 日志每次运行新增一个带时间戳的文件，从不清理；
# ④ 手动 GUI 证据运行留下的 artifacts/tmp-* 目录；⑤ web/wasm 日志同样堆积。
# 这里在正式测试前统一清理，避免磁盘被悄悄吃满。
Write-Step "Stale artifact cleanup"
$cleanedBytes = 0

# ① + ② %TEMP% 下过期的 rustlua / p2 前缀目录（超过 1 小时的）
# 覆盖两类：package.ps1 的 "rustlua release test {ts}" / "rustlua user data test {ts}"（空格
# 分隔，故意带空格测路径），和 Rust 测试建的 rustlua-{module}-{label}-{token} 目录（连字符
# 分隔）。p2-* 是重命名前遗留，一并清掉。
$staleCutoff = (Get-Date).AddHours(-1)
foreach ($pattern in @("rustlua-*", "rustlua *", "p2-*", "p2 *")) {
    Get-ChildItem -Path $env:TEMP -Directory -Filter $pattern -ErrorAction SilentlyContinue |
        Where-Object { $_.CreationTime -lt $staleCutoff } |
        ForEach-Object {
            try {
                $size = (Get-ChildItem $_.FullName -Recurse -File -ErrorAction SilentlyContinue |
                    Measure-Object -Property Length -Sum).Sum
                Remove-Item -LiteralPath $_.FullName -Recurse -Force -ErrorAction Stop
                $cleanedBytes += $size
            } catch {
                Write-Host "  failed to remove $($_.Name): $_" -ForegroundColor Yellow
            }
        }
}

# ② quality 日志轮转：保留最近 10 个，删除更旧的
$logFiles = Get-ChildItem -LiteralPath $logRoot -File -Filter "verify-*.log" -ErrorAction SilentlyContinue |
    Sort-Object CreationTime -Descending
if ($logFiles.Count -gt 10) {
    $logFiles | Select-Object -Skip 10 | ForEach-Object {
        $cleanedBytes += $_.Length
        Remove-Item -LiteralPath $_.FullName -Force -ErrorAction SilentlyContinue
    }
    Write-Host "  rotated quality logs: kept 10, removed $($logFiles.Count - 10)" -ForegroundColor DarkGray
}

# ③ artifacts/tmp-* 目录（手动 GUI 证据运行的残留，超过 1 天的）
$evidenceCutoff = (Get-Date).AddDays(-1)
Get-ChildItem -LiteralPath $projectRoot -Directory -Filter "tmp-*" -ErrorAction SilentlyContinue |
    Where-Object { $_.CreationTime -lt $evidenceCutoff } |
    ForEach-Object {
        try {
            $size = (Get-ChildItem $_.FullName -Recurse -File -ErrorAction SilentlyContinue |
                Measure-Object -Property Length -Sum).Sum
            Remove-Item -LiteralPath $_.FullName -Recurse -Force -ErrorAction Stop
            $cleanedBytes += $size
            Write-Host "  removed stale evidence: $($_.Name)" -ForegroundColor DarkGray
        } catch {
            Write-Host "  failed to remove $($_.Name): $_" -ForegroundColor Yellow
        }
    }
# artifacts/ 下的 tmp-* 子目录
$artifactsDir = Join-Path $projectRoot "artifacts"
if (Test-Path -LiteralPath $artifactsDir) {
    Get-ChildItem -LiteralPath $artifactsDir -Directory -Filter "tmp-*" -ErrorAction SilentlyContinue |
        Where-Object { $_.CreationTime -lt $evidenceCutoff } |
        ForEach-Object {
            try {
                $size = (Get-ChildItem $_.FullName -Recurse -File -ErrorAction SilentlyContinue |
                    Measure-Object -Property Length -Sum).Sum
                Remove-Item -LiteralPath $_.FullName -Recurse -Force -ErrorAction Stop
                $cleanedBytes += $size
                Write-Host "  removed stale evidence: artifacts/$($_.Name)" -ForegroundColor DarkGray
            } catch {
                Write-Host "  failed to remove artifacts/$($_.Name): $_" -ForegroundColor Yellow
            }
        }
}

# ④ web/wasm 日志轮转：各保留最近 10 个
foreach ($subDir in @("webgl", "wasm-lua")) {
    $subPath = Join-Path $projectRoot "artifacts\logs\$subDir"
    if (Test-Path -LiteralPath $subPath) {
        $subLogs = Get-ChildItem -LiteralPath $subPath -File -Filter "*.log" -ErrorAction SilentlyContinue |
            Sort-Object CreationTime -Descending
        if ($subLogs.Count -gt 10) {
            $subLogs | Select-Object -Skip 10 | ForEach-Object {
                $cleanedBytes += $_.Length
                Remove-Item -LiteralPath $_.FullName -Force -ErrorAction SilentlyContinue
                # 也清理配套的 .status 和 .err 文件
                Remove-Item -LiteralPath "$($_.FullName).status" -Force -ErrorAction SilentlyContinue
                Remove-Item -LiteralPath "$($_.FullName).err" -Force -ErrorAction SilentlyContinue
            }
            Write-Host "  rotated $subDir logs: kept 10, removed $($subLogs.Count - 10)" -ForegroundColor DarkGray
        }
    }
}

$cleanedMB = [math]::Round($cleanedBytes / 1MB, 1)
if ($cleanedBytes -gt 0) {
    Write-Host "  cleaned up $cleanedMB MB of stale artifacts" -ForegroundColor Green
} else {
    Write-Host "  no stale artifacts found" -ForegroundColor DarkGray
}
