//! G02 / G10 跨 crate 集成门：运行期按需增删带组件的实体、显隐开关。
//!
//! 这条门刻意从组合根（`RuntimeScene::from_scene`）起跑，而不是在 `rustlua-ecs` 里
//! 手工塞一个假 applier：G02 的验收要求是「与场景 `.scene` 装配走同一条代码路径」，
//! 只有真的拿 `api_spine.scene` 里的 `SpineSkeleton` 实体与运行期 `entity.spawn` 出来的
//! 单位对照，才能证明 applier 同源、工程根解析同源、失败回滚不留下半装配实体。

use engine::host::runtime_scene::RuntimeScene;
use rustlua_ecs::active::Active;
use rustlua_ecs::entity::EntityId;
use rustlua_ecs::world::World;
use rustlua_render::visibility::{Visibility, entity_visible_in};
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

fn boot(name: &str) -> RuntimeScene {
    let root = project_root();
    let scene = Scene::load(root.join("scenes").join(format!("{name}.scene"))).expect("加载场景");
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

fn id_from_lua(raw: &str) -> EntityId {
    EntityId::from_lua_i64(raw.parse().expect("句柄应为整数")).expect("合法句柄")
}

fn with_entity<T>(
    runtime: &mut RuntimeScene,
    lua_id: &str,
    f: impl FnOnce(&World, EntityId) -> T,
) -> T {
    let id = id_from_lua(lua_id);
    runtime.with_script(|script| script.with_world(|world| f(world, id)))
}

/// 与 `examples/game_api/scenes/api_spine.scene` 里 `Hero` 逐字相同的 `SpineSkeleton` 载荷。
const SPINE_PAYLOAD: &str = "data=assets/spine/spineboy.spine;animation=idle;skin=default;speed=1.000000;scale=1.000000;z=0.000000;loop=true;enabled=true;sorting_layer=default;order=10";

fn spine_spawn_call(name: &str, persist: &str, payload: &str) -> String {
    format!(
        "return entity.spawn('{name}', '{persist}', {{ {{ name = 'SpineSkeleton', value = '{payload}' }} }})"
    )
}

fn entity_count(runtime: &mut RuntimeScene) -> usize {
    let hero = eval(runtime, "return entity.find('Hero')");
    with_entity(runtime, &hero, |world, _| world.entity_count())
}

/// `.scene` 装配与运行期 `entity.spawn(..., components)` 共用同一批 applier 和工程根。
#[test]
fn spawn_with_components_uses_the_same_applier_as_scene_assembly() {
    let mut runtime = boot("api_spine");
    let hero = eval(&mut runtime, "return entity.find('Hero')");
    assert_ne!(hero, "nil", "场景里应有名为 Hero 的 Spine 实体");
    assert!(
        with_entity(&mut runtime, &hero, |world, id| {
            world.has::<rustlua_spine::SpinePlayer>(id).unwrap()
        }),
        "`.scene` 装配应挂上 SpinePlayer"
    );

    let first = eval(
        &mut runtime,
        &spine_spawn_call("DynamicHero", "dyn-hero-1", SPINE_PAYLOAD),
    );
    let second = eval(
        &mut runtime,
        &spine_spawn_call("DynamicHero2", "dyn-hero-2", SPINE_PAYLOAD),
    );
    assert_ne!(first, second, "两次 spawn 应得到不同句柄");
    for (lua_id, name, persist) in [
        (first.as_str(), "DynamicHero", "dyn-hero-1"),
        (second.as_str(), "DynamicHero2", "dyn-hero-2"),
    ] {
        assert!(
            with_entity(&mut runtime, lua_id, |world, id| {
                world.has::<rustlua_spine::SpinePlayer>(id).unwrap()
            }),
            "运行期 spawn 的 {name} 应挂上 SpinePlayer（与 .scene 装配同源）"
        );
        assert_eq!(
            eval(&mut runtime, &format!("return entity.find('{name}')")),
            lua_id
        );
        assert_eq!(
            eval(&mut runtime, &format!("return entity.find_id('{persist}')")),
            lua_id
        );
    }
}

/// 半装配失败必须回滚：不留活实体、不留名字与 persist_id 登记。
#[test]
fn spawn_rolls_back_half_assembled_entity_on_failure() {
    let mut runtime = boot("api_spine");
    let before = entity_count(&mut runtime);

    let error = eval_err(
        &mut runtime,
        &format!(
            "return entity.spawn('HalfBaked', 'half-1', {{ \
             {{ name = 'SpineSkeleton', value = '{SPINE_PAYLOAD}' }}, \
             {{ name = 'NoSuchComponent', value = '' }} }})"
        ),
    );
    assert!(
        error.contains("unknown component: NoSuchComponent"),
        "{error}"
    );

    let after = entity_count(&mut runtime);
    assert_eq!(before, after, "失败后不能留下半装配实体");
    assert_eq!(eval(&mut runtime, "return entity.find('HalfBaked')"), "nil");
    assert_eq!(eval(&mut runtime, "return entity.find_id('half-1')"), "nil");

    // 资源缺失（applier 中途失败）同样回滚。
    let error = eval_err(
        &mut runtime,
        &spine_spawn_call(
            "MissingAsset",
            "missing-1",
            &SPINE_PAYLOAD.replace("spineboy.spine", "missing.spine"),
        ),
    );
    assert!(error.contains("SpineSkeleton"), "{error}");
    let after_asset = entity_count(&mut runtime);
    assert_eq!(before, after_asset, "资源缺失失败后也不能留下实体");
    assert_eq!(
        eval(&mut runtime, "return entity.find('MissingAsset')"),
        "nil"
    );
}

/// 未知组件、非法载荷均报 api_error，且不破坏实体上原有的组件。
#[test]
fn set_component_reports_unknown_and_invalid_without_damaging_existing_state() {
    let mut runtime = boot("api_spine");
    let hero = eval(&mut runtime, "return entity.find('Hero')");

    let error = eval_err(
        &mut runtime,
        &format!("return entity.set_component({hero}, 'NoSuchComponent', 'x')"),
    );
    assert!(
        error.contains("unknown component: NoSuchComponent"),
        "{error}"
    );

    let bad_payload = SPINE_PAYLOAD.replace("spineboy.spine", "missing.spine");
    let error = eval_err(
        &mut runtime,
        &format!("return entity.set_component({hero}, 'SpineSkeleton', '{bad_payload}')"),
    );
    assert!(error.contains("SpineSkeleton"), "{error}");

    assert!(
        with_entity(&mut runtime, &hero, |world, id| {
            world.has::<rustlua_spine::SpinePlayer>(id).unwrap()
        }),
        "装配失败不得破坏 Hero 上已有的 SpinePlayer"
    );
}

/// 已登记 remover 的组件可 remove_component；未登记者明确报错，不静默成功。
#[test]
fn set_component_and_remove_component_roundtrip() {
    let mut runtime = boot("api_spine");
    let hero = eval(&mut runtime, "return entity.find('Hero')");

    eval(
        &mut runtime,
        &format!("return entity.set_component({hero}, 'Visibility', 'layers=0b1010')"),
    );
    assert_eq!(
        with_entity(&mut runtime, &hero, |world, id| {
            world.get::<Visibility>(id).unwrap().map(|v| v.layers)
        }),
        Some(0b1010)
    );
    eval(
        &mut runtime,
        &format!("return entity.remove_component({hero}, 'Visibility')"),
    );
    assert!(with_entity(&mut runtime, &hero, |world, id| {
        world.get::<Visibility>(id).unwrap().is_none()
    }));
    eval(
        &mut runtime,
        &format!("return entity.remove_component({hero}, 'SpineSkeleton')"),
    );
    assert!(with_entity(&mut runtime, &hero, |world, id| {
        world
            .get::<rustlua_spine::SpinePlayer>(id)
            .unwrap()
            .is_none()
    }));
    let error = eval_err(
        &mut runtime,
        &format!("return entity.remove_component({hero}, 'Collider')"),
    );
    assert!(
        error.contains("component has no runtime remover: Collider"),
        "{error}"
    );
}

/// G10：`set_active` / `set_visible` 真实改变渲染可见性，移除 `Active` 恢复默认激活。
#[test]
fn set_active_and_set_visible_control_render_visibility() {
    let mut runtime = boot("api_spine");
    let hero = eval(&mut runtime, "return entity.find('Hero')");
    let visible = |runtime: &mut RuntimeScene| {
        with_entity(runtime, &hero, |world, id| {
            entity_visible_in(world, id, 0x1)
        })
    };
    assert!(visible(&mut runtime), "默认应可见");

    eval(
        &mut runtime,
        &format!("return entity.set_active({hero}, false)"),
    );
    assert!(
        with_entity(&mut runtime, &hero, |world, id| {
            !Active::is_active(world, id)
        }),
        "Active=false 应写入 ECS"
    );
    assert!(!visible(&mut runtime), "Active=false 应从渲染提取中隐藏");

    eval(
        &mut runtime,
        &format!("return entity.set_visible({hero}, true)"),
    );
    assert!(visible(&mut runtime), "set_visible(true) 应恢复可见");

    eval(
        &mut runtime,
        &format!("return entity.set_active({hero}, false)"),
    );
    eval(
        &mut runtime,
        &format!("return entity.remove_component({hero}, 'Active')"),
    );
    assert!(visible(&mut runtime), "移除 Active 应恢复默认激活");
}
