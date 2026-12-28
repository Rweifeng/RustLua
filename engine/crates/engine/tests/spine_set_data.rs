//! G01 跨 crate 集成门：`spine.set_data(id, path)` 运行期换骨骼（M92-10）。
//!
//! 从组合根 `RuntimeScene::from_scene` 起跑，拿真实 `api_spine.scene` 的 `Hero`
//! 与 `rustlua_spine::loader::load_spine_player` 对照：证明运行期换骨与 `.scene`
//! 装配同源、保留运行态、三类 `api_error` 均不破坏旧骨骼（不静默回退）。

use engine::host::runtime_scene::RuntimeScene;
use rustlua_ecs::entity::EntityId;
use rustlua_ecs::world::World;
use rustlua_scene::scene::Scene;
use std::path::PathBuf;

fn project_root() -> PathBuf {
    let root = rustlua_infra::games_dir().join("examples/game_api");
    assert!(
        root.join("project.toml").is_file(),
        "演示工程不存在：{}",
        root.display()
    );
    root
}

fn boot() -> RuntimeScene {
    let root = project_root();
    let scene = Scene::load(root.join("scenes/api_spine.scene")).expect("加载 api_spine.scene");
    RuntimeScene::from_scene(Some(&root), scene).expect("实例化场景")
}

fn eval(runtime: &mut RuntimeScene, source: &str) -> String {
    runtime
        .run_lua_console(source)
        .unwrap_or_else(|error| panic!("console failed: {error}"))
        .trim()
        .to_owned()
}

fn eval_err(runtime: &mut RuntimeScene, source: &str) -> String {
    runtime
        .run_lua_console(source)
        .expect_err("应返回 api_error")
        .to_string()
}

fn lua_id(raw: &str) -> EntityId {
    EntityId::from_lua_i64(raw.parse().expect("句柄应为整数")).expect("合法句柄")
}

fn with_player<T>(
    runtime: &mut RuntimeScene,
    raw_id: &str,
    f: impl FnOnce(&rustlua_spine::SpinePlayer) -> T,
) -> T {
    let id = lua_id(raw_id);
    runtime.with_script(|script| {
        script.with_world(|world: &World| {
            let player = world
                .get::<rustlua_spine::SpinePlayer>(id)
                .expect("查询 SpinePlayer")
                .expect("实体应挂 SpinePlayer");
            f(player)
        })
    })
}

const ORIGINAL_DATA: &str = "assets/spine/spineboy.spine";

/// 换骨与 `.scene` 装配走同一个 `loader::load_spine_player`，并保留运行态。
#[test]
fn set_data_rebuilds_player_from_the_same_loader_and_preserves_runtime_state() {
    let mut runtime = boot();
    let hero = eval(&mut runtime, "return entity.find('Hero')");
    assert_ne!(hero, "nil", "场景里应有名为 Hero 的 Spine 实体");

    eval(
        &mut runtime,
        &format!(
            "spine.set_animation({hero}, 'idle', true); \
             spine.set_speed({hero}, 0.5); \
             spine.set_skin({hero}, 'default'); \
             spine.set_enabled({hero}, false)"
        ),
    );

    let before = with_player(&mut runtime, &hero, |player| {
        let c = player.component().clone();
        (
            c,
            player.animation_names().to_vec(),
            player.skin_names().to_vec(),
            player.page_paths().clone(),
        )
    });
    assert_eq!(before.0.data, ORIGINAL_DATA);
    assert_eq!(before.0.speed, 0.5);
    assert!(!before.0.enabled);

    eval(
        &mut runtime,
        &format!("spine.set_data({hero}, '{ORIGINAL_DATA}')"),
    );

    let after = with_player(&mut runtime, &hero, |player| {
        let c = player.component().clone();
        (
            c,
            player.animation_names().to_vec(),
            player.skin_names().to_vec(),
            player.page_paths().clone(),
        )
    });
    assert_eq!(after.0.data, ORIGINAL_DATA, "data 指向新清单");
    assert_eq!(after.0.animation, before.0.animation, "保留动画");
    assert_eq!(after.0.skin, before.0.skin, "保留皮肤");
    assert_eq!(after.0.speed, before.0.speed, "保留速度");
    assert_eq!(after.0.scale, before.0.scale, "保留缩放");
    assert_eq!(after.0.z, before.0.z, "保留深度");
    assert_eq!(after.0.looped, before.0.looped, "保留循环标记");
    assert_eq!(after.0.enabled, before.0.enabled, "保留启停状态");
    assert_eq!(after.0.sorting_layer, before.0.sorting_layer, "保留排序层");
    assert_eq!(after.0.order, before.0.order, "保留排序号");
    assert_eq!(after.1, before.1, "动画清单与装配期同源");
    assert_eq!(after.2, before.2, "皮肤清单与装配期同源");
    assert_eq!(after.3, before.3, "图集页路径与装配期同源");

    // 直接走共享加载器应得到同一份骨架事实，证明没有第二条加载路径。
    let expected = rustlua_spine::loader::load_spine_player(&project_root(), &after.0)
        .expect("共享加载器应能重建同一骨架");
    assert_eq!(expected.animation_names(), after.1.as_slice());
    assert_eq!(expected.skin_names(), after.2.as_slice());
    assert_eq!(expected.page_paths(), &after.3);

    // 启用状态下换骨应立刻采出一帧网格：编辑器不跑调度 / Play 首帧前也不会闪没一帧。
    eval(
        &mut runtime,
        &format!("spine.set_enabled({hero}, true); spine.set_data({hero}, '{ORIGINAL_DATA}')"),
    );
    let vertices = with_player(&mut runtime, &hero, |player| player.output().vertices.len());
    assert!(vertices > 0, "set_data 后应立刻有可渲染顶点");
}

/// 实体不存在 / 无组件 / 资源缺失 / 空路径四类错误均为 `api_error`，且不破坏旧骨骼。
#[test]
fn set_data_rejects_invalid_inputs_without_damaging_old_player() {
    let mut runtime = boot();
    let hero = eval(&mut runtime, "return entity.find('Hero')");
    let backdrop = eval(&mut runtime, "return entity.find('Backdrop')");
    assert_ne!(backdrop, "nil", "Backdrop 不挂 SpineSkeleton");

    eval(
        &mut runtime,
        &format!("spine.set_animation({hero}, 'idle', true); spine.set_speed({hero}, 0.75)"),
    );
    let before = with_player(&mut runtime, &hero, |player| player.component().clone());

    for (call, expected) in [
        (
            format!("spine.set_data(-1, '{ORIGINAL_DATA}')"),
            "invalid entity id",
        ),
        (
            format!("spine.set_data({backdrop}, '{ORIGINAL_DATA}')"),
            "entity has no spine skeleton",
        ),
        (
            format!("spine.set_data({hero}, 'assets/spine/__no_such__.spine')"),
            "failed to read manifest",
        ),
        (format!("spine.set_data({hero}, '')"), "data path is empty"),
    ] {
        let error = eval_err(&mut runtime, &call);
        assert!(
            error.contains(expected),
            "{call} 的报错应含 `{expected}`，实际：{error}"
        );
        let after = with_player(&mut runtime, &hero, |player| player.component().clone());
        assert_eq!(
            after.data, before.data,
            "报错后 data 不应被静默改写（{call}）"
        );
        assert_eq!(
            after.animation, before.animation,
            "报错后动画不应被破坏（{call}）"
        );
        assert_eq!(after.speed, before.speed, "报错后速度不应被破坏（{call}）");
    }
}
