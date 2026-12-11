# 50-test-build-check.ps1 —— verify.ps1 的「测试、构建与工程校验」阶段：AI 确定性回放、全量测试、构建、git diff --check、两条判据自测、game --check、editor --check。
# 由 scripts/verify/verify.ps1 点源（同一作用域）。本文件是「完整语句的顺序表」：不带 if/try 外壳，
# 不写 exit、不用 $PSScriptRoot（原因与替代写法见入口头部）。原 verify.ps1 第 863–951 行原样搬入，
# 整体去缩进到顶格（纯空白；来源清单 manifest.json 逐行可核）。2026-12-10 拆分。

if (-not $SkipTests) {
    # M75-02：确定性回放门。fixture 里的 tool 序列（建实体/加组件/写字段/撤销）
    # 在 CI 上无 LLM 重放，两次独立会话必须得到逐字节同一场景——把"AI 动作"里
    # 唯一非确定的 LLM 留在环外，进门的只是它产出的 tool 调用。
    Write-Step "AI deterministic replay"
    Invoke-Checked cargo @("test", "-p", "editor", "--bin", "editor", "--all-features", "ai_host::tests::replay_fixture_is_deterministic_across_fresh_sessions")

    Write-Step "Workspace tests (excluding GPU crate)"
    Invoke-Checked cargo @("test", "--workspace", "--all-features", "--exclude", "rustlua-gpu")

    # M90-02：GPU 套件并行跑在本机 GT 1030 / WARP 上都出现过进程级异常退出（exit 2173）。
    # 单独串行跑，且本机要求真实 GPU；CI 无 GPU 时按测试自身的 gpu_skipped 语义显式跳过。
    Write-Step "GPU suite (single-thread, required GPU locally)"
    Invoke-Checked powershell @("-NoProfile", "-ExecutionPolicy", "Bypass", "-File", (Join-Path $projectRoot "scripts/verify/check-gpu-suite.ps1"))

}

if (-not $SkipBuild) {
    if ($Release) {
        Write-Step "Release build"
        Invoke-Checked cargo @("build", "--workspace", "--release")
    }
    else {
        Write-Step "Debug build"
        Invoke-Checked cargo @("build", "--workspace")
    }
}

Write-Step "Git diff check"
Push-Location $projectRoot
try {
    Invoke-Checked git @("diff", "--check")
}
finally {
    Pop-Location
}

# docs/54 §7：性能红线的**判定逻辑**本身要有测试。这段自测证明"超出 p95 +5% / p99 +10% /
# 内存 +10% / 几何量变化"都会让比较脚本以非零退出（此前它把超阈定义为成功）。
Write-Step "Baseline comparison thresholds"
Push-Location $projectRoot
try {
    Invoke-Checked powershell @("-NoProfile", "-ExecutionPolicy", "Bypass", "-File", (Join-Path $projectRoot "scripts/test/test-compare-baseline.ps1"))
}
finally {
    Pop-Location
}

# M27-03：docs/55 阶段 0 立下的 soak **判据脚本**自己坏了五天没人发现（`6bcdabd` 起首行少了
# 前括号；读 JSON 又没写 `-Encoding UTF8`），因为调用方是"验收当天手点的人"，不在任何门里。
# 这段自测把它的四种判读钉住：稳态放行、持续增长退 2、大锯齿不误报、坏输入不静默退 0。
Write-Step "Soak analyzer self test"
Push-Location $projectRoot
try {
    Invoke-Checked powershell @("-NoProfile", "-ExecutionPolicy", "Bypass", "-File", (Join-Path $projectRoot "scripts/test/test-analyze-soak.ps1"))
}
finally {
    Pop-Location
}

Write-Step "Game project check"
Push-Location $projectRoot
try {
    Invoke-Checked cargo @("run", "--quiet", "--manifest-path", "engine/Cargo.toml", "-p", "game", "--", "--project", $defaultGameProject, "--check")
}
finally {
    Pop-Location
}

# docs/55 §1 第 3 条：组件 schema 审计。`editor --check` 现在会逐个校验真实场景/Prefab 里的
# 组件负载；已注册组件的字段级漂移（schema_errors）必须为 0，未注册组件按 component_no_schema
# 单独计数（扩展组件本来就可以没有 schema，不算失败）。
Write-Step "Editor project check + component schema audit"
Push-Location $projectRoot
try {
    $editorCheck = Invoke-Captured cargo @("run", "--quiet", "--manifest-path", "engine/Cargo.toml", "-p", "editor", "--", "--project", $defaultGameProject, "--check")
    $editorCheckOutput = $editorCheck.Output
    $editorCheckExit = $editorCheck.ExitCode
    $editorCheckOutput | ForEach-Object { Write-Host $_ }
    if ($editorCheckExit -ne 0) {
        throw "editor project check failed (exit code $editorCheckExit)"
    }
    $editorCheckText = $editorCheckOutput -join "`n"
    if ($editorCheckText -notmatch "editor_project_ok") {
        throw "editor project check output has no editor_project_ok line"
    }
    if ($editorCheckText -notmatch "schema_errors=0") {
        throw "editor project check reports component schema drift (schema_errors != 0)"
    }
}
finally {
    Pop-Location
}
