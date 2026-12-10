# 任务：巨石拆分——verify.ps1 阶段化与 render_passes 按 pass 拆分

- 任务 ID：M91-01
- 状态：已验收（verify 半边与 GPU 半边的证据见下；全量 GPU 套件未重跑，列在未完成项）
- 关联里程碑：M91（可维护性：两处巨石拆分，行为不变）
- 创建日期：2026-12-10

## 目标

把两处"单文件 / 单函数巨石"按职责拆开且**行为不变**：

1. `scripts/verify/verify.ps1`（拆分前 2,856 行、顶层 56 条语句、其中一条 1,153 行）仿照 `scripts/build/package.ps1`
   拆成「入口 + 阶段文件」，并让每次运行以一行机器可读的**结构化结论行**收尾（同时进控制台与质量日志）。
2. `engine/crates/rustlua-gpu/src/renderer/passes.rs` 里的 `render_passes`（约 1,450 行单函数）按渲染 pass 拆成
   独立方法与文件。

## 影响文件

- `scripts/verify/verify.ps1`（入口，276 行）与新建 `scripts/verify/verify/*.ps1`（21 个阶段文件）
- 新建 `scripts/verify/check-verify-stages.ps1`（结构守卫 + 结论行自测）
- `scripts/verify/check-platform-parity.ps1`、`scripts/verify/check-silent-traces.ps1`（两条读文本的门跟着搬家）
- `engine/crates/rustlua-gpu/src/renderer/passes.rs` 与新建 `renderer/passes/*.rs`（14 个文件）
- 文档：`README.md`、`scripts/README.md`、`docs/34-质量门与发布清单.md` §3.6、`docs/changelog/最新条目.md`

## 风险

- **点源语义**（Windows PowerShell 5.1 实测，不是凭印象）：点源文件里的 `exit N` 只结束那个文件、入口接着跑；
  `$PSScriptRoot` 是所在文件的目录；点源文件里定义的函数用 `$script:` 读写的是入口的脚本作用域，
  但函数里 `$x++` 改不到外层变量。前两条会让 BLOCKED 变假绿 / 路径指错目录，都由守卫钉死。
- **编辑工具会剥 BOM**：改 `.ps1` 后 BOM 丢失，5.1 按 ANSI 读、中文注释吞掉引号 → 解析错误（`check-platform-parity.ps1`
  当场复现）。落盘后统一用 `check_ps_files` 与文档门（`ps1_bom_ok` / `ps1_parse_ok`）复核。
- **并行会话**：同一工作树上有另一个会话在做 M90（含 `verify.ps1` 的日志写入器与硬件证据门）。verify 侧以它提交后的
  版本（`c6691ffe`，2,856 行）为基线，安装前比对哈希；GPU 侧它在新结构上继续做后处理路由的逻辑修改。
- 阶段整体去缩进是纯空白改动：拆分前用 AST 核实 `verify.ps1` **没有任何 here-string**（808 个字符串字面量全是单行）。

## 方案声明

- verify：入口 = 参数 / 模式开关（原样）+ 编排骨架（原有 `if / try / finally` 行原样，仅在 `try` 内整体缩进 4 格）
  + 点源行 + 结论行收口；阶段文件 = 文件头 + 原样搬入的「完整语句的顺序表」。切分点只落在语法树的语句边界上
  （`dump_ast.ps1` → `split_verify.py`），每一原始行恰好归入一处。
- GPU：`render_passes` 只留编排（取/还时间戳查询集 → `prepare_pass_frame` → 按原顺序逐通道调用 → 收尾）；
  跨通道状态进 `PassContext<'a>`（视图句柄存自有的 `wgpu::TextureView`，避免结构体自引用）；`PassTimestamps<'a>`
  借用查询集，所以仍是编排层的局部变量、按参数逐个传；通道体逐行原样搬入，方法开头用解构还原原来的局部名。

## 验收方式

- verify：① 每个生成文件被解析器单独读通且带 BOM（`check_ps_files_ok`）；② 来源清单核对 `origin_equiv_ok`；
  ③ 从磁盘生成物反向还原后的记号流与原文件相同（`token_equiv_ok`）；④ 文档门 `check_docs_ok`；⑤ 平台一致性门
  `platform_parity_ok`；⑥ 结构守卫 `verify_stages_ok`（含五种回退的反面对照）；⑦ 四条真实退出路径的端到端测试
  （仓库外临时树：判红 / 两条受限 / 阶段库加载失败）；⑧ 仓库内真实 `-Quick`。
- GPU：`cargo fmt --all -- --check`、`cargo clippy -p rustlua-gpu --all-targets --all-features -- -D warnings`、
  `cargo check -p game_web --target wasm32-unknown-unknown`、`cargo test -p rustlua-gpu --lib --no-run`、
  覆盖各通道的定向测试、来源核对（原函数体逐行按序出现在新文件里）、`check-silent-traces.ps1`。

## 实现记录

- verify 侧由脚本切分（不手抄）：`split_verify.py` 按语法树锚点定位 21 个阶段的行范围，输出阶段文件、入口与
  `manifest.json`（每行的来源）；`check_origin_equiv.ps1` / `check_token_equiv.ps1` 只读核对。设计内改写共 15 条：
  4 处 `$PSScriptRoot`、9 处 `exit 3`、`Write-Step` 登记步骤名、受限计数改调 `Get-VerifyBlockedLineCount`。
- 预检块带 `else` 分支（证据模式跳过预检的提示），留在入口；预检之前新增 `check-verify-stages.ps1` 一步。
- 入口 `catch` 统一收口：`Stop-VerifyBlocked` 置原因 + `throw` → 结论行 `verdict=blocked exit=3` → `exit 3`；
  其它异常 → `verdict=fail exit=1` → 重新抛出；阶段库未加载时兜底输出一行（仅控制台）。
- GPU 侧由子代理按方案执行，定格于 23:11:16；随后另一会话在 `passes/setup.rs`、`passes/post_process.rs` 上继续做
  后处理路由的逻辑修改，并把拆分连同其 M89 渲染加固一起提交（`cd4a2c77`）。

## 验收证据

- [x] `check_ps_files_ok files=22`（入口 + 21 阶段）；守卫脚本另测
- [x] `origin_equiv_ok lines=2856 stages=21 rewrites=14 new_lines_entry=77 new_lines_stages=223`
- [x] `token_equiv_ok tokens=12323 comments=605 stages=21 reverted_rewrites=15`
- [x] `check_docs_ok docs=80 game_docs= h1=82 links=511 ps1_bom_ok=108 ps1_parse_ok=108`
- [x] `platform_parity_ok wasm_cells=4 commands=2`
- [x] `verify_stages_ok stages=21 checks=63 result_selftest=ok`；反面对照 5 例（阶段写 `exit` / 引用 `$PSScriptRoot` /
      入口漏点源 / 删阶段文件 / catch 去掉 blocked 结论行）全部 exit 1
- [x] 端到端（仓库外临时树，真实入口 + 真实阶段文件）：T0 阶段库缺失 → exit 1、兜底结论行；T1 `-Quick` → exit 1、
      `verdict=fail mode=quick steps=5 last_step="Documentation claims" quick_skipped=5`；T2 `-Coverage` → exit 3、
      `verdict=blocked reason=missing_script`；T2b `-Metrics` → exit 3。三份质量日志各含恰好 1 行结论
- [x] 仓库内真实 `-Quick`：见下方「复跑记录」
- [x] 受限计数口径：同一份完整门日志（`verify-20261209-233509.log`）旧口径 5 条 → 新口径 2 条；
      一次真实 `-Quick` 日志（`verify-20261210-232919.log`）9 条 → 4 条（差的是用例名与各门 `--self-test` 输出；
      旧口径是不区分大小写的裸词 `BLOCKED`，连上一行结论行里的 `blocked_lines=` 都会中）
- [x] GPU：`cargo fmt --all -- --check`（仅 `rustlua-infra/src/bundle.rs` 有他人未格式化改动；`passes*` 干净）；
      `cargo clippy -p rustlua-gpu --all-targets --all-features -- -D warnings` exit 0；wasm32 `cargo check` exit 0
- [x] GPU 来源核对（子代理定格版，LCS 对齐）：原函数体非空 1,442 行，按序命中 1,399；未命中 43 行全部是设计内胶水
      （17 行守卫加 `ctx.` 前缀后逐字在编排里、10 行纯括号、6 行 rustfmt 重折行、10 行改写为结构体字段 / 方法守卫）
- [x] `check-silent-traces.ps1`：`silent_traces_ok assertions=9`（留痕现位于 `passes/screen.rs:60/118/139`）
- [x] `passes/*.rs` 内无 `return`，每个通道恰好一对 `mem::take(&mut ctx.metrics)` / `ctx.metrics = metrics`（没有会丢度量的提前返回）

## 复跑记录（仓库内真实 `-Quick` 与 GPU 定向测试）

- 第一次 `-Quick`（23:02）：`verdict=fail exit=1 mode=quick steps=6 last_step="Silent-failure traces"`——
  正是本任务预判的依赖：静默留痕门还钉着 `passes.rs`，而留痕已随拆分搬走。结论行与出错定位（`verify/30-preflight.ps1:98`）
  均按设计工作；修门后复跑。
- 第二次 `-Quick`（23:44）：`verdict=partial exit=0 mode=quick steps=36 last_step="Editor project check + component schema audit" quick_skipped=8 blocked_lines=4`，日志 `artifacts/logs/quality/verify-20261210-234430.log`；阶段结构、文档、平台一致性、wasm 默认/无默认 feature 编译均通过。
- 口径修正的来历：23:29 那次 `-Quick` 报 `blocked_lines=9`（`verify-20261210-232919.log`），逐行审计发现其中 5 条是硬件证据门
  `--self-test` 打印的用例名与模拟提示——旧写法是不区分大小写的裸词匹配。改为「锚定行首 + `-CaseSensitive` + 只认门自己的
  状态行前缀」后同一份日志回到 4，并把 8 类反例（用例名、自测输出、上一行结论行、句中的 blocked 等）写进
  `check-verify-stages.ps1` 的自测。
- GPU 定向测试（23:39–23:52，`cd4a2c77` 之后的树，逐条 `--test-threads=1`）：**51 passed / 0 failed**——
  `renderer::tests::passes::` 7 条（含另一会话新写、随其修复转绿的 `hdr_post_fx_is_not_applied_twice`）、`hdr::` 27 条、
  `ssao::` 5 条、`world_sprite::` 5 条，以及平面反射剔除、点光阴影归属、粒子软边、叠加批处理、叠加层混色、
  逐通道时间戳配对、渲染度量各 1 条（命令与耗时见 `%TEMP%\rl-split-20261210\gpu-tests.log`）。
- 最终复跑 `-Quick`（23:53，HEAD `8030350f`，即已提交的最终状态）：`verdict=partial exit=0 mode=quick steps=36
  quick_skipped=8 blocked_lines=4 duration_s=170`，日志 `artifacts/logs/quality/verify-20261210-235323.log` 恰含 1 行结论。
- 拆分与核对用的一次性工具（`split_verify.py`、`dump_ast.ps1`、`check_origin_equiv.ps1`、`check_token_equiv.ps1`、
  `check_ps_files.ps1`）在 `%TEMP%\rl-split-20261210\`，未入库；拆分前的原文件可由
  `git show 8cdbf2e9^:scripts/verify/verify.ps1` 取回，需要时可重放整条等价性核对。

## 未完成项 / 已知限制

- 全量 GPU 套件（337 条，WARP 上 37–82 分钟）未在拆分后由本任务重跑；只跑了定向子集。建议并入下一次夜间全量门。
- 非 `-Quick` 的 `[SKIP]` 提示走 `Write-Host`、不进日志，结论行统计不到这类"未验证"（与拆分前一致）。
- 参数用法错误的 `throw`（入口开头的 `-Quick` 互斥检查）不出结论行。
- `render_passes` 的拆分与另一会话的后处理路由逻辑改动落在同一提交（`cd4a2c77`）里，提交粒度上没有单独成一笔。
- wasm32 `cargo check` 现多 3 条 `field … is never read` 警告（`renderer/mod.rs` 对这几个构造产物的读取被加上
  `#[cfg(not(target_arch = "wasm32"))]`）；不是本拆分引入，登记备查。

## 归档记录

- 2026-12-10：verify 阶段化与 GPU pass 拆分均已提交；真实 Quick 门输出 `verdict=partial exit=0`，移入 `tasks/done/`。全量 GPU 套件未重跑，继续在 M90-02 可靠性任务中跟踪。
