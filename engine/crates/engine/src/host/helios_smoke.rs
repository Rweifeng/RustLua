//! Helios-9 外部工程永久冒烟测试（12 章主线 + 动画/船员/科技/终章）。
//!
//! 与 `tank_project` 同类：仅在 `RUSTLUA_HELIOS_PROJECT` 指向游戏工程根时运行。
//! 由游戏仓库 `tests/campaign_smoke.ps1` 触发，避免每次引擎全量测试都依赖外部工程。
use super::RuntimeScene;
use rustlua_input::input::{InputSnapshot, KeyCode};
use rustlua_scene::scene::Scene;
use std::path::PathBuf;

fn root() -> Option<PathBuf> {
    let raw = std::env::var("RUSTLUA_HELIOS_PROJECT").ok()?;
    if raw.trim().is_empty() {
        return None;
    }
    let path = PathBuf::from(raw);
    assert!(
        path.join("project.toml").is_file(),
        "RUSTLUA_HELIOS_PROJECT 已设置但工程根无效：{}",
        path.display()
    );
    Some(path)
}
fn st(r: &RuntimeScene) -> serde_json::Value {
    r.script.eval_json("__helios_debug_state()").unwrap()
}
fn eval(r: &RuntimeScene, lua: &str) -> serde_json::Value {
    r.script.eval_json(lua).unwrap()
}
fn step(r: &mut RuntimeScene, n: usize) {
    let input = InputSnapshot::default();
    for _ in 0..n {
        r.run_script_steps(1, 1.0 / 60.0, &input).unwrap();
    }
}
fn press(r: &mut RuntimeScene, key: KeyCode) {
    let mut down = InputSnapshot::default();
    down.key_event(key, true);
    for _ in 0..3 {
        r.run_script_steps(1, 1.0 / 60.0, &down).unwrap();
    }
    let mut up = InputSnapshot::default();
    up.key_event(key, false);
    r.run_script_steps(1, 1.0 / 60.0, &up).unwrap();
}
fn tap(r: &mut RuntimeScene, key: KeyCode) {
    let mut down = InputSnapshot::default();
    down.key_event(key, true);
    r.run_script_steps(1, 1.0 / 60.0, &down).unwrap();
    let mut up = InputSnapshot::default();
    up.key_event(key, false);
    r.run_script_steps(1, 1.0 / 60.0, &up).unwrap();
}
fn teleport(r: &mut RuntimeScene, x: f32, z: f32) {
    eval(
        r,
        &format!("local id=entity.find('Player'); transform3d.set(id,{x},0.0,{z},0,0,0,1,1,1,1)"),
    );
    step(r, 2);
}
fn ensure_play(r: &mut RuntimeScene) {
    if st(r)["screen"] == "intro" {
        press(r, KeyCode::Enter);
    }
    assert_eq!(st(r)["screen"], "play", "{}", st(r));
}
fn scan_all(r: &mut RuntimeScene) {
    eval(r, "__helios_debug_scan_all()");
    step(r, 2);
}
fn next_chapter(r: &mut RuntimeScene) {
    press(r, KeyCode::KeyN);
    ensure_play(r);
    scan_all(r);
}
fn build(r: &mut RuntimeScene, x: f32, z: f32, kind: u32) {
    teleport(r, x, z);
    if st(r)["mode"] == "build" {
        press(r, KeyCode::KeyB);
    }
    press(r, KeyCode::KeyB);
    let key = match kind {
        1 => KeyCode::Digit1,
        2 => KeyCode::Digit2,
        3 => KeyCode::Digit3,
        4 => KeyCode::Digit4,
        5 => KeyCode::Digit5,
        6 => KeyCode::Digit6,
        other => panic!("kind {other}"),
    };
    press(r, key);
    press(r, KeyCode::KeyF);
}

#[test]
fn helios_v16_campaign_smoke() {
    let Some(root) = root() else {
        println!("helios_skipped reason=RUSTLUA_HELIOS_PROJECT_not_set");
        return;
    };
    let scene = Scene::load(root.join("scenes/landing.scene")).expect("scene");
    let mut r = RuntimeScene::from_scene(Some(&root), scene).expect("instantiate");
    step(&mut r, 80);

    press(&mut r, KeyCode::KeyN);
    press(&mut r, KeyCode::Digit1);
    press(&mut r, KeyCode::Enter);
    ensure_play(&mut r);
    scan_all(&mut r);

    // 主角骨骼动画：移动 → Walk，停下 → Idle，采集 → Collect。
    let mut walk = InputSnapshot::default();
    walk.key_event(KeyCode::KeyW, true);
    for _ in 0..20 {
        r.run_script_steps(1, 1.0 / 60.0, &walk).unwrap();
    }
    assert_eq!(
        eval(&r, "animation3d.get(entity.find('Player'))").as_str(),
        Some("Walk")
    );
    step(&mut r, 4);
    assert_eq!(
        eval(&r, "animation3d.get(entity.find('Player'))").as_str(),
        Some("Idle")
    );
    teleport(&mut r, 3.5, -2.4);
    press(&mut r, KeyCode::KeyE);
    assert_eq!(st(&r)["side_completed"]["probe"], true);
    build(&mut r, 6.0, 6.0, 1);
    assert_eq!(st(&r)["chapter_done"], true);
    next_chapter(&mut r);

    // 第 2 章：修通讯塔。
    teleport(&mut r, -4.0, -2.0);
    press(&mut r, KeyCode::KeyE);
    teleport(&mut r, 0.0, -4.6);
    press(&mut r, KeyCode::KeyR);
    next_chapter(&mut r);

    // 第 3/4 章：太阳能、温室；科技前升级应被拒绝。
    build(&mut r, -6.0, 10.0, 2);
    teleport(&mut r, -6.0, 7.5);
    tap(&mut r, KeyCode::KeyU);
    assert_eq!(st(&r)["building_levels"][0].as_i64().unwrap(), 1);
    next_chapter(&mut r);
    build(&mut r, 6.0, -2.0, 4);
    next_chapter(&mut r);

    // 第 5 章：生物质采集。
    for (x, z) in [(8.0, -7.0), (-8.0, 6.0), (9.0, 3.0)] {
        teleport(&mut r, x, z);
        press(&mut r, KeyCode::KeyE);
    }
    next_chapter(&mut r);

    // 第 6 章：沙暴电池 + 仓库。
    build(&mut r, -10.0, 2.0, 5);
    build(&mut r, 10.0, -2.0, 3);
    next_chapter(&mut r);

    // 第 7 章：居住穹顶。
    build(&mut r, 0.0, 4.0, 6);
    next_chapter(&mut r);

    // 第 8 章：灰烬风暴生存 + 布景存在。
    assert_eq!(st(&r)["chapter"].as_i64().unwrap(), 8);
    assert!(
        eval(&r, "entity.find('Prop_ch8_ash_storm_1') ~= nil")
            .as_bool()
            .unwrap_or(false)
    );
    step(&mut r, 121 * 60);
    assert_eq!(st(&r)["chapter_done"], true, "ch8: {}", st(&r));
    next_chapter(&mut r);

    // 第 9 章：冰谷采集。
    teleport(&mut r, 7.0, 5.0);
    press(&mut r, KeyCode::KeyE);
    assert_eq!(st(&r)["chapter_done"], true, "ch9: {}", st(&r));
    next_chapter(&mut r);

    // 第 10 章：遗迹太阳能。
    build(&mut r, -10.0, 6.0, 2);
    next_chapter(&mut r);

    // 第 11 章：殖民者落位、船员分配、科技研究。
    assert_eq!(st(&r)["chapter"].as_i64().unwrap(), 11);
    for name in ["ColonistEngineer", "ColonistBotanist", "ColonistMedic"] {
        assert!(
            eval(
                &r,
                &format!(
                    "local id=entity.find('{name}'); return id and transform3d.get(id).y or -9999"
                ),
            )
            .as_f64()
            .unwrap()
                > -10.0,
            "{name} 应在营地"
        );
    }
    tap(&mut r, KeyCode::Escape);
    tap(&mut r, KeyCode::KeyP);
    assert_eq!(st(&r)["screen"], "crew");
    tap(&mut r, KeyCode::ArrowRight);
    assert_eq!(st(&r)["assignments"]["engineer"], "food");
    tap(&mut r, KeyCode::Escape);
    tap(&mut r, KeyCode::Escape);
    tap(&mut r, KeyCode::Escape);
    tap(&mut r, KeyCode::KeyT);
    assert_eq!(st(&r)["screen"], "tech");
    tap(&mut r, KeyCode::Enter);
    assert_eq!(st(&r)["techs"]["life_support_2"], true);
    tap(&mut r, KeyCode::Escape);
    tap(&mut r, KeyCode::Escape);
    assert_eq!(st(&r)["screen"], "play");
    build(&mut r, 0.0, 10.0, 6);
    next_chapter(&mut r);

    // 第 12 章：终章与回菜单。
    step(&mut r, 61 * 60);
    assert_eq!(st(&r)["campaign_done"], true, "{}", st(&r));
    assert_eq!(st(&r)["screen"], "choice", "终章应弹出结局选择");
    tap(&mut r, KeyCode::Enter);
    assert_eq!(st(&r)["ending_choice"], "leave");
    assert_eq!(st(&r)["screen"], "intro", "选择后应进入完成卡");
    // 单帧确认，避免同一次按键在完成卡/菜单里被重复消费。
    tap(&mut r, KeyCode::KeyN);
    assert_eq!(st(&r)["screen"], "menu");
    assert_eq!(r.script_error_total(), 0, "scripts");
    println!("helios_v16_campaign_smoke_ok");
}

#[test]
fn helios_scan_gameplay_smoke() {
    let Some(root) = root() else {
        println!("helios_skipped reason=RUSTLUA_HELIOS_PROJECT_not_set");
        return;
    };
    let scene = Scene::load(root.join("scenes/landing.scene")).expect("scene");
    let mut r = RuntimeScene::from_scene(Some(&root), scene).expect("instantiate");
    step(&mut r, 80);
    press(&mut r, KeyCode::KeyN);
    press(&mut r, KeyCode::Digit1);
    press(&mut r, KeyCode::Enter);
    ensure_play(&mut r);

    let points = eval(&r, "__helios_debug_scan_points()");
    let first = points
        .as_array()
        .and_then(|rows| rows.first())
        .expect("chapter 1 应有扫描点");
    let x = first["x"].as_f64().unwrap() as f32;
    let z = first["z"].as_f64().unwrap() as f32;
    teleport(&mut r, x, z);
    step(&mut r, 3);

    // 按住 E 2.2 秒完成扫描；中途应出现扫描目标。
    let mut down = InputSnapshot::default();
    down.key_event(KeyCode::KeyE, true);
    let mut saw_target = false;
    for _ in 0..170 {
        r.run_script_steps(1, 1.0 / 60.0, &down).unwrap();
        if eval(&r, "__helios_debug_scan_status().target")
            .as_bool()
            .unwrap_or(false)
        {
            saw_target = true;
        }
    }
    let mut up = InputSnapshot::default();
    up.key_event(KeyCode::KeyE, false);
    r.run_script_steps(1, 1.0 / 60.0, &up).unwrap();

    let status = eval(&r, "__helios_debug_scan_status()");
    assert!(saw_target, "靠近扫描点时应进入扫描目标状态");
    assert!(
        status["scanned"].as_i64().unwrap_or(0) >= 1,
        "按住 E 后至少完成 1 个扫描点: {status}"
    );
    assert_eq!(r.script_error_total(), 0, "scripts");
    println!("helios_scan_gameplay_smoke_ok");
}
