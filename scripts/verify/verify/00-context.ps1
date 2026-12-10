# 00-context.ps1 —— verify.ps1 的「上下文」阶段：仓库根、基线目录、质量日志路径、并行度上限与继承给子进程的环境变量。
# 由 scripts/verify/verify.ps1 点源（同一作用域）。本文件是「完整语句的顺序表」：不带 if/try 外壳，
# 不写 exit、不用 $PSScriptRoot（原因与替代写法见入口头部）。原 verify.ps1 第 109–164 行原样搬入，
# 整体去缩进到顶格（纯空白；来源清单 manifest.json 逐行可核）。2026-12-10 拆分。

$projectRoot = Split-Path -Parent (Split-Path -Parent $verifyScriptRoot)
$engineRoot = Join-Path $projectRoot "engine"
# 基线目录：默认 `<仓库根>\baselines`（整机本地，不入库），可用 RUSTLUA_BASELINES_DIR 指到别处。
# 缺目录时由用到它的步骤现场建，不假设上一台机器留下了什么。
$baselinesRoot = if ($env:RUSTLUA_BASELINES_DIR) { $env:RUSTLUA_BASELINES_DIR } else { Join-Path $projectRoot "baselines" }
New-Item -ItemType Directory -Force -Path $baselinesRoot | Out-Null
$gameRoot = Join-Path $projectRoot "examples"
# 工程校验与干净目录自测的默认目标工程：仓库里唯一的样板工程是 `examples/game_api`
# （《江湖有田》已迁出仓库）。根目录没有 project.toml——写死 `examples` 会让
# 「Game project check」必然失败。
$defaultGameProject = Join-Path $gameRoot "game_api"
$logRoot = Join-Path $projectRoot "artifacts\logs\quality"
$timestamp = Get-Date -Format "yyyyMMdd-HHmmss"
$logPath = Join-Path $logRoot "verify-$timestamp.log"

# ── Resource limits ──────────────────────────────────────────────────────────
# 完整回归（fmt + clippy + test + build + MVP examples + WP0 benchmarks）默认会把所有
# CPU 核心与尽可能多的内存吃满，在 8 核 / 16 GB 的开发机上足以让系统卡死甚至崩溃重启。
# 在第一条 cargo 命令之前就把并行度上限写进环境变量，后续所有 cargo / benchmark 子进程
# 都会继承：
#   CARGO_BUILD_JOBS  → cargo 编译（rustc）并行度，直接决定 CPU 与链接期内存峰值
#   RAYON_NUM_THREADS → benchmark 示例运行时线程池（sprite/tilemap/3D stress 等）
if ($MaxJobs -le 0) {
    $procCount = if ($IsWindows -or $env:OS -like '*Windows*') {
        (Get-CimInstance Win32_ComputerSystem).NumberOfLogicalProcessors
    } else {
        [Environment]::ProcessorCount
    }
    $cpuBased = [math]::Max(2, [math]::Floor($procCount / 2))
    # 内存感知：每个 rustc 进程峰值约 3-4 GB，留一半给系统与其他进程。
    # 16 GB 机器 → max 4 jobs，32 GB → max 8 jobs，避免大核数机器把内存吃满。
    $maxJobs = $cpuBased
    try {
        if ($IsWindows -or $env:OS -like '*Windows*') {
            $freeRamGb = [math]::Round((Get-CimInstance Win32_OperatingSystem).FreePhysicalMemory / 1MB, 1)
        } else {
            $freeRamGb = [math]::Round((Get-Content /proc/meminfo | Select-String 'MemAvailable' | ForEach-Object { ($_ -split '\s+')[1] }) / 1MB, 1)
        }
        $memBased = [math]::Max(2, [math]::Floor($freeRamGb / 4))
        $maxJobs = [math]::Min($cpuBased, $memBased)
        Write-Host "  memory check: free=${freeRamGb}GB → mem-based max=$memBased"
    } catch {
        Write-Host "  memory check unavailable ($_), using CPU-based max=$cpuBased" -ForegroundColor Yellow
    }
    $MaxJobs = $maxJobs
}
$env:CARGO_BUILD_JOBS = "$MaxJobs"
$env:RAYON_NUM_THREADS = "$MaxJobs"
# 2026-10-21：`engine --lib` 在 CI 上走到 runtime_scene/schedule 测试时 0xC0000005。
# libtest 在 `--test-threads=1` 时把测试跑在主线程，`RUST_MIN_STACK` 影响不到它；
# 固定 2 个测试线程让用例跑在带 64MB 栈的派生线程上，同时保留最基本的并发隔离。
$env:RUST_TEST_THREADS = "2"

New-Item -ItemType Directory -Force -Path $logRoot | Out-Null
. (Join-Path $verifyScriptRoot "write-verify-log.ps1")
