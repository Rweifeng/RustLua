# 75-release-selftest.ps1 —— verify.ps1 的「发布自测」阶段：干净目录发布自测（-Mvp / -MvpOnly）。
# 由 scripts/verify/verify.ps1 点源（同一作用域）。本文件是「完整语句的顺序表」：不带 if/try 外壳，
# 不写 exit、不用 $PSScriptRoot（原因与替代写法见入口头部）。原 verify.ps1 第 1731–1737 行原样搬入，
# 整体去缩进到顶格（纯空白；来源清单 manifest.json 逐行可核）。2026-12-10 拆分。

# 《江湖有田》整套 headless 回归随工程迁出仓库（现在在 E:\Qoder\game_jhyt）而退役：
# 81 个 jhyt_* 示例、发布产物门与旧 MVP 清单都已从本仓库删除，样板工程只剩 examples/game_api。
# 开关保留是为了不破坏既有调用方；这一段现在只跑 game_api 的干净目录发布自测。
Write-Step "Clean release directory self test (game_api)"
Invoke-PackageSelfTest -ProjectRootPath $defaultGameProject

# M92-04 阶段 5：刚发布的制品必须能被清单门逐项复核（产物哈希、资源清单、deps、
# 许可、SBOM、版本、git、签名状态）。manifest 不在就明说"没跑"，不写成通过。
$releaseManifestPath = Join-Path $defaultGameProject "builds\pc\release-manifest.json"
if (Test-Path -LiteralPath $releaseManifestPath) {
    Write-Step "Release manifest gate (package on disk)"
    Invoke-Checked powershell @(
        "-NoProfile", "-ExecutionPolicy", "Bypass",
        "-File", (Join-Path $projectRoot "scripts\verify\check-release-manifest.ps1"),
        "-BundleRoot", (Join-Path $defaultGameProject "builds\pc"),
        "-WorkspaceRoot", $projectRoot,
        "-EngineToml", (Join-Path $projectRoot "engine\Cargo.toml"),
        "-ProjectToml", (Join-Path $defaultGameProject "project.toml"),
        "-RequireSbom"
    )
}
else {
    Write-Host "  [SKIP] 发布根没有 release-manifest.json：制品清单门未运行（不是通过）" -ForegroundColor Yellow
}

Write-Host "`nMVP gate passed (jhyt regression retired). Log: $logPath" -ForegroundColor Green
