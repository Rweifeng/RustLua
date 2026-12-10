# 42-release-closure.ps1 —— verify.ps1 的「静态门（二）」阶段：发布闭包回归、微信小游戏产物静态验收。
# 由 scripts/verify/verify.ps1 点源（同一作用域）。本文件是「完整语句的顺序表」：不带 if/try 外壳，
# 不写 exit、不用 $PSScriptRoot（原因与替代写法见入口头部）。原 verify.ps1 第 652–691 行原样搬入，
# 整体去缩进到顶格（纯空白；来源清单 manifest.json 逐行可核）。2026-12-10 拆分。

# ---------- 发布闭包（容器内容）：此前没有任何自动化入口 ----------
# `assetc closure` 是"容器文件都在、但计划里某条资源没进容器"的唯一拦截点：启动场景刚好不用
# 那条资源时，缺件不会掀翻启动，只会在玩到一半白图。它此前只在发布机上真有产物时才跑
# （`apply-bundle-layout.ps1` / `verify-wechat-minigame.ps1`），总门与 CI 都覆盖不到。这里补两条：
#   ① 合成一份 grouped 产物 → 正例 + 三个反例（改坏容器 / 删容器 / 多容器），零依赖、秒级；
#   ② 微信产物存在时，把整份发布包静态验收拉进总门（此前总门**完全不碰**微信产物）。
Write-Step "Release closure (grouped containers, regress)"
$assetcExe = $null
foreach ($closureProfile in @("release", "debug")) {
    $closureCandidate = Join-Path $projectRoot "engine\target\$closureProfile\assetc.exe"
    if (-not $assetcExe -and (Test-Path -LiteralPath $closureCandidate -PathType Leaf)) {
        $assetcExe = $closureCandidate
    }
}
$closureTestArgs = @(
    "-NoProfile", "-ExecutionPolicy", "Bypass",
    "-File", (Join-Path $projectRoot "scripts\test\test-release-closure.ps1")
)
if ($assetcExe) { $closureTestArgs += @("-Assetc", $assetcExe) }
Invoke-Checked powershell $closureTestArgs

# 微信发布包：总门此前从不验收它（只有 `package.ps1` 那一次 layout 检查）。产物在就跑静态验收
# （`assetc closure` + boot 闭包 + 主包配额 + 上传白名单），产物不在就明说"没跑"——
# 跳过写成通过是这个项目反复踩过的坑。
if (-not (Get-Command Resolve-GameBundle -ErrorAction SilentlyContinue)) {
    . (Join-Path $projectRoot "scripts/lib/bundle-discovery.ps1")
}
$wechatBundle = Resolve-GameBundle -Platform "wechat-minigame" -WorkspaceRoot $projectRoot
if ($wechatBundle) {
    Write-Step "WeChat mini-game package (static release closure)"
    Invoke-Checked powershell @(
        "-NoProfile", "-ExecutionPolicy", "Bypass",
        "-File", (Join-Path $projectRoot "scripts\verify\verify-wechat-minigame.ps1"),
        "-BundleRoot", $wechatBundle, "-SkipRuntime"
    )
}
else {
    Write-Host "  [SKIP] 没有微信小游戏产物：发布包验收未运行（不是通过；先跑 scripts\build\package.ps1 -Platform wechat-minigame）" -ForegroundColor Yellow
}
