#Requires -Version 5.1
<#
.SYNOPSIS
发布制品清单校验门（M92-04 阶段 5）。

.DESCRIPTION
校验 `release-manifest.json` 与它声明的制品**逐项一致**：
产物逐文件 SHA256、内置资源清单指纹、deps/oq SBOM/许可登记、平台、引擎/工程版本、
git commit/branch/dirty/tag、以及签名状态。它回答的是"这次发出去的包就是清单描述的那份，
没有在交换/拷贝/补签之后漂移"。

用法：
  powershell -NoProfile -File scripts\verify\check-release-manifest.ps1 -BundleRoot <发布根> `
      -WorkspaceRoot <仓库根> -EngineToml engine\Cargo.toml -RequireSbom -RequireClean
  powershell -NoProfile -File scripts\verify\check-release-manifest.ps1 -SelfTest

退出码：0 = 通过（或仅 SKIP）；1 = 判红。
#>
[CmdletBinding()]
param(
    [string]$BundleRoot = "",
    [string]$ManifestPath = "",
    [string]$WorkspaceRoot = "",
    [string]$EngineToml = "",
    [string]$ProjectToml = "",
    [string]$ExpectTag = "",
    [switch]$RequireSbom,
    [switch]$RequireSigned,
    [switch]$RequireClean,
    [switch]$AllowDirty,
    [switch]$SelfTest
)

$ErrorActionPreference = "Stop"
$scriptDir = Split-Path -Parent $PSScriptRoot
$repoRoot = Split-Path -Parent $scriptDir
. (Join-Path $scriptDir "build\release-manifest.ps1")

function Resolve-ReleaseChild([string]$Root, [string]$Relative) {
    if ([string]::IsNullOrWhiteSpace($Relative)) { return $null }
    $normalized = $Relative -replace '\\', '/'
    if ($normalized.StartsWith("/") -or $normalized -match '^[A-Za-z]:' -or $normalized -match '(^|/)\.\.(/|$)') { return $null }
    $full = Join-Path $Root ($normalized -replace '/', '\')
    try {
        $resolvedRoot = [System.IO.Path]::GetFullPath($Root)
        $resolved = [System.IO.Path]::GetFullPath($full)
    }
    catch {
        return $null
    }
    $prefix = $resolvedRoot.TrimEnd('\', '/') + [System.IO.Path]::DirectorySeparatorChar
    if (-not $resolved.StartsWith($prefix, [System.StringComparison]::OrdinalIgnoreCase)) { return $null }
    return $resolved
}

function Get-SectionVersion([string]$Path, [string]$Section) {
    if ([string]::IsNullOrWhiteSpace($Path) -or -not (Test-Path -LiteralPath $Path -PathType Leaf)) { return $null }
    $text = ([System.IO.File]::ReadAllText($Path)).TrimStart([char]0xFEFF)
    $inside = $false
    foreach ($line in ($text -split "`r?`n")) {
        if ($line -match ('^\[' + [regex]::Escape($Section) + '\]')) { $inside = $true; continue }
        if ($inside -and $line -match '^\[') { break }
        if ($inside -and $line -match '^\s*version\s*=\s*"([^"]+)"') { return $Matches[1] }
    }
    return $null
}

function Get-ManifestEntryCount([string]$Path) {
    $entries = 0
    $bytes = 0
    foreach ($line in (Get-Content -LiteralPath $Path -Encoding UTF8)) {
        if ([string]::IsNullOrWhiteSpace($line) -or $line.StartsWith("#")) { continue }
        $parts = $line -split "`t"
        if ($parts.Count -ge 3) {
            $entries++
            $bytes += [long]$parts[1]
        }
    }
    return [pscustomobject]@{ entries = $entries; bytes = $bytes }
}

<#
.SYNOPSIS
对一份发布根执行全部一致性检查；返回失败/通过/跳过清单（不直接退出）。
#>
function Invoke-ReleaseManifestChecks {
    param(
        [Parameter(Mandatory = $true)][string]$Root,
        [string]$ManifestFile = "",
        [string]$Workspace = "",
        [string]$EngineTomlFile = "",
        [string]$ProjectTomlFile = "",
        [string]$Tag = "",
        [bool]$NeedSbom = $false,
        [bool]$NeedSigned = $false,
        [bool]$NeedClean = $false,
        [bool]$PermitDirty = $false
    )
    $failures = New-Object System.Collections.Generic.List[string]
    $passes = New-Object System.Collections.Generic.List[string]
    $skips = New-Object System.Collections.Generic.List[string]
    if ([string]::IsNullOrWhiteSpace($ManifestFile)) { $ManifestFile = Join-Path $Root "release-manifest.json" }
    if (-not (Test-Path -LiteralPath $ManifestFile -PathType Leaf)) {
        $failures.Add("缺少 release-manifest.json：$ManifestFile")
        return [pscustomobject]@{ Failures = @($failures); Passes = @($passes); Skips = @($skips) }
    }
    try {
        $manifest = Get-Content -LiteralPath $ManifestFile -Raw -Encoding UTF8 | ConvertFrom-Json
    }
    catch {
        $failures.Add("release-manifest.json 解析失败：$($_.Exception.Message)")
        return [pscustomobject]@{ Failures = @($failures); Passes = @($passes); Skips = @($skips) }
    }
    if ([int]$manifest.format -ne 1) { $failures.Add("清单 format=$($manifest.format)，只认 1") }
    else { $passes.Add("format=1") }

    # ---- 产物逐文件哈希 ----
    $artifacts = @($manifest.artifacts)
    if ($artifacts.Count -eq 0) {
        $failures.Add("清单 artifacts 为空：没有任何产物被登记")
    }
    elseif ([int]$manifest.artifact_count -ne $artifacts.Count) {
        $failures.Add("artifact_count=$($manifest.artifact_count) 与实际条目 $($artifacts.Count) 不一致")
    }
    $listed = @{}
    foreach ($artifact in $artifacts) {
        $relative = [string]$artifact.path
        $full = Resolve-ReleaseChild -Root $Root -Relative $relative
        if (-not $full) {
            $failures.Add("产物路径非法（越出发布根）：$relative")
            continue
        }
        $listed[$relative] = $true
        if (-not (Test-Path -LiteralPath $full -PathType Leaf)) {
            $failures.Add("产物缺失：$relative")
            continue
        }
        $actualBytes = (Get-Item -LiteralPath $full).Length
        if ($actualBytes -ne [long]$artifact.bytes) {
            $failures.Add("产物字节数不符：$relative 清单=$($artifact.bytes) 实际=$actualBytes")
        }
        $actualHash = Get-ReleaseFileSha256 -Path $full
        if ($actualHash -ne [string]$artifact.sha256) {
            $failures.Add("产物 SHA256 不符（交换/补签后未更新清单？）：$relative")
        }
    }
    # 未登记的额外文件（排除清单自身）：发布根只应有清单登记过的东西。
    $extras = @()
    foreach ($file in @(Get-ChildItem -LiteralPath $Root -Recurse -File -Force -ErrorAction SilentlyContinue)) {
        if ($file.Name -eq "release-manifest.json") { continue }
        $relative = (Get-ReleaseRelativePath -Root $Root -FullName $file.FullName)
        if (-not $listed.ContainsKey($relative)) { $extras += $relative }
    }
    if ($extras.Count -gt 0) { $failures.Add("发布根里有未登记的文件：$($extras -join ', ')") }
    else { $passes.Add("artifacts=$($artifacts.Count) 逐文件哈希一致") }

    # ---- 内置资源清单 ----
    if ([string]$manifest.pack_manifest.status -eq "present") {
        $packPath = Resolve-ReleaseChild -Root $Root -Relative ([string]$manifest.pack_manifest.path)
        if (-not $packPath -or -not (Test-Path -LiteralPath $packPath -PathType Leaf)) {
            $failures.Add("内置资源清单缺失：$($manifest.pack_manifest.path)")
        }
        else {
            $hash = Get-ReleaseFileSha256 -Path $packPath
            if ($hash -ne [string]$manifest.pack_manifest.sha256) { $failures.Add("内置资源清单 SHA256 不符：$($manifest.pack_manifest.path)") }
            $counts = Get-ManifestEntryCount -Path $packPath
            if ($counts.entries -ne [int]$manifest.pack_manifest.entries) {
                $failures.Add("内置资源清单条目数不符：清单=$($manifest.pack_manifest.entries) 实际=$($counts.entries)")
            }
            elseif ($counts.bytes -ne [long]$manifest.pack_manifest.bytes) {
                $failures.Add("内置资源清单字节合计不符：清单=$($manifest.pack_manifest.bytes) 实际=$($counts.bytes)")
            }
            else { $passes.Add("pack_manifest entries=$($counts.entries)") }
        }
    }
    else {
        $failures.Add("清单没有登记内置资源清单（pack_manifest=absent）")
    }

    # ---- 依赖清单 / 许可 / SBOM ----
    if ([string]$manifest.dependencies.status -eq "present") {
        $depsPath = Resolve-ReleaseChild -Root $Root -Relative "deps.txt"
        if (-not $depsPath -or -not (Test-Path -LiteralPath $depsPath -PathType Leaf)) {
            $failures.Add("deps.txt 缺失")
        }
        elseif ((Get-ReleaseFileSha256 -Path $depsPath) -ne [string]$manifest.dependencies.sha256) {
            $failures.Add("deps.txt SHA256 不符")
        }
        else { $passes.Add("deps.txt sha256 ok lines=$($manifest.dependencies.lines)") }
    }
    else {
        $failures.Add("依赖清单缺席（deps.txt absent）：发布包必须带可复核依赖登记")
    }
    if ([string]$manifest.licenses.status -eq "present") {
        $licensePath = Resolve-ReleaseChild -Root $Root -Relative ([string]$manifest.licenses.path)
        if (-not $licensePath -or -not (Test-Path -LiteralPath $licensePath -PathType Leaf)) {
            $failures.Add("许可登记表缺失：$($manifest.licenses.path)")
        }
        elseif ((Get-ReleaseFileSha256 -Path $licensePath) -ne [string]$manifest.licenses.sha256) {
            $failures.Add("许可登记表 SHA256 不符")
        }
        else { $passes.Add("licenses ok") }
    }
    else {
        $failures.Add("许可登记缺席（THIRD_PARTY.md absent）")
    }
    if ([string]$manifest.sbom.status -eq "present") {
        $sbomPath = Resolve-ReleaseChild -Root $Root -Relative ([string]$manifest.sbom.path)
        if (-not $sbomPath -or -not (Test-Path -LiteralPath $sbomPath -PathType Leaf)) {
            $failures.Add("SBOM 缺失：$($manifest.sbom.path)")
        }
        elseif ((Get-ReleaseFileSha256 -Path $sbomPath) -ne [string]$manifest.sbom.sha256) {
            $failures.Add("SBOM SHA256 不符")
        }
        else { $passes.Add("sbom ok") }
    }
    elseif ($NeedSbom) {
        $failures.Add("要求 SBOM（-RequireSbom），但清单登记为 absent：$($manifest.sbom.reason)")
    }
    else {
        $skips.Add("SBOM absent（未要求 -RequireSbom）")
    }

    # ---- 版本 / git / tag ----
    $engineVersion = Get-SectionVersion -Path $EngineTomlFile -Section "workspace.package"
    if (-not $engineVersion) { $engineVersion = Get-SectionVersion -Path $EngineTomlFile -Section "package" }
    if ($engineVersion) {
        if ($engineVersion -ne [string]$manifest.engine_version) {
            $failures.Add("engine_version 不符：清单=$($manifest.engine_version) 源码=$engineVersion")
        }
        else { $passes.Add("engine_version=$engineVersion") }
    }
    elseif ($EngineTomlFile) { $failures.Add("读不出 engine Cargo.toml 的版本：$EngineTomlFile") }
    else { $skips.Add("未给 -EngineToml，跳过引擎版本比对") }

    $projectVersion = Get-SectionVersion -Path $ProjectTomlFile -Section "project"
    if ($projectVersion) {
        if ($projectVersion -ne [string]$manifest.project_version) {
            $failures.Add("project_version 不符：清单=$($manifest.project_version) 源码=$projectVersion")
        }
        else { $passes.Add("project_version=$projectVersion") }
    }
    elseif ($ProjectTomlFile) { $failures.Add("读不出工程 project.toml 的版本：$ProjectTomlFile") }
    else { $skips.Add("未给 -ProjectToml，跳过工程版本比对") }

    if (-not [string]::IsNullOrWhiteSpace($Workspace) -and (Test-Path -LiteralPath (Join-Path $Workspace ".git"))) {
        $git = Get-ReleaseGitState -WorkspaceRoot $Workspace
        if ($git.commit -ne [string]$manifest.git.commit) {
            $failures.Add("清单 git.commit=$($manifest.git.commit) 与工作区 HEAD=$($git.commit) 不一致")
        }
        else { $passes.Add("git.commit=$($git.commit)") }
        if ([bool]$manifest.git.dirty -ne [bool]$git.dirty) {
            $failures.Add("清单 git.dirty=$($manifest.git.dirty) 与工作区实际=$($git.dirty) 不一致")
        }
        elseif ($git.dirty) {
            if ($NeedClean -and -not $PermitDirty) { $failures.Add("工作树是脏的（dirty=true），-RequireClean 要求干净发布") }
            else { $skips.Add("工作树 dirty=true（已按开关放行）") }
        }
        else { $passes.Add("git tree clean") }
        if (-not [string]::IsNullOrWhiteSpace($Tag)) {
            $saved = $ErrorActionPreference
            $ErrorActionPreference = "Continue"
            try { $tagCommit = (& git -C $Workspace rev-parse "$Tag^{commit}" 2>$null) }
            finally { $ErrorActionPreference = $saved }
            if ($LASTEXITCODE -ne 0 -or [string]::IsNullOrWhiteSpace($tagCommit)) {
                $failures.Add("tag 不存在：$Tag")
            }
            elseif (([string]$tagCommit).Trim() -ne [string]$manifest.git.commit) {
                $failures.Add("tag=$Tag 指向 $(([string]$tagCommit).Trim())，清单 commit=$($manifest.git.commit)")
            }
            else { $passes.Add("tag=$Tag matches commit") }
        }
    }
    else {
        $skips.Add("未给 -WorkspaceRoot（或不是 git 工作树），跳过 commit/dirty 比对")
    }

    # ---- 签名 ----
    $actualSignature = Get-ReleaseSignatureState -Root $Root -Platform ([string]$manifest.platform)
    $declaredSignature = [string]$manifest.signature.status
    if ([string]::IsNullOrWhiteSpace($declaredSignature)) { $failures.Add("清单 signature.status 为空") }
    elseif ($actualSignature.status -ne $declaredSignature) {
        $failures.Add("签名状态不符：清单=$declaredSignature 实际=$($actualSignature.status)（补签后必须更新清单）")
    }
    else { $passes.Add("signature=$declaredSignature") }
    if ($NeedSigned -and $declaredSignature -ne "signed") {
        $failures.Add("要求签名（-RequireSigned），清单状态=$declaredSignature：$($manifest.signature.reason)")
    }

    # ---- 平台已知限制 ----
    if (@($manifest.known_limits).Count -eq 0) { $failures.Add("known_limits 为空：发布必须登记平台已知限制") }
    else { $passes.Add("known_limits=$(@($manifest.known_limits).Count)") }

    # ---- 远端资源包（瘦首包） ----
    if ([string]$manifest.remote_assets.status -eq "present") {
        $assetsRoot = Join-Path (Split-Path -Parent $Root) "assets"
        if (-not (Test-Path -LiteralPath $assetsRoot -PathType Container)) {
            $failures.Add("清单声明了远端资源包，但发布根同级没有 assets/（首包与资源包必须配套）")
        }
        else {
            $files = @(Get-ChildItem -LiteralPath $assetsRoot -Recurse -File -Force -ErrorAction SilentlyContinue)
            if ($files.Count -lt 1) { $failures.Add("远端资源包 assets/ 是空的") }
            else { $passes.Add("remote_assets files=$($files.Count)") }
        }
    }

    return [pscustomobject]@{ Failures = @($failures); Passes = @($passes); Skips = @($skips) }
}

function Write-CheckResult($Result) {
    foreach ($pass in $Result.Passes) { Write-Host "  [PASS] $pass" -ForegroundColor DarkGray }
    foreach ($skip in $Result.Skips) { Write-Host "  [SKIP] $skip" -ForegroundColor Yellow }
    foreach ($failure in $Result.Failures) { Write-Host "  [RED] $failure" -ForegroundColor Red }
}

if ($SelfTest) {
    $temp = Join-Path ([IO.Path]::GetTempPath()) ("rustlua-release-manifest-" + [guid]::NewGuid().ToString("N"))
    New-Item -ItemType Directory -Path $temp | Out-Null
    $cases = 0
    try {
        $release = Join-Path $temp "pc"
        New-Item -ItemType Directory -Path (Join-Path $release "pack") -Force | Out-Null
        [IO.File]::WriteAllBytes((Join-Path $release "game.exe"), [byte[]](1, 2, 3, 4, 5))
        [IO.File]::WriteAllText((Join-Path $release "pack\manifest.txt"), "assetc_manifest=1`tassetc-package-2`nscenes/main.scene`t10`t00ff`n", (New-Object System.Text.UTF8Encoding($false)))
        [IO.File]::WriteAllText((Join-Path $release "deps.txt"), "rustlua-engine`n", (New-Object System.Text.UTF8Encoding($false)))
        [IO.File]::WriteAllText((Join-Path $release "THIRD_PARTY.md"), "# licenses`n", (New-Object System.Text.UTF8Encoding($false)))
        [IO.File]::WriteAllText((Join-Path $release "sbom.cdx.json"), '{"bomFormat":"CycloneDX"}', (New-Object System.Text.UTF8Encoding($false)))
        $manifest = New-ReleaseManifest -Root $release -Platform "pc" -PublishName "selftest" -EngineVersion "0.1.1" `
            -ProjectVersion "0.1.1" -WorkspaceRoot $temp -FileRoot $release `
            -PackManifestPath (Join-Path $release "pack\manifest.txt") -PackManifestRelative "pack/manifest.txt" `
            -DepsPath (Join-Path $release "deps.txt") -LicensePath "THIRD_PARTY.md" -SbomPath "sbom.cdx.json"
        Write-ReleaseManifestJson -Manifest $manifest -Path (Join-Path $release "release-manifest.json")

        $ok = Invoke-ReleaseManifestChecks -Root $release -EngineTomlFile "" -ProjectTomlFile "" -NeedSbom $true
        if (@($ok.Failures).Count -ne 0) { throw ("正例被判红：`n  - " + (@($ok.Failures) -join "`n  - ")) }
        $cases++

        # 反例 1：产物被改一个字节。
        [IO.File]::WriteAllBytes((Join-Path $release "game.exe"), [byte[]](9, 2, 3, 4, 5))
        $tampered = Invoke-ReleaseManifestChecks -Root $release -NeedSbom $true
        if (-not (@($tampered.Failures) | Where-Object { $_ -match "SHA256|字节数" })) { throw "改坏产物必须判红" }
        $cases++
        [IO.File]::WriteAllBytes((Join-Path $release "game.exe"), [byte[]](1, 2, 3, 4, 5))

        # 反例 2：清单声明 signed，但 exe 实际没有有效签名。
        $path = Join-Path $release "release-manifest.json"
        $manifest = Get-Content -LiteralPath $path -Raw -Encoding UTF8 | ConvertFrom-Json
        $manifest.signature.status = "signed"
        Write-ReleaseManifestJson -Manifest $manifest -Path $path
        $fakeSigned = Invoke-ReleaseManifestChecks -Root $release -NeedSbom $true
        if (-not (@($fakeSigned.Failures) | Where-Object { $_ -match "签名状态不符" })) { throw "假签名状态必须判红" }
        $cases++
        $manifest.signature.status = "unsigned"
        Write-ReleaseManifestJson -Manifest $manifest -Path $path

        # 反例 3：要求 SBOM 但清单是 absent。
        $manifest.sbom.status = "absent"
        Write-ReleaseManifestJson -Manifest $manifest -Path $path
        $missingSbom = Invoke-ReleaseManifestChecks -Root $release -NeedSbom $true
        if (-not (@($missingSbom.Failures) | Where-Object { $_ -match "SBOM" })) { throw "-RequireSbom 必须判红" }
        $cases++

        # 反例 4：多一个未登记文件。
        $manifest.sbom.status = "present"
        Write-ReleaseManifestJson -Manifest $manifest -Path $path
        [IO.File]::WriteAllText((Join-Path $release "stray.log"), "player data`n", (New-Object System.Text.UTF8Encoding($false)))
        $stray = Invoke-ReleaseManifestChecks -Root $release
        if (-not (@($stray.Failures) | Where-Object { $_ -match "未登记" })) { throw "未登记文件必须判红" }
        $cases++

        Write-Host "release_manifest_gate_selftest_ok cases=$cases (1 green + 4 red)" -ForegroundColor Green
    }
    finally {
        Remove-Item -LiteralPath $temp -Recurse -Force -ErrorAction SilentlyContinue
    }
    exit 0
}

if ([string]::IsNullOrWhiteSpace($BundleRoot)) {
    Write-Host "[RED] 缺少 -BundleRoot（或 -SelfTest）" -ForegroundColor Red
    exit 1
}
if (-not (Test-Path -LiteralPath $BundleRoot -PathType Container)) {
    Write-Host "[RED] 发布根不存在：$BundleRoot" -ForegroundColor Red
    exit 1
}
$root = (Resolve-Path -LiteralPath $BundleRoot).Path
if ([string]::IsNullOrWhiteSpace($WorkspaceRoot)) { $WorkspaceRoot = $repoRoot }
$result = Invoke-ReleaseManifestChecks -Root $root -ManifestFile $ManifestPath -Workspace $WorkspaceRoot `
    -EngineTomlFile $EngineToml -ProjectTomlFile $ProjectToml -Tag $ExpectTag `
    -NeedSbom $RequireSbom.IsPresent -NeedSigned $RequireSigned.IsPresent -NeedClean $RequireClean.IsPresent -PermitDirty $AllowDirty.IsPresent
Write-CheckResult $result
if (@($result.Failures).Count -gt 0) {
    Write-Host ("release_manifest_failed failures={0} root={1}" -f @($result.Failures).Count, $root) -ForegroundColor Red
    exit 1
}
Write-Host ("release_manifest_ok root={0} checks={1} skipped={2}" -f $root, @($result.Passes).Count, @($result.Skips).Count) -ForegroundColor Green
exit 0
