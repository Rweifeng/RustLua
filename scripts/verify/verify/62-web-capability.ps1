# 62-web-capability.ps1 —— verify.ps1 的「Web 证据（二）」阶段：渲染器能力预检、浏览器契约、WebGL 产物发现。
# 由 scripts/verify/verify.ps1 点源（同一作用域）。本文件是「完整语句的顺序表」：不带 if/try 外壳，
# 不写 exit、不用 $PSScriptRoot（原因与替代写法见入口头部）。原 verify.ps1 第 1216–1283 行原样搬入，
# 整体去缩进到顶格（纯空白；来源清单 manifest.json 逐行可核）。2026-12-10 拆分。

    # ⓪ 能力预检（2026-11-16）：先问"这套无头浏览器能不能真的承载我们的渲染器"。
# 给不出可用 WebGL2（含软件光栅缺 3D 贴图这类能力缺口）时，下游四步（契约/产物/
# 渲染器/新 EH）会各自红一次，把**一个环境缺口**显示成**四个代码回归**——2026-11-16
# 的 CI 实测正是这样（`run 43821083086` 的 web-evidence 红在 gpu=initializing）。
# 判定语义：
#   exit 0 → 继续跑完整证据链；
#   exit 3 → 整条 Web 证据链 **BLOCKED(3)**：落状态文件、打印原因后结束
#            （既不是通过、也不是红；与 `-Security` 的 exit 3 同一语义）；
#   exit 1 → 真回归，照旧判红。
# 代价：渲染器探针会跑两次（能力预检一次 + 后面的正式门一次）。probe 的 wasm 构建在
# 第二次复用缓存，换来的是"红/绿/受限"三者不再互相冒充。
$capabilityScript = Join-Path $projectRoot "scripts/verify/gpu-web-probe.ps1"
$capabilityRun = & $runWebEvidence $capabilityScript "web-capability" -ExtraArgs @("-Stage", "render")
$capabilityExit = $capabilityRun.ExitCode
if ($capabilityExit -eq 1) {
    throw "web renderer capability probe FAILED (gpu-web-probe.ps1 -Stage render exit 1; 见 gate-web-capability-*.log)"
}
if ($capabilityExit -eq 3) {
    $capabilityStatus = Join-Path $projectRoot "artifacts/logs/quality/web-evidence.status"
    New-Item -ItemType Directory -Force -Path (Split-Path $capabilityStatus) | Out-Null
    [System.IO.File]::WriteAllText(
        $capabilityStatus,
        "exit=3`nreason=environment_limited:webgl2_render_capability",
        (New-Object System.Text.UTF8Encoding($false)))
    Write-Host "web_evidence_blocked reason=environment_limited:webgl2_render_capability" -ForegroundColor Yellow
    Write-Host "  这套无头浏览器给不出渲染器所需的 WebGL2 能力（详见 gate-web-capability-*.log）；" -ForegroundColor Yellow
    Write-Host "  浏览器运行时证据本轮**未取得**，按 BLOCKED(3) 结束，不冒充通过。" -ForegroundColor Yellow
    Stop-VerifyBlocked -Reason "environment_limited:webgl2_render_capability"
}
Write-Host "web_capability_ok (无头浏览器可承载渲染器，继续跑完整 Web 证据链)" -ForegroundColor Green

$webScript = Join-Path $projectRoot "scripts/verify/verify-webgl.ps1"
    $webRun = & $runWebEvidence $webScript "browser"
    $webExit = $webRun.ExitCode
    if ($webExit -eq 1) {
        throw "browser contract check FAILED (verify-webgl.ps1 exit 1)"
    }
    if ($webExit -ne 0) {
        Write-Host "webgl_browser_skipped reason=environment_limited exit=$webExit" -ForegroundColor Yellow
    }
    else {
        # 证据必须**这一次**真的落盘：退出码 0 不够，摘要 JSON 的 status 必须是 ok，而且这份
        # 摘要必须是本轮子进程写的（`LastWriteTime >= 子进程启动时刻`）——否则读到的可能是上
        # 一轮遗留的摘要，"通过"就变成了陈旧证据的复读（本轮实际踩到过）。
        $summary = Get-ChildItem -LiteralPath $webEvidenceRoot -Filter "summary-*.json" -ErrorAction SilentlyContinue |
            Where-Object { $_.LastWriteTime -ge $webRun.StartedAt } |
            Sort-Object LastWriteTime -Descending | Select-Object -First 1
        if (-not $summary) {
            throw "browser contract check reported success but wrote no FRESH summary JSON (stale evidence is not evidence)"
        }
        $payload = Get-Content -LiteralPath $summary.FullName -Raw | ConvertFrom-Json
        if ($payload.status -ne "ok") {
            throw "browser contract summary status is '$($payload.status)' (expected ok): $($summary.Name)"
        }
        Write-Host "webgl_browser_ok status=$($payload.status) wasm_target=$($payload.wasmTarget) browser=$($payload.browserVersion)" -ForegroundColor Green
    }

    $bundleScript = Join-Path $projectRoot "scripts/verify/verify-webgl-bundle.ps1"
    # 产物层的证据要求"真的有产物"：本机**一个 webgl 产物都没有**时就地发布一份
    # （wasm 构建 + wasm-bindgen 胶水）。否则 CI 上这一步永远是 skip，"Web 有可重复质量
    # 证据"就只剩契约层。已存在产物（哪怕有多个候选）时不动它——"拿 A 的包验证 B 并报出
    # 通过"比跳过更糟（与 bundle-discovery 的既有口径一致）。
    . (Join-Path $projectRoot "scripts/lib/bundle-discovery.ps1")
    $existingBundle = Resolve-GameBundle -Platform "webgl" -WorkspaceRoot $projectRoot
    $webglBuilds = @(
        Get-ChildItem -Path (Join-Path $projectRoot "examples") -Recurse -Directory -ErrorAction SilentlyContinue |
            Where-Object { $_.Parent -and $_.Parent.Name -eq "webgl" }
    )
