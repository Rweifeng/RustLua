# 82-benchmark-semantic.ps1 —— verify.ps1 的「基准（二）」阶段：3D 基线对比与各份基准/黄金报告的语义断言。
# 由 scripts/verify/verify.ps1 点源（同一作用域）。本文件是「完整语句的顺序表」：不带 if/try 外壳，
# 不写 exit、不用 $PSScriptRoot（原因与替代写法见入口头部）。原 verify.ps1 第 1972–2723 行原样搬入，
# 整体去缩进到顶格（纯空白；来源清单 manifest.json 逐行可核）。2026-12-10 拆分。

# docs/54 §8-⑩：把"这一次的 3D 报告"和**提交进版本库**的结构性基线比一次——几何量
# （draw/instances/triangles）与分配峰值跨机可比，因此可以进门判红；时间（p95/p99）是机器
# 相关的量，这一档只打印不判定（同机 A/B 用完整模式，见 metrics/README.md §7）。
# P4-00：长期基线先读 `metrics/baselines/wp0-3d-stress.json`（被 git 跟踪），
# 不存在再回退旧路径 `baselines/wp0-3d-stress.committed.json`（gitignore），避免"基线换位置"假红。
Write-Step "3D baseline comparison (geometry + allocation)"
$metricsBaseline = Join-Path $projectRoot "metrics\baselines\wp0-3d-stress.json"
$committedBaseline = Join-Path $baselinesRoot "wp0-3d-stress.committed.json"
if (Test-Path -LiteralPath $metricsBaseline) {
    $committedBaseline = $metricsBaseline
    Write-Host "  using tracked baseline: $metricsBaseline"
}
if (-not (Test-Path -LiteralPath $committedBaseline)) {
    throw "committed 3D baseline is missing: $committedBaseline（结构性基线放 metrics/baselines/wp0-3d-stress.json，本地 A/B 可放 baselines/；生成与更新流程见 metrics/README.md §5/§8。示例：在干净 HEAD 上跑 `cargo run --release -p engine --example wp0_3d_stress -- --cycles 30` 后人工核对几何量并写入 metrics/baselines/）"
}
Invoke-Checked powershell @(
    "-NoProfile", "-ExecutionPolicy", "Bypass",
    "-File", (Join-Path $projectRoot "scripts\verify\compare-baseline.ps1"),
    "-Current", $threeDBaselinePath,
    "-Previous", $committedBaseline,
    "-GeometryOnly"
)
$threeDReport = Get-Content -LiteralPath $threeDBaselinePath -Raw | ConvertFrom-Json
if ($threeDReport.report_version -ne "wp0-v3" -or $threeDReport.stairs.Count -ne 3) {
    throw "3D WP0 report schema invalid: expected wp0-v3 with three stairs"
}
foreach ($stair in $threeDReport.stairs) {
    if ($stair.render.draw_calls -ne 2 -or
        $stair.render.instances -ne $stair.mesh_count -or
        $stair.render.triangles -ne $stair.mesh_count -or
        (($stair.render.gpu_timestamp_supported -and $null -eq $stair.render.gpu_frame_us -and $stair.render.gpu_timestamp_reason -notin @("pending", "resolved")) -or
         (-not $stair.render.gpu_timestamp_supported -and $null -ne $stair.render.gpu_frame_us)) -or
        -not $stair.render.gpu_timestamp_reason) {
        throw "3D WP0 report metrics invalid for mesh_count=$($stair.mesh_count)"
    }
    # docs/54 §7：内存峰值是红线之一（+10% 需评审）。这里先强制"必须报出真实数字"——
    # 没有测量就没有判定，缺字段比数字难看更危险（阈值对照由 compare-baseline.ps1 负责）。
    if ($null -eq $stair.cpu_peak_bytes -or $stair.cpu_peak_bytes -le 0) {
        throw "3D WP0 report is missing cpu_peak_bytes for mesh_count=$($stair.mesh_count)"
    }
}
$goldenReport = Get-Content -LiteralPath $threeDGoldenPath -Raw | ConvertFrom-Json
if ($goldenReport.report_version -ne "wp0-golden-v1" -or
    $goldenReport.scene -ne "demo3d" -or
    $goldenReport.semantic.drawable_names.Count -ne 3 -or
    $goldenReport.semantic.draw_calls -lt 4 -or
    $goldenReport.semantic.instances -lt 3 -or
    $goldenReport.semantic.triangles -lt 3 -or
    $goldenReport.semantic.non_background_pixels -le 1000 -or
    $goldenReport.semantic.center_non_background_pixels -le 100) {
    throw "3D semantic golden invalid"
}
# wp0-v4：场景/帧报告契约。场景数**必须等于样板工程 scenes/ 里的场景文件数**
# （此前写死一个下界，示例工程重建后它既挡不住"扫漏了场景"，也会在场景增减时误报）；
# 帧阶梯必须三档且每档都有非零时间、非零分配——分配为 0 只可能意味着计数没生效，
# 而不是"优化到位"。
$sceneFrameReport = Get-Content -LiteralPath $sceneFramePath -Raw | ConvertFrom-Json
$sceneFileCount = @(
    Get-ChildItem -Path (Join-Path $gameRoot "game_api/scenes") `
        -Filter *.scene -File -ErrorAction SilentlyContinue
).Count
if ($sceneFileCount -le 0) {
    throw "示例工程目录里找不到任何 .scene 文件（路径或布局变了）"
}
if ($sceneFrameReport.report_version -ne "wp0-v4" -or
    $sceneFrameReport.benchmark -ne "scene_frame" -or
    $sceneFrameReport.scene_load.scenes -ne $sceneFileCount -or
    $sceneFrameReport.frame_stairs.Count -ne 3) {
    throw "wp0-v4 scene/frame report schema invalid: scenes=$($sceneFrameReport.scene_load.scenes) expected=$sceneFileCount"
}
foreach ($entry in $sceneFrameReport.scene_load.entries) {
    # 空门面场景（UI 全走 prefab 实例化）是合法的：所以"每条 entry 都要有 typed 组件"
    # 在它上面必然为假。判据改成从场景文本自己推：
    # **声明了实体的场景**必须有非零 typed 计数与非零 typed 编译耗时，空场景只查"载入没报错"。
    # 这样"场景有实体但 typed 编译没计数"这类真事故仍然 RED，而不是把整条门下界成 0。
    $scenePath = Join-Path $gameRoot (Join-Path $entry.project "scenes\$($entry.scene).scene")
    if (-not (Test-Path -LiteralPath $scenePath)) {
        throw "wp0-v4 scene file not found for entry $($entry.project)/$($entry.scene): $scenePath"
    }
    $entityLines = @(Get-Content -LiteralPath $scenePath -Encoding UTF8 |
        Where-Object { $_ -match '^entity\s' }).Count
    if ($entry.diagnostics -ne 0 -or $entry.load_us.p50_us -le 0) {
        throw "wp0-v4 scene load invalid: $($entry.project)/$($entry.scene) diagnostics=$($entry.diagnostics) load_p50=$($entry.load_us.p50_us)"
    }
    if ($entityLines -gt 0 -and ($entry.typed_components -le 0 -or $entry.typed_compile_us.p50_us -le 0)) {
        throw ("wp0-v4 typed compile entry invalid: {0}/{1} entities={2} typed_components={3} " +
            "typed_compile_p50={4}") -f $entry.project, $entry.scene, $entityLines, `
            $entry.typed_components, $entry.typed_compile_us.p50_us
    }
}
foreach ($stair in $sceneFrameReport.frame_stairs) {
    if ($stair.frame_us.p50_us -le 0 -or $stair.alloc_count_p50 -le 0 -or
        $stair.alloc_bytes_p50 -le 0 -or $stair.vertices -le 0) {
        throw "wp0-v4 frame metrics invalid for sprites=$($stair.sprites)"
    }
}
# docs/54 §4.4 批 N：**动画路径的每帧分配不许随实体数增长**。
#
# 背景：批 H 把"帧 → UV"与帧事件改成走轨道视图，但每次调用都现算一遍——对一群动画实体就是
# 每帧每实体一次分配。**静态精灵阶梯完全看不见它**（WP0 的场景里没有动画实体），所以这条
# 回归是读代码时发现的，不是门发现的。现在单列一档动画阶梯，并在这里判红两件事：
# ① 两档实体数相差 10 倍时每帧分配次数几乎不变（差值上限 20 次）；② 绝对上限 200 次兜住
# "两档一起退化"（5000 实体若每实体一次分配就是 5000，远超门槛）。
if ($sceneFrameReport.animation_stairs.Count -ne 2) {
    throw "wp0-v4 animation stairs missing: expected two entity counts"
}
# 判据用**配对基线**：动画阶梯减去"同实体数、同布局、只少一个 `Animation` 组件"的
# 控制组阶梯。理由是本条 2026-11-02 的实测——5,000 实体时动画档 11,069 次/帧、控制组
# 也 11,069 次/帧，**差值为 0**：整帧分配里那 2.2 次/实体是实体数的固定成本（脚本侧
# 每实体一份登记 + 提取侧批次项），静态精灵阶梯一样付（1,000 精灵 = 2,341 次/帧，其中
# 脚本步 1,225 次），跟动画路径无关。此前拿整帧绝对数去比 200，等于把这笔固定成本记在
# 动画头上，判据从落地那天起就永远不可能通过（门红了两个月没人发现，正是因为它红得
# 没有信息量）。现在判的是 docs/54 §4.4 真正主张的那件事：**动画路径自己多花多少**。
if ($sceneFrameReport.animation_control_stairs.Count -ne 2) {
    throw "wp0-v4 animation control stairs missing: expected two entity counts (paired baseline)"
}
$animationAlloc = @($sceneFrameReport.animation_stairs | ForEach-Object { [int]$_.alloc_count_p50 })
$animationControlAlloc = @($sceneFrameReport.animation_control_stairs | ForEach-Object { [int]$_.alloc_count_p50 })
$animationEntities = @($sceneFrameReport.animation_stairs | ForEach-Object { [int]$_.entities })
$controlEntities = @($sceneFrameReport.animation_control_stairs | ForEach-Object { [int]$_.entities })
if ($animationEntities[0] -ge $animationEntities[1]) {
    throw "animation stairs must increase in entity count: $($animationEntities -join ',')"
}
if (($controlEntities -join ',') -ne ($animationEntities -join ',')) {
    throw "animation control stairs must pair with animation stairs: control=$($controlEntities -join ',') animation=$($animationEntities -join ',')"
}
if (($animationAlloc | Measure-Object -Minimum).Minimum -le 0) {
    throw "animation measurement is dead: alloc_count_p50 must be positive"
}
$animationExtra = @(0..1 | ForEach-Object {
    [Math]::Max(0, $animationAlloc[$_] - $animationControlAlloc[$_])
})
$maxAnimationExtra = ($animationExtra | Measure-Object -Maximum).Maximum
if ($maxAnimationExtra -gt 200) {
    throw ("animation path allocations too high: extra={0} per frame " +
        "(animated={1} control={2})") -f $maxAnimationExtra, ($animationAlloc -join ','), ($animationControlAlloc -join ',')
}
if (($animationExtra[1] - $animationExtra[0]) -gt 20) {
    throw ("animation path allocations scale with entities: extra {0}->{1} vs {2}->{3}" -f `
        $animationEntities[0], $animationExtra[0], $animationEntities[1], $animationExtra[1])
}
# docs/54 §11.1：`spatial=local` 场景里的**世界变换传播**必须有实测数字（此前那条"不做
# dirty/version 增量"的理由只是判断；现在它由这份报告给出占比）。每档三个相位：
#   静态（顶层字段，整棵层级不动，应走批 R 的"没变就跳过"）／`moving_one`（只挪一个叶子）／
#   `moving`（挪动所有链根，最坏情况）。
# 这里只判"测量是活的 + 跳过真的发生 + 有改动就不会被跳过"：阶梯恰为 2 档、静态
# `spatial_propagate_us` 非零、静态 `spatial_skips_p50` 非零（跳过生效的证据）、占比落在
# 0..100、三个相位里"有改动"的传播耗时**严格大于**静态档（指纹不能把真改动吞掉）。
# **时间阈值不进门**（跨机不可比，与 `compare-baseline -GeometryOnly` 同一口径）；
# 占比与省下的量记在 docs/53 §3.4c/§3.4e。
if ($sceneFrameReport.hierarchy_stairs.Count -ne 2) {
    throw "wp0-v4 hierarchy stairs missing: expected two entity counts"
}
foreach ($stair in $sceneFrameReport.hierarchy_stairs) {
    $share = [double]$stair.spatial_share_pct
    # 静态档（整棵层级不动）的**正确**读数就是"全跳过"：propagate_us=0、share=0、
    # recomputed_p50=0，跳过生效的证据是 skips_p50>0（docs/54 §11.1 的主张）。
    # 2026-11-16 的 gates 红就是这个：判据原先要求静态 propagate_us>0/share>0，而 11-06
    # 把层级脏标记做到"真跳过"之后，静态档必然为 0 ⇒ 这条门恒假（本地可复现：
    # propagate_us=0 skips=3 share=0）。改成判"跳过真的发生 + 一个都没重算 + 没有传播耗时"，
    # 比原来的 >0 更严；"测量活着"由后面的 moving 相位负责（仍要求 >0 且严格大于静态档）。
    if ([int]$stair.entities -le 0 -or [int]$stair.chains -le 0 -or
        [int]$stair.chain_depth -le 0 -or [int]$stair.spatial_skips_p50 -le 0 -or
        [int]$stair.spatial_recomputed_p50 -ne 0 -or
        [int]$stair.spatial_propagate_us -ne 0 -or [Math]::Abs($share) -gt 0.001) {
        throw ("hierarchy static stair must skip everything but recompute nothing " +
            "for entities={0}: propagate_us={1} skips={2} recomputed={3} share={4}" -f `
            $stair.entities, $stair.spatial_propagate_us, $stair.spatial_skips_p50, `
            $stair.spatial_recomputed_p50, $stair.spatial_share_pct)
    }
    foreach ($phase in @('moving_one', 'moving')) {
        $moving = $stair.$phase
        if ($null -eq $moving) {
            throw ("hierarchy stair missing {0} phase for entities={1}" -f $phase, $stair.entities)
        }
        $movingShare = [double]$moving.spatial_share_pct
        if ([int]$moving.spatial_propagate_us -le 0 -or [int]$moving.spatial_recomputed_p50 -le 0 -or
            $movingShare -le 0 -or $movingShare -gt 100) {
            throw ("hierarchy {0} phase metrics invalid for entities={1}: propagate_us={2} recomputed={3} share={4}" -f `
                $phase, $stair.entities, $moving.spatial_propagate_us, `
                $moving.spatial_recomputed_p50, $moving.spatial_share_pct)
        }
        if ([int]$moving.spatial_propagate_us -le [int]$stair.spatial_propagate_us) {
            throw ("hierarchy {0} phase does not cost more than the skipped static phase for entities={1}: " +
                "{2} <= {3} (fingerprint may be swallowing a real change)" -f `
                $phase, $stair.entities, $moving.spatial_propagate_us, $stair.spatial_propagate_us)
        }
    }
    # docs/54 §10 批 S：**逐实体增量**的判据（都是确定量，不受跨机速度影响）。
    # - 静态相位不许重算任何实体（整趟跳过 ⇒ 0）；
    # - 只挪一个叶子时重算数必须**恰好是 1**：这是"增量真的生效"的核心证据——批 R 时代它是
    #   实体总数（"单叶动与全动同价"就是这么量出来的）；
    # - 挪动所有链根时必须重算到**几乎每个实体**（父的世界值一变，整棵子树过期；少算就是错）。
    if ([int]$stair.spatial_recomputed_p50 -ne 0) {
        throw ("hierarchy static phase recomputed entities: expected 0, got {0} (entities={1})" -f `
            $stair.spatial_recomputed_p50, $stair.entities)
    }
    if ([int]$stair.moving_one.spatial_recomputed_p50 -ne 1) {
        throw ("hierarchy single-leaf phase must recompute exactly 1 entity (entities={0}, got {1}, " +
            "incremental_calls={2})" -f $stair.entities, $stair.moving_one.spatial_recomputed_p50, `
            $stair.moving_one.spatial_incremental_calls_p50)
    }
    if ([int]$stair.moving_one.spatial_incremental_calls_p50 -le 0) {
        throw ("hierarchy single-leaf phase never took the incremental path (entities={0})" -f `
            $stair.entities)
    }
    if ([int]$stair.moving.spatial_recomputed_p50 -lt ([int]$stair.entities / 2)) {
        throw ("hierarchy all-roots phase recomputed too few entities (entities={0}, got {1})" -f `
            $stair.entities, $stair.moving.spatial_recomputed_p50)
    }
    # 时间比值**同进程内**可比：单叶动至少要比全动省一半（批 S 实测 2.8×/3.0×，留约四成余量）。
    if ([int]$stair.moving_one.spatial_propagate_us * 2 -gt [int]$stair.moving.spatial_propagate_us) {
        throw ("hierarchy incremental path did not pay off for entities={0}: single-leaf {1} us vs " +
            "all-roots {2} us" -f $stair.entities, $stair.moving_one.spatial_propagate_us, `
            $stair.moving.spatial_propagate_us)
    }
}
# docs/54 §10 批 Q/R/S：传播路径的**每帧分配不许随实体数增长**，三个相位都算。修前 1 万实体是
# 4.5 万次/帧（`BTreeSet`/`BTreeMap` 逐实体树节点），批 Q 修成 138/155，批 R 静态档 75/80，
# 批 S 三档实测 75/87/87 与 80/96/96；门槛留约四倍余量。分配次数是确定量，不受跨机速度影响。
# 判据同样用**相位内配对**：静态相位当作基线（顶层字段整棵不动 ⇒ 传播应零分配，批 R 的
# "没变就跳过"）；两个运动相位减去基线，剩下的才是传播路径自己的账。
#
# 2026-11-02 实测（5,000 实体）：静态 22,005 / 单叶 22,021 / 全动 22,021——三个相位都被
# 同一笔"每实体固定成本"（约 2.2 次/帧，脚本侧登记 + 提取侧批次项，静态精灵阶梯同样付）
# 抬到两万二；**相位差只有 12~16 次，与实体数无关**，也就是说本条要判的不变量（传播分配
# 不随实体数增长）其实是成立的。旧判据拿绝对数比 400，量的却是实体数成本，于是从批 S 落地
# 之后一路红到今天。现在判差值，绝对值仍写进报告供人看。
$hierarchyAlloc = @($sceneFrameReport.hierarchy_stairs | ForEach-Object { [int]$_.alloc_count_p50 })
$hierarchyEntities = @($sceneFrameReport.hierarchy_stairs | ForEach-Object { [int]$_.entities })
$hierarchyPhaseAlloc = @($sceneFrameReport.hierarchy_stairs | ForEach-Object {
        $_.alloc_count_p50
        $_.moving_one.alloc_count_p50
        $_.moving.alloc_count_p50
    })
if (($hierarchyPhaseAlloc | Measure-Object -Minimum).Minimum -le 0) {
    throw ("hierarchy measurement is dead: alloc_count_p50 must be positive ({0})" -f ($hierarchyPhaseAlloc -join ','))
}
$hierarchyExtra = @($sceneFrameReport.hierarchy_stairs | ForEach-Object {
        [int]$_.moving_one.alloc_count_p50 - [int]$_.alloc_count_p50
        [int]$_.moving.alloc_count_p50 - [int]$_.alloc_count_p50
    })
if (($hierarchyExtra | Measure-Object -Maximum).Maximum -gt 400) {
    throw ("hierarchy propagation allocations too high: extra={0} (three phases={1})" -f `
        ($hierarchyExtra -join ','), ($hierarchyPhaseAlloc -join ','))
}
$hierarchyMovingOneExtra = @($sceneFrameReport.hierarchy_stairs | ForEach-Object {
        ([int]$_.moving_one.alloc_count_p50 - [int]$_.alloc_count_p50) })
if (($hierarchyMovingOneExtra[1] - $hierarchyMovingOneExtra[0]) -gt 100) {
    throw ("hierarchy propagation allocations scale with entities: extra {0}->{1} vs {2}->{3}" -f `
        $hierarchyEntities[0], $hierarchyMovingOneExtra[0], $hierarchyEntities[1], $hierarchyMovingOneExtra[1])
}
# 深度阶梯：增量传播的不变量必须成立——叶子变动只重算 1 个节点，根变动重算整条链。
# 任一条不成立就说明脏标记或父先序求解已经错了。
if ($sceneFrameReport.transform_depth.Count -ne 3) {
    throw "wp0-v4 transform depth stairs invalid: expected three depths"
}
foreach ($stair in $sceneFrameReport.transform_depth) {
    if ($stair.full_ns.p50_ns -le 0 -or $stair.incremental_leaf_ns.p50_ns -le 0 -or
        $stair.incremental_root_ns.p50_ns -le 0 -or
        $stair.full_recomputes -ne $stair.depth -or
        $stair.leaf_recomputes -ne 1 -or
        $stair.root_recomputes -ne $stair.depth -or
        $stair.leaf_alloc_p50 -le 0) {
        throw "wp0-v4 transform depth metrics invalid for depth=$($stair.depth)"
    }
}
# Tilemap 阶梯：WP4 ④ 起顶点数**不再**等于格数 × 6——视口外的瓦片会被剔除，这正是要证明
# 的事。因此改断言"顶点数是 6 的倍数、非零、且确实少于整层"：最后一条证明剔除在生效，
# 而"没有漏画任何可见瓦片"由 2D golden 的像素等价证明负责（关/开剔除像素逐字节相同）。
if ($sceneFrameReport.tilemap_stairs.Count -ne 2) {
    throw "wp0-v4 tilemap stairs invalid: expected two sides"
}
foreach ($stair in $sceneFrameReport.tilemap_stairs) {
    if ($stair.frame_us.p50_us -le 0 -or $stair.alloc_bytes_p50 -le 0 -or
        $stair.tiles -ne ($stair.side * $stair.side) -or
        $stair.vertices -le 0 -or
        ($stair.vertices % 6) -ne 0 -or
        $stair.vertices -ge ($stair.tiles * 6)) {
        throw "wp0-v4 tilemap metrics invalid for side=$($stair.side): vertices=$($stair.vertices) tiles=$($stair.tiles)"
    }
}
# WP4 ④ 编辑阶梯：改一格之后再渲染一帧的成本必须可测（两侧非零），否则这把量尺失效。
if ($sceneFrameReport.tilemap_edit_stairs.Count -ne 2) {
    throw "wp0-v4 tilemap edit stairs invalid: expected two sides"
}
foreach ($stair in $sceneFrameReport.tilemap_edit_stairs) {
    if ($stair.steady_frame_us.p50_us -le 0 -or $stair.edited_frame_us.p50_us -le 0 -or
        $stair.edit_cost_p50_us -lt 0 -or $stair.vertices -le 0) {
        throw "wp0-v4 tilemap edit metrics invalid for side=$($stair.side)"
    }
}
# 粒子阶梯：docs/40 §8 的目标是 1 万 CPU 粒子帧 < 4 ms，这里把该目标直接纳入门。活粒子数
# 必须等于请求数（发射器没补满说明补发逻辑或统计已错），顶点数必须是粒子的 6 倍。
if ($sceneFrameReport.particle_stairs.Count -ne 2) {
    throw "wp0-v4 particle stairs invalid: expected two scales"
}
foreach ($stair in $sceneFrameReport.particle_stairs) {
    if ($stair.particles -ne $stair.live -or
        $stair.frame_us.p50_us -le 0 -or $stair.alloc_count_p50 -le 0 -or
        $stair.alloc_bytes_p50 -le 0 -or
        $stair.vertices -ne ($stair.particles * 6)) {
        throw "wp0-v4 particle metrics invalid for particles=$($stair.particles)"
    }
    if ($stair.frame_us.p50_us -ge 4000) {
        throw "wp0-v4 particle budget exceeded: $($stair.frame_us.p50_us) us at particles=$($stair.particles)"
    }
}
# wp0-2d-golden-v1：2D overlay 语义契约。场景是基准自己合成的固定场景（2 精灵 + 8 瓦片），
# 因此这些数字是**精确**契约而不是"下界"：顶点数、draw range、实例与三角形数一变就说明
# 提取路径动了结构；leaked_pixels 必须为 0，它是"投影或合批顺序错了"最灵敏的一条。
$twoDGoldenReport = Get-Content -LiteralPath $twoDGoldenPath -Raw | ConvertFrom-Json
if ($twoDGoldenReport.report_version -ne "wp0-2d-golden-v1") {
    throw "2D golden report version invalid: $($twoDGoldenReport.report_version)"
}
$twoD = $twoDGoldenReport.semantic
if ($twoD.vertices -ne 60 -or $twoD.draw_ranges -lt 3 -or $twoD.instances -ne 10 -or $twoD.triangles -ne 20) {
    throw "2D golden overlay structure changed: vertices=$($twoD.vertices) draws=$($twoD.draw_ranges) instances=$($twoD.instances) triangles=$($twoD.triangles)"
}
if ($twoD.leaked_pixels -ne 0) {
    throw "2D golden leaked $($twoD.leaked_pixels) pixels outside the expected rects: projection or batching order is wrong"
}
if ($twoD.center_pixel[0] -lt 200 -or $twoD.center_pixel[1] -gt 40 -or $twoD.center_pixel[2] -gt 40) {
    throw "2D golden solid sprite is not red: $($twoD.center_pixel -join ',')"
}
foreach ($region in $twoD.regions) {
    if ($region.non_background_pixels -le 0) {
        throw "2D golden region '$($region.name)' rendered nothing"
    }
}
# docs/54 §8-④：混合 2D/3D 的遮挡契约。三条必须**同时**成立——只断言"精灵可见"会在
# 精灵永远画在最上层时也通过；只断言"被遮挡"会在精灵根本没被画出时也通过。
$mixedGoldenReport = Get-Content -LiteralPath $mixedGoldenPath -Raw | ConvertFrom-Json
if ($mixedGoldenReport.report_version -ne "wp0-mixed-golden-v1") {
    throw "mixed golden report version invalid: $($mixedGoldenReport.report_version)"
}
if ($mixedGoldenReport.semantic.meshes -lt 1 -or $mixedGoldenReport.semantic.world_sprites -lt 3) {
    throw "mixed golden is not mixed: meshes=$($mixedGoldenReport.semantic.meshes) world_sprites=$($mixedGoldenReport.semantic.world_sprites)"
}
if ($mixedGoldenReport.semantic.draw_calls -lt 4) {
    throw "mixed golden frame is missing passes: draw_calls=$($mixedGoldenReport.semantic.draw_calls)"
}
$occlusion = $mixedGoldenReport.occlusion
if (-not $occlusion.front_sprite_visible) {
    throw "mixed golden: 网格前面的不透明精灵不可见（不透明精灵必须写深度）：$($occlusion.samples.front -join ',')"
}
if (-not $occlusion.behind_sprite_occluded) {
    throw "mixed golden: 网格后面的精灵没有被遮挡——Sprite 与 Mesh 没有共用同一份深度：$($occlusion.samples.behind -join ',') wall=$($occlusion.samples.wall -join ',')"
}
if (-not $occlusion.translucent_blended) {
    throw "mixed golden: 半透明精灵不是叠加结果（深度策略没有按不透明性下发）：$($occlusion.samples.veil -join ',')"
}
# docs/54 §8-⑤：HUD 隔离。ScreenUI 必须画在世界内容与 Overlay2D **之后**——这不是"看起来
# 差不多"，而是同一像素在开关屏幕 UI 前后的两次采样：关闭时是调试线的青色（证明那段叠加
# 内容确实画在这里），打开后必须变成 HUD 的品红（证明 HUD 盖住了它）。
$hudGoldenReport = Get-Content -LiteralPath $hudGoldenPath -Raw | ConvertFrom-Json
if ($hudGoldenReport.report_version -ne "wp0-hud-golden-v1") {
    throw "HUD golden report version invalid: $($hudGoldenReport.report_version)"
}
if (-not $hudGoldenReport.hud_isolated) {
    throw "HUD golden declares the HUD is not isolated"
}
if (($hudGoldenReport.layer_order -join ',') -ne "world2d,overlay2d,screen_ui") {
    throw "HUD golden layer order changed: $($hudGoldenReport.layer_order -join ',')"
}
if ($hudGoldenReport.layers.world2d -lt 1 -or $hudGoldenReport.layers.overlay2d -lt 1 -or $hudGoldenReport.layers.screen_ui -lt 1) {
    throw "HUD golden is missing a layer: world=$($hudGoldenReport.layers.world2d) overlay=$($hudGoldenReport.layers.overlay2d) screen_ui=$($hudGoldenReport.layers.screen_ui)"
}
$hud = $hudGoldenReport.samples
if ($hud.overlay_pixel_without_ui[1] -le 150 -or $hud.overlay_pixel_without_ui[2] -le 180) {
    throw "HUD golden: 关闭屏幕 UI 时那个像素不是静态碰撞体轮廓的青色（叠加层没画到 HUD 面板的位置）：$($hud.overlay_pixel_without_ui -join ',')"
}
if ($hud.overlay_pixel_with_ui[0] -le 180 -or $hud.overlay_pixel_with_ui[2] -le 180 -or $hud.overlay_pixel_with_ui[1] -ge 90) {
    throw "HUD golden: 打开屏幕 UI 后那个像素不是 HUD 的颜色——ScreenUI 没有盖住 Overlay2D：$($hud.overlay_pixel_with_ui -join ',')"
}
if ($hud.hud_inside_without_ui[0] -le 180 -or $hud.hud_inside_without_ui[1] -ge 70) {
    throw "HUD golden: 关闭屏幕 UI 时 HUD 区域没有露出下面的世界精灵：$($hud.hud_inside_without_ui -join ',')"
}
if ($hud.world_only_with_ui[0] -le 180 -or $hud.world_only_with_ui[1] -ge 70 -or $hud.world_only_with_ui[2] -ge 70) {
    throw "HUD golden: HUD 矩形之外的世界内容被改了颜色（屏幕 UI 不该影响它矩形外的像素）：$($hud.world_only_with_ui -join ',')"
}
# P3-E01-4a：场景级动画契约。三个时刻的读数都是**精确**的：`.anim` 的线性键
# 540→740（2D）与 0→4（3D）在 t=0/0.5/1.0 的世界坐标由插值唯一确定；屏幕质心把
# "采样值 → 写回 Transform → 提取 → 投影 → 光栅"整条链钉在一起；像素数 >100 排除
# "坐标对了但根本没画出来"；clamp 段证明非循环片段走完停在末键而不是继续推。
if (-not $animGoldenSkipped) {
    $animGolden = Get-Content -LiteralPath $animGoldenPath -Raw | ConvertFrom-Json
    if ($animGolden.report_version -ne "wp0-anim-golden-v1") {
        throw "anim golden report version invalid: $($animGolden.report_version)"
    }
    if ($animGolden.frames.Count -ne 3) {
        throw "anim golden must sample three frames, got $($animGolden.frames.Count)"
    }
    $animExpected = @(
        @{ t = 0.0; sprite = 540.0; sun = 0.0; screen = 100.0 },
        @{ t = 0.5; sprite = 640.0; sun = 2.0; screen = 200.0 },
        @{ t = 1.0; sprite = 740.0; sun = 4.0; screen = 300.0 }
    )
    for ($i = 0; $i -lt 3; $i++) {
        $frame = $animGolden.frames[$i]
        $expected = $animExpected[$i]
        if ([math]::Abs($frame.t - $expected.t) -gt 1e-4 -or
            [math]::Abs($frame.sprite_world_x - $expected.sprite) -gt 0.05 -or
            [math]::Abs($frame.sun_world_x - $expected.sun) -gt 0.01) {
            throw "anim golden frame $i 的世界坐标不对：t=$($frame.t) sprite_x=$($frame.sprite_world_x) sun_x=$($frame.sun_world_x)"
        }
        if ([math]::Abs($frame.sprite_screen_center[0] - $expected.screen) -gt 3) {
            throw "anim golden frame $i 的精灵屏幕质心不对：$($frame.sprite_screen_center -join ',')（期望 x≈$($expected.screen)）"
        }
        if ($frame.sprite_pixels -le 100) {
            throw "anim golden frame $i 的精灵几乎没画出来：pixels=$($frame.sprite_pixels)"
        }
    }
    $clamped = $animGolden.clamped_after_duration
    if (-not $clamped.unchanged -or
        [math]::Abs($clamped.after[0] - 740.0) -gt 0.05 -or
        [math]::Abs($clamped.after[1] - 4.0) -gt 0.01) {
        throw "anim golden: 非循环片段播完后没有停在末键：$($clamped | ConvertTo-Json -Compress)"
    }
    foreach ($check in @("two_d_moves_100px_per_second", "three_d_moves_4units_per_second", "pixels_track_the_transform", "non_loop_stops_at_duration")) {
        if (-not $animGolden.checks.$check) {
            throw "anim golden check '$check' is false"
        }
    }
    Write-Host ("anim_golden_ok frames=3 sprite_x={0}/{1}/{2} screen_x={3}/{4}/{5} pixels={6}/{7}/{8}" -f `
        $animGolden.frames[0].sprite_world_x, $animGolden.frames[1].sprite_world_x, $animGolden.frames[2].sprite_world_x,
        $animGolden.frames[0].sprite_screen_center[0], $animGolden.frames[1].sprite_screen_center[0], $animGolden.frames[2].sprite_screen_center[0],
        $animGolden.frames[0].sprite_pixels, $animGolden.frames[1].sprite_pixels, $animGolden.frames[2].sprite_pixels) -ForegroundColor Green
}
# P3-E02-4：材质参数确实改变着色。四组只差 metallic/roughness，读数来自 640×360 读回：
# 电介质平均亮度必须高于同粗糙度的金属（金属没有漫反射）；0.1 粗糙度在镜面采样点的
# 峰值必须高于 0.9；任意两组至少在一个通道上差 ≥4（参数真的进了 uniform 与 BRDF）。
if (-not $materialGoldenSkipped) {
    $materialGolden = Get-Content -LiteralPath $materialGoldenPath -Raw | ConvertFrom-Json
    if ($materialGolden.report_version -ne "wp0-material-golden-v1") {
        throw "material golden report version invalid: $($materialGolden.report_version)"
    }
    foreach ($check in @("groups_are_distinct", "metal_removes_diffuse", "smooth_highlight_peaks_dielectric", "smooth_highlight_peaks_metal")) {
        if (-not $materialGolden.checks.$check) {
            throw "material golden check '$check' is false"
        }
    }
    if ($materialGolden.min_pair_delta -lt 4) {
        throw "material golden: 四组材质几乎没有像素差：min_pair_delta=$($materialGolden.min_pair_delta)"
    }
    Write-Host ("material_golden_ok groups={0} min_pair_delta={1} dielectric_mean={2} metal_mean={3} peaks={4}/{5}/{6}/{7}" -f `
        $materialGolden.groups.Count, $materialGolden.min_pair_delta,
        $materialGolden.groups[1].mean_luma, $materialGolden.groups[3].mean_luma,
        $materialGolden.groups[0].max_luma, $materialGolden.groups[1].max_luma,
        $materialGolden.groups[2].max_luma, $materialGolden.groups[3].max_luma) -ForegroundColor Green
}
# docs/54 §8-⑩：材质/光照与阴影。三条都必须成立，任何一条不成立都说明 3D 着色链断了：
# ① 漫反射随光照方向变化（光反向 → 地面只剩环境光）；② 阴影把地面压暗；③ 阴影足迹落在
# "遮挡物足迹 + 光照偏移"处（落点算错/遮挡物尺寸写错都会在这里显形）。
$lighting = Get-Content -LiteralPath $lightingGoldenPath -Raw | ConvertFrom-Json
if ($lighting.report_version -ne "wp0-lighting-golden-v1") {
    throw "lighting golden report version invalid: $($lighting.report_version)"
}
if (-not $lighting.diffuse_responds_to_light_direction) {
    throw "lighting golden: 漫反射没有随光照方向变化（光反向时地面仍是 $($lighting.luminance.opposite_light)）——`Light::direction` 的符号或光照 uniform 有问题"
}
if (-not $lighting.shadow_darkens_ground) {
    throw "lighting golden: 阴影没有把地面压暗：lit=$($lighting.luminance.lit) shadow=$($lighting.luminance.shadow)"
}
if ($lighting.luminance.lit -le ($lighting.luminance.shadow + 8)) {
    throw "lighting golden: 受光与阴影的亮度差太小：$($lighting.luminance.lit) vs $($lighting.luminance.shadow)"
}
if ($lighting.luminance.lit -le ($lighting.luminance.opposite_light + 20)) {
    throw "lighting golden: 受光地面没比「只有环境光」亮多少：$($lighting.luminance.lit) vs $($lighting.luminance.opposite_light)"
}
if ($lighting.shadow_samples -lt 100) {
    throw "lighting golden: 被遮暗的地面采样点太少（$($lighting.shadow_samples)）——阴影几乎不存在"
}
$shadowBbox = $lighting.shadow_world_bbox
if ([math]::Abs($shadowBbox[0] - -0.7) -gt 0.35 -or [math]::Abs($shadowBbox[2] - 1.3) -gt 0.35 -or
    [math]::Abs($shadowBbox[1] - -0.8) -gt 0.35 -or [math]::Abs($shadowBbox[3] - 1.2) -gt 0.35) {
    throw "lighting golden: 阴影世界足迹不对：[$(($shadowBbox) -join ',')]，期望≈(-0.7,-0.8,1.3,1.2)（遮挡物 2×2 + 光照偏移 (0.30,0.20)）"
}
# 多点光源：两盏异色点光分别照亮各自正下方的地面，range 截断后同一点必须变暗；
# 默认（非 PBR）着色路径也必须同样上色。四条都断在像素上。
$pointLight = Get-Content -LiteralPath $pointLightGoldenPath -Raw | ConvertFrom-Json
if ($pointLight.report_version -ne "wp0-point-light-golden-v1") {
    throw "point light golden report version invalid: $($pointLight.report_version)"
}
if ($pointLight.luminance.red_lit -le ($pointLight.luminance.red_dark + 15)) {
    throw "point light golden: 红灯正下方没有变亮（count/偏移/衰减）：$($pointLight.luminance.red_lit) vs $($pointLight.luminance.red_dark)"
}
if ($pointLight.luminance.green_lit -le ($pointLight.luminance.green_dark + 15)) {
    throw "point light golden: 绿灯正下方没有变亮（数组第 1 槽没读到）：$($pointLight.luminance.green_lit) vs $($pointLight.luminance.green_dark)"
}
if ($pointLight.samples.red_lit[0] -le ($pointLight.samples.red_lit[1] + 20)) {
    throw "point light golden: 红灯位置没有偏红：[$($pointLight.samples.red_lit -join ',')]"
}
if ($pointLight.samples.green_lit[1] -le ($pointLight.samples.green_lit[0] + 20)) {
    throw "point light golden: 绿灯位置没有偏绿：[$($pointLight.samples.green_lit -join ',')]"
}
if ($pointLight.samples.legacy_red_lit[0] -le ($pointLight.samples.legacy_red_lit[1] + 20)) {
    throw "point light golden: 默认着色路径（mesh3d.wgsl）没吃到点光：[$($pointLight.samples.legacy_red_lit -join ',')]"
}
Write-Host ("point_light_golden_ok red={0} green={1} dark={2} legacy_red={3}" -f `
    $pointLight.luminance.red_lit, $pointLight.luminance.green_lit,
    $pointLight.luminance.red_dark, $pointLight.samples.legacy_red_lit) -ForegroundColor Green
# docs/54 §8-⑨：编辑器路径。文档 → 撤销/重做 → 空间语义 → 预览一帧，四段都要有牙：
# 世界保持的编辑、撤销回原样、重做回同一结果、预览真的画出了像素、两次预览逐字节相同。
$editorPreview = Get-Content -LiteralPath $editorPreviewPath -Raw | ConvertFrom-Json
if ($editorPreview.report_version -ne "wp0-editor-preview-golden-v1") {
    throw "editor preview golden report version invalid: $($editorPreview.report_version)"
}
if ($editorPreview.entities -lt 3) {
    throw "editor preview golden scene is too small: entities=$($editorPreview.entities)"
}
if (-not $editorPreview.edit.preserved -or -not $editorPreview.edit.parent_unmoved) {
    throw "editor preview golden: 世界保持的编辑 / 父实体不动这两条没成立：$($editorPreview.edit | ConvertTo-Json -Compress)"
}
if (-not $editorPreview.history.executed -or -not $editorPreview.history.undo_restores_original -or -not $editorPreview.history.redo_reapplies) {
    throw "editor preview golden: 撤销/重做链断了：$($editorPreview.history | ConvertTo-Json -Compress)"
}
if ($editorPreview.preview.non_background_pixels -le 200) {
    throw "editor preview golden: 预览几乎什么都没画（$($editorPreview.preview.non_background_pixels) 个非背景像素）"
}
if (-not $editorPreview.preview.deterministic -or -not $editorPreview.preview.digest) {
    throw "editor preview golden: 同一份文档的两次预览不是逐字节相同"
}
if ($editorPreview.timing.p50_us -le 0 -or $editorPreview.timing.p95_us -lt $editorPreview.timing.p50_us) {
    throw "editor preview golden: 预览耗时采样异常：$($editorPreview.timing | ConvertTo-Json -Compress)"
}

# 瓦片行序：把 tiles 的两行交换后，上下两半的颜色必须整体对调。这条用像素证明了
# "tiles 第 0 行画在地图最下方"（2D 世界 Y 向上），不依赖任何具体贴图颜色。
$rows = $twoD.tile_rows
if (-not $rows.row_zero_is_bottom) {
    throw "2D golden declares tile row 0 not at the bottom"
}
if (($rows.in_order_lower -join ',') -ne ($rows.swapped_upper -join ',') -or
    ($rows.in_order_upper -join ',') -ne ($rows.swapped_lower -join ',')) {
    throw "2D golden tile row order changed: swapping the tiles rows no longer swaps the rendered halves"
}
# WP7 ② collider 调试绘制：默认关闭，开启后**只多出轮廓**（box 4 段 × 6 顶点 = 24），
# 且轮廓必须压在碰撞体的真实位置（绿占优）——这条把"世界→屏幕投影与碰撞体位置一致"
# 变成了像素级契约。
$debug = $twoD.collider_debug
if ($null -eq $debug) {
    throw "2D golden report has no collider_debug block"
}
if ($debug.default_enabled) {
    throw "collider debug draw must default to off"
}
if ($debug.extra_vertices -ne 24) {
    throw "collider debug outline vertex count changed: extra=$($debug.extra_vertices) (expected 24)"
}
if ($debug.total_vertices -ne 84) {
    throw "collider debug total vertex count changed: $($debug.total_vertices) (expected 60 + 24)"
}
if ($debug.outline_pixel[1] -le ($debug.outline_pixel[0] + 60) -or
    $debug.outline_pixel[1] -le ($debug.outline_pixel[2] + 40)) {
    throw "collider debug outline pixel is not green: $($debug.outline_pixel -join ',')"
}
if ($debug.leaked_pixels -ne 0) {
    throw "collider debug outline drew $($debug.leaked_pixels) pixels outside the expected rects"
}
# WP4 ④ 视口外瓦片剔除：默认开启、确实剔掉了瓦片、且**像素逐字节不变**（这条是它正确性的
# 全部依据：被剔掉的瓦片本就不该影响任何像素）。
$culling = $twoD.tilemap_culling
if ($null -eq $culling) {
    throw "2D golden report has no tilemap_culling block"
}
if (-not $culling.default_enabled) {
    throw "tilemap culling must default to on"
}
if (-not $culling.pixels_identical) {
    throw "tilemap culling changed the rendered pixels"
}
if (($culling.full_vertices % 6) -ne 0 -or
    ($culling.tiles_only_vertices % 6) -ne 0 -or
    ($culling.both_culled_vertices % 6) -ne 0) {
    throw "culling vertex counts are not whole quads: full=$($culling.full_vertices) tiles=$($culling.tiles_only_vertices) both=$($culling.both_culled_vertices)"
}
if ($culling.tiles_only_vertices -ge $culling.full_vertices -or
    $culling.both_culled_vertices -ge $culling.tiles_only_vertices) {
    throw "sprite culling removed nothing: full=$($culling.full_vertices) tiles=$($culling.tiles_only_vertices) both=$($culling.both_culled_vertices)"
}
# WP6 精灵剔除的同进程交替 A/B：必须确实减少顶点。帧时间刻意**不**断言——跨运行噪声
# ±15–25%，同进程交替实测 -36.7%，但写成门会在负载波动时假红。
$spriteCulling = $sceneFrameReport.sprite_culling_ab
if ($spriteCulling.Count -ne 2) {
    throw "wp0-v4 sprite culling A/B invalid: expected two scales (10k vertex stage, 50k collection stage)"
}
foreach ($stair in $spriteCulling) {
    if ($stair.full_frame_us.p50_us -le 0 -or $stair.culled_frame_us.p50_us -le 0) {
        throw "sprite culling A/B frame timings invalid for sprites=$($stair.sprites)"
    }
    if ($stair.culled_vertices -le 0 -or
        $stair.culled_vertices -ge $stair.full_vertices -or
        ($stair.culled_vertices % 6) -ne 0) {
        throw "sprite culling removed nothing (or removed badly) for sprites=$($stair.sprites): full=$($stair.full_vertices) culled=$($stair.culled_vertices)"
    }
}
# WP8 并行合批契约（sprite_stress 的 parallel_ab）：**唯一硬要求是"并行 == 串行"**。
# 这里刻意不断言"并行更快"——收益随规模变化（10k 档实测在噪声内），把它写成门会在负载
# 波动时假红。判定提速请用同一进程内交替采样的 A/B 数据（见 docs/53 §3.6）。
$spriteAbReport = Get-Content -LiteralPath $spriteBaselinePath -Raw | ConvertFrom-Json
$ab = $spriteAbReport.parallel_ab
if ($null -eq $ab) {
    throw "sprite report has no parallel_ab block: $spriteBaselinePath"
}
if (-not $ab.used) {
    throw "WP8 parallel A/B did not exercise the parallel path (used=false)"
}
if (-not $ab.identical) {
    throw "WP8 parallel build output differs from sequential byte-for-byte (digest=$($ab.digest))"
}
if ($ab.threads -lt 2) {
    throw "WP8 parallel A/B reports threads=$($ab.threads)"
}
$sequentialBuild = $ab.sequential_build_us.p50_us
$parallelBuild = $ab.parallel_build_us.p50_us
if ($sequentialBuild -le 0 -or $parallelBuild -le 0) {
    throw "WP8 parallel A/B build timings invalid: sequential=$sequentialBuild parallel=$parallelBuild"
}
# 只有"灾难性变慢"才判红：并行慢到 2 倍以上说明退化逻辑或线程使用已经错了。
if ($parallelBuild -gt ($sequentialBuild * 2)) {
    throw "WP8 parallel build is catastrophically slower: parallel=${parallelBuild}us sequential=${sequentialBuild}us"
}
# wp0-v5：存储 A/B 契约。dense 侧必须在四个操作上都非零，且"全量可变遍历"必须快于
# 现状——现状每次调用克隆整份实体表，若 dense 连这一点都不占优，说明前提判断错了。
$ecsStorageReport = Get-Content -LiteralPath $ecsStoragePath -Raw | ConvertFrom-Json
if ($ecsStorageReport.report_version -ne "wp0-v5" -or
    $ecsStorageReport.benchmark -ne "ecs_storage" -or
    $ecsStorageReport.stairs.Count -ne 3) {
    throw "wp0-v5 storage report schema invalid"
}
foreach ($stair in $ecsStorageReport.stairs) {
    foreach ($op in @("insert", "get", "for_each_mut", "remove_half")) {
        if ($stair.hash.$op.p50_ns -le 0 -or $stair.dense.$op.p50_ns -le 0) {
            throw "wp0-v5 $op metrics invalid for entities=$($stair.entities)"
        }
    }
    if ($stair.speedup.for_each_mut -le 1 -or $stair.speedup.remove_half -le 1) {
        throw "wp0-v5 storage speedup invalid for entities=$($stair.entities): dense 未占优"
    }
}
# P3-R07-3：instanced GPU 粒子的语义契约。只有本机真的跑了 compute 才判；跳过时上面已经
# 打印过 gpu_particles_golden_skipped，这里不能把"没跑"读成"通过"。
if (-not $gpuParticlesGoldenSkipped) {
    $gpuParticles = Get-Content -LiteralPath $gpuParticlesGoldenPath -Raw | ConvertFrom-Json
    if ($gpuParticles.report_version -ne "wp0-gpu-particles-golden-v1") {
        throw "gpu particles golden report version invalid: $($gpuParticles.report_version)"
    }
    $particles = $gpuParticles.semantic
    if ($particles.mode -ne "gpu" -or $particles.fallback -ne "none") {
        throw "gpu particles golden is not the GPU path: mode=$($particles.mode) fallback=$($particles.fallback)"
    }
    if ($particles.count -ne 10000 -or $particles.spawned -ne 10000) {
        throw "gpu particles golden scale changed: count=$($particles.count) spawned=$($particles.spawned)（R07-3 的验收规模是 10k）"
    }
    if ($particles.first_frame_mismatches -ne 0) {
        throw "gpu particles golden: 首帧 GPU 状态与 CPU burst 不同（mismatches=$($particles.first_frame_mismatches)）——这不是精度问题，是接线问题"
    }
    if ($particles.max_position_error -ge 1e-4 -or $particles.max_velocity_error -ge 1e-4) {
        throw "gpu particles golden: 0.5 s 对拍超容差 pos=$($particles.max_position_error) vel=$($particles.max_velocity_error)"
    }
    if ($particles.near_non_finite -ne 0 -or $particles.far_non_finite -ne 0) {
        throw "gpu particles golden: 状态里出现非有限值 near=$($particles.near_non_finite) far=$($particles.far_non_finite)"
    }
    if ($particles.far_dead_count -le 0) {
        throw "gpu particles golden: 9 s 时没有粒子死亡（$($particles.far_dead_count)）——寿命门失效，剔除/冻结无从验证"
    }
    if ($particles.draw_calls -ne 1 -or $particles.instances -ne 10000) {
        throw "gpu particles golden: instanced 记账变了 draws=$($particles.draw_calls) instances=$($particles.instances)（一次 draw、实例数 = capacity）"
    }
    if ($particles.vertices -ne 40000 -or $particles.triangles -ne 20000) {
        throw "gpu particles golden: 顶点/三角形不对 vertices=$($particles.vertices) triangles=$($particles.triangles)（4 顶点 triangle strip，期望 4×/2× capacity）"
    }
    if ($particles.dropped_draws -ne 0) {
        throw "gpu particles golden: 本帧丢弃了 $($particles.dropped_draws) 次 draw（管线或绑定组不可用）"
    }
    if ($particles.state_bytes -ne 480000) {
        throw "gpu particles golden: 状态缓冲不是 capacity×48 B（$($particles.state_bytes)）——GpuParticleState 布局漂移"
    }
    if ($particles.content_pixels_near -le 200 -or $particles.content_pixels_far -le 200) {
        throw "gpu particles golden: 粒子几乎没画进附件 near=$($particles.content_pixels_near) far=$($particles.content_pixels_far)"
    }
    if ($particles.pixels_checksum_near -eq $particles.pixels_checksum_far) {
        throw "gpu particles golden: 0.5 s 与 9 s 两帧像素校验和相同（粒子没在动，或读的是同一张图）"
    }
    if ($particles.rollback_particle_pass -or $particles.rollback_content_pixels -ne 0 -or -not $particles.rollback_unsupported) {
        throw "gpu particles golden: 关掉 compute 的回滚档不干净 particle_pass=$($particles.rollback_particle_pass) content=$($particles.rollback_content_pixels) unsupported=$($particles.rollback_unsupported)"
    }
    Write-Host ("gpu_particles_golden_ok count=10000 draw_calls=1 instances=10000 vertices=40000 " +
        "content_near={0} content_far={1} max_position_error={2}" -f `
        $particles.content_pixels_near, $particles.content_pixels_far, $particles.max_position_error) -ForegroundColor Green
}
# P3-R07-4：50k 基准的结构性契约。默认档是**结论**而不是前提——这里不判"必须选 gpu"，
# 只判读数自洽（规模/内存/instanced 记账/两档门槛的一致性）；本机 WARP 上 total_ratio
# 不可代表真实 GPU，所以默认档结论连同理由一起记进报告，由 docs/24 §3.15 解释。
if (-not $gpuParticles50kSkipped) {
    # 报告里有中文的 default_mode_reason：Windows PowerShell 5.1 的 Get-Content 默认按
    # ANSI 读，会把 UTF-8 字节截断成非法 JSON——必须显式 -Encoding UTF8。
    $bench50k = Get-Content -LiteralPath $gpuParticles50kPath -Raw -Encoding UTF8 | ConvertFrom-Json
    if ($bench50k.report_version -ne "wp0-gpu-particles-50k-v1") {
        throw "gpu particles 50k report version invalid: $($bench50k.report_version)"
    }
    $p50 = $bench50k.semantic
    if ($p50.mode -ne "gpu" -or $p50.fallback -ne "none") {
        throw "gpu particles 50k is not the GPU path: mode=$($p50.mode) fallback=$($p50.fallback)"
    }
    if ($p50.count -ne 50000 -or $p50.capacity -ne 50000 -or $p50.spawned -ne 50000) {
        throw "gpu particles 50k scale changed: count=$($p50.count) capacity=$($p50.capacity) spawned=$($p50.spawned)（R07-4 的验收规模是 50k）"
    }
    if ($p50.state_bytes -ne 2400000 -or $p50.particle_buffer_bytes -ne ($p50.state_bytes + 64)) {
        throw "gpu particles 50k buffer layout drifted: state=$($p50.state_bytes) total=$($p50.particle_buffer_bytes)（期望 50000×48 B，params 64 B）"
    }
    if (-not $p50.memory_ok -or $p50.particle_buffer_bytes -gt $p50.memory_budget_bytes) {
        throw "gpu particles 50k exceeds memory budget: $($p50.particle_buffer_bytes) > $($p50.memory_budget_bytes)"
    }
    if (-not $p50.buffer_stable) {
        throw "gpu particles 50k: 状态缓冲帧间增长（容量漂移/重复建缓冲）"
    }
    if ($p50.draw_calls -ne 1 -or $p50.instances -ne 50000) {
        throw "gpu particles 50k: instanced 记账变了 draws=$($p50.draw_calls) instances=$($p50.instances)（一次 draw、实例数 = capacity）"
    }
    if ($p50.vertices -ne 200000 -or $p50.triangles -ne 100000) {
        throw "gpu particles 50k: 顶点/三角形不对 vertices=$($p50.vertices) triangles=$($p50.triangles)（4×/2× capacity）"
    }
    if ($p50.dropped_draws -ne 0) {
        throw "gpu particles 50k: 本帧丢弃了 $($p50.dropped_draws) 次 draw（管线或绑定组不可用）"
    }
    if ($p50.non_finite -ne 0) {
        throw "gpu particles 50k: 状态里出现非有限值（$($p50.non_finite)）"
    }
    if ($p50.gpu_alive -le 0 -or $p50.gpu_alive -gt 50000 -or $p50.cpu_live -le 0) {
        throw "gpu particles 50k: 存活数异常 gpu=$($p50.gpu_alive) cpu=$($p50.cpu_live)（应落在 (0, 50000]）"
    }
    if ($p50.content_pixels -le 200) {
        throw "gpu particles 50k: 粒子几乎没画进附件（content=$($p50.content_pixels)）"
    }
    if ($p50.default_mode -ne "cpu" -and $p50.default_mode -ne "gpu") {
        throw "gpu particles 50k: 默认档取值非法（$($p50.default_mode)）"
    }
    if ($p50.default_mode -eq "gpu") {
        # 选 gpu 必须真的有收益：任一条门槛成立，且总帧不慢于 CPU 档。
        if (-not ($p50.cpu_side_gate -or $p50.total_gate) -or $p50.total_ratio -gt 1.0) {
            throw "gpu particles 50k: 默认档选了 gpu 但门槛不成立 cpu_side=$($p50.cpu_side_ratio) total=$($p50.total_ratio)"
        }
    }
    elseif ([string]::IsNullOrWhiteSpace($p50.default_mode_reason)) {
        throw "gpu particles 50k: 默认档为 cpu 但没记录理由（结论必须可复核）"
    }
    Write-Host ("gpu_particles_50k_ok count=50000 state_bytes=2400000 default_mode={0} cpu_side_ratio={1:N3} total_ratio={2:N3}" -f `
        $p50.default_mode, $p50.cpu_side_ratio, $p50.total_ratio) -ForegroundColor Green
}
Write-Host "WP0 benchmark baselines and semantic golden written and schema-checked: $baselineRoot" -ForegroundColor Green
