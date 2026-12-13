# 任务：Unity 级垂直切片与发布验收（M92-07）

- 任务 ID：M92-07
- 状态：待办（终验包）
- 关联里程碑：M92
- 创建日期：2026-12-12

## 目标

用一个真实可制作、可运行、可保存、可热重载、可发布的轻量 3D 游戏垂直切片证明 RustLua具备 Unity 类平替资格。

## 垂直切片范围

工程应由一个开发者在编辑器中完成，不允许为验收专门手写 Rust场景逻辑。

最小功能：

- 一个可编辑且可保存的 3D场景；
- 角色、敌人或目标实例；
- 第三人称或俯视角色控制；
- 至少一处物理碰撞和射线或触发器；
- 至少一个Lua玩法脚本；
- 至少一个Prefab嵌套实例；
- 一个可动画角色或Spine角色；
- 至少一个动态UI或主界面；
- 开始、暂停、胜负或任务状态；
- 存档、读档和场景切换；
- 热重载脚本可在不重建或重开场景的情况下更新玩法；
- 增量资源导入和发布。

不要求完整商业内容，但要求能完整玩一轮。

## 影响文件

- `examples/game_api/**` 或新增正式示例工程
- `engine/crates/editor/src/**`
- `engine/crates/engine/src/**`
- `engine/crates/rustlua-scripting/src/**`
- `engine/crates/rustlua-lua-api/src/**`
- `scripts/build/**`
- `scripts/verify/**`
- `docs/**`

## 验收场景

### 制作流程

- 新建工程并打开编辑器；
- 导入模型、纹理和音频；
- 创建场景和Prefab；
- 配置角色、相机、物理、脚本和UI；
- 保存并关闭编辑器；
- 重开工程并确认内容恢复一致。

### Play流程

- 在编辑器中Play；
- 控制角色移动和旋转；
- 触发脚本交互；
- 触发碰撞、受伤或任务状态；
- 暂停、继续和重置；
- 在Lua断点处查看调用栈和局部变量；
- 修改脚本并热重载；
- Stop后确认编辑状态恢复。

### 发布流程

- PC发布；
- WebGL发布；
- 微信发布产物；
- Android发布入口；
- 验证存档和设置写用户目录；
- 验证版本升级和损坏资源诊断。

### 平台流程

平台按实际证据等级验收：

- 产物存在；
- 静态闭包；
- 软件启动；
- 硬件呈现；
- 真机交互。

## 质量门

必须至少通过：

- `cargo fmt --all -- --check`
- 相关 crate的定向 test
- `cargo clippy --workspace --all-targets --all-features -- -D warnings`
- `cargo test --workspace --exclude rustlua-gpu --all-features`
- GPU串行suite
- `cargo build --workspace`
- `scripts/verify/verify.ps1 -Quick`
- 完整 `scripts/verify/verify.ps1`
- 编辑器GUI smoke和性能基线
- 资源、发布、供应链和平台策略门

完整门不得因为缺工具或证据而伪装为通过。

## 性能验收

建立固定硬件和固定场景基线，至少记录：

- frame time；
- draw call；
- set pass或等价提交；
- triangle；
- CPU峰值；
- 每帧分配；
- Lua回调或脚本耗时；
- GPU时间；
- 包体和首帧启动时间。

阈值应基于对比基线，不允许只有主观目视。

## 诚实边界

以下状态不得写成完全成熟：

- 只有产物没有启动证据；
- 只有软件适配没有硬件像素证据；
- 只有模拟器没有真机证据；
- 只有headless没有真实输入和存档；
- 只有截图没有交互流程；
- 只有Demo没有中型工程维护证据。

## 验收证据

- [ ] 可制作的垂直切片工程完整。
- [ ] 编辑器完整制作和恢复流程通过。
- [ ] Lua脚本、热重载、断点和错误恢复通过。
- [ ] Prefab、资源、场景切换和存档通过。
- [ ] PC、Web、微信、Android产物存在且进入正确证据等级。
- [ ] 至少一个平台具备硬件或真机交互证据。
- [ ] 完整质量门和性能基线可复核。
- [ ] 用户手册、文档、CHANGELOG和任务台账同步。

## 未完成项 / 已知限制

- 一个垂直切片通过不证明完整Unity生态成熟。
- 商业素材、多人、网络、云构建、主机平台和大世界不在本验收范围。
- 平台真机证据按实际设备和工具更新，不允许把静态产物读成运行证据。

## 进度记录

### 2026-12-13（第 1 轮）

- 新增垂直切片工程 `examples/game_slice`（"Echoes of the Vault"）：`title` / `arena` 两张
  场景、第三人称角色、2 守卫、3 碎片、嵌套 Prefab 哨站（`sentry_post` 内嵌
  `sentry` + `shard`）、场景 UI 主菜单、动态 HUD/暂停/胜负、存档/继续、场景切换、
  实体脚本热重载与断点调试。规则全在 Lua，无 Rust 玩法代码。
- 新增 `engine::host::slice_project` 11 条端到端门（真实鼠标点击开局、行走朝向、射线攻击、
  碎片开门 + 通关 + 存档恢复、暂停、热重载、Lua 断点、场景文本往返 + 嵌套 Prefab、坏档诊断、双向场景切换）：
  `cargo test -p engine --lib slice_` → **11 passed / 0 failed**。
- 新增 `editor::actions::tests::slice_project` 编辑器制作/保存/重开门：
  `cargo test -p editor slice_project` → **1 passed**（arena 19 实体、4 个嵌套实例根、
  speed 改 6.5 → Undo/Redo → 保存 → 重开仍 6.5）。
- 修复 M92-05 遗留的三个真实缺陷：实体钩子被写成 `M.on_update`（从未执行）、
  `camera` 局部变量遮蔽全局、角色 yaw 偏 90° + 相机在角色正前方。新增
  `character_faces_the_direction_it_walks` 与相机姿态断言；`sample_project` 18 条仍绿。
- 发布：PC（25.7 MB）、WebGL（11.6 MB）、微信（11.1 MB）均打包成功并生成
  release manifest/SBOM；Android 因本机无 SDK 未取证（保持 `blocked/E0`）。
- 性能基线（release arena）：frame p50/p95/p99 = 2.94/6.75/7.84 ms，GPU p50 2.65 ms，
  draw 69 / tris 18,095 / set passes 8，Lua update p50 0.07 ms；每帧分配（runtime）
  411 次 / 120.1 KB（`engine --example slice_alloc`）。真实窗口截图 4 张由渲染器回读。
- 文档：新增 `docs/90-垂直切片制作运行与发布验收.md`；`docs/16` 记录实体钩子全局约定；
  `docs/24 §3.20` 记录朝向/相机约定；CHANGELOG 与 docs/README 已同步。

**剩余**：完整 `scripts/verify/verify.ps1`（GPU 串行 suite / GUI smoke / 性能基线）与
`cargo test --workspace --exclude rustlua-gpu` 的整包读数；Quick 门先收口。

### 2026-12-14（第 2 轮）

- `verify.ps1 -Quick`：**verdict=partial exit=0 steps=39**（`artifacts/logs/quality/verify-20261213-233139.log`）。
- `cargo test --workspace --exclude rustlua-gpu --all-features`（`RUST_TEST_THREADS=1`）：
  **全部 `test result: ok`**，包含 editor bin **874 passed / 0 failed / 2 ignored**；
  日志 `.temp/workspace-tests-serial.log`。默认并行档曾在 editor GPU 测试上撞到
  `0x887A0005`（设备移除，疑与另一会话的编辑器抢 GPU），串行档无失败。
- 完整门首跑在静态阶段拦下两处**先前遗留的基线漂移**并修正：
  ① 编辑器 UI 布局 golden 仍是 M92-05 之前的 `index.scene 72 节点`，已按“新增样例工程同步
  重生成”的规矩更新（index 76 + game_slice/title 3 分辨率，15 个 UI 源 / 45 条报告）；
  ② `engine-pub-surface` 漏登 M92-05 的 `RuntimeScene::dispatch_character_contacts`
  （`items 3385 → 3386`），按脚本 `--update` 重生成本地基线。
- 真实窗口证据：`artifacts/m92-07/editor-play-arena.png`（编辑器自动 Play arena：标题栏工程
  路径、层级 19 实体 + 嵌套/覆盖徽标、Game 视图 HUD/角色/守卫）。
- 增量导入：`assetc import` 冷 `28/0/0`、热 `0/28/0`、只改 shard.material `4/24/0`
  （依赖闭包 material → shard.prefab → sentry_post.prefab + arena.scene）。
- 完整 `verify.ps1` 已跑到 **GPU 串行 suite**（前序 workspace tests 无 FAILED）；
  本文件下一轮回收 `verdict` 与 GUI smoke/性能基线读数。
