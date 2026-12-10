[CmdletBinding()]
param(
    [switch]$SkipClippy,
    [switch]$SkipTests,
    [switch]$SkipBuild,
    [switch]$Release,
    [switch]$KeepLog,
    # MVP 退出门：历史上是《江湖有田》的 headless 回归 + 干净发行目录自测。
    # jhyt 工程已整体迁出仓库（E:\Qoder\game_jhyt），81 个 jhyt_* 示例与清单已删除；
    # 现在这一段只跑默认样板工程（examples/game_api）的 package.ps1 -SelfTest。
    [switch]$Mvp,
    # 仅跑 MVP 这一段（跳过 fmt/clippy/test/build 常规门）。
    [switch]$MvpOnly,
    # WP0：运行固定 ECS/2D/3D 阶梯基准并写入本地 baselines/（RUSTLUA_BASELINES_DIR 可改位置）。
    [switch]$Benchmarks,
    # docs/54 §8-⑨：跑 Web 平台证据（浏览器契约层 + 已发布产物的启动层）。
    # 环境受限（无浏览器/无 node/无 wasm32 目标）时**显式**跳过并打印原因，不伪造通过。
    [switch]$Web,
    # wasm Lua 运行期验证门（scripts/verify/verify-wasm-lua.ps1）：no-modules 桥（game_web Lua 桥）
    # + gpu2d 宿主画布探针的 Node 验证。退出码 0=通过/1=判红/3=环境受限跳过，
    # 与 -Web 同一哲学：缺 node/wasm32/zig/wasm-bindgen 时显式跳过，绝不把"跳过"当"通过"。
    [switch]$WasmLua,
    # 供应链安全门（P2-01）：cargo-audit / cargo-deny / fork 同步 / SBOM 一致性。
    # 默认关：它需要固定版本的工具（scripts/release/install-security-tools.ps1）与
    # advisory DB；CI 的 security job 直接跑 check-security.ps1，不经过总门。
    [switch]$Security,
    # 快速读数（M66+）：只跑「零成本 + 数据级」的门，跳过编译重活与编辑器实机步骤。
    # 它与 -Mvp/-MvpOnly/-Benchmarks/-Web/-WasmLua 互斥（混用会让「跳过了什么」说不清），
    # 归一化与覆盖面见下面 `if ($Quick)` 那段长注释。
    # M99：显式跑叠加层帧耗时 A/B（scripts/verify/bench_overlay_ab.ps1，真实窗口 + release game.exe，
    # 约 1–2 分钟）。默认关：它不是"红/绿"判据，只在需要台账读数时开；缺产物时如实报错，不伪造通过。
    [switch]$OverlayBench,
    [switch]$Quick,
    # P4-01：只跑覆盖率采集 + 棘轮门（重活，需 cargo-llvm-cov；缺工具退 3，不是通过）。
    [switch]$Coverage,
    # P4-04/06/07：只跑「已有产物的尺寸采集 + cfg 门 + 趋势检查」，不重跑 benchmark/构建。
    [switch]$Metrics,
    # 限制 cargo 编译并行度与 benchmark rayon 线程池上限，防止完整回归把 CPU/内存打满导致系统崩溃。
    # 未指定时自动取 CPU 核数的一半（最少 2），已足够在 8 核 / 16 GB 机器上把峰值内存与 CPU 占用
    # 控制在安全范围。CI 不受影响（runner 资源固定，可显式传 -MaxJobs 覆盖）。
    [int]$MaxJobs = 0,
    # 起跑前的「树是否在动」探针阈值（秒）：源文件在这个窗口内被写过就退 3（blocked，不是红）。
    # 完整门要 25–45 分钟，边写边跑会把半保存态编译成假红（2026-10-27 实测三次）。
    # 0 = 关闭探针；`-Quick` 不受影响（它的语义就是「刚存完，现在到底红不红」）。
    [int]$TreeQuietSeconds = 60
)

# 证据模式（-Web / -Benchmarks / -WasmLua / -Coverage / -Metrics）的语义：
# 只跑对应证据段，不串行跑预检与主门；完整认证仍然是不带这些开关跑一次。
# 这样 Web/基准不会因为无关的文档/lint 在途红而“一行都没执行”（M78 §26.3 第 24 条）。
# 预检跳过时会显式打印未验证的步骤——跳过绝不写成通过。

# ── -Quick：回答「这棵树现在是不是红的」的便宜读数 ─────────────────────────────
# 为什么需要它：pre-commit hook 只镜像 CI 的 lint job（`git diff --cached --check` + fmt + clippy），
# 而真正咬人的**数据级工程校验**（`game --check` / `editor --check`：场景引用的资源、脚本语法、
# `validate_data.lua`、组件 schema）此前只存在于总门里。总门在 8 核 / 16 GB 的开发机上要几十分钟
# 到几小时，于是「想拿一次读数」的成本高到没人愿意付——代价已经真实发生过：`scenes/main.scene`
# 的一句中文注释让 `game --check` 判红，这条红在本地 HEAD 里活了 5 个提交才被发现
# （见 `docs/changelog/发布-CI与质量门.md`「场景注释不再冒充依赖」）。`-Quick` 把这一类红的发现成本降到几十秒（热缓存）。
#
# 跑什么：文档门、vendor 补丁门、cargo metadata、fmt、**wasm32 平台编译（game_web）**、
#         Lua API 文档桩、Web API 覆盖清单、git diff --check、两个判据自测、
#         `game --check`、`editor --check`（两个工程）。
# 不跑什么（每一步都会在结尾逐个打印出来）：clippy、rustdoc、对外 Rust 符号面门（依赖 rustdoc
#         产物）、pre-commit hook 回归、全量测试、原生构建、空间迁移报告、编辑器性能基线、GUI smoke。
# 为什么 wasm 编译进 -Quick：它是唯一能回答「WebGL/微信还编不编得过」的读数，热缓存下约 10 s
#         （2026-11-02 实测 10.5 s）。此前它只存在于 opt-in 的 -WasmLua/-Web 与 CI matrix 里，
#         结果是 `rustlua-gameplay/src/net_lua.rs` 的 E0282 在 HEAD 上活了两天没人发现——
#         本机 -Quick 全绿、平台链却是断的。跳过清单里没有它，因为它不是"重活"。
#
# 本仓库口径是「跳过绝不等于通过」：`-Quick` 的绿灯只能读作「数据级与格式门通过」，
# 不能读作总门通过——所以它不打印 Quality gate passed，只打印 Quick gate passed (PARTIAL)。
if ($Quick -and ($Mvp -or $MvpOnly -or $Benchmarks -or $Web -or $WasmLua -or $Security -or $Coverage -or $Metrics)) {
    throw "-Quick 与 -Mvp/-MvpOnly/-Benchmarks/-Web/-WasmLua/-Security/-Coverage/-Metrics 不能同时使用：-Quick 的定义就是「只跑便宜的那一档」，混用会让「跳过了什么」说不清。"
}
$quick = [bool]$Quick
# `-Quick` 本次跳过的步骤名：只由 guard 的调用点与下面这三行登记，结尾统一打印。
# 本仓库不接受「静默跳过」——跳过的每一步都必须在结尾的清单里露面。
$skippedByQuick = [System.Collections.Generic.List[string]]::new()
# 清单只在脚本**走到底**时才是完整的（guard 是走到才登记的）。判红时脚本停在半路，
# 清单必须自曝这一点，否则读者会把"登记了 3 条"误读成"只跳了 3 步"。
$quickCompleted = $false
# -Security 的三态：false=未跑/通过，true=工具或 advisory DB 受限（exit 3，不是通过）。
$securityBlocked = $false

# `-Quick` 的跳过判定：返回 $true 表示「这一步本次跳过」，**副作用**是把步骤名登记进
# `$skippedByQuick`。步骤名写在调用点（也就是 guard 那一行）上，所以清单与 guard 不可能漂移。
function Test-QuickSkip([string]$Step) {
    if (-not $script:quick) { return $false }
    [void]$skippedByQuick.Add($Step)
    return $true
}

if ($quick) {
    # 这三步是编译重活（clippy --all-targets --all-features / 全量测试 / debug+release 构建）。
    # 复用既有开关跳过，而不是并列写第二套判断逻辑——skip 的语义只留一处定义。
    $SkipClippy = $true
    $SkipTests = $true
    $SkipBuild = $true
    [void]$skippedByQuick.Add("Clippy (--all-targets --all-features)")
    [void]$skippedByQuick.Add("Workspace tests (--all-features)")
    [void]$skippedByQuick.Add("Release build + Debug build")
    # P4：覆盖率采集与趋势检查都是重活/依赖工具，-Quick 不跑；登记进跳过清单，不静默。
    [void]$skippedByQuick.Add("Coverage (P4-01, needs cargo-llvm-cov)")
    [void]$skippedByQuick.Add("Metrics (P4-04/06/07, size collection + cfg gate + trend check)")
}

$ErrorActionPreference = "Stop"

# ── 阶段编排（2026-12-10 按阶段拆分；范式同 scripts/build/package.ps1）──────────────────
# 本文件只保留参数、模式开关、阶段编排与结论行收口。各阶段在 scripts/verify/verify/*.ps1，
# 由下面的 try 块按顺序 dot-source：与拆分前是**同一个作用域**，共享变量、
# $ErrorActionPreference、throw 语义都不变；if / try / finally 外壳留在这里，阶段文件只装
# 「完整语句的顺序表」，所以每个阶段文件都能被解析器单独读通。
#
# 拆分时在 Windows PowerShell 5.1 上实测过、并据此定下的三条规矩（check-verify-stages.ps1 守着）：
#   1. 阶段文件里不能写 `exit`：点源文件里的 `exit N` 只结束那个文件，入口会接着往下跑，
#      BLOCKED(3) 会变成假绿。要退 3 一律 `Stop-VerifyBlocked -Reason <原因>`，入口的 catch 负责退出。
#   2. 阶段文件里不能用 `$PSScriptRoot`：它是「所在文件的目录」，不是入口的目录。用 `$verifyScriptRoot`。
#   3. 阶段文件不能带 param() / [CmdletBinding()]：参数与开关只在入口声明一次。
$verifyScriptRoot = $PSScriptRoot
$verifyStageRoot = Join-Path $verifyScriptRoot "verify"

# ── 结构化结论行的状态（字段含义见 10-helpers.ps1 的 Write-VerifyResult）────────────────
$verifyStartedAt = Get-Date
$verifySteps = [System.Collections.Generic.List[string]]::new()
$script:verifyBlockedReason = $null
$script:verifyResultEmitted = $false

try {
    . (Join-Path $verifyStageRoot "00-context.ps1")
    . (Join-Path $verifyStageRoot "10-helpers.ps1")
    . (Join-Path $verifyStageRoot "20-setup.ps1")
    # 证据模式只跑自己的段：`-Mvp` 仍含全量门，`-MvpOnly` 仍跑预检（文档/版本等廉价门），
    # `-Security` 也保留预检（它要工具链锁定），其余五个证据开关不跑预检/主门。
    $evidenceOnly = $Web -or $Benchmarks -or $WasmLua -or $Coverage -or $Metrics
    $runPreflight = (-not $evidenceOnly) -or $MvpOnly -or $Security
    $runGates = -not ($MvpOnly -or $evidenceOnly)

    if ($runPreflight) {
        Write-Step "Verify stage layout + result line self-test"
        & (Join-Path $verifyScriptRoot "check-verify-stages.ps1")
        if ($LASTEXITCODE -ne 0) { throw "check-verify-stages.ps1 failed (exit code $LASTEXITCODE)" }
        . (Join-Path $verifyStageRoot "30-preflight.ps1")
    }
    else {
        Write-Host "==> Preflight skipped: evidence-only mode (-Web/-Benchmarks/-WasmLua/-Coverage/-Metrics)." -ForegroundColor Yellow
        Write-Host "    NOT verified in this run: documentation consistency, documentation claims, silent-failure traces," -ForegroundColor Yellow
        Write-Host "    vendor patches, toolchain lock, project version consistency, decoupling, supply-chain security." -ForegroundColor Yellow
        Write-Host "    This run is evidence for the selected mode only; it is NOT a full quality-gate pass." -ForegroundColor Yellow
    }

    # `-Web` 只跑 Web 证据段：进入下面这个大块是为了复用它的日志/收尾结构，但主门那部分
    # 由块内的 `if ($runGates)` 守；其余证据开关（-Benchmarks/-WasmLua/-Coverage/-Metrics）
    # 的证据段在各自顶层，连这个块都不进。
    if ($runGates -or $Web) {
        Push-Location $engineRoot
        try {
        if ($runGates) {
            . (Join-Path $verifyStageRoot "40-static-gates.ps1")
            . (Join-Path $verifyStageRoot "42-release-closure.ps1")
            . (Join-Path $verifyStageRoot "44-ai-ui-gates.ps1")
            . (Join-Path $verifyStageRoot "46-clippy-wasm.ps1")
            . (Join-Path $verifyStageRoot "48-rustdoc-hooks.ps1")
            . (Join-Path $verifyStageRoot "50-test-build-check.ps1")
            . (Join-Path $verifyStageRoot "55-editor-evidence.ps1")
        } # end of mainstream gate steps (skipped in evidence-only mode)

        # docs/54 §8-⑨：Web 平台的可重复证据。两层，退出码语义严格区分：
        #   ① 浏览器契约层（verify-webgl.ps1）：真实浏览器 + Node 静态服务器跑资源获取/解析、
        #      WebGL2 能力、存储降级与缺失资源诊断。不需要 wasm 目标，本机可跑。
        #   ② 产物层（verify-webgl-bundle.ps1）：真实发布包在浏览器里启动（wasm 模块 + Lua 引导）。
        #      需要 wasm32 目标与已发布产物。
        # 0 = 通过；1 = **真失败**（判红）；2/3 = 环境受限（无浏览器/node/产物）——打印原因后跳过，
        # 绝不把"跳过"说成"通过"。
        if ($Web) {
            . (Join-Path $verifyStageRoot "60-web-evidence.ps1")
            Push-Location $projectRoot
            try {
                . (Join-Path $verifyStageRoot "62-web-capability.ps1")
                . (Join-Path $verifyStageRoot "64-web-bundle.ps1")
            }
            finally {
                Pop-Location
            }
        }

        . (Join-Path $verifyStageRoot "70-verdict.ps1")
    }
    finally {
        Pop-Location
        # 清单放在 finally：红的读数要说清「哪一步红了」，同样也要说清「还有哪些根本没跑」。
        # 清单由 Test-QuickSkip 的调用点登记，不在这里手写。
        if ($quick -and $skippedByQuick.Count -gt 0) {
            Write-Host "  本轮 -Quick 未运行的步骤（跳过不等于通过）：" -ForegroundColor Yellow
            foreach ($skippedStep in $skippedByQuick) {
                Write-Host "    [SKIP] $skippedStep" -ForegroundColor Yellow
            }
            if (-not $quickCompleted) {
                Write-Host "  （上面只登记到脚本走到的位置：本轮中途判红，后面的 guard 还没走到，清单并不完整）" -ForegroundColor Yellow
            }
            Write-Host "  要拿到可号称「门全绿」的读数：不带 -Quick 跑一次完整 verify.ps1。" -ForegroundColor Yellow
        }
    }
    }

    if ($Mvp -or $MvpOnly) {
        . (Join-Path $verifyStageRoot "75-release-selftest.ps1")
    }

    if ($Benchmarks) {
        Write-Step "WP0 performance baselines"
        Push-Location $engineRoot
        try {
            . (Join-Path $verifyStageRoot "80-benchmark-run.ps1")
        }
        finally {
            Pop-Location
        }
        . (Join-Path $verifyStageRoot "82-benchmark-semantic.ps1")
    }

    # wasm Lua 运行期验证门：把 scripts/lib/wasm-lua 下的两个 Node 用例（no-modules 桥 + gpu2d 宿主画布探针）
    # 纳入可重复门。与 -Web 同一子进程约定——Start-Process -PassThru 在重定向下 ExitCode 是
    # $null，退出码**只**认子进程写的 StatusFile；缺失即判失败。0=通过 / 1=判红 / 3=环境受限跳过。
    if ($WasmLua) {
        . (Join-Path $verifyStageRoot "85-wasm-lua.ps1")
    }

    # P4-01 覆盖率门：全 workspace 采集 + 棘轮。哲学与 -Web/-WasmLua 一致：
    # 缺工具/缺基线退 3（BLOCKED，打印原因），测试失败退 1——覆盖率数字不能掩盖红测试。
    if ($Coverage) {
        . (Join-Path $verifyStageRoot "88-coverage.ps1")
    }

    # P4-04/06/07：对**已有产物**做尺寸采集 + cfg 门 + 趋势检查，不重跑 benchmark/构建。
    # 依赖脚本未落地时显式退 3（BLOCKED），不静默跳过。
    if ($Metrics) {
        . (Join-Path $verifyStageRoot "89-metrics.ps1")
    }

    if (-not $KeepLog) {
        Write-Host "Quality log retained for review and regression." -ForegroundColor DarkGray
    }

}
catch {
    # 判红与环境受限都从这里收口。结论行先于错误打印（finally 里的 -Quick 跳过清单已在上面打完）。
    # `exit 3` 必须在入口这一层执行——阶段文件是点源进来的，那里的 exit 不会结束进程。
    $verifyFailure = $_.Exception.Message
    if (Get-Command Write-VerifyResult -ErrorAction SilentlyContinue) {
        if ($script:verifyBlockedReason) {
            Write-VerifyResult -Verdict "blocked" -ExitCode 3 -Reason $script:verifyBlockedReason
            exit 3
        }
        Write-VerifyResult -Verdict "fail" -ExitCode 1 -Reason $verifyFailure
    }
    else {
        # 阶段文件自身没加载成功（10-helpers.ps1 还没点源进来）：没有 Write-VerifyResult 可用，
        # 也要给控制台留一行机器可读的结论——CI 读的就是控制台。这里只用入口自己的变量。
        $fallbackReason = ($verifyFailure -replace '[\r\n"]', ' ')
        if ($fallbackReason.Length -gt 200) { $fallbackReason = $fallbackReason.Substring(0, 200) }
        Write-Host ('verify_result verdict=fail exit=1 reason="stage files failed to load: {0}"' -f $fallbackReason) -ForegroundColor Red
    }
    throw
}

# 正常走到底：按实际跑过的模式给结论（-Quick 永远是 partial；单一证据模式是 evidence）。
# `-Security` 的受限不在这里——它在 70-verdict.ps1 里以 Stop-VerifyBlocked 结束。
if (-not $script:verifyResultEmitted) {
    $finalVerdict = "evidence"
    if ($runGates -or $Web) {
        $finalVerdict = if ($quick) { "partial" } elseif ($evidenceOnly) { "evidence" } else { "pass" }
    }
    Write-VerifyResult -Verdict $finalVerdict -ExitCode 0
}
