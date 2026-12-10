# 80-benchmark-run.ps1 —— verify.ps1 的「基准（一）」阶段：WP0 各阶梯基准与 golden 的采集。
# 由 scripts/verify/verify.ps1 点源（同一作用域）。本文件是「完整语句的顺序表」：不带 if/try 外壳，
# 不写 exit、不用 $PSScriptRoot（原因与替代写法见入口头部）。原 verify.ps1 第 1744–1967 行原样搬入，
# 整体去缩进到顶格（纯空白；来源清单 manifest.json 逐行可核）。2026-12-10 拆分。

$baselineRoot = $baselinesRoot
$ecsBaselinePath = Join-Path $baselineRoot "ecs-stairs.json"
$spriteBaselinePath = Join-Path $baselineRoot "sprite-10000.json"
$tilemapBaselinePath = Join-Path $baselineRoot "tilemap-100x100.json"
$threeDBaselinePath = Join-Path $baselineRoot "wp0-3d-stress.json"
$threeDGoldenPath = Join-Path $baselineRoot "wp0-3d-golden.json"
$sceneFramePath = Join-Path $baselineRoot "wp0-scene-frame.json"
$ecsStoragePath = Join-Path $baselineRoot "wp0-ecs-storage.json"
$twoDGoldenPath = Join-Path $baselineRoot "wp0-2d-golden.json"
$mixedGoldenPath = Join-Path $baselineRoot "wp0-mixed-golden.json"
$hudGoldenPath = Join-Path $baselineRoot "wp0-hud-golden.json"
$animGoldenPath = Join-Path $baselineRoot "wp0-anim-golden.json"
$materialGoldenPath = Join-Path $baselineRoot "wp0-material-golden.json"
$lightingGoldenPath = Join-Path $baselineRoot "wp0-lighting-golden.json"
$pointLightGoldenPath = Join-Path $baselineRoot "wp0-point-light-golden.json"
$editorPreviewPath = Join-Path $baselineRoot "wp0-editor-preview-golden.json"
$gpuParticlesGoldenPath = Join-Path $baselineRoot "wp0-gpu-particles-golden.json"
$gpuParticles50kPath = Join-Path $baselineRoot "wp0-gpu-particles-50k.json"
Invoke-Checked cargo @(
    "run", "--quiet", "--release", "-p", "engine", "--example", "ecs_stress", "--",
    "--stairs", "--seconds", "1", "--output", $ecsBaselinePath
)
Invoke-Checked cargo @(
    "run", "--quiet", "--release", "-p", "engine", "--example", "sprite_stress", "--",
    "--sprites", "10000", "--cycles", "30", "--output", $spriteBaselinePath
)
Invoke-Checked cargo @(
    "run", "--quiet", "--release", "-p", "engine", "--example", "tilemap_stress", "--",
    "--width", "100", "--height", "100", "--cycles", "30", "--output", $tilemapBaselinePath
)
Invoke-Checked cargo @(
    "run", "--quiet", "--release", "-p", "engine", "--example", "wp0_3d_stress", "--",
    "--cycles", "30", "--output", $threeDBaselinePath
)
Invoke-Checked cargo @(
    "run", "--quiet", "--release", "-p", "engine", "--example", "wp0_3d_golden", "--",
    "--output", $threeDGoldenPath
)
# WP0 增量（wp0-v4）：场景装载 / typed 编译 / 运行时帧分配。帧内分配是 WP1-5、
# WP3、WP6 的前后对照量尺——运行帧本就不解析字符串，真正要替换的是分配与克隆。
Invoke-Checked cargo @(
    "run", "--quiet", "--release", "-p", "engine", "--example", "wp0_scene_frame", "--",
    "--cycles", "30", "--output", $sceneFramePath
)
# WP0 增量（wp0-2d-golden-v1）：2D overlay 的语义 golden。WP6 要把 2D 顶点改成单趟
# 生成，改动的风险是"画歪/少画/顺序错"——3D golden 与 CPU 顶点计数都发现不了。
Invoke-Checked cargo @(
    "run", "--quiet", "--release", "-p", "engine", "--example", "wp0_2d_golden", "--",
    "--output", $twoDGoldenPath
)
# docs/54 §8-④：混合 2D/3D 的像素级遮挡证据。2D golden 只覆盖 overlay 顶点管线、
# 3D golden 只覆盖网格 pass，两者都看不到"精灵与网格在同一份深度缓冲上互相遮挡"。
Invoke-Checked cargo @(
    "run", "--quiet", "--release", "-p", "engine", "--example", "wp0_mixed_golden", "--",
    "--output", $mixedGoldenPath
)
# docs/54 §8-⑤：HUD 隔离的像素级证据。2D golden 只看单层内容，看不到"层与层谁盖谁"——
# 这条用同一次场景的 A/B 渲染证明 ScreenUI 画在世界内容与 Overlay2D 之后。
Invoke-Checked cargo @(
    "run", "--quiet", "--release", "-p", "engine", "--example", "wp0_hud_golden", "--",
    "--output", $hudGoldenPath
)
# P3-E01-4a：场景级动画 golden。E01 的播放器此前只有单元测试（采样值），"动画真的
# 驱动了渲染"没有被任何 golden 证明过——这条用同一场里的 2D 精灵与 3D 灯各跑一遍
# `.anim`，在三个时刻**同时**断言世界坐标、屏幕质心与像素数：采样对了但没写回
# Transform、或写回了却没走到提取/投影，都会立刻在这里显形。exit 3 = 本机没有
# offscreen adapter，显式跳过而不是通过；RUSTLUA_REQUIRE_GPU=1 时升级为红。
$animGoldenSkipped = $false
& cargo run --quiet --release -p engine --example wp0_anim_golden -- --output $animGoldenPath
$animGoldenExit = $LASTEXITCODE
if ($animGoldenExit -eq 3) {
    if ($env:RUSTLUA_REQUIRE_GPU -eq "1") {
        throw "anim golden skipped (exit 3) 但 RUSTLUA_REQUIRE_GPU=1：这台机器必须提供 offscreen adapter"
    }
    $animGoldenSkipped = $true
    Write-Host "anim_golden_skipped reason=no_adapter exit=3（不是通过）" -ForegroundColor Yellow
}
elseif ($animGoldenExit -ne 0) {
    throw "anim golden FAILED (wp0_anim_golden exit $animGoldenExit)"
}
# P3-E02-4：材质四组场景级 golden。四块地面只差 `.material` 的 metallic/roughness，
# 镜面反射点必须落在采样网格内——否则 0.1 的窄高光会被整片漏采，看起来像参数没生效。
# exit 3 与 anim golden 同一语义：无 offscreen adapter 显式跳过，不是通过。
$materialGoldenSkipped = $false
& cargo run --quiet --release -p engine --example wp0_material_golden -- --output $materialGoldenPath
$materialGoldenExit = $LASTEXITCODE
if ($materialGoldenExit -eq 3) {
    if ($env:RUSTLUA_REQUIRE_GPU -eq "1") {
        throw "material golden skipped (exit 3) 但 RUSTLUA_REQUIRE_GPU=1：这台机器必须提供 offscreen adapter"
    }
    $materialGoldenSkipped = $true
    Write-Host "material_golden_skipped reason=no_adapter exit=3（不是通过）" -ForegroundColor Yellow
}
elseif ($materialGoldenExit -ne 0) {
    throw "material golden FAILED (wp0_material_golden exit $materialGoldenExit)"
}
# docs/54 §8-⑩：**材质/光照与阴影**的像素级证据。3D golden 只断言"有内容、几何量对"，
# 材质颜色错、`Light` 方向反了、阴影贴图没被采样都能蒙过去——这条门就是为它们立的，
# 也是本轮量出 `Light::direction` 符号缺陷的那个探针。
Invoke-Checked cargo @(
    "run", "--quiet", "--release", "-p", "engine", "--example", "wp0_lighting_golden", "--",
    "--output", $lightingGoldenPath
)
# 多点光源：两盏异色点光 + range 截断，PBR 与默认着色路径各一次。方向光强度为 0，
# 所以读回的颜色只可能来自点光——打包偏移、count 字段、数组槽位任何一处错位都会红。
Invoke-Checked cargo @(
    "run", "--quiet", "--release", "-p", "engine", "--example", "wp0_point_light_golden", "--",
    "--output", $pointLightGoldenPath
)
Invoke-Checked cargo @(
    "run", "--quiet", "--release", "-p", "engine", "--example", "wp0_ecs_storage", "--",
    "--cycles", "30", "--output", $ecsStoragePath
)
# docs/54 §8-⑨：**编辑器路径**的可重复证据。运行时的三种画面都有 golden，但"编辑器里改了
# 东西之后预览画成什么样"此前只有人工目测；这条把文档 → 撤销/重做 → 空间语义 → 预览一帧
# 整条链在无窗口条件下跑通并逐条断言。
Invoke-Checked cargo @(
    "run", "--quiet", "--release", "-p", "editor", "--example", "editor_preview_golden", "--",
    "--output", $editorPreviewPath
)
# P3-R07-3：instanced GPU 粒子的场景级 golden（10k 粒子、固定 seed/dt；首帧逐位对拍 +
# 0.5 s 积分对拍 + 9 s 状态在界 + instanced 记账 + 两帧像素校验和 + 回滚档空帧）。
# 与上面的 Compute 门同一约定：exit 3 = 本机没有 compute，**显式跳过而不是通过**；
# RUSTLUA_REQUIRE_GPU=1 时把跳过升级为红（发布门用）。
$gpuParticlesGoldenSkipped = $false
& cargo run --quiet --release -p engine --example wp0_gpu_particles_golden -- --output $gpuParticlesGoldenPath
$gpuParticlesExit = $LASTEXITCODE
if ($gpuParticlesExit -eq 3) {
    if ($env:RUSTLUA_REQUIRE_GPU -eq "1") {
        throw "gpu particles golden skipped (exit 3) 但 RUSTLUA_REQUIRE_GPU=1：这台机器必须提供 compute"
    }
    $gpuParticlesGoldenSkipped = $true
    Write-Host "gpu_particles_golden_skipped reason=no_compute exit=3（CPU 粒子仍是默认与回滚档；不是通过）" -ForegroundColor Yellow
}
elseif ($gpuParticlesExit -ne 0) {
    throw "gpu particles golden FAILED (wp0_gpu_particles_golden exit $gpuParticlesExit)"
}
# P3-R07-4：50k 粒子的 CPU/GPU 两档读数与默认档判定。与 golden 同一约定——exit 3 =
# 本机没有 compute，显式跳过而不是通过；RUSTLUA_REQUIRE_GPU=1 时升级为红。
# 注意这**不是**像素 golden：它刻意只比"两档读数 + instanced 记账 + 内存界"，因为
# 默认档结论依赖机器（WARP 上总帧读数不代表性），像素契约由上面的 10k golden 负责。
$gpuParticles50kSkipped = $false
& cargo run --quiet --release -p engine --example wp0_gpu_particles_50k -- --output $gpuParticles50kPath
$gpuParticles50kExit = $LASTEXITCODE
if ($gpuParticles50kExit -eq 3) {
    if ($env:RUSTLUA_REQUIRE_GPU -eq "1") {
        throw "gpu particles 50k benchmark skipped (exit 3) 但 RUSTLUA_REQUIRE_GPU=1：这台机器必须提供 compute"
    }
    $gpuParticles50kSkipped = $true
    Write-Host "gpu_particles_50k_skipped reason=no_compute exit=3（默认档仍按 CPU 路径，不是通过）" -ForegroundColor Yellow
}
elseif ($gpuParticles50kExit -ne 0) {
    throw "gpu particles 50k benchmark FAILED (wp0_gpu_particles_50k exit $gpuParticles50kExit)"
}

# M85-04（2026-11-26）：10 条此前"exists 但没人跑"的 golden 接入总门。
# 这些例子**自带语义断言**（内部 assert + 非 0 退出），本段只补三件事：真的执行、
# 报告落盘、report_version 对得上。像素/几何判据留在各 example 内，不在这里重复实现。
# exit 3 = 本机拿不到离屏 GPU（与 wp0_gpu_particles_golden 同一约定：显式跳过不是通过；
# RUSTLUA_REQUIRE_GPU=1 时升级为红）。
$extraGoldens = @(
    @{ name = "wp0_pbr_golden";               version = "wp0-pbr-golden-v1";               file = "wp0-pbr-golden.json" },
    @{ name = "wp0_pbr_alpha_golden";         version = "wp0-pbr-alpha-golden-v1";         file = "wp0-pbr-alpha-golden.json" },
    @{ name = "wp0_pbr_material_golden";      version = "wp0-pbr-material-golden-v1";      file = "wp0-pbr-material-golden.json" },
    @{ name = "wp0_pbr_normal_golden";        version = "wp0-pbr-normal-golden-v1";        file = "wp0-pbr-normal-golden.json" },
    @{ name = "wp0_hdr_golden";               version = "wp0-hdr-golden-v1";               file = "wp0-hdr-golden.json" },
    @{ name = "wp0_ibl_golden";               version = "wp0-ibl-golden-v1";               file = "wp0-ibl-golden.json" },
    @{ name = "wp0_lod_golden";               version = "wp0-lod-golden-v1";               file = "wp0-lod-golden.json" },
    @{ name = "wp0_particle_parallel_golden"; version = "wp0-particle-parallel-golden-v1"; file = "wp0-particle-parallel-golden.json" },
    @{ name = "wp0_spatial_index_golden";     version = "wp0-spatial-index-golden-v1";     file = "wp0-spatial-index-golden.json" }
)
$extraGoldenSkipped = @()
foreach ($golden in $extraGoldens) {
    $goldenPath = Join-Path $baselineRoot $golden.file
    Write-Host ("  running " + $golden.name + " ...")
    & cargo run --quiet --release -p engine --example $golden.name -- --output $goldenPath
    $goldenExit = $LASTEXITCODE
    if ($goldenExit -eq 3) {
        if ($env:RUSTLUA_REQUIRE_GPU -eq "1") {
            throw "$($golden.name) skipped (exit 3) 但 RUSTLUA_REQUIRE_GPU=1：这台机器必须提供离屏 GPU"
        }
        $extraGoldenSkipped += $golden.name
        Write-Host ("{0}_skipped reason=no_offscreen_gpu exit=3（不是通过）" -f $golden.name) -ForegroundColor Yellow
        continue
    }
    if ($goldenExit -ne 0) {
        throw ("{0} FAILED (exit {1})" -f $golden.name, $goldenExit)
    }
    if (-not (Test-Path -LiteralPath $goldenPath)) {
        throw ("{0} 没有写出报告：{1}" -f $golden.name, $goldenPath)
    }
    $goldenReport = Get-Content -LiteralPath $goldenPath -Raw | ConvertFrom-Json
    if ($goldenReport.report_version -ne $golden.version) {
        throw ("{0} report_version={1}，期望 {2}" -f $golden.name, $goldenReport.report_version, $golden.version)
    }
}
# `wp0_variant_golden` 的"启动期变体编译预算"是**机器/驱动相关**读数（本机 Dx12 首次
# 管线编译实测 7.8 s，而预算是 250 ms；CI 快慢也不同）。语义不变量（variants/misses/
# hits/资源口径）由 example 内部 assert 硬判，这里按 advisory 跑：超预算只告警 + 落报告，
# 不让整棵树因"机器慢"判红（2026-11-26 第一次接线时就是它把 -Benchmarks 打红的）。
$variantPath = Join-Path $baselineRoot "wp0-variant-golden.json"
$previousVariantAdvisory = $env:RUSTLUA_VARIANT_BUDGET_ADVISORY
try {
    $env:RUSTLUA_VARIANT_BUDGET_ADVISORY = "1"
    Invoke-Checked cargo @(
        "run", "--quiet", "--release", "-p", "engine", "--example", "wp0_variant_golden", "--",
        "--output", $variantPath
    )
} finally {
    $env:RUSTLUA_VARIANT_BUDGET_ADVISORY = $previousVariantAdvisory
}
if (-not (Test-Path -LiteralPath $variantPath)) {
    throw "wp0_variant_golden 没有写出报告：$variantPath"
}
$variantReport = Get-Content -LiteralPath $variantPath -Raw | ConvertFrom-Json
if ($variantReport.report_version -ne "wp0-variant-golden-v1") {
    throw ("wp0_variant_golden report_version={0}，期望 wp0-variant-golden-v1" -f $variantReport.report_version)
}
if ($variantReport.variant_count -lt 4) {
    throw ("wp0_variant_golden variant_count={0}，至少 4 条基础变体" -f $variantReport.variant_count)
}
Write-Host ("variant_golden_ok compile_ms={0} budget_ms={1} within_budget={2}（预算按 advisory 记录，语义断言已硬判）" -f `
        $variantReport.compile_ms, $variantReport.budget_ms, $variantReport.within_budget) -ForegroundColor Green
Write-Host ("extra_goldens_ok count=" + ($extraGoldens.Count - $extraGoldenSkipped.Count) + " skipped=" + $extraGoldenSkipped.Count)
