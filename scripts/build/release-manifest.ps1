#Requires -Version 5.1
<#
.SYNOPSIS
发布制品清单（release-manifest.json）的生成库。

.DESCRIPTION
M92-04 阶段 5：每次发布都要留下**可复核**的制品账本——产物逐文件 SHA256、内置资源清单
指纹、SBOM、依赖与许可、签名状态、版本/tag/工作树、上一版制品与平台已知限制。本文件只提供
函数，由 `scripts/build/package/83-release-manifest.ps1` 在原子交换前调用；校验由
`scripts/verify/check-release-manifest.ps1` 负责。

为什么不把哈希写进 build-info.txt：那是一份给人读的多行文本，机器解析一次就得再写一个
解析器；JSON 清单有格式版本号，校验脚本只认字段，不认排版。
#>

$ErrorActionPreference = "Stop"

function Get-ReleaseFileSha256([string]$Path) {
    if (-not (Test-Path -LiteralPath $Path -PathType Leaf)) { return "" }
    return (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash.ToLowerInvariant()
}

function Get-ReleaseRelativePath([string]$Root, [string]$FullName) {
    $relative = $FullName.Substring($Root.Length).TrimStart('\', '/')
    return ($relative -replace '\\', '/')
}

function Get-ReleaseArtifactList([string]$Root) {
    $items = @()
    $files = @(Get-ChildItem -LiteralPath $Root -Recurse -File -Force -ErrorAction Stop | Sort-Object FullName)
    foreach ($file in $files) {
        if ($file.Name -eq "release-manifest.json") { continue }
        $items += [pscustomobject]@{
            path   = (Get-ReleaseRelativePath -Root $Root -FullName $file.FullName)
            bytes  = [long]$file.Length
            sha256 = (Get-FileHash -LiteralPath $file.FullName -Algorithm SHA256).Hash.ToLowerInvariant()
        }
    }
    return $items
}

function Get-ReleaseSignatureState([string]$Root, [string]$Platform) {
    if ($Platform -ne "pc") {
        return [pscustomobject]@{
            status = "not_applicable"
            reason = "$Platform 发布物不是 Windows PE，Authenticode 不适用；签名状态按平台记为 not_applicable"
        }
    }
    $exe = Join-Path $Root "game.exe"
    if (-not (Test-Path -LiteralPath $exe -PathType Leaf)) {
        return [pscustomobject]@{ status = "missing"; reason = "game.exe 不在发布根" }
    }
    try {
        $signature = Get-AuthenticodeSignature -LiteralPath $exe -ErrorAction Stop
    }
    catch {
        return [pscustomobject]@{ status = "not_available"; reason = "读取 Authenticode 失败：$($_.Exception.Message)" }
    }
    $status = [string]$signature.Status
    $record = [pscustomobject]@{
        status  = "unknown"
        reason  = ""
        subject = ""
        thumbprint = ""
    }
    if ($signature.SignerCertificate) {
        $record.subject = [string]$signature.SignerCertificate.Subject
        $record.thumbprint = [string]$signature.SignerCertificate.Thumbprint
    }
    switch ($status) {
        "NotSigned" { $record.status = "unsigned"; $record.reason = "打包时未签名；正式发行由 scripts/release/sign-windows.ps1 在发布流程里补签" }
        "Valid" { $record.status = "signed"; $record.reason = "打包时读取到有效 Authenticode 签名" }
        default { $record.status = "invalid"; $record.reason = "Authenticode 状态=$status" }
    }
    return $record
}

function Get-ReleaseGitState([string]$WorkspaceRoot) {
    $saved = $ErrorActionPreference
    $ErrorActionPreference = "Continue"
    try {
        $commit = (& git -C $WorkspaceRoot rev-parse HEAD 2>$null)
        if ($LASTEXITCODE -ne 0 -or [string]::IsNullOrWhiteSpace($commit)) { $commit = "" }
        else { $commit = ([string]$commit).Trim() }
        $branch = (& git -C $WorkspaceRoot rev-parse --abbrev-ref HEAD 2>$null)
        if ($LASTEXITCODE -ne 0 -or [string]::IsNullOrWhiteSpace($branch)) { $branch = "" }
        else { $branch = ([string]$branch).Trim() }
        $status = (& git -C $WorkspaceRoot status --porcelain 2>$null)
        $dirty = -not [string]::IsNullOrWhiteSpace((@($status) -join ""))
        $tag = (& git -C $WorkspaceRoot describe --tags --exact-match HEAD 2>$null)
        if ($LASTEXITCODE -ne 0 -or [string]::IsNullOrWhiteSpace($tag)) { $tag = $null }
        else { $tag = ([string]$tag).Trim() }
    }
    finally {
        $ErrorActionPreference = $saved
    }
    return [pscustomobject]@{
        commit = $commit
        branch = $branch
        dirty  = $dirty
        tag    = $tag
    }
}

function Get-ReleaseManifestFileState([string]$WorkspaceRoot, [string]$RelativePath, [string]$Label) {
    if ([string]::IsNullOrWhiteSpace($RelativePath)) {
        return [pscustomobject]@{ status = "absent"; path = $null; sha256 = ""; reason = "未提供 $Label" }
    }
    $full = if ([System.IO.Path]::IsPathRooted($RelativePath)) { $RelativePath } else { Join-Path $WorkspaceRoot $RelativePath }
    if (-not (Test-Path -LiteralPath $full -PathType Leaf)) {
        return [pscustomobject]@{ status = "absent"; path = ($RelativePath -replace '\\', '/'); sha256 = ""; reason = "文件不存在：$full" }
    }
    return [pscustomobject]@{
        status = "present"
        path   = ($RelativePath -replace '\\', '/')
        sha256 = (Get-ReleaseFileSha256 -Path $full)
        bytes  = (Get-Item -LiteralPath $full).Length
    }
}

function Get-PreviousReleaseState([string]$PreviousRoot, [string]$WorkspaceRoot) {
    if ([string]::IsNullOrWhiteSpace($PreviousRoot) -or -not (Test-Path -LiteralPath $PreviousRoot -PathType Container)) {
        return [pscustomobject]@{ status = "none"; reason = "发布根此前不存在：这是干净目录发布" }
    }
    $previousManifest = Join-Path $PreviousRoot "release-manifest.json"
    $previousBuildInfo = Join-Path $PreviousRoot "build-info.txt"
    if (Test-Path -LiteralPath $previousManifest -PathType Leaf) {
        try {
            $parsed = Get-Content -LiteralPath $previousManifest -Raw -Encoding UTF8 | ConvertFrom-Json
            return [pscustomobject]@{
                status         = "manifest"
                engine_version = [string]$parsed.engine_version
                build_time     = [string]$parsed.generated_at
                sha256         = (Get-ReleaseFileSha256 -Path $previousManifest)
                reason         = "上一版 release-manifest.json（回退前制品指纹）"
            }
        }
        catch {
            return [pscustomobject]@{ status = "unreadable"; reason = "上一版 release-manifest.json 解析失败：$($_.Exception.Message)" }
        }
    }
    if (Test-Path -LiteralPath $previousBuildInfo -PathType Leaf) {
        $text = Get-Content -LiteralPath $previousBuildInfo -Encoding UTF8
        $version = ""
        foreach ($line in $text) {
            if ($line -match '^engine version:\s*(\S+)') { $version = $Matches[1]; break }
        }
        return [pscustomobject]@{
            status         = "build_info"
            engine_version = $version
            build_time     = ""
            sha256         = (Get-ReleaseFileSha256 -Path $previousBuildInfo)
            reason         = "上一版只有 build-info.txt（旧发布产物）"
        }
    }
    return [pscustomobject]@{ status = "none"; reason = "发布根存在但没有可识别的上一版制品" }
}

function Get-ReleasePlatformLimits([string]$Platform) {
    switch ($Platform) {
        "pc" {
            return @(
                "Authenticode 签名在发布流程里补签；清单记录的是打包当刻的真实签名状态",
                "GPU/驱动与性能证据属于平台证据矩阵（M92-06），本清单只证明制品完整性"
            )
        }
        "webgl" {
            return @(
                "玩家数据在浏览器存储，不写发布目录",
                "运行时要求 WebGL2；浏览器/真机画面证据属于 M92-06",
                "ESP/SharedArrayBuffer 等宿主能力按探测结果降级"
            )
        }
        "wechat-minigame" {
            return @(
                "主包 / 单分包 / 总计体积上限由构建期门强制（4MB / 4MB / 20MB）",
                "瘦首包的远端资源需要公网 HTTPS 与 downloadFile 白名单；真机证据属于 M92-06",
                "开发者工具无法替代真机的分包加载与配额语义"
            )
        }
        default { return @("未知平台：没有登记平台已知限制") }
    }
}

<#
.SYNOPSIS
生成一份 release-manifest 对象（不落盘）。
#>
function New-ReleaseManifest {
    param(
        [Parameter(Mandatory = $true)][string]$Root,
        [Parameter(Mandatory = $true)][string]$Platform,
        [Parameter(Mandatory = $true)][string]$PublishName,
        [Parameter(Mandatory = $true)][string]$EngineVersion,
        [string]$ProjectVersion = "",
        [string]$ApiDimension = "3d",
        [string]$WorkspaceRoot = "",
        [string]$FileRoot = "",
        [string]$PackManifestPath = "",
        [string]$PackManifestRelative = "",
        [string]$DepsPath = "",
        [string]$LicensePath = "docs/THIRD_PARTY.md",
        [string]$SbomPath = "",
        [string]$PreviousRoot = "",
        [string]$RemoteAssetRoot = "",
        [string]$ReleaseRootLabel = ""
    )
    if ([string]::IsNullOrWhiteSpace($WorkspaceRoot)) {
        $WorkspaceRoot = (Get-Location).Path
    }
    if ([string]::IsNullOrWhiteSpace($FileRoot)) {
        $FileRoot = $WorkspaceRoot
    }
    $artifacts = @(Get-ReleaseArtifactList -Root $Root)
    $manifestState = [pscustomobject]@{ status = "absent"; path = $null; sha256 = ""; entries = 0; bytes = 0 }
    if (-not [string]::IsNullOrWhiteSpace($PackManifestPath) -and (Test-Path -LiteralPath $PackManifestPath -PathType Leaf)) {
        $lineCount = 0
        $bytes = 0
        foreach ($line in (Get-Content -LiteralPath $PackManifestPath -Encoding UTF8)) {
            if ([string]::IsNullOrWhiteSpace($line) -or $line.StartsWith("#")) { continue }
            $parts = $line -split "`t"
            if ($parts.Count -ge 3) {
                $lineCount++
                $bytes += [long]$parts[1]
            }
        }
        $manifestState = [pscustomobject]@{
            status  = "present"
            path    = ($PackManifestRelative -replace '\\', '/')
            sha256  = (Get-ReleaseFileSha256 -Path $PackManifestPath)
            entries = $lineCount
            bytes   = $bytes
        }
    }
    $depsState = [pscustomobject]@{ status = "absent"; sha256 = ""; lines = 0 }
    if (-not [string]::IsNullOrWhiteSpace($DepsPath) -and (Test-Path -LiteralPath $DepsPath -PathType Leaf)) {
        $depsState = [pscustomobject]@{
            status = "present"
            sha256 = (Get-ReleaseFileSha256 -Path $DepsPath)
            lines  = @(Get-Content -LiteralPath $DepsPath -Encoding UTF8 | Where-Object { -not [string]::IsNullOrWhiteSpace($_) }).Count
        }
    }
    $licenseState = Get-ReleaseManifestFileState -WorkspaceRoot $FileRoot -RelativePath $LicensePath -Label "许可登记表"
    $sbomState = Get-ReleaseManifestFileState -WorkspaceRoot $FileRoot -RelativePath $SbomPath -Label "SBOM"
    $remoteState = [pscustomobject]@{ status = "none" }
    if (-not [string]::IsNullOrWhiteSpace($RemoteAssetRoot) -and (Test-Path -LiteralPath $RemoteAssetRoot -PathType Container)) {
        $remoteFiles = @(Get-ChildItem -LiteralPath $RemoteAssetRoot -Recurse -File -Force -ErrorAction SilentlyContinue)
        $remoteTotal = ($remoteFiles | Measure-Object -Property Length -Sum).Sum
        $remoteManifest = Join-Path $RemoteAssetRoot "manifest.txt"
        $remoteState = [pscustomobject]@{
            status         = "present"
            label          = "assets/（CDN 资源包）"
            files          = $remoteFiles.Count
            bytes          = [long]$remoteTotal
            manifest_sha256 = if (Test-Path -LiteralPath $remoteManifest -PathType Leaf) { Get-ReleaseFileSha256 -Path $remoteManifest } else { "" }
        }
    }
    $signature = Get-ReleaseSignatureState -Root $Root -Platform $Platform
    $git = Get-ReleaseGitState -WorkspaceRoot $WorkspaceRoot
    $previous = Get-PreviousReleaseState -PreviousRoot $PreviousRoot -WorkspaceRoot $WorkspaceRoot
    return [pscustomobject]@{
        format          = 1
        generated_at    = (Get-Date).ToString("yyyy-MM-ddTHH:mm:sszzz")
        publish_name    = $PublishName
        platform        = $Platform
        release_root    = $ReleaseRootLabel
        engine_version  = $EngineVersion
        project_version = $ProjectVersion
        api_dimension   = $ApiDimension
        git             = $git
        artifacts       = $artifacts
        artifact_count  = $artifacts.Count
        pack_manifest   = $manifestState
        dependencies    = $depsState
        licenses        = $licenseState
        sbom            = $sbomState
        signature       = $signature
        previous_release = $previous
        remote_assets   = $remoteState
        known_limits    = @(Get-ReleasePlatformLimits -Platform $Platform)
    }
}

function Write-ReleaseManifestJson {
    param(
        [Parameter(Mandatory = $true)]$Manifest,
        [Parameter(Mandatory = $true)][string]$Path
    )
    $json = $Manifest | ConvertTo-Json -Depth 10
    $utf8 = New-Object System.Text.UTF8Encoding($false)
    [System.IO.File]::WriteAllText($Path, $json + "`n", $utf8)
}
