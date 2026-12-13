# 40-static-gates.ps1 —— verify.ps1 的「静态门（一）」阶段：cargo metadata、fmt、日志写入器自测、Lua API 文档桩、node 侧各门。
# 由 scripts/verify/verify.ps1 点源（同一作用域）。本文件是「完整语句的顺序表」：不带 if/try 外壳，
# 不写 exit、不用 $PSScriptRoot（原因与替代写法见入口头部）。原 verify.ps1 第 571–651 行原样搬入，
# 整体去缩进到顶格（纯空白；来源清单 manifest.json 逐行可核）。2026-12-10 拆分。

Write-Step "Cargo metadata"
Invoke-Checked cargo @("metadata", "--no-deps", "--format-version", "1") -QuietOutput

Write-Step "Rust formatting"
Invoke-Checked cargo @("fmt", "--all", "--", "--check")

Write-Step "Verify log writer self-test"
Invoke-Checked powershell @("-NoProfile", "-ExecutionPolicy", "Bypass", "-File", (Join-Path $projectRoot "scripts/test/test-verify-log-writer.ps1"))

# 优化项 10：Lua API 文档桩的再生成一致性。事实源是**运行期 API 面基线**
# （`engine/crates/rustlua-scripting/src/api_surface_snapshot/lua_api_surface.json`），所以这一步查的是
# 「文档桩与真正暴露给脚本的那 275 个函数是否还是同一份清单」，外加「待补桩数没有变多」。
# 缺 node 时打印原因后跳过——沿用本仓库口径，跳过绝不写成通过。
Write-Step "Lua API doc stubs"
if (Get-Command node -ErrorAction SilentlyContinue) {
    Invoke-Checked node @((Join-Path $projectRoot "scripts/docgen/gen-lua-api-docs.js"), "--check")
    # **L2「覆盖清单」门已退休**（B8）：它量的是"`web-runtime.js` 里那批 Lua 宿主补丁
    # 盖掉了引擎多少实现"（56 个函数式覆盖点 / 23 处整表替换 / 275 个函数里 77 个因此在 web
    # 上是 nil）。**补丁层随旧世界一起消失**，于是"谁盖了谁"这个问题整体不存在了 ——
    # 名字面与行为面的分叉源（`clock.now()` 少三个字段那类）也一并消失。
    # 门脚本 `scripts/check-web-api-overrides.mjs` 已删除；它依赖的那本账
    # `plugins/webgl/lua_api_overrides.json（已随 B8 删除；逐表分类见 tasks/plan/M73-02）` **降级为历史记录**（第二个消费者
    # `scripts/lua-api-overrides-report.mjs` 仍能把它导出成工单，读的是历史，不读产物）。
    # **M72-02 的跨宿主哈希契约已退休**（B8）：它从 `web-runtime.js` 里抽**两份抄本**
    # （JS 解算 + 内嵌 Lua 垫片）互相对拍并与金标比。那两份抄本随旧世界一起消失，而它守的
    # 那份关切（"地表别换个样子"）**已经在 Rust 侧**：同一组金标数字由
    # `engine/crates/rustlua-ecs/src/tilemap.rs`（crate 内测试）钉着（jhyt 迁移示例已随工程迁出删除）。
    # 门脚本 `scripts/check-tile-hash-parity.mjs` 一并删除。
    # M73-00：两条**不需要 wasm 产物**的运行时回归门。它们是"改坏了看不出来、而且要
    # 等一次完整微信打包才能发现"的那类规则的唯一快速判据，因此和上面几条同层：每次质量门都跑。
    #   ① 资源路由：主体 mainpack/pack、远端 URL、远端缓存的发布标识与旧版清理。
    #      抓的是"首屏音频指向不存在的 pack/ 路径"与"换版本后旧缓存永久遮蔽新内容"。
    #   ② wasm 兜底通道：首选通道失败/抛错时必须真的用兜底通道的结果，而不是一律判失败。
    Write-Step "WeChat asset routing (adapter unit)"
    Invoke-Checked node @((Join-Path $projectRoot "scripts/test/wechat-asset-routing-test.js"))
    #   ①′ boot 闭包自测：`check-boot-closure.js` 有两条通路（散文件 / 主包容器认领），
    #      而真产物的 boot 条目恰好全是散文件（loose=7/container=0）——没有这条自测，
    #      "容器认领"那条分支只有等到换产物形态才会被走到。
    Write-Step "WeChat boot closure (self-test)"
    Invoke-Checked node @((Join-Path $projectRoot "scripts/build/check-boot-closure.js"), "--self-test")
    #   ①″ 跨端路径黄金对拍（JS 侧）：与 `cargo test -p rustlua-infra --test asset_routing_golden`
    #      读**同一份** `scripts/test/fixtures/asset-routing-golden.json`。两侧都绿才算
    #      "键的口径一致"；各绿各的只证明两份测试各说各话（症状是真机白图）。
    Write-Step "Cross-host path routing golden table (js)"
    Invoke-Checked node @((Join-Path $projectRoot "scripts/test/asset-routing-golden-test.js"))
    Write-Step "WeChat wasm bridge fallback (unit)"
    Invoke-Checked node @((Join-Path $projectRoot "scripts/test/wasm-bridge-fallback-test.js"))
    #   ③ 固定时间步：把 `advanceFixedSteps` 从 web-runtime.js **抽出源码**直接跑，
    #      判据对齐 Rust `FixedTimeStep::advance`（追帧上限/整数步丢弃/长跑不漂移/高刷与低刷）。
    #      "逻辑速度与刷新率解耦"全靠它，写错不会崩、只会慢半拍或快半拍。
    Write-Step "Web fixed timestep (unit)"
    Invoke-Checked node @((Join-Path $projectRoot "scripts/test/web-fixed-step-test.js"))
    #   **④ 已退休**（B8）：原"64 位变体哈希 oracle 对拍"的被测物是 `web-runtime.js` 里那版
    #   "两个 32 位字"的 JS 实现，它随旧世界消失；oracle（旧 BigInt 实现）本来就在测试内联。
    #   同一份算法的**生产侧是 Rust**，金标由上面那两条 Rust 门钉着；测试 `scripts/web-u64-hash-test.js`
    #   与被测物一起删除。
    #   ⑤ 输入线格式键表：批量 ABI 把键名从"每帧上线"变成"位图 + 固定键表"，于是多了一个
    #      静默失效面——游戏绑定了某个键而键表里没有它，那个键就永远收不到。静态对三份来源
    #      （Rust 键表 / 预置层 bindings / 宿主 DOM 键名归一），构建前即可判红。
    Write-Step "Input frame ABI key table (static parity)"
    Invoke-Checked node @((Join-Path $projectRoot "scripts/verify/check-input-abi-parity.mjs"))
    #   ⑥ flaky skip 账本：CI 用 RUSTLUA_SKIP_CI_FLAKY=1 少跑的用例，必须逐条有原因/读者/
    #      恢复条件/复审日期（scripts/verify/flaky-skips.json）。门扫所有读该变量的代码，
    #      拦三种静默失效：新加 skip 不登记、登记的读者/发放点被删、skip 代码只跳名字不打。
    Write-Step "Flaky CI skip-ledger (static parity)"
    Invoke-Checked node @((Join-Path $projectRoot "scripts/verify/check-flaky-skips.mjs"))
    #   ⑦ Web 浏览器运行时证据的受限登记（M83-04 §三-1）：无可用 WebGL2 的环境里
    #      `-Web` 以 exit 3 BLOCKED 结束，这解决了"环境缺口冒充回归"，但 BLOCKED 可以
    #      永远绿下去。登记文件 `metrics/web-evidence.json` 给它到期日：过期仍 blocked ⇒ 判 2。
    Write-Step "Web evidence blocked-policy (expiry)"
    Invoke-Checked node @((Join-Path $projectRoot "scripts/verify/check-web-evidence-policy.mjs"), "--check")
    #   ⑧ 硬件运行时证据链（M90-02）：WebGL2 沿用上面的登记，微信/Android 真机证据
    #      登记在 metrics/mobile-evidence.json。status=ok 必须给齐 required_evidence；
    #      blocked 必须带到日期，过期仍 blocked 判红。
    Write-Step "Hardware evidence policy (WebGL2 / WeChat / Android)"
    Invoke-Checked node @((Join-Path $projectRoot "scripts/verify/check-hardware-evidence-policy.mjs"), "--check")
    Invoke-Checked node @((Join-Path $projectRoot "scripts/verify/check-hardware-evidence-policy.mjs"), "--self-test")
    #   ⑨ 平台证据矩阵（M92-06）：把 WebGL2 / 微信 / Android / Windows 放进同一张 E0–E4
    #      分档表，并给每档一个到期日。它拦的是"有产物就算平台通过""模拟器写成真机""一次
    #      取证永远绿"三种假绿：tier 不得高于 scope 上限，ok 必须给齐该档及以下证据键，
    #      blocked 必须带原因，review_by 到期后 ok/blocked 都判红。
    #      本地持有 artifacts/ 时再跑 `check-platform-evidence.mjs --audit-paths` 或
    #      `check-hardware-evidence-paths.mjs` 核对文件与 SHA256（CI checkout 没有这些文件）。
    Write-Step "Platform evidence matrix (E0-E4 tiers / expiry)"
    Invoke-Checked node @((Join-Path $projectRoot "scripts/verify/check-platform-evidence.mjs"), "--check")
    Invoke-Checked node @((Join-Path $projectRoot "scripts/verify/check-platform-evidence.mjs"), "--self-test")
} else {
    Write-Host "  [SKIP] 未找到 node：Lua API 文档桩门、微信资源路由门、wasm 兜底通道门、固定时间步门、输入键表门、flaky skip 账本门、Web 证据受限登记门、硬件证据链门与平台证据矩阵门未运行（不是通过）" -ForegroundColor Yellow
}

# M92-04 阶段 5：发布制品清单门自身的正反例（不需要产物、秒级）。
# 正例证明"哈希/版本/签名状态一致时放行"，四条反例证明它会拦：改坏产物、假签名状态、
# 要求 SBOM 但缺席、发布根多出未登记文件。
Write-Step "Release manifest gate (self-test)"
Invoke-Checked powershell @("-NoProfile", "-ExecutionPolicy", "Bypass", "-File", (Join-Path $projectRoot "scripts/verify/check-release-manifest.ps1"), "-SelfTest")
