# game_slice —— Unity 级 3D 垂直切片（M92-07）

一个**真实可玩一轮**的轻量 3D 小游戏，用来证明 RustLua 可以做 Unity 类工作流：
在编辑器里做场景/Prefab/脚本/UI，Play 调试与热重载，存档切场景，再发布到 PC / WebGL /
微信小游戏 / Android 入口。工程**没有一行 Rust 玩法代码**——规则全在 Lua 与场景数据里。

> 这是验收工程，不是 API 演示。每个 Lua API 的活文档仍是 [`../game_api`](../game_api)。

## 1. 一分钟跑起来

```powershell
# 编辑器里打开（Play 后 WASD 移动、J 攻击）
cargo run -p editor -- --project examples/game_slice

# 直接以游戏宿主运行（窗口 + 真实 GPU）
cargo run -p game -- --project examples/game_slice

# 只做启动闭包检查（不开窗、不需要 GPU）
cargo run -p game -- --project examples/game_slice --check
```

无头验收（11 条端到端门，见 §5）：

```powershell
cargo test -p engine --lib slice_
```

## 2. 玩法

- **目标**：收集 3 枚碎片，然后回到场地南侧的光柱（Exit Gate）通关。
- **失败**：生命值归零。守卫接触每秒左右造成 12 点伤害。
- **操作**：

| 键 / 手柄 | 作用 |
|---|---|
| `WASD` / 左摇杆 | 移动（角色朝移动方向转身） |
| `Shift` / `LB` | 冲刺 |
| `Space` / `A` | 跳跃（落地才生效） |
| `J` / `X` | 射线攻击（3.4 m，命中守卫 34 点伤害） |
| `P` / `Start` | 暂停 / 继续（暂停时玩法时钟不推进） |
| `R` | 结束后重开本局 |
| `ESC` / `B` | 回标题 |
| `Enter` | 标题：新开一局；结算：回标题 |

标题的 `NEW EXPEDITION` / `CONTINUE RUN` / `QUIT` 是**场景 UI 实体**（`UiEvents`
→ 工程级 `on_click`），鼠标点击与键盘都走同一条命令路径。

## 3. 工程结构

```text
examples/game_slice/
├── project.toml                  # 工程配置 + [render]/[audio]/[input] 段（settings.toml 已退役）
├── assets/
│   ├── models/kaykit-warrior.glb # 角色/守卫网格与 Idle/Running_A 剪辑
│   ├── env/studio.hdr|.rlenv     # 环境光照
│   ├── audio/*.ogg               # bgm / attack / hit / pickup
│   ├── materials/*.material      # 碎片、光柱、守卫、石柱
│   ├── prefabs/shard.prefab      # 内层：碎片（sensor 触发器）
│   ├── prefabs/sentry.prefab     # 内层：守卫（胶囊碰撞 + 实体脚本）
│   └── prefabs/sentry_post.prefab# 外层：**嵌套** sentry + shard 两个实例
├── scenes/title.scene            # 3D 展示位 + 主菜单（Canvas/Text/Image/UiEvents）
├── scenes/arena.scene            # 可玩关卡（玩家/守卫/碎片/光柱/墙/石柱/环境）
└── scripts/
    ├── main.lua                  # 工程级回调 → router
    ├── router.lua                # 场景 → 模块分发（title / arena）
    ├── title.lua                 # 菜单、存档探测、按钮
    ├── arena.lua                 # 规则：攻击/受伤/拾取/胜负/暂停/存档
    └── entity/
        ├── player.lua            # 输入 → character 电机 + 第三人称相机 + 剪辑
        └── sentry.lua            # 巡逻/追击（**可热重载的玩法参数**）
```

### 嵌套 Prefab

`arena.scene` 里 `PostA` / `PostB` 是 `sentry_post.prefab` 的两个实例；这个外层
Prefab 自身内嵌 `sentry.prefab` 与 `shard.prefab` 的实例（`entity_meta prefab.source*`
+ `prefab.outer_id`）。内层身份在编辑器里可继续进入编辑，运行时则只是普通实体。
`slice_scene_text_round_trips_and_keeps_a_nested_prefab_instance` 钉住这条身份。

### 存档与场景切换

- 存档走 `save.blob_write("run", …)` + `save.commit()`，写在
  `<工程>/.cache/save.sav`（开发态）或发布包的用户目录（`%APPDATA%/game_slice`）。
- 拾取碎片与结算时自动提交；标题的 `CONTINUE RUN` 先 `save.load()` 再切场景，
  `arena.on_create` 依据一次性 `resume` 标记把血量/碎片/角色位置灌回世界。
- 新开一局会 `save.clear()` + `commit()`，确保上一局状态不残留。
- 场景切换：`title → arena`（新开/继续）、`arena → title`（ESC / 结算 Enter）、
  `arena → arena`（R 重开）。切换会重建工程脚本 VM，但保留磁盘存档。

### 热重载

- 每实体脚本（`player.lua` / `sentry.lua`）按**文件指纹**热重载，已生成实体的
  位置等 ECS 状态保留；`arena.lua` 的规则模块在工程级脚本重载时随候选 VM 重新
  `require`。
- 端到端证据：`slice_entity_script_hot_reload_changes_gameplay_without_reloading_the_scene`
  把 `player.lua` 的移动输入缩到 1/4，重载后同场景速度立即变化、位置不重置。

### 调试

`slice_lua_breakpoint_exposes_the_player_stack_and_locals` 在 `player.lua` 的
`character.set_move(...)` 行下断点，断言暂停现场带文件/行号、调用栈帧与
`id` / `x` / `z` 局部变量（编辑器 Lua 调试面板消费同一份 `PauseSnapshot`）。

## 4. 平台发布

```powershell
# PC（Windows，产物在 examples/game_slice/builds/desktop/）
pwsh scripts/build/package.ps1 -ProjectRoot examples/game_slice -Platform desktop

# WebGL / 微信小游戏 / Android 入口
pwsh scripts/build/package.ps1 -ProjectRoot examples/game_slice -Platform webgl
pwsh scripts/build/package.ps1 -ProjectRoot examples/game_slice -Platform wechat-minigame
pwsh scripts/build/package.ps1 -ProjectRoot examples/game_slice -Platform android
```

发布制品清单（`release-manifest.json`、逐文件 SHA256、内置资源清单）由
`scripts/build/release-manifest.ps1` 生成，校验门是
`scripts/verify/check-release-manifest.ps1`。平台证据等级（E0–E4）仍以
[`metrics/platform-evidence.json`](../../metrics/platform-evidence.json) 为准：
**产物存在 ≠ 真机交互**。

## 5. 验收门

| 门 | 钉住的东西 |
|---|---|
| `slice_title_starts_a_fresh_run_in_the_arena` | 标题 3D + 场景 UI 点击 → 新局 → HUD |
| `slice_player_lands_walks_and_faces_the_movement_direction` | 落地、WASD 位移、按住 W 朝 +z、命名动作映射 |
| `slice_attack_ray_damages_a_sentry` | 射线攻击命中守卫、扣血 |
| `slice_shards_open_the_gate_and_the_run_is_saved_and_resumed` | 拾取 3 枚碎片 → 通关 → 存档 → CONTINUE 恢复 |
| `slice_pause_freezes_the_run_and_resume_releases_it` | P 暂停时玩法时钟不推进，再按恢复 |
| `slice_entity_script_hot_reload_changes_gameplay_without_reloading_the_scene` | 实体脚本热重载改玩法且不重置场景 |
| `slice_lua_breakpoint_exposes_the_player_stack_and_locals` | 实体脚本断点 + 调用栈 + 局部变量 |
| `slice_corrupt_save_is_reported_and_a_new_run_still_starts` | 坏档不崩、不显示“继续”、仍能开新局 |
| `slice_scene_switch_and_restart_reset_the_run` | ESC 回标题；通关后 R 重开清零 |
| `slice_scene_text_round_trips_and_keeps_a_nested_prefab_instance` | 两份场景文本稳定往返、嵌套 Prefab 身份 |
| `editor --project examples/game_slice --check` | `schema_errors=0 unknown_components=0` |

M92-07 的完整验收矩阵、已取证读数与未收口边界见
[docs/90](../../docs/90-垂直切片制作运行与发布验收.md)。
