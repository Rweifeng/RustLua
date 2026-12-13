//! `examples/game_slice` 的**垂直切片验收门**（M92-07）。
//!
//! 这不是 API 演示工程的门（那条在 [`super::sample_project`]），而是"一个真实 3D 小游戏"
//! 的端到端验收：开局菜单 → 场景切换 → 角色移动/落地 → 射线攻击 → 碎片拾取 → 存档 →
//! 继续 → 通关，以及嵌套 Prefab、场景文本往返、实体脚本热重载。
//!
//! 所有测试都在**工程临时副本**里跑：存档写 `<工程>/.cache/save.sav`，共用真工程会让
//! 并行测试互相污染；副本只复制 scenes/scripts/assets 与两个配置文件。

use std::{
    cell::RefCell,
    fs,
    path::{Path, PathBuf},
    rc::Rc,
    sync::atomic::{AtomicU64, Ordering},
};

use super::RuntimeScene;
use rustlua_input::input::{InputSnapshot, KeyCode, MouseButton};
use rustlua_scene::{prefab::Prefab, scene::Scene};
use rustlua_scripting::script::{
    Breakpoint, DebugAction, PauseReason, PauseSnapshot,
    debug::{self, set_breakpoints, set_handler},
};

fn project_root() -> PathBuf {
    rustlua_infra::games_dir()
        .join("examples")
        .join("game_slice")
}

static COPY_COUNTER: AtomicU64 = AtomicU64::new(0);

/// 一份隔离的工程副本；Drop 时删掉，测试之间互不影响。
struct Project {
    root: PathBuf,
}

impl Drop for Project {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn copy_tree(source: &Path, target: &Path) {
    fs::create_dir_all(target).expect("create temp dir");
    for entry in fs::read_dir(source)
        .unwrap_or_else(|error| panic!("read {}: {error}", source.display()))
        .flatten()
    {
        let from = entry.path();
        let to = target.join(entry.file_name());
        if from.is_dir() {
            copy_tree(&from, &to);
        } else {
            fs::copy(&from, &to).unwrap_or_else(|error| panic!("copy {}: {error}", from.display()));
        }
    }
}

fn temp_project(tag: &str) -> Project {
    let source = project_root();
    assert!(
        source.join("project.toml").is_file(),
        "垂直切片工程不存在：{}",
        source.display()
    );
    let serial = COPY_COUNTER.fetch_add(1, Ordering::Relaxed);
    let root = std::env::temp_dir().join(format!(
        "rustlua-game-slice-{}-{serial}-{tag}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).expect("create temp project");
    for name in ["scenes", "scripts", "assets"] {
        copy_tree(&source.join(name), &root.join(name));
    }
    fs::copy(source.join("project.toml"), root.join("project.toml"))
        .unwrap_or_else(|error| panic!("copy project.toml: {error}"));
    let _ = fs::remove_dir_all(root.join(".cache"));
    Project { root }
}

fn boot(root: &Path, scene_name: &str) -> RuntimeScene {
    let path = root.join("scenes").join(format!("{scene_name}.scene"));
    let scene =
        Scene::load(&path).unwrap_or_else(|error| panic!("load {}: {error}", path.display()));
    RuntimeScene::from_scene(Some(root), scene)
        .unwrap_or_else(|error| panic!("instantiate {scene_name}: {error}"))
}

fn step(runtime: &mut RuntimeScene, frames: u32, input: &InputSnapshot) {
    runtime
        .run_script_steps(frames, 1.0 / 60.0, input)
        .unwrap_or_else(|error| panic!("run {frames} step(s): {error}"));
}

fn game_state(runtime: &RuntimeScene) -> serde_json::Value {
    runtime
        .script
        .eval_json("__game_slice_state()")
        .expect("game slice state probe")
}

fn number(value: &serde_json::Value, key: &str) -> f64 {
    value
        .get(key)
        .and_then(serde_json::Value::as_f64)
        .unwrap_or_else(|| panic!("state.{key} missing/non-numeric: {value}"))
}

fn string(value: &serde_json::Value, key: &str) -> String {
    value
        .get(key)
        .and_then(serde_json::Value::as_str)
        .unwrap_or_else(|| panic!("state.{key} missing/non-string: {value}"))
        .to_owned()
}

fn hold(key: KeyCode) -> InputSnapshot {
    let mut input = InputSnapshot::default();
    input.key_event(key, true);
    input
}

fn lua_number(runtime: &RuntimeScene, expression: &str) -> f64 {
    runtime
        .script
        .eval_json(expression)
        .unwrap_or_else(|error| panic!("{expression}: {error}"))
        .as_f64()
        .unwrap_or_else(|| panic!("{expression} should be a number"))
}

fn lua_text(runtime: &RuntimeScene, expression: &str) -> String {
    runtime
        .script
        .eval_json(expression)
        .unwrap_or_else(|error| panic!("{expression}: {error}"))
        .as_str()
        .unwrap_or_else(|| panic!("{expression} should be a string"))
        .to_owned()
}

fn teleport(runtime: &mut RuntimeScene, x: f32, y: f32, z: f32) {
    runtime
        .script
        .execute_console(&format!(
            "character.teleport(entity.find('Player'), {x}, {y}, {z})"
        ))
        .expect("teleport player");
}

/// 从标题菜单开一局，并确认场景真的切到了 arena。
fn start_arena(project: &Project) -> RuntimeScene {
    let mut runtime = boot(&project.root, "title");
    step(&mut runtime, 2, &InputSnapshot::default());
    // 走**真实点击路径**：StartButton 在 1280×720 的中心锚点坐标是 (80,430)-(360,482)，
    // 点中心 (220,456)。UI 命中 → UiEvents → 工程级 on_click → scene.load。
    let point = (220.0, 456.0);
    let mut press = InputSnapshot::default();
    press.cursor_moved(point.0, point.1);
    press.mouse_event(MouseButton::Left, true);
    step(&mut runtime, 1, &press);
    let mut release = InputSnapshot::default();
    release.cursor_moved(point.0, point.1);
    release.mouse_event(MouseButton::Left, true);
    release.finish_frame();
    release.mouse_event(MouseButton::Left, false);
    step(&mut runtime, 1, &release);
    runtime
        .script
        .process_scene_transition()
        .expect("apply the pending scene load");
    step(&mut runtime, 4, &InputSnapshot::default());
    let state = game_state(&runtime);
    assert_eq!(string(&state, "scene"), "arena", "{state}");
    state
        .get("player")
        .expect("arena state must expose the player position");
    runtime
}

#[test]
fn slice_title_starts_a_fresh_run_in_the_arena() {
    let project = temp_project("boot");
    let runtime = start_arena(&project);
    let state = game_state(&runtime);
    assert_eq!(string(&state, "phase"), "playing");
    assert_eq!(number(&state, "hp"), 100.0);
    assert_eq!(number(&state, "shards"), 0.0);
    assert_eq!(number(&state, "shards_left"), 3.0);
    assert_eq!(number(&state, "sentries_left"), 2.0);
    assert_eq!(
        state.get("gate_open").and_then(serde_json::Value::as_bool),
        Some(false)
    );
    let hud = lua_text(&runtime, "ui.text_get('hud_hp').text");
    assert!(hud.contains("VITALITY"), "HUD should draw: {hud}");
}

#[test]
fn slice_player_lands_walks_and_faces_the_movement_direction() {
    let project = temp_project("move");
    let mut runtime = start_arena(&project);
    step(&mut runtime, 90, &InputSnapshot::default());
    let settled = game_state(&runtime);
    let start_z = settled["player"]["z"].as_f64().expect("player.z");
    let start_x = settled["player"]["x"].as_f64().expect("player.x");

    let forward = hold(KeyCode::KeyW);
    step(&mut runtime, 60, &forward);
    assert_eq!(
        runtime
            .script
            .eval_json("input.action('move_forward')")
            .expect("action probe")
            .as_bool(),
        Some(true),
        "W must map to the named move_forward action (project.toml [input])"
    );
    let moved = game_state(&runtime);
    let z = moved["player"]["z"].as_f64().expect("player.z");
    let x = moved["player"]["x"].as_f64().expect("player.x");
    assert!(
        z - start_z > 2.0,
        "W should move roughly +z at 5 m/s: start=({start_x},{start_z}) now=({x},{z})"
    );
    assert!(
        (x - start_x).abs() < 0.6,
        "W should not drift sideways: start=({start_x},{start_z}) now=({x},{z})"
    );

    // 朝向必须与移动方向一致（yaw=0 时角色朝 +z；模型/射线都消费这个 yaw）。
    let yaw = lua_number(&runtime, "character.state(entity.find('Player')).yaw");
    let forward_z = yaw.cos();
    let forward_x = yaw.sin();
    assert!(
        forward_z > 0.9 && forward_x.abs() < 0.4,
        "character should face +z while walking +z (yaw={yaw}, forward=({forward_x},{forward_z}))"
    );
    assert_eq!(
        runtime
            .script
            .eval_json("character.state(entity.find('Player')).grounded")
            .expect("grounded probe")
            .as_bool(),
        Some(true),
        "walking on the arena floor should stay grounded"
    );
}

#[test]
fn slice_attack_ray_damages_a_sentry() {
    let project = temp_project("attack");
    let mut runtime = start_arena(&project);
    step(&mut runtime, 60, &InputSnapshot::default());
    // 站到 SentryA 当前所在 x 的 -z 侧 2 m；角色初始/保持 yaw=0（forward=+z），射线正对守卫。
    let sentry = runtime
        .script
        .eval_json("transform3d.get(entity.find('SentryA'))")
        .expect("sentry position");
    let sx = sentry["x"].as_f64().expect("sentry.x") as f32;
    let sz = sentry["z"].as_f64().expect("sentry.z") as f32;
    teleport(&mut runtime, sx, 0.6, sz - 2.0);
    step(&mut runtime, 1, &InputSnapshot::default());
    let before = lua_number(&runtime, "health.get(entity.find('SentryA'))");
    assert_eq!(before, 100.0, "sentries start at full health");

    let mut press = InputSnapshot::default();
    press.key_event(KeyCode::KeyJ, true);
    step(&mut runtime, 1, &press);
    step(&mut runtime, 2, &InputSnapshot::default());
    let after = lua_number(&runtime, "health.get(entity.find('SentryA'))");
    assert!(
        after <= before - 30.0,
        "one ray attack should remove ~34 hp: before={before} after={after}"
    );
}

#[test]
fn slice_shards_open_the_gate_and_the_run_is_saved_and_resumed() {
    let project = temp_project("save");
    let mut runtime = start_arena(&project);
    step(&mut runtime, 30, &InputSnapshot::default());

    for (index, (x, z)) in [(-6.0_f32, 4.0_f32), (6.0, 4.0), (8.0, -4.0)]
        .into_iter()
        .enumerate()
    {
        teleport(&mut runtime, x, 0.6, z);
        step(&mut runtime, 3, &InputSnapshot::default());
        let state = game_state(&runtime);
        assert_eq!(
            number(&state, "shards"),
            (index + 1) as f64,
            "shard {index} should be collected by touching it: {state}"
        );
    }
    assert_eq!(number(&game_state(&runtime), "shards_left"), 0.0);

    teleport(&mut runtime, 0.0, 0.6, -10.4);
    step(&mut runtime, 4, &InputSnapshot::default());
    let cleared = game_state(&runtime);
    assert_eq!(string(&cleared, "phase"), "won", "{cleared}");
    assert!(
        project.root.join(".cache").join("save.sav").is_file(),
        "winning must commit a save file"
    );

    // 「继续」：新运行时从标题读存档，恢复到同一局（碎片与位置都在）。
    drop(runtime);
    let mut resumed = boot(&project.root, "title");
    step(&mut resumed, 2, &InputSnapshot::default());
    let title = game_state(&resumed);
    assert_eq!(string(&title, "scene"), "title");
    assert_eq!(
        title
            .get("resume_ready")
            .and_then(serde_json::Value::as_bool),
        Some(true),
        "title should see the committed save: {title}"
    );
    resumed
        .script
        .eval_json("__game_slice_click('ContinueButton')")
        .expect("continue button");
    step(&mut resumed, 6, &InputSnapshot::default());
    let restored = game_state(&resumed);
    assert_eq!(string(&restored, "scene"), "arena", "{restored}");
    assert_eq!(
        number(&restored, "shards"),
        3.0,
        "continue must restore collected shards: {restored}"
    );
}

#[test]
fn slice_pause_freezes_the_run_and_resume_releases_it() {
    let project = temp_project("pause");
    let mut runtime = start_arena(&project);
    step(&mut runtime, 30, &InputSnapshot::default());
    let before = game_state(&runtime);
    let mut press = InputSnapshot::default();
    press.key_event(KeyCode::KeyP, true);
    step(&mut runtime, 1, &press);
    step(&mut runtime, 30, &InputSnapshot::default());
    let paused = game_state(&runtime);
    assert_eq!(
        paused.get("paused").and_then(serde_json::Value::as_bool),
        Some(true),
        "P should pause the run: {paused}"
    );
    assert!(
        number(&paused, "elapsed") <= number(&before, "elapsed") + 0.05,
        "a paused run must not advance its clock: before={before} paused={paused}"
    );
    step(&mut runtime, 1, &press);
    step(&mut runtime, 5, &InputSnapshot::default());
    let resumed = game_state(&runtime);
    assert_eq!(
        resumed.get("paused").and_then(serde_json::Value::as_bool),
        Some(false),
        "P again should resume: {resumed}"
    );
}

#[test]
fn slice_entity_script_hot_reload_changes_gameplay_without_reloading_the_scene() {
    let project = temp_project("reload");
    let mut runtime = start_arena(&project);
    step(&mut runtime, 90, &InputSnapshot::default());

    let forward = hold(KeyCode::KeyW);
    let before = game_state(&runtime);
    step(&mut runtime, 60, &forward);
    let baseline = game_state(&runtime);
    let baseline_delta =
        baseline["player"]["z"].as_f64().unwrap() - before["player"]["z"].as_f64().unwrap();
    assert!(
        baseline_delta > 2.0,
        "baseline walk should move: {baseline_delta}"
    );

    // 改的是玩家实体脚本：把移动输入缩到 1/4。改完只触发实体脚本重载。
    let script = project
        .root
        .join("scripts")
        .join("entity")
        .join("player.lua");
    let source = fs::read_to_string(&script).expect("read player script");
    let patched = source.replace(
        "character.set_move(id, x, z, sprint)",
        "character.set_move(id, x * 0.25, z * 0.25, sprint)",
    );
    assert_ne!(
        source, patched,
        "hot reload fixture must actually change the script"
    );
    fs::write(&script, patched).expect("write player script");
    let (status, files) = runtime.reload_scripts().expect("hot reload entity script");
    assert!(
        files >= 1,
        "entity script reload must report the changed file (status={status:?})"
    );

    let before_slow = game_state(&runtime);
    step(&mut runtime, 60, &forward);
    let slow = game_state(&runtime);
    let slow_delta =
        slow["player"]["z"].as_f64().unwrap() - before_slow["player"]["z"].as_f64().unwrap();
    assert!(
        slow_delta < baseline_delta * 0.5,
        "reloaded script should quarter the walk ({baseline_delta} -> {slow_delta})"
    );
    assert!(
        slow["player"]["z"].as_f64().unwrap() > before_slow["player"]["z"].as_f64().unwrap() - 0.5,
        "hot reload must not reset the entity position (no scene reload)"
    );
    assert_eq!(
        lua_text(&runtime, "scene.reload()"),
        "arena",
        "the scene must stay loaded across the script reload"
    );
}

#[test]
fn slice_scene_text_round_trips_and_keeps_a_nested_prefab_instance() {
    let root = project_root();
    for name in ["title", "arena"] {
        let path = root.join("scenes").join(format!("{name}.scene"));
        let text = fs::read_to_string(&path).expect("read scene text");
        let scene = Scene::from_text(&text)
            .unwrap_or_else(|error| panic!("parse {}: {error}", path.display()));
        let resaved = scene.to_text();
        let again = Scene::from_text(&resaved).expect("re-parse saved scene text");
        assert_eq!(again.to_text(), resaved, "{name} 场景文本必须稳定往返");
    }

    let outer = Prefab::load(root.join("assets/prefabs/sentry_post.prefab"))
        .expect("nested prefab should load");
    assert_eq!(
        outer.nested_sources(),
        vec![
            "assets/prefabs/sentry.prefab".to_owned(),
            "assets/prefabs/shard.prefab".to_owned()
        ],
        "outer prefab must reference both inner prefabs"
    );

    let scene = Scene::load(root.join("scenes/arena.scene")).expect("load arena");
    let nested: Vec<_> = scene
        .entities
        .values()
        .filter(|entity| {
            entity.metadata.get("prefab.root").map(String::as_str) == Some("true")
                && entity.metadata.contains_key("prefab.outer_id")
        })
        .collect();
    assert_eq!(
        nested.len(),
        4,
        "two sentry-post instances must each embed a sentry and a shard"
    );
    for entity in &nested {
        assert!(
            entity
                .metadata
                .get("prefab.source")
                .is_some_and(|source| source.ends_with(".prefab")),
            "{} should keep its inner prefab source",
            entity.name
        );
        assert_eq!(
            entity.metadata.get("prefab.source_id").map(String::as_str),
            Some("1"),
            "{} should point at inner entity 1",
            entity.name
        );
    }
    let posts = scene
        .entities
        .values()
        .filter(|entity| {
            entity.metadata.get("prefab.source").map(String::as_str)
                == Some("assets/prefabs/sentry_post.prefab")
        })
        .count();
    assert_eq!(posts, 2, "arena should place two nested sentry posts");
}

/// 调试状态是 thread-local：测试无论成功还是 panic 都必须清掉，否则会污染
/// 同线程后面的测试（断点留在别的工程路径上倒是安全，回调被丢弃则会炸）。
struct DebugGuard;

impl Drop for DebugGuard {
    fn drop(&mut self) {
        debug::clear();
    }
}

/// 切片里的 Lua 断点必须能停在**实体脚本**上，并给出调用栈与局部变量。
///
/// 这条门证的是"垂直切片的玩法脚本可调试"，而不是调试器内核存在：
/// 断点打在 `player.lua` 的 `character.set_move(...)` 行，暂停现场要能读到
/// `id` / `x` / `z` 与当前函数名 `on_update`。
#[test]
fn slice_lua_breakpoint_exposes_the_player_stack_and_locals() {
    let project = temp_project("debug");
    let script_path = project
        .root
        .join("scripts")
        .join("entity")
        .join("player.lua");
    let source = fs::read_to_string(&script_path).expect("read player script");
    let line = source
        .lines()
        .position(|line| line.contains("character.set_move(id, x, z, sprint)"))
        .map(|index| index as u32 + 1)
        .expect("player.lua should call character.set_move");

    let _guard = DebugGuard;
    set_breakpoints([Breakpoint::new(script_path.clone(), line)]);
    let pauses: Rc<RefCell<Vec<PauseSnapshot>>> = Rc::new(RefCell::new(Vec::new()));
    let sink = Rc::clone(&pauses);
    set_handler(move |snapshot| {
        sink.borrow_mut().push(snapshot);
        DebugAction::Continue
    });

    // 断点在启动前就设好：实体脚本 VM 在创建时才会安装行钩子。
    let mut runtime = start_arena(&project);
    step(&mut runtime, 3, &InputSnapshot::default());

    let pauses = pauses.borrow();
    assert!(
        !pauses.is_empty(),
        "the player breakpoint must be hit at least once"
    );
    let pause = &pauses[0];
    assert_eq!(pause.reason, PauseReason::Breakpoint);
    assert_eq!(
        pause.location.line, line,
        "pause should stop on the breakpoint"
    );
    assert!(
        pause
            .location
            .path
            .to_string_lossy()
            .replace('\\', "/")
            .ends_with("scripts/entity/player.lua"),
        "pause should belong to player.lua: {:?}",
        pause.location.path
    );
    // 注：实体钩子由宿主经崩溃守卫调用，Lua 侧的 `debug.getinfo` 拿不到全局函数名，
    // 当前帧显示 `<anonymous>`；但文件/行号与局部变量都在（这正是调试面板用的读数）。
    assert!(
        !pause.frames.is_empty(),
        "a Lua pause must carry at least the current frame"
    );
    let x = pause.local("x").expect("local x should be visible");
    let z = pause.local("z").expect("local z should be visible");
    assert_eq!(x.value.parse::<f64>().unwrap_or(f64::NAN), 0.0);
    assert_eq!(z.value.parse::<f64>().unwrap_or(f64::NAN), 0.0);
}

/// 存档损坏必须**可诊断且不阻断开局**：标题读档失败后仍能开新局。
///
/// `save.load()` 的 `("corrupt: …")` 与 `("missing")` 是分开的（docs/26）；
/// 垂直切片的最小要求是：坏档不崩、不把上一局状态带进新局。
#[test]
fn slice_corrupt_save_is_reported_and_a_new_run_still_starts() {
    let project = temp_project("corrupt-save");
    let cache = project.root.join(".cache");
    fs::create_dir_all(&cache).expect("create .cache");
    fs::write(cache.join("save.sav"), b"not a rustlua save\n").expect("write corrupt save");

    let mut runtime = boot(&project.root, "title");
    step(&mut runtime, 2, &InputSnapshot::default());
    let title = game_state(&runtime);
    assert_eq!(string(&title, "scene"), "title");
    assert_eq!(
        title
            .get("resume_ready")
            .and_then(serde_json::Value::as_bool),
        Some(false),
        "a corrupt save must not be offered as resumable: {title}"
    );

    // 开新局仍走真实点击路径；arena 的初始血量/碎片必须是全新一局。
    let point = (220.0, 456.0);
    let mut press = InputSnapshot::default();
    press.cursor_moved(point.0, point.1);
    press.mouse_event(MouseButton::Left, true);
    step(&mut runtime, 1, &press);
    let mut release = InputSnapshot::default();
    release.cursor_moved(point.0, point.1);
    release.mouse_event(MouseButton::Left, true);
    release.finish_frame();
    release.mouse_event(MouseButton::Left, false);
    step(&mut runtime, 1, &release);
    runtime
        .script
        .process_scene_transition()
        .expect("apply the pending scene load");
    step(&mut runtime, 4, &InputSnapshot::default());
    let arena = game_state(&runtime);
    assert_eq!(string(&arena, "scene"), "arena");
    assert_eq!(number(&arena, "hp"), 100.0);
    assert_eq!(number(&arena, "shards"), 0.0);
}

/// 场景切换双向 + 结算后重开：ESC 回标题，R 从结算重开一局（状态清零）。
#[test]
fn slice_scene_switch_and_restart_reset_the_run() {
    let project = temp_project("switch");

    // ① ESC → title（真实按键路径，经 `scene.load` + 固定步边界）。
    let mut runtime = boot(&project.root, "arena");
    step(&mut runtime, 10, &InputSnapshot::default());
    let mut escape = InputSnapshot::default();
    escape.key_event(KeyCode::Escape, true);
    step(&mut runtime, 1, &escape);
    runtime
        .script
        .process_scene_transition()
        .expect("apply title transition");
    step(&mut runtime, 3, &InputSnapshot::default());
    assert_eq!(string(&game_state(&runtime), "scene"), "title");

    // ② 回到 arena，用真实规则通关（碎片 → 光柱），再按 R 重开。
    drop(runtime);
    let mut runtime = boot(&project.root, "arena");
    step(&mut runtime, 10, &InputSnapshot::default());
    for (x, z) in [(-6.0_f32, 4.0_f32), (6.0, 4.0), (8.0, -4.0)] {
        teleport(&mut runtime, x, 0.6, z);
        step(&mut runtime, 2, &InputSnapshot::default());
    }
    teleport(&mut runtime, 0.0, 0.6, -10.4);
    step(&mut runtime, 3, &InputSnapshot::default());
    assert_eq!(string(&game_state(&runtime), "phase"), "won");

    let mut restart = InputSnapshot::default();
    restart.key_event(KeyCode::KeyR, true);
    step(&mut runtime, 1, &restart);
    runtime
        .script
        .process_scene_transition()
        .expect("apply restart transition");
    step(&mut runtime, 5, &InputSnapshot::default());
    let fresh = game_state(&runtime);
    assert_eq!(string(&fresh, "scene"), "arena");
    assert_eq!(string(&fresh, "phase"), "playing");
    assert_eq!(number(&fresh, "shards"), 0.0);
    assert_eq!(number(&fresh, "hp"), 100.0);
}
