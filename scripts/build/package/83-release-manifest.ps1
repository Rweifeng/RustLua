# -----------------------------------------------------------------------------
# 打包阶段：发布制品清单（M92-04 阶段 5）
# 在 82-manifest 之后、84-swap 之前执行——此时 run.txt / build-info.txt / deps.txt /
# 代码包改名 / 容器布局都已定稿，记录的就是**即将被原子换入**的那份产物。
# 与其它阶段一样被入口 dot-source，共享入口脚本作用域。
# -----------------------------------------------------------------------------

    # 发布许可登记：把入库的 docs/THIRD_PARTY.md 复制进发布根，让制品自包含"用了什么、
    # 什么许可"。微信代码包只上传白名单后缀，`.md` 读不到——所以那边落成 `THIRD_PARTY.md.txt`
    # （内容不变，后缀合规），清单登记实际文件名。
    $releaseLicenseName = if ($Platform -eq "wechat-minigame") { "THIRD_PARTY.md.txt" } else { "THIRD_PARTY.md" }
    $releaseLicensePath = Join-Path $distRoot $releaseLicenseName
    $workspaceLicensePath = Join-Path $workspaceRoot "docs\THIRD_PARTY.md"
    if (Test-Path -LiteralPath $workspaceLicensePath -PathType Leaf) {
        Copy-Item -LiteralPath $workspaceLicensePath -Destination $releaseLicensePath -Force
    }
    else {
        Write-Warning "==> 缺少 docs/THIRD_PARTY.md：发布清单将记录 licenses=absent"
    }

    # SBOM：每次发布都在发布根生成一份 CycloneDX。node 缺失时**不伪装成功**：清单记 absent，
    # 校验门（check-release-manifest.ps1 -RequireSbom）在 CI 里把它判红。
    $releaseSbomPath = Join-Path $distRoot "sbom.cdx.json"
    $sbomGenerator = Join-Path $workspaceRoot "scripts\release\gen-sbom.mjs"
    if ((Get-Command node -ErrorAction SilentlyContinue) -and (Test-Path -LiteralPath $sbomGenerator -PathType Leaf)) {
        Write-Host "==> Generating SBOM for the release (CycloneDX)" -ForegroundColor DarkGray
        $savedSbomEap = $ErrorActionPreference
        $ErrorActionPreference = "Continue"
        try {
            $sbomOutput = & node $sbomGenerator --output $releaseSbomPath 2>&1
            $sbomExit = $LASTEXITCODE
        }
        finally {
            $ErrorActionPreference = $savedSbomEap
        }
        if ($sbomExit -ne 0 -or -not (Test-Path -LiteralPath $releaseSbomPath -PathType Leaf)) {
            Write-Warning ("==> SBOM 生成失败（exit {0}）：{1}" -f $sbomExit, (@($sbomOutput) -join " | "))
            if (Test-Path -LiteralPath $releaseSbomPath) { Remove-Item -LiteralPath $releaseSbomPath -Force -ErrorAction SilentlyContinue }
        }
    }
    else {
        Write-Warning "==> node 或 scripts/release/gen-sbom.mjs 不可用：发布清单将记录 sbom=absent"
    }

    # 工程版本：与 engine 版本分开记录，便于门发现"引擎升了、工程没升"。
    $projectVersion = ""
    $inProjectSection = $false
    foreach ($line in (Get-Content -LiteralPath $projectToml -Encoding UTF8)) {
        if ($line -match '^\[project\]') { $inProjectSection = $true; continue }
        if ($inProjectSection -and $line -match '^\[') { break }
        if ($inProjectSection -and $line -match '^\s*version\s*=\s*"([^"]+)"') { $projectVersion = $Matches[1]; break }
    }

    . (Join-Path $packageScriptRoot "release-manifest.ps1")
    # 微信分包形态的首屏清单位于主包 `pack/`（pack-sub 是分包 root，只放非首屏资源）；
    # 其它平台/形态仍取 `$packRoot`。取错会让清单把"包内资源索引"错记成 absent。
    $packManifestForRelease = if ($Platform -eq "wechat-minigame" -and $isSubpackagePack) {
        Join-Path $mainPackRoot "manifest.txt"
    }
    else {
        Join-Path $packRoot "manifest.txt"
    }
    $packManifestRelative = if ($Platform -eq "wechat-minigame" -and $isSubpackagePack) {
        "$mainPackDirName/manifest.txt"
    }
    else {
        "$packDirName/manifest.txt"
    }
    $manifest = New-ReleaseManifest `
        -Root $distRoot `
        -Platform $Platform `
        -PublishName $PublishName `
        -EngineVersion $engineVersion `
        -ProjectVersion $projectVersion `
        -ApiDimension $ApiDimension `
        -WorkspaceRoot $workspaceRoot `
        -FileRoot $distRoot `
        -PackManifestPath $packManifestForRelease `
        -PackManifestRelative $packManifestRelative `
        -DepsPath (Join-Path $distRoot "deps.txt") `
        -LicensePath $releaseLicenseName `
        -SbomPath "sbom.cdx.json" `
        -PreviousRoot $finalRoot `
        -RemoteAssetRoot $assetPackStage `
        -ReleaseRootLabel $(if ($Platform -eq "wechat-minigame") { "launcher/" } else { "" })

    $manifestPath = Join-Path $distRoot "release-manifest.json"
    Write-ReleaseManifestJson -Manifest $manifest -Path $manifestPath
    Write-Host ("release_manifest_ok artifacts={0} pack_manifest={1} deps={2} sbom={3} licenses={4} signature={5} previous={6}" -f `
        $manifest.artifact_count, $manifest.pack_manifest.status, $manifest.dependencies.status, `
        $manifest.sbom.status, $manifest.licenses.status, $manifest.signature.status, $manifest.previous_release.status) -ForegroundColor Green
