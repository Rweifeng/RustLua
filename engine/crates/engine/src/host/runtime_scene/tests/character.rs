//! M92-05 stage 1: fixed-step character controller integration.

use super::*;
use rustlua_ecs::character_controller::CharacterController3d;
use rustlua_scene::scene::{Scene, SceneEntityId};

fn character_scene() -> Scene {
    let mut scene = Scene::new("character");
    let ground = SceneEntityId(1);
    let player = SceneEntityId(2);
    scene.add_entity(ground, "Ground", None).unwrap();
    scene.add_entity(player, "Player", None).unwrap();
    {
        let entity = scene.entities.get_mut(&ground).unwrap();
        entity.components.insert(
            "Transform".into(),
            "position=0,-0.5,0;rotation=0,0,0,1;scale=1,1,1".into(),
        );
        entity.components.insert(
            "Collider3d".into(),
            "shape=cuboid;half_width=20;half_height=0.5;half_z=20;dynamic=false".into(),
        );
    }
    {
        let entity = scene.entities.get_mut(&player).unwrap();
        entity.components.insert(
            "Transform".into(),
            "position=0,2,0;rotation=0,0,0,1;scale=1,1,1".into(),
        );
        entity
            .components
            .insert("CharacterController3d".into(), "speed=4;gravity=18".into());
    }
    scene
}

fn player_id(runtime: &RuntimeScene) -> EntityId {
    let mut found = None;
    runtime.script.with_world(|world| {
        world.for_each::<CharacterController3d>(|id, _| {
            if found.is_none() {
                found = Some(id);
            }
        });
    });
    found.expect("scene should instantiate one character")
}

fn set_move(runtime: &mut RuntimeScene, id: EntityId, x: f32, z: f32) {
    runtime.script.with_world_mut(|world| {
        let mut controller = world
            .get::<CharacterController3d>(id)
            .unwrap()
            .unwrap()
            .clone();
        controller.set_move(x, z).unwrap();
        world.insert(id, controller).unwrap();
    });
}

fn player_state(runtime: &RuntimeScene, id: EntityId) -> (Vec3, bool) {
    let mut result = (Vec3::ZERO, false);
    runtime.script.with_world(|world| {
        let transform = world.get::<Transform3D>(id).unwrap().unwrap().position;
        let controller = world.get::<CharacterController3d>(id).unwrap().unwrap();
        result = (transform, controller.grounded);
    });
    result
}

fn step(runtime: &mut RuntimeScene, hz: u32, seconds: f32) {
    let dt = 1.0 / hz as f32;
    let steps = (seconds * hz as f32).round() as u32;
    for _ in 0..steps {
        runtime
            .run_script_steps(1, dt, &rustlua_input::input::InputSnapshot::default())
            .expect("character step");
    }
}

#[test]
fn character_lands_moves_and_reports_grounded() {
    let mut runtime =
        RuntimeScene::from_scene_edit(None, character_scene()).expect("runtime scene");
    let id = player_id(&runtime);
    step(&mut runtime, 60, 1.0);
    let (landed, grounded) = player_state(&runtime, id);
    assert!(
        grounded,
        "character should be grounded after falling: {landed:?}"
    );
    assert!(landed.y < 0.05, "feet should rest on the floor: {landed:?}");

    set_move(&mut runtime, id, 0.0, 1.0);
    step(&mut runtime, 60, 1.0);
    let (moved, grounded) = player_state(&runtime, id);
    assert!(
        moved.z > 3.0,
        "speed=4 should move ~4 units in 1s: {moved:?}"
    );
    assert!(grounded, "walking on flat ground stays grounded");
}

#[test]
fn character_is_deterministic_across_30_60_144_hz() {
    let mut distances = Vec::new();
    for hz in [30, 60, 144] {
        let run = |hz: u32| {
            let mut runtime =
                RuntimeScene::from_scene_edit(None, character_scene()).expect("runtime scene");
            let id = player_id(&runtime);
            step(&mut runtime, 60, 0.5);
            set_move(&mut runtime, id, 0.0, 1.0);
            step(&mut runtime, hz, 1.0);
            player_state(&runtime, id).0.z
        };
        let first = run(hz);
        let second = run(hz);
        assert_eq!(
            first.to_bits(),
            second.to_bits(),
            "{hz} Hz must be bit-identical across runs"
        );
        distances.push(first);
    }
    let min = distances.iter().copied().fold(f32::INFINITY, f32::min);
    let max = distances.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    assert!(
        max - min < 0.15,
        "30/60/144 Hz should agree within 1.5% over 1s: {distances:?}"
    );
}

#[test]
fn jump_only_fires_when_grounded_and_returns_to_ground() {
    let mut runtime =
        RuntimeScene::from_scene_edit(None, character_scene()).expect("runtime scene");
    let id = player_id(&runtime);
    step(&mut runtime, 60, 1.0);
    let (_, grounded) = player_state(&runtime, id);
    assert!(grounded);
    runtime.script.with_world_mut(|world| {
        let mut controller = world
            .get::<CharacterController3d>(id)
            .unwrap()
            .unwrap()
            .clone();
        controller.request_jump();
        world.insert(id, controller).unwrap();
    });
    step(&mut runtime, 60, 0.1);
    let (air, grounded) = player_state(&runtime, id);
    assert!(!grounded, "jump should leave the ground");
    assert!(air.y > 0.1, "jump should gain height: {air:?}");
    step(&mut runtime, 60, 2.0);
    let (landed, grounded) = player_state(&runtime, id);
    assert!(grounded, "jump should land again: {landed:?}");
}

/// M92-07：角色朝向必须与移动方向一致。
///
/// `character.camera_pose` 与攻击射线都消费 `character.state().yaw`，所以这个
/// yaw 一旦和实际移动方向偏 90°，玩家看到的就是"走路横着走、攻击打空气、
/// 相机对着脸"。约定是 forward = (sin yaw, cos yaw)。
#[test]
fn character_faces_the_direction_it_walks() {
    let mut runtime = RuntimeScene::from_scene_edit(None, character_scene()).expect("runtime");
    let id = player_id(&runtime);
    step(&mut runtime, 60, 1.0);
    set_move(&mut runtime, id, 0.0, 1.0);
    step(&mut runtime, 60, 1.0);
    runtime.script.with_world(|world| {
        let transform = world.get::<Transform3D>(id).unwrap().unwrap();
        let forward = transform.rotation.rotate(Vec3::new(0.0, 0.0, 1.0)).unwrap();
        assert!(
            forward.z > 0.95 && forward.x.abs() < 0.1,
            "walking +z must face +z (forward={forward:?})"
        );
    });
}
