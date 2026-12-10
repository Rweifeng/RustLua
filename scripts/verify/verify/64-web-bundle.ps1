# 64-web-bundle.ps1 —— verify.ps1 的「Web 证据（三）」阶段：WebGL 产物发布与启动验收、GPU/渲染探针、API 契约、跨浏览器 EH。
# 由 scripts/verify/verify.ps1 点源（同一作用域）。本文件是「完整语句的顺序表」：不带 if/try 外壳，
# 不写 exit、不用 $PSScriptRoot（原因与替代写法见入口头部）。原 verify.ps1 第 1284–1675 行原样搬入，
# 整体去缩进到顶格（纯空白；来源清单 manifest.json 逐行可核）。2026-12-10 拆分。

# CI 上"卡住"和"在编译"必须分得出来（2026-11-03 实测：这一步在 CI 上跑了一个多小时，
# 中间一行输出都没有，而 job 日志要认证才能读）。$emitProgress 在上一段定义好了：
# 每 10 分钟发一条进度，CI 上是 `::warning::` annotation（不需要认证）。
if (-not $existingBundle -and $webglBuilds.Count -eq 0) {
    Write-Step "Publish WebGL bundle (no published artifact found)"
    $publishLog = Join-Path $webEvidenceRoot ("publish-webgl-$timestamp.log")
    $publishStatus = "$publishLog.status"
    $bootstrap = Join-Path $webEvidenceRoot ("publish-webgl-$timestamp.ps1")
    # 退出码**只认子进程自己写的状态文件**：PS 5.1 上 `Start-Process -PassThru
    # -RedirectStandardOutput` 的 `.ExitCode` 是 $null，`[int]$null` 静默变 0，
    # "失败"会被读成"通过"（`$runWebEvidence` 的注释里记着同一条）。`package.ps1`
    # 自己不写状态文件，所以外面套一层 bootstrap 代写。
    $bootstrapBody = @(
        'param([string]$PackageScript, [string]$ProjectRoot, [string]$StatusFile)',
        '$ErrorActionPreference = "Continue"',
        '# 用**和父进程同一个宿主**：CI 的步骤跑在 pwsh 7 上。以前这里固定写 powershell(5.1)，',
        '# 子进程会继承 7 的 PSModulePath、却按 5.1 的 $PSHOME 找模块 ⇒ 模块自动加载失败，',
        '# `Get-FileHash` 这类"用到才加载"的命令直接 CommandNotFoundException（2026-11-03 实测），',
        '# 发布就死在一个与打包逻辑无关的地方。优先 pwsh；没有就退回 powershell，并把',
        '# $PSHOME\Modules 拼回 PSModulePath——两条都要，缺一条都可能再踩回去。',
        '$hostExe = (Get-Command pwsh -ErrorAction SilentlyContinue | Select-Object -First 1).Source',
        'if (-not $hostExe) { $hostExe = (Get-Command pwsh -ErrorAction SilentlyContinue | Select-Object -First 1).Path }',
        'if (-not $hostExe) { $hostExe = "powershell" }',
        '$env:PSModulePath = (Join-Path $PSHOME "Modules") + ";" + $env:PSModulePath',
        '& $hostExe -NoProfile -ExecutionPolicy Bypass -File $PackageScript -ProjectRoot $ProjectRoot -Platform webgl',
        '$code = $LASTEXITCODE',
        'Set-Content -LiteralPath $StatusFile -Value ("exit=" + $code) -Encoding ASCII',
        'exit $code'
    ) -join "`n"
    [IO.File]::WriteAllText($bootstrap, $bootstrapBody, [Text.UTF8Encoding]::new($true))
    & $emitProgress "publish_start platform=webgl timeout=${publishLimitMin}m log=$publishLog"
    $publishStart = Get-Date
    $publishProc = Start-Process powershell -PassThru -NoNewWindow -ArgumentList @(
        "-NoProfile", "-ExecutionPolicy", "Bypass", "-File", $bootstrap,
        "-PackageScript", (Join-Path $projectRoot "scripts\build\package.ps1"),
        "-ProjectRoot", $defaultGameProject, "-StatusFile", $publishStatus
    ) -RedirectStandardOutput $publishLog -RedirectStandardError "$publishLog.err"
    $lastMark = 0
    while (-not $publishProc.HasExited) {
        Start-Sleep -Seconds 10
        $elapsedMin = [int]((Get-Date) - $publishStart).TotalMinutes
        if ($elapsedMin -ge ($lastMark + 10)) {
            $lastMark = $elapsedMin
            $tailLine = ""
            if (Test-Path -LiteralPath $publishLog) {
                $tailLine = ((Get-Content -LiteralPath $publishLog -Tail 1) -join " ").Trim()
            }
            & $emitProgress "publish_running elapsed=${elapsedMin}m tail=$tailLine"
        }
        if ($elapsedMin -ge $publishLimitMin) {
            # 杀**进程树**：publish 会起 cargo/rustc/zig，只杀父进程会留下孙进程继续烧 CPU。
            & taskkill /T /F /PID $publishProc.Id 2>&1 | Out-Null
            throw "WebGL publish 超过 ${publishLimitMin} 分钟未完成（判为挂死，已杀进程树）。日志：$publishLog"
        }
    }
    $publishExit = 1
    if (Test-Path -LiteralPath $publishStatus) {
        $rawStatus = (Get-Content -LiteralPath $publishStatus -Raw).Trim()
        $parsedStatus = 0
        if ([int]::TryParse(($rawStatus -replace '^exit=', ''), [ref]$parsedStatus)) {
            $publishExit = $parsedStatus
        }
    }
    $publishElapsed = [int]((Get-Date) - $publishStart).TotalMinutes
    & $emitProgress "publish_done exit=$publishExit elapsed=${publishElapsed}m"
    # 发布说自己成功之后，**当场**把产物再发现一次并报出候选/否决原因。
    # 2026-11-04 实测：CI 上 `publish_done exit=0` 紧接着 bundle 阶段报"先发布一个"
    # （0 个候选），而同一份代码在本机干净 worktree 里发布 7 分钟就产出齐备产物、候选=1。
    # 差异只能在 CI 的产物布局上，光看退出码看不出来——所以把 `Find-GameBundle` 的
    # 扫描根与否决理由直接发成注解，下一次跑就能指名是哪个文件缺了。
    if ($publishExit -eq 0) {
        try {
            $postReport = Find-GameBundle -Platform "webgl" -WorkspaceRoot $projectRoot
            & $emitProgress ("publish_bundle_candidates=" + @($postReport.Candidates).Count)
            foreach ($root2 in @($postReport.ScanRoots)) { & $emitProgress ("publish_bundle_scan_root=" + $root2) }
            foreach ($rej in @($postReport.Rejected)) { & $emitProgress ("publish_bundle_rejected: " + $rej) }
            foreach ($cand in @($postReport.Candidates)) { & $emitProgress ("publish_bundle_candidate=" + $cand.Path) }
        }
        catch {
            & $emitProgress ("publish_bundle_report_failed: " + $_.Exception.Message)
        }
        # 胶水指纹：2026-11-04 CI 上 bundle 阶段报 `Failed to resolve module specifier "env"`
        # （页面 boot=pending，随后 timeout waiting for scene），而同一份代码在本机干净
        # worktree 里 bundle 阶段是绿的。`--target web` 的 ESM 胶水**不该**出现裸 `"env"`
        # 说明符（那是 bundler/nodejs 目标的形状），所以先把胶水的身份钉下来：
        # 大小、sha256、wasm-bindgen 版本、以及胶水里是否真的出现 `"env"`。
        try {
            $gluePath = Join-Path (Join-Path $projectRoot "examples/game_api/builds/webgl/pkg") "game_web.js"
            if (Test-Path -LiteralPath $gluePath) {
                $glueItem = Get-Item -LiteralPath $gluePath
                $glueHash = (Get-FileHash -LiteralPath $gluePath -Algorithm SHA256).Hash
                & $emitProgress ("publish_glue size=" + $glueItem.Length + " sha256=" + $glueHash.Substring(0, 16))
                $glueText = [IO.File]::ReadAllText($gluePath)
                $envHits = @([regex]::Matches($glueText, '["'']env["'']')).Count
                & $emitProgress ("publish_glue_env_specifier_hits=" + $envHits)
                $moduleHits = @([regex]::Matches($glueText, '(?m)^\s*import\s')).Count
                & $emitProgress ("publish_glue_import_lines=" + $moduleHits)
                $firstLine = ([string](($glueText -split "`n")[0])).Trim()
                & $emitProgress ("publish_glue_first_line=" + $firstLine.Substring(0, [Math]::Min(120, $firstLine.Length)))
            }
            else {
                & $emitProgress "publish_glue_missing: $gluePath"
            }
            # 产物目录清单 + index.html 指纹：胶水一样而页面不一样，说明问题在页面/加载方式；
            # 胶水本身不一样，说明 CI 的发布产出与本地不同源（工具链/目标/版本）。
            $pkgDir = Join-Path (Join-Path $projectRoot "examples/game_api/builds/webgl") "pkg"
            if (Test-Path -LiteralPath $pkgDir) {
                $listing = (Get-ChildItem -LiteralPath $pkgDir -File | Sort-Object Name | ForEach-Object { "{0}={1}" -f $_.Name, $_.Length }) -join ","
                & $emitProgress ("publish_pkg_listing=" + $listing)
            }
            $indexPath = Join-Path (Join-Path $projectRoot "examples/game_api/builds/webgl") "index.html"
            if (Test-Path -LiteralPath $indexPath) {
                $idxHash = (Get-FileHash -LiteralPath $indexPath -Algorithm SHA256).Hash
                & $emitProgress ("publish_index size=" + (Get-Item -LiteralPath $indexPath).Length + " sha256=" + $idxHash.Substring(0, 16))
                $idxText = [IO.File]::ReadAllText($indexPath)
                $scriptTags = ([regex]::Matches($idxText, '<script[^>]*src="([^"]+)"') | ForEach-Object { $_.Groups[1].Value }) -join ","
                & $emitProgress ("publish_index_scripts=" + $scriptTags)
            }
            # zig 版本 + wasm 导入模组：2026-11-04 的真因就在这两行的关系上——
            # CI 用 choco 的 zig 0.17（仓库固定 0.16）编 vendored Lua，产物多出裸 `env`
            # 导入模组，浏览器加载即 `Failed to resolve module specifier "env"`，
            # 而发布 exit=0。把这两个读数钉住，以后同类漂移一眼可见。
            try {
                $zigTool = Join-Path $projectRoot "scripts/build/zig-toolchain.ps1"
                if (Test-Path -LiteralPath $zigTool) {
                    $zigExe = & powershell -NoProfile -File $zigTool -NoDownload -PrintPath 2>$null | Select-Object -Last 1
                    if ($zigExe -and (Test-Path -LiteralPath $zigExe)) {
                        $zigVer = (& $zigExe version 2>$null | Select-Object -First 1)
                        & $emitProgress ("publish_zig=" + $zigExe + " version=" + $zigVer)
                    }
                    else {
                        & $emitProgress "publish_zig=unresolved"
                    }
                }
                $wasmProd = Join-Path (Join-Path $projectRoot "examples/game_api/builds/webgl/pkg") "game_web_bg.wasm"
                if (Test-Path -LiteralPath $wasmProd) {
                    $probeJs = Join-Path $projectRoot "artifacts/logs/webgl/wasm-imports.mjs"
                    $probeSrc = @(
                        'import fs from "node:fs";'
                        'const bytes = fs.readFileSync(process.argv[2]);'
                        'const mod = new WebAssembly.Module(bytes);'
                        'const seen = new Map();'
                        'for (const imp of WebAssembly.Module.imports(mod)) { seen.set(imp.module, (seen.get(imp.module) ?? 0) + 1); }'
                        'const parts = [];'
                        'for (const [k, v] of seen) { parts.push(k + "=" + v); }'
                        'console.log(parts.join(","));'
                    ) -join $([char]10)
                    [IO.File]::WriteAllText($probeJs, $probeSrc, (New-Object System.Text.UTF8Encoding($false)))
                    $mods = & node $probeJs $wasmProd 2>&1 | Select-Object -First 1
                    & $emitProgress ("publish_wasm_import_modules=" + $mods)
                }
            }
            catch {
                & $emitProgress ("publish_zig_report_failed: " + $_.Exception.Message)
            }
            $bindgen = Get-Command wasm-bindgen -ErrorAction SilentlyContinue
            if ($bindgen) { & $emitProgress ("publish_wasm_bindgen=" + (& $bindgen.Source --version 2>&1 | Select-Object -First 1)) }
            $toolsBindgen = Join-Path (Join-Path $projectRoot "engine/.tools/wasm-bindgen/bin") "wasm-bindgen.exe"
            if (Test-Path -LiteralPath $toolsBindgen) {
                & $emitProgress ("publish_wasm_bindgen_tool=" + (& $toolsBindgen --version 2>&1 | Select-Object -First 1))
            }
        }
        catch {
            & $emitProgress ("publish_glue_report_failed: " + $_.Exception.Message)
        }
    }
    if ($publishExit -ne 0) {
        $tail = "(no log)"
        $tailRows = @()
        # package.ps1 的 `throw` 落在 **stderr**：只倒 stdout 会看到"最后一个正常步骤"，
        # 2026-11-03 就这样连着两轮只看到 "Installing wasm-bindgen.exe" 而看不到原因。
        $errRows = @()
        if (Test-Path -LiteralPath "$publishLog.err") {
            $errRows = @(Get-Content -LiteralPath "$publishLog.err" -Tail 25)
        }
        if (Test-Path -LiteralPath $publishLog) {
            $tailRows = @(Get-Content -LiteralPath $publishLog -Tail 25)
            $tail = $tailRows -join "`n"
        }
        # 失败时把发布日志的尾 25 行**逐行发成 annotation**：CI 的 ::error:: 截断只保留很短一段，
        # 而真正的原因（例如 binaryen 下载失败的原句）常常正好被截掉。这里一行一条，保证读得到。
        if ($env:GITHUB_ACTIONS -eq 'true') {
            foreach ($row in $errRows) {
                $line = ("{0}" -f $row).TrimEnd()
                if ($line) { Write-Host "::error::web evidence: publish stderr: $line" }
            }
            foreach ($row in $tailRows) {
                $line = ("{0}" -f $row).TrimEnd()
                if ($line) { Write-Host "::error::web evidence: publish log: $line" }
            }
        }
        $errTail = $errRows -join "`n"
        throw "WebGL publish failed (exit $publishExit, ${publishElapsed}m)。stdout 尾部：`n$tail`nstderr 尾部：`n$errTail"
    }
}
$bundleRun = & $runWebEvidence $bundleScript "bundle"
$bundleExit = $bundleRun.ExitCode
if ($bundleExit -eq 1) {
    throw "published webgl bundle FAILED verification (verify-webgl-bundle.ps1 exit 1; boot / scene-verify / blank check - see bundle-summary-*.json)"
}
if ($bundleExit -ne 0) {
    Write-Host "webgl_bundle_skipped reason=environment_limited_or_no_bundle exit=$bundleExit (先跑 scripts\build\package.ps1 -Platform webgl)" -ForegroundColor Yellow
}
else {
    # 产物层同样要**新鲜**的摘要：`boot` 必须是可接受状态，且画面采样必须 > 0
    # （`drawnSamples == 0` 就是"页面能跑却黑屏"）。
    $bundleSummary = Get-ChildItem -LiteralPath $webEvidenceRoot -Filter "bundle-summary-*.json" -ErrorAction SilentlyContinue |
        Where-Object { $_.LastWriteTime -ge $bundleRun.StartedAt } |
        Sort-Object LastWriteTime -Descending | Select-Object -First 1
    if (-not $bundleSummary) {
        throw "webgl bundle check reported success but wrote no FRESH bundle-summary JSON"
    }
    $bundlePayload = Get-Content -LiteralPath $bundleSummary.FullName -Raw | ConvertFrom-Json
    if ($bundlePayload.boot -notin @("ok", "booted", "running")) {
        throw "webgl bundle boot state is '$($bundlePayload.boot)' (expected ok/booted/running): $($bundleSummary.Name)"
    }
    # 非黑屏判据有**两个写者**，按页面自报的形态选：
    #   · 旧 JS 世界出帧 ⇒ `drawnSamples`（它自己的像素采样）＋ `sceneVerify`；
    #   · 引擎宿主出帧（`jsHostSkipped`）⇒ `gpuState` 的 `presented…`（present 后的引擎侧
    #     像素回读），而旧世界那两个读数**必然缺席**——这是设计，不是回归。
    # **两者都缺席才是黑屏**：所以这里不是"跳过断言"，而是"换一个有写者的断言"。
    # （R2 纪律：不能把"缺席"当"正常"。）
    $jsHostSkipped = ($bundlePayload.PSObject.Properties.Name -contains 'jsHostSkipped') -and [bool]$bundlePayload.jsHostSkipped
    $gpuStateNow = if ($bundlePayload.PSObject.Properties.Name -contains 'gpuState') { [string]$bundlePayload.gpuState } else { '' }
    if ($jsHostSkipped) {
        if ($gpuStateNow -notlike 'presented*') {
            throw "webgl bundle: 旧 JS 世界未参与，且引擎宿主没有给出 presented 证据（gpu=$gpuStateNow）⇒ 有绘制者但画面全空：$($bundleSummary.Name)"
        }
        Write-Host "webgl_bundle_engine_host_ok boot=$($bundlePayload.boot) wasm_bytes=$($bundlePayload.wasmBytes) gpu=$gpuStateNow ui=$($bundlePayload.uiElements) missing_host_api=$($bundlePayload.missingCount)（旧世界未参与，非黑屏判据改用引擎侧像素证据）" -ForegroundColor Green
    } else {
        if ($null -eq $bundlePayload.drawnSamples -or $bundlePayload.drawnSamples -le 0) {
            throw "webgl bundle reports no painted canvas samples (blank frame): drawn=$($bundlePayload.drawnSamples)"
        }
        # 场景切换防回归门：verify-webgl-bundle 默认在 URL 里带 rustlua-scene-verify=1，
        # 断言首帧把当前场景重新走一遍 applySceneSwitch 全流程（fetch → parse →
        # 重绑 Lua → 重跑 on_create）。这里独立于子脚本 exit code 再兜一层，防止
        # 未来 URL/断言解耦时被无意跳过；旧产物若没升级 web-runtime.js 会是 absent。
        if ($bundlePayload.PSObject.Properties.Name -contains 'sceneVerify') {
            if ($bundlePayload.sceneVerify -ne 'done') {
                throw "webgl scene switch gate FAILED: scene_verify=$($bundlePayload.sceneVerify) detail=$($bundlePayload.sceneVerifyDetail)"
            }
        }
        Write-Host "webgl_bundle_ok boot=$($bundlePayload.boot) wasm_bytes=$($bundlePayload.wasmBytes) drawn=$($bundlePayload.drawnSamples) ui=$($bundlePayload.uiElements) missing_host_api=$($bundlePayload.missingCount) scene_verify=$($bundlePayload.sceneVerify)" -ForegroundColor Green
    }
}

# ②′ wgpu 的 WebGL2 后端能力门（WP2 的 GPU 后端技术验证，已进门）：
# 上面 ①（verify-webgl.ps1）只证明**页面**能拿到 `getContext('webgl2')`；这一步证明
# **wgpu 自己**能在这条后端上建 surface、拿适配器、建设备、清屏并读回像素。
# 两者是不同的东西：wgpu 27 在 wasm 上默认**不带** GL 后端（default 只给 webgpu），
# `Instance::new(&Default::default())` 在浏览器里可能一个适配器都拿不到。
# 这门直接量 WP5（GPU 2D 渲染器）的地基，地基塌了不该等到渲染器写完才发现。
# 0=通过；1=真回归；3=这台机器给不出 WebGL2 画布（打印原因后跳过）。
$gpuProbeScript = Join-Path $projectRoot "scripts/verify/gpu-web-probe.ps1"
$gpuRun = & $runWebEvidence $gpuProbeScript "gpu-probe"
$gpuExit = $gpuRun.ExitCode
if ($gpuExit -eq 1) {
    throw "wgpu WebGL2 backend check FAILED (gpu-web-probe.ps1 exit 1; 见 gate-gpu-probe-*.log)"
}
if ($gpuExit -ne 0) {
    Write-Host "gpu_probe_skipped reason=environment_limited exit=$gpuExit (无头实例给不出 WebGL2 画布)" -ForegroundColor Yellow
}
else {
    Write-Host "gpu_probe_ok (wgpu 在 WebGL2 后端上建 surface/适配器/设备并可读回)" -ForegroundColor Green
}

# ②′ 渲染器门（WP5 第一片）：上面 ② 证明"wgpu 的 GL 后端能用"，这一步证明
# **本仓那台按 WebGPU 规格写的渲染器**在 WebGL2 上能把一帧画对——真
# `engine::host::Renderer` 离屏渲染 + 像素按解析期望值精确对拍 + 帧计数对账
# （draw_calls/triangles/dropped_draws）。能力探针过了不代表渲染器过了：
# 管线翻译、绑定组布局、深度附件、构造期的存储缓冲都是后者才有的坑。
# 0=通过；1=真回归（含"构造期被设备拒绝"这种已知未完成态）；3=给不出 WebGL2 画布。
$renderProbeRun = & $runWebEvidence $gpuProbeScript "render-probe" -ExtraArgs @("-Stage", "render")
$renderProbeExit = $renderProbeRun.ExitCode
if ($renderProbeExit -eq 1) {
    throw "engine renderer on WebGL2 FAILED (gpu-web-probe.ps1 -Stage render exit 1; 见 gate-render-probe-*.log)"
}
if ($renderProbeExit -ne 0) {
    Write-Host "render_probe_skipped reason=environment_limited exit=$renderProbeExit (无头实例给不出 WebGL2 画布)" -ForegroundColor Yellow
}
else {
    Write-Host "render_probe_ok (真渲染器在 WebGL2 上离屏出帧且像素精确)" -ForegroundColor Green
}

# ③′ 完整玩法剧本门（P0-②）：verify-webgl-bundle -DriveJhyt 驱动 URL
# `?rustlua-drive=jhyt`，在真实浏览器里跑完"标题确认 → 新游戏(manor) →
# 移动 → 背包/任务面板开合 → 山庄↔云泽村真实场景切换 → 回山庄"的完整玩法
# 链路，M1-M6 里程碑全落定才写 data-rustlua-drive=done（bundle-summary 的
# driveJhyt 字段）。这步把"产物层验收 ≠ 完整剧本"的诚实标注升级成机器门：
# 玩法内容动不了、动线不对、UI 开合失效、场景切换丢失实体，都会在这里判红。
# 与常规 bundle 步互补（那步带 scene-verify，这一步自动关掉它走完整玩法）。
$jhytRun = & $runWebEvidence $bundleScript "bundle-jhyt" -ExtraArgs @("-DriveJhyt")
$jhytExit = $jhytRun.ExitCode
if ($jhytExit -eq 1) {
    throw "webgl complete playthrough FAILED (verify-webgl-bundle.ps1 -DriveJhyt exit 1; playthrough milestones did not all land - see bundle-summary-*.json driveJhyt=)"
}
if ($jhytExit -ne 0) {
    Write-Host "webgl_playthrough_skipped reason=environment_limited_or_no_bundle exit=$jhytExit" -ForegroundColor Yellow
}
else {
    $jhytSummary = Get-ChildItem -LiteralPath $webEvidenceRoot -Filter "bundle-summary-*.json" -ErrorAction SilentlyContinue |
        Where-Object { $_.LastWriteTime -ge $jhytRun.StartedAt } |
        Sort-Object LastWriteTime -Descending | Select-Object -First 1
    if (-not $jhytSummary) {
        throw "webgl complete playthrough reported success but wrote no FRESH bundle-summary JSON"
    }
    $jhytPayload = Get-Content -LiteralPath $jhytSummary.FullName -Raw | ConvertFrom-Json
    if ($jhytPayload.PSObject.Properties.Name -contains 'driveJhyt') {
        if ($jhytPayload.driveJhyt -eq 'skipped') {
            # B8：剧本写者（旧 JS 世界）已删除。子脚本在页面自报 `legacy JS world skipped`
            # 时判黄跳过并写 `skipped`；`absent`/`failed` 仍然是真红（请求了剧本却连自报都没有）。
            Write-Host "webgl_playthrough_skipped reason=writer_retired (旧 JS 世界写者已随 B8 删除；引擎侧玩法证据见 tasks/plan/M73-00 WP3)" -ForegroundColor Yellow
        }
        elseif ($jhytPayload.driveJhyt -ne 'done') {
            throw "webgl complete playthrough gate FAILED: driveJhyt=$($jhytPayload.driveJhyt) detail=$($jhytPayload.driveJhytDetail)"
        }
        else {
            Write-Host "webgl_playthrough_ok driveJhyt=$($jhytPayload.driveJhyt) milestones=$($jhytPayload.driveJhytDetail)" -ForegroundColor Green
        }
    }
}

# ③″ L3 行为契约层（docs/51）：把桌面那份 `lua_api_contract.lua` 注进**这个已打完
# 宿主补丁的活体 Lua 状态**再跑一遍，与 PC 的 transcript 逐行对拍。它是三层门里唯一
# 能抓"名字两边都在、行为不一样"的那层——L1 比的是注册表（wasm 与桌面同源，空转），
# L2 比的是名字清单（整表替换那 77 个 nil 它只知道"没了"）。
# 判红口径沿用子脚本：`unavailable`（产物没接 Lua 桥、报告首行三选一都对不上）同样
# 算红——"没数据所以放行"等于给门开洞。无浏览器/无产物才是环境受限（exit 2/3）。
$contractRun = & $runWebEvidence $bundleScript "bundle-api-contract" -ExtraArgs @("-ApiContract")
$contractExit = $contractRun.ExitCode
if ($contractExit -eq 1) {
    throw "webgl API contract FAILED (verify-webgl-bundle.ps1 -ApiContract exit 1; PC 与打完补丁的 web 活体行为不一致，或契约报告首行读不出来 - 见 bundle-summary-*.json 的 apiContract 与 artifacts/logs/webgl/api-contract-*.txt)"
}
if ($contractExit -ne 0) {
    Write-Host "webgl_api_contract_skipped reason=environment_limited_or_no_bundle exit=$contractExit" -ForegroundColor Yellow
}
else {
    $contractSummary = Get-ChildItem -LiteralPath $webEvidenceRoot -Filter "bundle-summary-*.json" -ErrorAction SilentlyContinue |
        Where-Object { $_.LastWriteTime -ge $contractRun.StartedAt } |
        Sort-Object LastWriteTime -Descending | Select-Object -First 1
    if (-not $contractSummary) {
        throw "webgl API contract reported success but wrote no FRESH bundle-summary JSON"
    }
    $contractPayload = Get-Content -LiteralPath $contractSummary.FullName -Raw | ConvertFrom-Json
    if ($contractPayload.apiContract -eq 'skipped') {
        # B8：L3 契约注入的是旧 JS 世界的活体 Lua 状态，写者已删除 ⇒ 没有被测物。
        # 等价覆盖在微信 harness（同一份契约文件、经 wasm 桥，l3_api_contract=ok）。
        Write-Host "webgl_api_contract_skipped reason=writer_retired (L3 契约写者已随 B8 删除；等价覆盖见微信 harness l3_api_contract)" -ForegroundColor Yellow
    }
    elseif ($contractPayload.apiContract -ne 'ok') {
        throw "webgl API contract gate FAILED: api_contract=$($contractPayload.apiContract) cases=$($contractPayload.apiContractCases)"
    }
    elseif ($contractPayload.apiContractCases -le 0) {
        throw "webgl API contract reports ok with cases=$($contractPayload.apiContractCases) (0 条用例的绿不算证据)"
    }
    else {
        Write-Host "webgl_api_contract_ok cases=$($contractPayload.apiContractCases) report=$($contractPayload.apiContractReport)" -ForegroundColor Green
    }
}

# ③ 新 EH（try_table/exnref）跨浏览器层：本产物是纯新 EH，低于门槛的引擎连编译都
# 过不去（iOS Safari 18.4 / Chrome·Edge 137 / Firefox 131）。这一层只**编译**真实
# wasm（不跑游戏），因此与启动层正交：启动层可能因运行期 bug 判红，但只要模块能编译，
# EH 覆盖就是绿的。runner 逐个验本机所有浏览器；无浏览器/无产物时以 3 显式跳过。
# Safari 无法在 Windows 自动化——runner 会打印 Mac 上的手动验证流程。
$ehScript = Join-Path $projectRoot "scripts/verify/verify-webgl-eh.ps1"
if (Test-Path -LiteralPath $ehScript) {
    $ehRun = & $runWebEvidence $ehScript "eh"
    $ehExit = $ehRun.ExitCode
    if ($ehExit -eq 1) {
        throw "webgl new-EH cross-browser check FAILED (verify-webgl-eh.ps1 exit 1)"
    }
    if ($ehExit -ne 0) {
        Write-Host "webgl_eh_skipped reason=environment_limited_or_no_browser exit=$ehExit" -ForegroundColor Yellow
    }
    else {
        $ehSummary = Get-ChildItem -LiteralPath $webEvidenceRoot -Filter "eh-summary-*.json" -ErrorAction SilentlyContinue |
            Where-Object { $_.LastWriteTime -ge $ehRun.StartedAt } |
            Sort-Object LastWriteTime -Descending | Select-Object -First 1
        if (-not $ehSummary) {
            throw "webgl new-EH check reported success but wrote no FRESH eh-summary JSON"
        }
        $ehPayload = Get-Content -LiteralPath $ehSummary.FullName -Raw | ConvertFrom-Json
        if ($ehPayload.fail -gt 0 -or $ehPayload.timeout -gt 0 -or $ehPayload.pass -le 0) {
            throw "webgl new-EH summary not clean: pass=$($ehPayload.pass) fail=$($ehPayload.fail) timeout=$($ehPayload.timeout)"
        }
        Write-Host "webgl_eh_ok tested=$($ehPayload.testedCount) pass=$($ehPayload.pass) (new-EH wasm compiles in all discovered browsers)" -ForegroundColor Green
    }
}
else {
    Write-Host "webgl_eh_skipped reason=script_missing ($ehScript)" -ForegroundColor Yellow
}
