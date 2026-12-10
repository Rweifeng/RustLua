# 任务：Shader 平台 feature 契约收口

- 任务 ID：M89-01
- 状态：已验收（单线程 GPU 全量 suite 与 2026-12-09 完整总门通过）
- 关联里程碑：M89（在制品验收收口）
- 创建日期：2026-12-09

## 目标

让 shader 预处理恒等性测试与内置 shader 接口校验采用生产一致的平台 feature 配置，并验证当前渲染工作树。

## 影响文件

- `engine/crates/rustlua-gpu/src/renderer/shader_hot_reload.rs`
- `engine/crates/rustlua-gpu/src/shader_reload.rs`
- `engine/crates/rustlua-gpu/src/renderer/mod.rs`、`engine/crates/rustlua-gpu/src/renderer/construct/mod.rs`（测试复用生产白名单）
- `engine/crates/rustlua-gpu/shaders/post_process.wgsl`（仅移除多余文件尾空行）
- 本任务文件

## 风险

- 原生平台启用的 feature 会裁掉 WebGL2 兼容分支；测试必须与生产的原生/wasm feature 语义一致，不能仅扩大 known 清单而让实际分支遗漏。
- 本次全量 GPU 测试在 WARP 软件适配器上耗时较长；已知 shader 校验错误须先以定向测试确认修复，再运行项目快速门和完整门。

## 验收方式

1. `cargo test -p rustlua-gpu --lib fixed_builtin_shaders_match_construction_after_preprocessing`
2. `cargo test -p rustlua-gpu --lib shader_reload::tests::every_builtin_shader_yields_a_valid_interface`
3. `cargo check -p rustlua-gpu` 与 `cargo check -p game_web --target wasm32-unknown-unknown`
4. 仓库快速门；可用时完成 `cargo test -p rustlua-gpu --lib` 与总门，并记录环境限制。
5. `cargo fmt --all -- --check`、`git diff --check`。

## 实现记录

- 固定槽位测试改为比较热重载预处理结果与构造期实际源；Tonemap/PostProcess 走生产使用的独立预处理路径。
- 内置 shader 接口测试复用统一 known feature 白名单，并分别校验全 feature 与空 feature 分支，覆盖原生和 WebGL2 兼容语义。
- 移除 `post_process.wgsl` 多余文件尾空行。

## 验收证据

- [x] 两条历史失败测试通过
- [x] `cargo check -p rustlua-gpu` 通过
- [x] `cargo check -p game_web --target wasm32-unknown-unknown` 通过
- [x] `verify.ps1 -Quick` 退出 0（PARTIAL，最近复验日志由门脚本生成）
- [x] `cargo clippy --workspace --all-targets --all-features -- -D warnings` 退出 0；资源包相关单测 7/7 通过
- [x] 格式与差异检查通过
- [x] 单线程 GPU 全量 suite 通过：`RUSTLUA_REQUIRE_GPU=1 cargo test -p rustlua-gpu --lib -- --test-threads=1`，337 passed / 0 failed / 0 ignored，进程码 0（WARP 4937.32 s）。此前单独并行执行 GPU crate 曾以进程码 2173 异常退出；本次完整 verify 使用 `RUST_TEST_THREADS=2` 后 workspace suite 与 GPU suite 全部通过。
- [x] 不带 `-Quick` 的完整 verify 总门通过：`verify-20261209-233509.log`，`Quality gate passed（unverified: skipped=0 blocked_lines=5）`；唯一环境受限项为本地 pre-commit hook 缺少 `sh`（按设计显式 BLOCKED）。
- [x] 历史上两次 `Add-Content: Stream was not readable` 复验未复现，完整门已正常写完并退出 0。
- [x] 2026-12-09 后续复验：shader 定向测试 2/2、workspace Clippy、game 测试 61/61、`verify.ps1 -Quick`、文档门均通过；Quick 仍明确跳过完整测试/构建等重门。

## 未完成项 / 已知限制

- 真实硬件 GPU 与浏览器 WebGL2 验收不由本任务覆盖。

## 归档记录

- 2026-12-10：代码、定向测试、Quick 门与完整总门均已验收，移入 `tasks/done/`。
- 保留限制：真实硬件 GPU 与浏览器 WebGL2 证据仍由 M90 平台证据任务跟踪。
