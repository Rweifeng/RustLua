# 44-ai-ui-gates.ps1 —— verify.ps1 的「静态门（三）」阶段：AI 工具面快照、AI 桥 feature 门、UI 资源来源门、M76 PC UI 宿主证据。
# 由 scripts/verify/verify.ps1 点源（同一作用域）。本文件是「完整语句的顺序表」：不带 if/try 外壳，
# 不写 exit、不用 $PSScriptRoot（原因与替代写法见入口头部）。原 verify.ps1 第 692–731 行原样搬入，
# 整体去缩进到顶格（纯空白；来源清单 manifest.json 逐行可核）。2026-12-10 拆分。

# M75-01：AI 能力层的 tool 面快照门。tool 名/参数/风险档一改，外部 MCP 客户端拿到的
# 契约就漂移；口径与 `lua_api_surface.json` 相同：先红，显式
# `AI_TOOL_SURFACE_BLESS=1 cargo test -p rustlua-editor-ai surface::tests` 刷基线再提交。
Write-Step "AI tool surface snapshot"
Invoke-Checked cargo @("test", "-p", "rustlua-editor-ai", "--lib", "surface::tests::tool_surface_matches_baseline")

# M75-01：feature gate 隔离。`ai-bridge` 只在原生编辑器默认开启；关掉后 editor 的
# 依赖图里必须**完全没有** AI crate（它带协议线程与文件写入 tool，绝不能漏进 wasm/游戏包）。
Write-Step "AI bridge feature gate"
$editorTree = & cargo tree -p editor --no-default-features -e normal --prefix none 2>&1
if ($LASTEXITCODE -ne 0) {
    throw "cargo tree -p editor --no-default-features failed: $editorTree"
}
if ($editorTree | Select-String -SimpleMatch "rustlua-editor-ai") {
    throw "feature gate broken: rustlua-editor-ai 出现在 --no-default-features 的 editor 依赖图里"
}

# M76-05/06：UI 发布门。扫工程内全部 `.ui.json` + provenance 边车：坏 JSON、
# 生成计划缺来源、未审阅被引用、单件/总包超体积都是 error。三宿主未测只打印读数，
# 不写成通过（报告里固定是 untested）。反面对照在该测试文件的单元测试里。
Write-Step "UI asset provenance & review gate"
Invoke-Checked cargo @(
    "test", "-p", "editor", "--test", "ui_asset_gate", "--", "--nocapture"
)

# M76-①：上面那条门只有**消费端**——`ui/hosts.json` 里没条目时它永远报 untested，绿得毫无意义。
# 这一步是生产端：把 `ui/matrix.ui.json` 走编辑器侧确定性导出桥（`ui_scene_export`）喂进真实的
# 运行时布局解算与网格绘制，逐键对拍预览器矩形（流向子树键此刻只对"运行时解出正尺寸"，
# 因为入库这版的预览器不推进它们）、逐图块对拍绘制次序；两项检查全绿才写产物。
# 产物只写 %TEMP% 的固定文件名：入库那份是 bless 后提交的，这一步证明"当前代码在这台机器上跑得
# 出同样绿"，不改动工作区（10-25 实测：现跑产物与入库那份 13583 字节逐位相同，且在 HEAD 干净检出
# 与主工作区两棵树上跑出的字节也相同——产物里不记预览数字，所以与预览器哪一版无关）。它**不与**入库
# 那份对账——那是上面 ui_asset_gate 用 revision 做的事；这里只买"生产端没有烂掉"。
Write-Step "M76-① PC UI host evidence"
$pcUiEvidencePath = Join-Path $env:TEMP "rustlua-m76-pc-ui-evidence.json"
Invoke-Checked cargo @(
    "run", "--quiet", "-p", "editor", "--example", "m76_ui_matrix", "--",
    "--document", "ui/matrix.ui.json", "--output", $pcUiEvidencePath
)

# M92-08：插件能力注册表快照。内置插件的能力/权限/范围/锁一改，快照就漂移；
# 口径与 AI tool 面相同：先红，确认改动后 `PLUGIN_CAPABILITY_BLESS=1` 刷基线再提交。
Write-Step "Plugin capability snapshot"
Invoke-Checked cargo @(
    "test", "-p", "editor",
    "plugins::tests::capability_snapshot_matches_the_committed_baseline"
)

# M92-08：社区插件包 + 信任库。目录摘要、HMAC 签名与源码必须一致，信任允许列表必须
# 覆盖目录项；改动插件后跑 `node scripts/verify/check-plugin-registry.mjs --bless`。
Write-Step "Community plugin contract"
Invoke-Checked cargo @("test", "-p", "rustlua-plugin-community", "--tests")
if (Get-Command node -ErrorAction SilentlyContinue) {
    Invoke-Checked node @((Join-Path $projectRoot "scripts/verify/check-plugin-registry.mjs"), "--self-test")
    Invoke-Checked node @((Join-Path $projectRoot "scripts/verify/check-plugin-registry.mjs"))
} else {
    Write-Host "plugin_registry_skipped reason=node_missing (NOT verified)" -ForegroundColor Yellow
}
