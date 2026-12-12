use super::*;

/// 每实体脚本的容错：某个实体的 `on_update` 报错只跳过**它自己**，另一个实体照常更新——
/// 按实体（而不是按文件）分预算就是为了这一点。
#[test]
fn entity_hook_errors_are_contained_per_entity() {
    let root = std::env::temp_dir().join(format!("rustlua-entity-guard-{}", std::process::id()));
    let scripts = root.join("scripts");
    fs::create_dir_all(&scripts).unwrap();
    fs::write(
        scripts.join("broken.lua"),
        "function on_update(id, dt) error('entity boom') end\n",
    )
    .unwrap();
    fs::write(
        scripts.join("healthy.lua"),
        "function on_update(id, dt)\n\
           local t = transform.get(id)\n\
           transform.set(id, t.x + 10 * dt, t.y)\n\
         end\n",
    )
    .unwrap();

    let mut scene = rustlua_scene::scene::Scene::new("entity-guard");
    let broken = rustlua_scene::scene::SceneEntityId(1);
    let healthy = rustlua_scene::scene::SceneEntityId(2);
    for id in [broken, healthy] {
        scene.add_entity(id, "Walker", None).unwrap();
        scene.entities.get_mut(&id).unwrap().components.insert(
            "Transform".into(),
            "position=0,0,0;rotation=0,0,0,1;scale=1,1,1".into(),
        );
    }
    scene
        .entities
        .get_mut(&broken)
        .unwrap()
        .components
        .insert("Script".into(), "file=scripts/broken.lua".into());
    scene
        .entities
        .get_mut(&healthy)
        .unwrap()
        .components
        .insert("Script".into(), "file=scripts/healthy.lua".into());

    let mut runtime = LuaRuntime::with_installers(rustlua_gameplay::input_lua::registry()).unwrap();
    runtime.set_project_root(root.clone());
    runtime.instantiate_scene(&scene).unwrap();

    // 严格档（默认）：首个报错的实体即上报，是否继续由调用方决定。
    assert!(
        runtime.call_entity_scripts(0.5).is_err(),
        "严格档必须上报实体钩子错误"
    );

    // 容错档：错误记账，循环继续——**后面的实体照样被调用**。
    runtime.set_error_policy(ScriptErrorPolicy::Contain);
    let called = runtime
        .call_entity_scripts(0.5)
        .expect("容错档下实体钩子错误不得上报");
    assert_eq!(called, 2, "两个实体都应被调用（含报错的那个）");
    assert_eq!(runtime.script_error_total(), 1, "错误必须被记账");

    // 观察点是"另一个实体的位置真的动了"，而不是"函数被调了"。
    let healthy_id = *runtime
        .state
        .borrow()
        .entity_state
        .with(|entities| entities.scene_entities.clone())
        .get(&healthy)
        .expect("健康实体的运行时实体");
    {
        let state = runtime.state.borrow();
        let world_guard = state.world().expect("world handle");
        let transform = world_guard
            .get::<Transform>(healthy_id)
            .unwrap()
            .expect("健康实体有 Transform");
        assert!(
            (transform.position.x - 5.0).abs() < 1e-4,
            "报错实体之后的实体仍应被推进（10*dt，dt=0.5）：实际 {}",
            transform.position.x
        );
    }

    let _ = fs::remove_dir_all(root);
}

/// docs/54 §4.1：场景声明的**每实体脚本**在加载期读入、`on_spawn` 一次、每步 `on_update`
/// 一次，并且能改自己那个实体。判据要的是"脚本归属真的下放到实体"，所以断言的是**实体位置**
/// 而不是"脚本被调用了"。
#[test]
fn entity_script_component_drives_its_own_entity() {
    let root = std::env::temp_dir().join(format!("rustlua-entity-script-{}", std::process::id()));
    let scripts = root.join("scripts");
    fs::create_dir_all(&scripts).unwrap();
    fs::write(
        scripts.join("patrol.lua"),
        "spawned = {}\n\
         function on_spawn(id) spawned[id] = true end\n\
         function on_update(id, dt)\n\
           local t = transform.get(id)\n\
           transform.set(id, t.x + 10 * dt, t.y)\n\
           speed_seen = dt\n\
         end\n",
    )
    .unwrap();

    let mut scene = rustlua_scene::scene::Scene::new("entity-script");
    let walker = rustlua_scene::scene::SceneEntityId(1);
    let idle = rustlua_scene::scene::SceneEntityId(2);
    scene.add_entity(walker, "Walker", None).unwrap();
    scene.add_entity(idle, "Idle", None).unwrap();
    for id in [walker, idle] {
        scene.entities.get_mut(&id).unwrap().components.insert(
            "Transform".into(),
            "position=0,0,0;rotation=0,0,0,1;scale=1,1,1".into(),
        );
    }
    scene
        .entities
        .get_mut(&walker)
        .unwrap()
        .components
        .insert("Script".into(), "file=scripts/patrol.lua".into());
    // 停用的脚本组件：既不加载也不调用。
    scene.entities.get_mut(&idle).unwrap().components.insert(
        "Script".into(),
        "file=scripts/missing.lua;enabled=false".into(),
    );

    let mut runtime = LuaRuntime::with_installers(rustlua_gameplay::input_lua::registry()).unwrap();
    runtime.set_project_root(root.clone());
    assert_eq!(
        runtime.instantiate_scene(&scene).unwrap(),
        2,
        "两个实体都实例化了"
    );
    assert_eq!(
        runtime.entity_script_files(),
        vec!["scripts/patrol.lua".to_owned()],
        "只应加载启用的那个脚本；enabled=false 的不许被读（否则文件不存在就会误报）"
    );

    // 每次 `call_entity_scripts` 只驱动声明了脚本的那个实体。
    let called = runtime.call_entity_scripts(0.5).unwrap();
    assert_eq!(called, 1, "只有 Walker 有启用脚本");
    let walker_id = *runtime
        .state
        .borrow()
        .entity_state
        .with(|entities| entities.scene_entities.clone())
        .get(&walker)
        .expect("Walker 的运行时实体");
    let idle_id = *runtime
        .state
        .borrow()
        .entity_state
        .with(|entities| entities.scene_entities.clone())
        .get(&idle)
        .expect("Idle 的运行时实体");
    runtime.call_entity_scripts(0.5).unwrap();
    {
        let state = runtime.state.borrow();
        let world_guard = state.world().expect("world handle");
        let walker_transform = world_guard
            .get::<Transform>(walker_id)
            .unwrap()
            .expect("Walker 有 Transform");
        assert!(
            (walker_transform.position.x - 10.0).abs() < 1e-4,
            "脚本应把实体移动 10*dt*2 次：实际 {}",
            walker_transform.position.x
        );
        let world_guard = state.world().expect("world handle");
        let idle_transform = world_guard
            .get::<Transform>(idle_id)
            .unwrap()
            .expect("Idle 有 Transform");
        assert_eq!(idle_transform.position.x, 0.0, "停用的脚本不该动实体");
    }

    // 热重载：文件没变 → 0；改过 → 1，且重载后仍能继续驱动。
    assert_eq!(
        runtime.reload_entity_scripts().unwrap(),
        0,
        "未改动不该重载"
    );
    fs::write(
        scripts.join("patrol.lua"),
        "function on_update(id, dt)\n\
           local t = transform.get(id)\n\
           transform.set(id, t.x + 100 * dt, t.y)\n\
         end\n",
    )
    .unwrap();
    assert_eq!(
        runtime.reload_entity_scripts().unwrap(),
        1,
        "改动后应重载一次"
    );
    runtime.call_entity_scripts(0.5).unwrap();
    {
        let state = runtime.state.borrow();
        let world_guard = state.world().expect("world handle");
        let walker_transform = world_guard
            .get::<Transform>(walker_id)
            .unwrap()
            .expect("Walker 有 Transform");
        assert!(
            (walker_transform.position.x - 60.0).abs() < 1e-4,
            "重载后应走新逻辑（+100*0.5）：实际 {}",
            walker_transform.position.x
        );
    }
    let _ = fs::remove_dir_all(&root);
}

/// 回归：切场景会替换 World 并从 `(0, 1)` 重新发号。旧世界的 `on_spawn` 记录与错误预算
/// 不能泄漏到同槽位的新实体，否则新场景的脚本不会初始化，或继续沿用旧场景的停用结论。
#[test]
fn scene_transition_rearms_entity_spawn_for_reused_slots() {
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!(
        "rustlua-entity-scene-transition-{}-{nonce}",
        std::process::id()
    ));
    let scripts = root.join("scripts");
    let scenes = root.join("scenes");
    fs::create_dir_all(&scripts).unwrap();
    fs::create_dir_all(&scenes).unwrap();
    fs::write(
        scripts.join("probe.lua"),
        "spawn_count = 0\nfunction on_spawn(id) spawn_count = spawn_count + 1 end\n",
    )
    .unwrap();

    let make_scene = |name: &str| {
        let mut scene = rustlua_scene::scene::Scene::new(name);
        let id = rustlua_scene::scene::SceneEntityId(1);
        scene.add_entity(id, "Walker", None).unwrap();
        scene
            .entities
            .get_mut(&id)
            .unwrap()
            .components
            .insert("Script".into(), "file=scripts/probe.lua".into());
        scene
    };
    let first = make_scene("first");
    let second = make_scene("second");
    first.save(scenes.join("first.scene")).unwrap();
    second.save(scenes.join("second.scene")).unwrap();

    let mut runtime = LuaRuntime::with_installers(rustlua_gameplay::input_lua::registry()).unwrap();
    runtime.set_project_root(root.clone());
    runtime.set_scene_compiler(|scene| {
        rustlua_scene::typed_scene::TypedScene::compile_v2(scene)
            .map_err(|diagnostics| format!("{} diagnostics", diagnostics.len()))
    });
    runtime.instantiate_scene(&first).unwrap();
    assert_eq!(runtime.call_entity_scripts(0.0).unwrap(), 1);

    let runtime_entity = |runtime: &LuaRuntime| {
        *runtime
            .state
            .borrow()
            .entity_state
            .with(|entities| entities.scene_entities.clone())
            .get(&rustlua_scene::scene::SceneEntityId(1))
            .expect("Walker 的运行时实体")
    };
    let first_id = runtime_entity(&runtime);
    runtime.guard.borrow_mut().set_error_limit(1);
    let _ = runtime
        .guard
        .borrow_mut()
        .record_error(BudgetSlot::Entity(first_id, EntityHook::Update));
    assert!(
        runtime
            .guard
            .borrow()
            .is_disabled(BudgetSlot::Entity(first_id, EntityHook::Update)),
        "先制造一条旧实体的停用预算"
    );

    runtime.state.borrow_mut().scene_pending_load = Some("second".to_owned());
    runtime.process_scene_transition().unwrap();
    let second_id = runtime_entity(&runtime);
    assert_eq!(first_id, second_id, "夹具必须复用同一个实体句柄槽位");
    assert!(
        !runtime
            .guard
            .borrow()
            .is_disabled(BudgetSlot::Entity(second_id, EntityHook::Update)),
        "新实体不能继承旧实体的停用预算"
    );
    assert_eq!(
        runtime.call_entity_scripts(0.0).unwrap(),
        1,
        "新场景同槽位实体必须重新 on_spawn"
    );
    let spawn_count: u64 = runtime
        .entity_scripts
        .get("scripts/probe.lua")
        .expect("实体脚本已加载")
        .lua
        .globals()
        .get("spawn_count")
        .expect("读取 spawn_count");
    assert_eq!(spawn_count, 2, "两个场景应各触发一次 on_spawn");

    let _ = fs::remove_dir_all(root);
}

#[test]
fn failed_scene_compile_keeps_the_current_world_alive() {
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!(
        "rustlua-scene-compile-atomic-{}-{nonce}",
        std::process::id()
    ));
    fs::create_dir_all(root.join("scenes")).unwrap();
    let mut next = rustlua_scene::scene::Scene::new("next");
    next.add_entity(rustlua_scene::scene::SceneEntityId(2), "Next", None)
        .unwrap();
    next.save(root.join("scenes/next.scene")).unwrap();

    let mut current = rustlua_scene::scene::Scene::new("current");
    current
        .add_entity(rustlua_scene::scene::SceneEntityId(1), "Current", None)
        .unwrap();
    current
        .entities
        .get_mut(&rustlua_scene::scene::SceneEntityId(1))
        .unwrap()
        .components
        .insert(
            "Transform".into(),
            "position=1,2,0;rotation=0,0,0,1;scale=1,1,1".into(),
        );

    let mut runtime = LuaRuntime::with_installers(rustlua_gameplay::input_lua::registry()).unwrap();
    runtime.set_project_root(root.clone());
    runtime.instantiate_scene(&current).unwrap();
    let previous_id = runtime
        .with_world(|world| world.entities_with::<Transform>().into_iter().next())
        .expect("current scene entity exists");
    runtime.set_scene_compiler(|_| Err("intentional compile rejection".to_owned()));
    runtime.state.borrow_mut().scene_pending_load = Some("next".to_owned());

    let result = runtime.process_scene_transition();
    assert!(
        result.is_err(),
        "typed compile failure must reject scene transition"
    );
    assert!(
        runtime.with_world(|world| world.is_alive(previous_id)),
        "compile failure must leave the previous ECS world intact"
    );

    let _ = fs::remove_dir_all(root);
}

/// 实体真正从世界消失时必须调用一次 `on_despawn(id)`，不能只剪掉脚本请求缓存。
#[test]
fn entity_script_despawn_calls_on_despawn_once() {
    let root = std::env::temp_dir().join(format!("rustlua-entity-despawn-{}", std::process::id()));
    let scripts = root.join("scripts");
    fs::create_dir_all(&scripts).unwrap();
    fs::write(
        scripts.join("probe.lua"),
        "despawned = {}\n\
         function on_spawn(id) spawn_count = (spawn_count or 0) + 1 end\n\
         function on_despawn(id) despawned[id] = true end\n",
    )
    .unwrap();

    let mut scene = rustlua_scene::scene::Scene::new("entity-despawn");
    let id = rustlua_scene::scene::SceneEntityId(1);
    scene.add_entity(id, "Probe", None).unwrap();
    scene.entities.get_mut(&id).unwrap().components.insert(
        "Transform".into(),
        "position=0,0,0;rotation=0,0,0,1;scale=1,1,1".into(),
    );
    scene
        .entities
        .get_mut(&id)
        .unwrap()
        .components
        .insert("Script".into(), "file=scripts/probe.lua".into());

    let mut runtime = LuaRuntime::with_installers(rustlua_gameplay::input_lua::registry()).unwrap();
    runtime.set_project_root(root.clone());
    runtime.instantiate_scene(&scene).unwrap();
    runtime.call_entity_scripts(0.016).unwrap();

    let entity_id = runtime
        .with_world(|world| {
            world
                .entities_with::<rustlua_ecs::transform::Transform>()
                .first()
                .copied()
        })
        .expect("脚本实体存在");
    runtime.with_world_mut(|world| world.despawn(entity_id).expect("销毁脚本实体"));
    runtime.call_entity_scripts(0.016).unwrap();

    let despawned_table: mlua::Table = runtime
        .entity_scripts
        .get("scripts/probe.lua")
        .expect("实体脚本已加载")
        .lua
        .globals()
        .get("despawned")
        .expect("读取 despawned 表");
    let despawned: bool = despawned_table
        .get(crate::script::values::entity_lua_id(entity_id))
        .unwrap_or(false);
    assert!(despawned, "on_despawn 应收到被销毁实体的 Lua句柄");

    let _ = fs::remove_dir_all(root);
}

/// 脚本文件不存在必须**在加载期报错**（而不是悄悄少跑一个脚本）：这是"场景声明了脚本"
/// 与"脚本真的在跑"之间唯一的防线。
#[test]
fn entity_script_reports_missing_files_and_missing_project_root() {
    let root =
        std::env::temp_dir().join(format!("rustlua-entity-script-miss-{}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    let mut scene = rustlua_scene::scene::Scene::new("entity-script-missing");
    let id = rustlua_scene::scene::SceneEntityId(1);
    scene.add_entity(id, "Walker", None).unwrap();
    scene
        .entities
        .get_mut(&id)
        .unwrap()
        .components
        .insert("Script".into(), "file=scripts/nope.lua".into());

    // 没有工程根：明确报错，而不是"脚本没跑"。
    let mut bare = LuaRuntime::with_installers(rustlua_gameplay::input_lua::registry()).unwrap();
    let error = bare
        .instantiate_scene(&scene)
        .expect_err("没有工程根时应报错");
    assert!(
        error.to_string().contains("project root"),
        "错误信息应指向工程根：{error}"
    );

    // 有工程根但文件不存在：同样是加载期错误。
    let mut runtime = LuaRuntime::with_installers(rustlua_gameplay::input_lua::registry()).unwrap();
    runtime.set_project_root(root.clone());
    let error = runtime
        .instantiate_scene(&scene)
        .expect_err("文件不存在时应报错");
    assert!(
        error.to_string().contains("nope.lua"),
        "错误信息应点名缺失的脚本：{error}"
    );
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn project_script_can_require_sibling_lua_modules() {
    let root = std::env::temp_dir().join(format!("rustlua-module-{}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    fs::write(
        root.join("helper.lua"),
        "local M = {}\nfunction M.answer() return 42 end\nreturn M\n",
    )
    .unwrap();
    let main = root.join("main.lua");
    fs::write(
        &main,
        "local h = require('helper')\nassert(h.answer() == 42)\nfunction update() return 'ok' end\n",
    )
    .unwrap();

    let mut runtime = LuaRuntime::with_installers(rustlua_gameplay::input_lua::registry()).unwrap();
    runtime.execute_project_script(&main).unwrap();
    assert_eq!(runtime.call_update().unwrap(), "ok");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn encrypted_project_and_modules_load_via_decode_and_require() {
    let root = std::env::temp_dir().join(format!("rustlua-enc-module-{}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    // 用发布包格式（压缩+加密）写模块与主脚本。
    let helper_src = "local M = {}\nfunction M.answer() return 7 end\nreturn M\n".as_bytes();
    fs::write(
        root.join("helper.lua"),
        rustlua_infra::pack::encode(helper_src, true, true),
    )
    .unwrap();
    let main = root.join("main.lua");
    let main_src = "local h = require('helper')\nassert(h.answer() == 7)\nfunction update() return 'enc-ok' end\n";
    fs::write(
        &main,
        rustlua_infra::pack::encode(main_src.as_bytes(), true, true),
    )
    .unwrap();

    let mut runtime = LuaRuntime::with_installers(rustlua_gameplay::input_lua::registry()).unwrap();
    runtime.execute_project_script(&main).unwrap();
    assert_eq!(runtime.call_update().unwrap(), "enc-ok");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn hot_reload_detects_changes_and_keeps_old_vm_on_failure() {
    let path = script("function update() return 'v1' end");
    let mut runtime = LuaRuntime::with_installers(rustlua_gameplay::input_lua::registry()).unwrap();
    runtime.execute_project_script(&path).unwrap();
    assert_eq!(runtime.call_update().unwrap(), "v1");
    assert_eq!(
        runtime.reload_if_changed().unwrap(),
        ReloadStatus::Unchanged
    );
    fs::write(&path, "function update() return 'v2' end").unwrap();
    assert_eq!(runtime.reload_if_changed().unwrap(), ReloadStatus::Reloaded);
    assert_eq!(runtime.call_update().unwrap(), "v2");
    fs::write(&path, "function update(").unwrap();
    assert!(runtime.reload_if_changed().is_err());
    assert_eq!(runtime.call_update().unwrap(), "v2");
    let _ = fs::remove_file(path);
}
#[test]
fn hot_reload_calls_lifecycle_callbacks() {
    let path = script(
        "function on_create() end; function on_destroy() end; function update() return 'v1' end",
    );
    let mut runtime = LuaRuntime::with_installers(rustlua_gameplay::input_lua::registry()).unwrap();
    runtime.execute_project_script(&path).unwrap();
    fs::write(
        &path,
        "function on_create() end; function on_destroy() end; function update() return 'v2' end",
    )
    .unwrap();
    runtime.reload_if_changed().unwrap();
    assert_eq!(runtime.call_update().unwrap(), "v2");
    let _ = fs::remove_file(path);
}
/// M92-03 阶段 3：实体脚本重载必须**跨文件原子**。
///
/// 旧实现边编译边替换：第二个文件语法错时第一个已经换新，实体就处在"一个用新剧本、
/// 一个用旧剧本"的半初始化状态。这条用两个文件 + 第二个故意写坏，断言第一个**行为仍是旧版**
/// （判据是实体位置增量，不是"函数被调了"）。
#[test]
fn entity_script_reload_is_atomic_across_files() {
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!(
        "rustlua-entity-reload-atomic-{}-{nonce}",
        std::process::id()
    ));
    let scripts = root.join("scripts");
    fs::create_dir_all(&scripts).unwrap();
    let step_script = |step: f32| {
        format!(
            "function on_update(id, dt)\n\
               local t = transform.get(id)\n\
               transform.set(id, t.x + {step} * dt, t.y)\n\
             end\n"
        )
    };
    fs::write(scripts.join("a.lua"), step_script(1.0)).unwrap();
    fs::write(scripts.join("b.lua"), step_script(2.0)).unwrap();

    let mut scene = rustlua_scene::scene::Scene::new("atomic");
    let a = rustlua_scene::scene::SceneEntityId(1);
    let b = rustlua_scene::scene::SceneEntityId(2);
    for id in [a, b] {
        scene.add_entity(id, "Walker", None).unwrap();
        scene.entities.get_mut(&id).unwrap().components.insert(
            "Transform".into(),
            "position=0,0,0;rotation=0,0,0,1;scale=1,1,1".into(),
        );
    }
    scene
        .entities
        .get_mut(&a)
        .unwrap()
        .components
        .insert("Script".into(), "file=scripts/a.lua".into());
    scene
        .entities
        .get_mut(&b)
        .unwrap()
        .components
        .insert("Script".into(), "file=scripts/b.lua".into());

    let mut runtime = LuaRuntime::with_installers(rustlua_gameplay::input_lua::registry()).unwrap();
    runtime.set_project_root(root.clone());
    runtime.instantiate_scene(&scene).unwrap();
    runtime.call_entity_scripts(1.0).unwrap();

    let position_x = |runtime: &LuaRuntime, entity: rustlua_scene::scene::SceneEntityId| {
        let runtime_entity = *runtime
            .state
            .borrow()
            .entity_state
            .with(|entities| entities.scene_entities.clone())
            .get(&entity)
            .expect("运行时实体");
        let state = runtime.state.borrow();
        let world = state.world().expect("world handle");
        world
            .get::<Transform>(runtime_entity)
            .unwrap()
            .expect("有 Transform")
            .position
            .x
    };
    assert!((position_x(&runtime, a) - 1.0).abs() < 1e-4);
    assert!((position_x(&runtime, b) - 2.0).abs() < 1e-4);

    // a 换成大步长、b 写坏：整批必须失败且**两个文件都不换**。
    fs::write(scripts.join("a.lua"), step_script(100.0)).unwrap();
    fs::write(scripts.join("b.lua"), "function on_update(").unwrap();
    assert!(
        runtime.reload_entity_scripts().is_err(),
        "有一个文件坏掉时整批重载必须失败"
    );
    runtime.call_entity_scripts(1.0).unwrap();
    assert!(
        (position_x(&runtime, a) - 2.0).abs() < 1e-4,
        "a 仍是旧版（+1/步）；若已换新应是 +100：实际 {}",
        position_x(&runtime, a)
    );
    assert!(
        (position_x(&runtime, b) - 4.0).abs() < 1e-4,
        "b 的旧 VM 必须保留（+2/步）：实际 {}",
        position_x(&runtime, b)
    );

    let _ = fs::remove_dir_all(root);
}

/// M92-03 阶段 2/3：热重载修好脚本后，该实体被旧代码拖停用的 `on_update` 必须解禁。
///
/// 只改实体脚本不会走 `reload_if_changed`（那条只 reset 工程级），旧实现因此存在
/// "文件改好了、回调仍被停用"的死角。
#[test]
fn reloading_an_entity_script_clears_its_hook_budget() {
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!(
        "rustlua-entity-reload-budget-{}-{nonce}",
        std::process::id()
    ));
    let scripts = root.join("scripts");
    fs::create_dir_all(&scripts).unwrap();
    fs::write(
        scripts.join("c.lua"),
        "function on_update(id, dt) error('boom') end\n",
    )
    .unwrap();

    let mut scene = rustlua_scene::scene::Scene::new("budget");
    let entity = rustlua_scene::scene::SceneEntityId(1);
    scene.add_entity(entity, "Walker", None).unwrap();
    scene.entities.get_mut(&entity).unwrap().components.insert(
        "Transform".into(),
        "position=0,0,0;rotation=0,0,0,1;scale=1,1,1".into(),
    );
    scene
        .entities
        .get_mut(&entity)
        .unwrap()
        .components
        .insert("Script".into(), "file=scripts/c.lua".into());

    let mut runtime = LuaRuntime::with_installers(rustlua_gameplay::input_lua::registry()).unwrap();
    runtime.set_project_root(root.clone());
    runtime.set_error_policy(ScriptErrorPolicy::Contain);
    runtime.set_callback_error_limit(1);
    runtime.instantiate_scene(&scene).unwrap();
    runtime.call_entity_scripts(0.5).unwrap();
    assert!(
        runtime
            .disabled_callbacks()
            .iter()
            .any(|key| key.starts_with("entity:")),
        "第一次报错应把该实体的 on_update 停用：{:?}",
        runtime.disabled_callbacks()
    );
    assert_eq!(
        runtime.call_entity_scripts(0.5).unwrap(),
        0,
        "停用后不再调用该实体"
    );

    // 文件改好并重载：停用必须解除，下一次调用真的进 Lua 并推进实体。
    fs::write(
        scripts.join("c.lua"),
        "function on_update(id, dt)\n\
           local t = transform.get(id)\n\
           transform.set(id, t.x + 10 * dt, t.y)\n\
         end\n",
    )
    .unwrap();
    assert_eq!(runtime.reload_entity_scripts().unwrap(), 1);
    assert!(
        runtime.disabled_callbacks().is_empty(),
        "重载应清掉该文件的实体预算：{:?}",
        runtime.disabled_callbacks()
    );
    assert_eq!(runtime.call_entity_scripts(0.5).unwrap(), 1);

    let _ = fs::remove_dir_all(root);
}

/// M92-03 阶段 2：切场景是"新一局"，**工程级**回调的停用预算也必须归零。
#[test]
fn scene_transition_resets_project_level_error_budget() {
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!(
        "rustlua-scene-budget-{}-{nonce}",
        std::process::id()
    ));
    fs::create_dir_all(root.join("scripts")).unwrap();
    fs::create_dir_all(root.join("scenes")).unwrap();
    fs::write(
        root.join("scripts/main.lua"),
        "function update() error('boom') end\n",
    )
    .unwrap();
    rustlua_scene::scene::Scene::new("first")
        .save(root.join("scenes/first.scene"))
        .unwrap();
    rustlua_scene::scene::Scene::new("second")
        .save(root.join("scenes/second.scene"))
        .unwrap();

    let mut runtime = LuaRuntime::with_installers(rustlua_gameplay::input_lua::registry()).unwrap();
    runtime.set_project_root(root.clone());
    runtime.set_error_policy(ScriptErrorPolicy::Contain);
    runtime.set_callback_error_limit(1);
    runtime
        .execute_project_script(&root.join("scripts/main.lua"))
        .unwrap();
    runtime.call_update().unwrap();
    assert!(
        runtime
            .disabled_callbacks()
            .iter()
            .any(|key| key == "update()"),
        "工程级 update() 应先被停用：{:?}",
        runtime.disabled_callbacks()
    );
    runtime.state.borrow_mut().scene_pending_load = Some("second".to_owned());
    runtime.process_scene_transition().unwrap();
    assert!(
        runtime.disabled_callbacks().is_empty(),
        "切场景应清空停用表（含工程级）：{:?}",
        runtime.disabled_callbacks()
    );
    // `reset()` 连计数一起清零（新一局从零开始）；随后再报一次错应重新记到 1。
    assert_eq!(runtime.script_error_total(), 0, "切场景应把错误计数清零");
    runtime.call_update().unwrap();
    assert_eq!(
        runtime.script_error_total(),
        1,
        "切场景后 update() 必须重新进 Lua（再次报错 → 计数 1）"
    );

    let _ = fs::remove_dir_all(root);
}
/// M92-03 阶段 2：切场景要**离开旧场景**（项目级 `on_destroy`）并在新场景重新 `on_create`。
#[test]
fn scene_transition_calls_project_on_destroy_then_on_create() {
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!(
        "rustlua-scene-destroy-{}-{nonce}",
        std::process::id()
    ));
    fs::create_dir_all(root.join("scripts")).unwrap();
    fs::create_dir_all(root.join("scenes")).unwrap();
    let main = root.join("scripts/main.lua");
    fs::write(
        &main,
        "created = 0\n\
         destroyed = 0\n\
         function on_create() created = created + 1 end\n\
         function on_destroy() destroyed = destroyed + 1 end\n\
         function update() end\n",
    )
    .unwrap();
    rustlua_scene::scene::Scene::new("first")
        .save(root.join("scenes/first.scene"))
        .unwrap();
    rustlua_scene::scene::Scene::new("second")
        .save(root.join("scenes/second.scene"))
        .unwrap();

    let mut runtime = LuaRuntime::with_installers(rustlua_gameplay::input_lua::registry()).unwrap();
    runtime.set_project_root(root.clone());
    runtime.set_scene_compiler(|scene| {
        rustlua_scene::typed_scene::TypedScene::compile_v2(scene)
            .map_err(|diagnostics| format!("{} diagnostics", diagnostics.len()))
    });
    runtime.execute_project_script(&main).unwrap();
    let global =
        |runtime: &LuaRuntime, name: &str| -> i64 { runtime.lua.globals().get(name).unwrap() };
    assert_eq!(global(&runtime, "created"), 1);
    assert_eq!(global(&runtime, "destroyed"), 0);

    runtime.state.borrow_mut().scene_pending_load = Some("second".to_owned());
    runtime.process_scene_transition().unwrap();

    assert_eq!(
        global(&runtime, "destroyed"),
        1,
        "离开旧场景必须调用一次 on_destroy"
    );
    assert_eq!(
        global(&runtime, "created"),
        2,
        "新场景必须再跑一次 on_create"
    );

    let _ = fs::remove_dir_all(root);
}

/// `on_destroy` 报错不得阻断切场景（收尾代码坏掉不该把玩家卡在旧场景）。
#[test]
fn a_broken_on_destroy_still_switches_the_scene() {
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!(
        "rustlua-scene-destroy-bad-{}-{nonce}",
        std::process::id()
    ));
    fs::create_dir_all(root.join("scripts")).unwrap();
    fs::create_dir_all(root.join("scenes")).unwrap();
    let main = root.join("scripts/main.lua");
    fs::write(
        &main,
        "function on_destroy() error('teardown boom') end\n\
         function update() end\n",
    )
    .unwrap();
    rustlua_scene::scene::Scene::new("first")
        .save(root.join("scenes/first.scene"))
        .unwrap();
    rustlua_scene::scene::Scene::new("second")
        .save(root.join("scenes/second.scene"))
        .unwrap();

    let mut runtime = LuaRuntime::with_installers(rustlua_gameplay::input_lua::registry()).unwrap();
    runtime.set_project_root(root.clone());
    runtime.set_scene_compiler(|scene| {
        rustlua_scene::typed_scene::TypedScene::compile_v2(scene)
            .map_err(|diagnostics| format!("{} diagnostics", diagnostics.len()))
    });
    runtime.execute_project_script(&main).unwrap();
    runtime.state.borrow_mut().scene_pending_load = Some("second".to_owned());

    runtime
        .process_scene_transition()
        .expect("on_destroy 失败不得让切场景失败");
    assert_eq!(
        runtime.state.borrow().scene.as_deref(),
        Some("second"),
        "场景必须真的切过去"
    );

    let _ = fs::remove_dir_all(root);
}

/// M92-03 阶段 2：编辑器 Play 暂停/恢复要能通知脚本（可选 `on_pause` / `on_resume`）。
#[test]
fn pause_and_resume_hooks_fire_only_when_defined() {
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!(
        "rustlua-pause-hooks-{}-{nonce}",
        std::process::id()
    ));
    fs::create_dir_all(root.join("scripts")).unwrap();
    let main = root.join("scripts/main.lua");
    fs::write(
        &main,
        "paused = 0\n\
         resumed = 0\n\
         function on_pause() paused = paused + 1 end\n\
         function on_resume() resumed = resumed + 1 end\n\
         function update() end\n",
    )
    .unwrap();

    let mut runtime = LuaRuntime::with_installers(rustlua_gameplay::input_lua::registry()).unwrap();
    runtime.set_project_root(root.clone());
    runtime.execute_project_script(&main).unwrap();
    runtime.notify_pause(true).unwrap();
    runtime.notify_pause(true).unwrap();
    runtime.notify_pause(false).unwrap();
    let global =
        |runtime: &LuaRuntime, name: &str| -> i64 { runtime.lua.globals().get(name).unwrap() };
    assert_eq!(global(&runtime, "paused"), 2);
    assert_eq!(global(&runtime, "resumed"), 1);

    // 没定义这两个回调的脚本：notify 是 no-op，不报错。
    fs::write(&main, "function update() end\n").unwrap();
    let mut bare = LuaRuntime::with_installers(rustlua_gameplay::input_lua::registry()).unwrap();
    bare.set_project_root(root.clone());
    bare.execute_project_script(&main).unwrap();
    bare.notify_pause(true).unwrap();
    bare.notify_pause(false).unwrap();

    let _ = fs::remove_dir_all(root);
}
/// M92-03 阶段 3：重载的"状态迁移契约"= **组件里的状态保留、Lua 里的状态重建**。
///
/// 判据用实体的 `Transform.x`（组件状态）跨重载保留，同时新版 chunk 的字段默认值真的生效
/// —— 不是"旧全局变量被偷偷留着"（那会掩盖作者删掉的字段）。
#[test]
fn reload_keeps_component_state_and_applies_new_chunk_defaults() {
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!(
        "rustlua-reload-state-{}-{nonce}",
        std::process::id()
    ));
    let scripts = root.join("scripts");
    fs::create_dir_all(&scripts).unwrap();
    fs::write(
        scripts.join("mover.lua"),
        "speed = 2\n\
         function on_update(id, dt)\n\
           local t = transform.get(id)\n\
           transform.set(id, t.x + speed * dt, t.y)\n\
         end\n",
    )
    .unwrap();

    let mut scene = rustlua_scene::scene::Scene::new("reload-state");
    let entity = rustlua_scene::scene::SceneEntityId(1);
    scene.add_entity(entity, "Walker", None).unwrap();
    scene.entities.get_mut(&entity).unwrap().components.insert(
        "Transform".into(),
        "position=0,0,0;rotation=0,0,0,1;scale=1,1,1".into(),
    );
    scene
        .entities
        .get_mut(&entity)
        .unwrap()
        .components
        .insert("Script".into(), "file=scripts/mover.lua".into());

    let mut runtime = LuaRuntime::with_installers(rustlua_gameplay::input_lua::registry()).unwrap();
    runtime.set_project_root(root.clone());
    runtime.instantiate_scene(&scene).unwrap();
    runtime.call_entity_scripts(1.0).unwrap();
    let position_x = |runtime: &LuaRuntime| {
        let runtime_entity = *runtime
            .state
            .borrow()
            .entity_state
            .with(|entities| entities.scene_entities.clone())
            .get(&entity)
            .expect("运行时实体");
        let state = runtime.state.borrow();
        let world = state.world().expect("world handle");
        world
            .get::<Transform>(runtime_entity)
            .unwrap()
            .expect("有 Transform")
            .position
            .x
    };
    assert!((position_x(&runtime) - 2.0).abs() < 1e-4, "v1：2/秒");

    // v2：改默认值并新增字段；组件里的 x 必须保留（2），新默认值必须生效（5+1=6）。
    fs::write(
        scripts.join("mover.lua"),
        "speed = 5\n\
         accel = 1\n\
         function on_update(id, dt)\n\
           local t = transform.get(id)\n\
           transform.set(id, t.x + (speed + accel) * dt, t.y)\n\
         end\n",
    )
    .unwrap();
    assert_eq!(runtime.reload_entity_scripts().unwrap(), 1);
    runtime.call_entity_scripts(1.0).unwrap();
    assert!(
        (position_x(&runtime) - 8.0).abs() < 1e-4,
        "组件状态保留（2）+ 新 chunk 默认值（6/秒）：实际 {}",
        position_x(&runtime)
    );

    // 反向证明：Lua 全局不迁移。v3 删掉 `accel` 再重载，若旧全局还被留着，这里会继续 +6
    // 而不是掉到 +5。
    fs::write(
        scripts.join("mover.lua"),
        "speed = 5\n\
         function on_update(id, dt)\n\
           local t = transform.get(id)\n\
           transform.set(id, t.x + speed * dt, t.y)\n\
         end\n",
    )
    .unwrap();
    assert_eq!(runtime.reload_entity_scripts().unwrap(), 1);
    runtime.call_entity_scripts(1.0).unwrap();
    assert!(
        (position_x(&runtime) - 13.0).abs() < 1e-4,
        "旧全局不得残留（8 + 5）：实际 {}",
        position_x(&runtime)
    );

    let _ = fs::remove_dir_all(root);
}
/// M92-03 阶段 2：`Script.enabled=false` 是**挂起**（保留实例、停 update、调 `on_disable`），
/// 恢复只调 `on_enable`、**不重跑** `on_spawn`。
#[test]
fn disabling_an_entity_script_pauses_without_respawning() {
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!(
        "rustlua-entity-toggle-{}-{nonce}",
        std::process::id()
    ));
    let scripts = root.join("scripts");
    fs::create_dir_all(&scripts).unwrap();
    fs::write(
        scripts.join("toggle.lua"),
        "spawn_count = 0\n\
         disable_count = 0\n\
         enable_count = 0\n\
         function on_spawn(id) spawn_count = spawn_count + 1 end\n\
         function on_disable(id) disable_count = disable_count + 1 end\n\
         function on_enable(id) enable_count = enable_count + 1 end\n\
         function on_update(id, dt)\n\
           local t = transform.get(id)\n\
           transform.set(id, t.x + 10 * dt, t.y)\n\
         end\n",
    )
    .unwrap();

    let mut scene = rustlua_scene::scene::Scene::new("toggle");
    let entity = rustlua_scene::scene::SceneEntityId(1);
    scene.add_entity(entity, "Walker", None).unwrap();
    scene.entities.get_mut(&entity).unwrap().components.insert(
        "Transform".into(),
        "position=0,0,0;rotation=0,0,0,1;scale=1,1,1".into(),
    );
    scene
        .entities
        .get_mut(&entity)
        .unwrap()
        .components
        .insert("Script".into(), "file=scripts/toggle.lua".into());

    let mut runtime = LuaRuntime::with_installers(rustlua_gameplay::input_lua::registry()).unwrap();
    runtime.set_project_root(root.clone());
    runtime.instantiate_scene(&scene).unwrap();
    runtime.call_entity_scripts(1.0).unwrap();

    let runtime_entity = {
        let state = runtime.state.borrow();
        *state
            .entity_state
            .with(|entities| entities.scene_entities.clone())
            .get(&entity)
            .expect("运行时实体")
    };
    let position_x = |runtime: &LuaRuntime| {
        let state = runtime.state.borrow();
        let world = state.world().expect("world handle");
        world
            .get::<Transform>(runtime_entity)
            .unwrap()
            .expect("有 Transform")
            .position
            .x
    };
    let counter = |runtime: &LuaRuntime, name: &str| -> i64 {
        runtime
            .entity_scripts
            .get("scripts/toggle.lua")
            .expect("脚本已加载")
            .lua
            .globals()
            .get(name)
            .expect("计数器")
    };
    assert!((position_x(&runtime) - 10.0).abs() < 1e-4);
    assert_eq!(counter(&runtime, "spawn_count"), 1);

    let set_enabled = |runtime: &LuaRuntime, enabled: bool| {
        use crate::script::domain::ecs::entity_script::EntityScript;
        let state = runtime.state.borrow();
        let mut world = state.world_mut().expect("world handle");
        let mut script = world
            .get::<EntityScript>(runtime_entity)
            .expect("读 Script")
            .expect("有 Script")
            .clone();
        script.enabled = enabled;
        world.insert(runtime_entity, script).expect("写 Script");
    };

    set_enabled(&runtime, false);
    assert_eq!(
        runtime.call_entity_scripts(1.0).unwrap(),
        0,
        "挂起后不再调用 on_update"
    );
    assert!(
        (position_x(&runtime) - 10.0).abs() < 1e-4,
        "挂起期间实体不得被推进"
    );
    assert_eq!(counter(&runtime, "disable_count"), 1);
    assert_eq!(counter(&runtime, "spawn_count"), 1, "挂起不得销毁实例");
    assert_eq!(counter(&runtime, "enable_count"), 0);

    set_enabled(&runtime, true);
    assert_eq!(runtime.call_entity_scripts(1.0).unwrap(), 1);
    assert!((position_x(&runtime) - 20.0).abs() < 1e-4, "恢复后继续推进");
    assert_eq!(counter(&runtime, "enable_count"), 1);
    assert_eq!(
        counter(&runtime, "spawn_count"),
        1,
        "恢复只调 on_enable，不重跑 on_spawn"
    );

    let _ = fs::remove_dir_all(root);
}
/// M92-03 阶段 2：运行收尾幂等——实体 `on_despawn` + 工程级 `on_destroy` 各一次。
#[test]
fn shutdown_calls_despawn_and_destroy_once() {
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root =
        std::env::temp_dir().join(format!("rustlua-shutdown-{}-{nonce}", std::process::id()));
    fs::create_dir_all(root.join("scripts")).unwrap();
    let main = root.join("scripts/main.lua");
    fs::write(
        &main,
        "destroyed = 0\n\
         function on_destroy() destroyed = destroyed + 1 end\n\
         function update() end\n",
    )
    .unwrap();
    fs::write(
        root.join("scripts/e.lua"),
        "despawned = 0\n\
         function on_despawn(id) despawned = despawned + 1 end\n\
         function on_update(id, dt) end\n",
    )
    .unwrap();

    let mut scene = rustlua_scene::scene::Scene::new("shutdown");
    let entity = rustlua_scene::scene::SceneEntityId(1);
    scene.add_entity(entity, "Walker", None).unwrap();
    scene.entities.get_mut(&entity).unwrap().components.insert(
        "Transform".into(),
        "position=0,0,0;rotation=0,0,0,1;scale=1,1,1".into(),
    );
    scene
        .entities
        .get_mut(&entity)
        .unwrap()
        .components
        .insert("Script".into(), "file=scripts/e.lua".into());

    let mut runtime = LuaRuntime::with_installers(rustlua_gameplay::input_lua::registry()).unwrap();
    runtime.set_project_root(root.clone());
    runtime.execute_project_script(&main).unwrap();
    runtime.instantiate_scene(&scene).unwrap();
    runtime.call_entity_scripts(0.0).unwrap();

    let destroyed =
        |runtime: &LuaRuntime| -> i64 { runtime.lua.globals().get("destroyed").unwrap() };
    let despawned = |runtime: &LuaRuntime| -> i64 {
        runtime
            .entity_scripts
            .get("scripts/e.lua")
            .expect("实体脚本已加载")
            .lua
            .globals()
            .get("despawned")
            .unwrap()
    };
    assert_eq!(destroyed(&runtime), 0);

    runtime.shutdown().unwrap();
    assert_eq!(destroyed(&runtime), 1, "退出时必须调用一次 on_destroy");
    assert_eq!(despawned(&runtime), 1, "存活实体必须收到 on_despawn");

    runtime.shutdown().unwrap();
    assert_eq!(destroyed(&runtime), 1, "shutdown 必须幂等");
    assert_eq!(despawned(&runtime), 1, "shutdown 必须幂等");

    let _ = fs::remove_dir_all(root);
}
/// M92-03 阶段 3：组合重载的预检——实体脚本写坏时，工程级 VM 也不许先换。
#[test]
fn preflight_keeps_every_vm_when_an_entity_script_is_broken() {
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!(
        "rustlua-reload-preflight-{}-{nonce}",
        std::process::id()
    ));
    fs::create_dir_all(root.join("scripts")).unwrap();
    let main = root.join("scripts/main.lua");
    fs::write(&main, "marker = 'v1'\nfunction update() end\n").unwrap();
    fs::write(
        root.join("scripts/e.lua"),
        "function on_update(id, dt) end\n",
    )
    .unwrap();

    let mut scene = rustlua_scene::scene::Scene::new("preflight");
    let entity = rustlua_scene::scene::SceneEntityId(1);
    scene.add_entity(entity, "Walker", None).unwrap();
    scene.entities.get_mut(&entity).unwrap().components.insert(
        "Transform".into(),
        "position=0,0,0;rotation=0,0,0,1;scale=1,1,1".into(),
    );
    scene
        .entities
        .get_mut(&entity)
        .unwrap()
        .components
        .insert("Script".into(), "file=scripts/e.lua".into());

    let mut runtime = LuaRuntime::with_installers(rustlua_gameplay::input_lua::registry()).unwrap();
    runtime.set_project_root(root.clone());
    runtime.execute_project_script(&main).unwrap();
    runtime.instantiate_scene(&scene).unwrap();
    runtime.call_entity_scripts(0.0).unwrap();

    // 工程脚本改 v2 + 实体脚本写坏：预检必须失败，且工程级 VM 仍是 v1。
    fs::write(&main, "marker = 'v2'\nfunction update() end\n").unwrap();
    fs::write(root.join("scripts/e.lua"), "function on_update(").unwrap();
    assert!(
        runtime.preflight_entity_scripts().is_err(),
        "坏掉的实体脚本必须在预检里报错"
    );
    let marker: String = runtime.lua.globals().get("marker").unwrap();
    assert_eq!(marker, "v1", "预检失败时不得先换工程级 VM（组合事务）");

    // 修好之后：预检 1 个、工程级重载、实体级重载各成功。
    fs::write(
        root.join("scripts/e.lua"),
        "function on_update(id, dt) end\n",
    )
    .unwrap();
    assert_eq!(runtime.preflight_entity_scripts().unwrap(), 1);
    assert_eq!(runtime.reload_if_changed().unwrap(), ReloadStatus::Reloaded);
    assert_eq!(runtime.reload_entity_scripts().unwrap(), 1);
    let marker: String = runtime.lua.globals().get("marker").unwrap();
    assert_eq!(marker, "v2");

    let _ = fs::remove_dir_all(root);
}
