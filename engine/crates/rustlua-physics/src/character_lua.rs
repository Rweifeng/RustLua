//! Lua `character` table (M92-05 stage 1).
//!
//! The motor lives in `rustlua-ecs::character_controller` and the sweep in
//! `physics3d::character3d`; this module only validates ids and exposes the
//! command/query surface. `character.camera_pose` is the explicit
//! character↔camera coupling: the script asks for a pose and feeds it to
//! `camera.set`, so the camera model stays a camera concern while the
//! character stays the authority for feet/yaw.

use crate::physics_state::PhysicsState;
use mlua::{Lua, Result as LuaResult};
use rustlua_ecs::character_controller::CharacterController3d;
use rustlua_ecs::entity::EntityId;
use rustlua_ecs::transform::Transform3D;
use rustlua_ecs::world::World;
use rustlua_lua_api::{Handle, api_error};
use rustlua_math::math3d::Vec3;

fn entity_from_lua(value: i64) -> LuaResult<EntityId> {
    if value < 0 {
        return Err(api_error("invalid entity id: negative value"));
    }
    EntityId::from_lua_i64(value).ok_or_else(|| api_error(format!("invalid entity id: {value}")))
}

fn require_alive(world: &World, entity: EntityId) -> LuaResult<()> {
    if world.is_alive(entity) {
        Ok(())
    } else {
        Err(api_error(format!("invalid entity id: {entity}")))
    }
}

fn with_controller_mut(
    world: &Handle<World>,
    id: EntityId,
    f: impl FnOnce(&mut CharacterController3d) -> LuaResult<()>,
) -> LuaResult<()> {
    let mut world = world.borrow_mut()?;
    require_alive(&world, id)?;
    let controller = world
        .get_mut::<CharacterController3d>(id)
        .map_err(|error| api_error(error.to_string()))?
        .ok_or_else(|| api_error("entity has no CharacterController3d"))?;
    f(controller)
}

fn finite(value: f32, what: &str) -> LuaResult<f32> {
    if value.is_finite() {
        Ok(value)
    } else {
        Err(api_error(format!("character.{what} must be finite")))
    }
}

/// Installs the `character` global table. Only called in 3D builds.
pub fn install(lua: &Lua, state: &Handle<PhysicsState>, world: &Handle<World>) -> LuaResult<()> {
    let character = lua.create_table()?;

    let w = world.clone();
    character.set(
        "set_move",
        lua.create_function(
            move |_, (id, x, z, sprint, enabled): (i64, f32, f32, Option<bool>, Option<bool>)| {
                let id = entity_from_lua(id)?;
                let x = finite(x, "set_move x")?;
                let z = finite(z, "set_move z")?;
                with_controller_mut(&w, id, |controller| {
                    controller
                        .set_move(x, z)
                        .map_err(|error| api_error(error.to_string()))?;
                    if let Some(sprint) = sprint {
                        controller.sprint = sprint;
                    }
                    if let Some(enabled) = enabled {
                        controller.enabled = enabled;
                    }
                    Ok(())
                })?;
                Ok(true)
            },
        )?,
    )?;

    let w = world.clone();
    character.set(
        "look",
        lua.create_function(move |_, (id, yaw): (i64, f32)| {
            let id = entity_from_lua(id)?;
            let yaw = finite(yaw, "look")?;
            with_controller_mut(&w, id, |controller| {
                controller
                    .look(yaw)
                    .map_err(|error| api_error(error.to_string()))
            })?;
            Ok(true)
        })?,
    )?;

    let w = world.clone();
    character.set(
        "jump",
        lua.create_function(move |_, id: i64| {
            let id = entity_from_lua(id)?;
            with_controller_mut(&w, id, |controller| {
                controller.request_jump();
                Ok(())
            })?;
            Ok(true)
        })?,
    )?;

    let w = world.clone();
    character.set(
        "stop",
        lua.create_function(move |_, id: i64| {
            let id = entity_from_lua(id)?;
            with_controller_mut(&w, id, |controller| {
                controller.stop();
                Ok(())
            })?;
            Ok(true)
        })?,
    )?;

    let w = world.clone();
    character.set(
        "set_enabled",
        lua.create_function(move |_, (id, enabled): (i64, bool)| {
            let id = entity_from_lua(id)?;
            with_controller_mut(&w, id, |controller| {
                controller.enabled = enabled;
                if !enabled {
                    controller.stop();
                    controller.clear_commands();
                }
                Ok(())
            })?;
            Ok(true)
        })?,
    )?;

    let w = world.clone();
    character.set(
        "get_enabled",
        lua.create_function(move |_, id: i64| {
            let id = entity_from_lua(id)?;
            let world = w.borrow()?;
            require_alive(&world, id)?;
            let controller = world
                .get::<CharacterController3d>(id)
                .map_err(|error| api_error(error.to_string()))?
                .ok_or_else(|| api_error("entity has no CharacterController3d"))?;
            Ok(controller.enabled)
        })?,
    )?;

    let p = state.clone();
    let w = world.clone();
    character.set(
        "state",
        lua.create_function(move |lua, id: i64| {
            let id = entity_from_lua(id)?;
            let world = w.borrow()?;
            require_alive(&world, id)?;
            let controller = world
                .get::<CharacterController3d>(id)
                .map_err(|error| api_error(error.to_string()))?
                .ok_or_else(|| api_error("entity has no CharacterController3d"))?;
            let transform = world
                .get::<Transform3D>(id)
                .map_err(|error| api_error(error.to_string()))?
                .copied()
                .unwrap_or_default();
            let physics = p.borrow()?;
            let (grounded, settings) = physics
                .world3d()
                .character_state(id)
                .map_or((controller.grounded, None), |(_, grounded, settings)| {
                    (grounded, Some(settings))
                });
            let table = lua.create_table()?;
            table.set("x", transform.position.x)?;
            table.set("y", transform.position.y)?;
            table.set("z", transform.position.z)?;
            table.set("yaw", controller.yaw)?;
            table.set("velocity_y", controller.velocity_y)?;
            table.set("grounded", grounded)?;
            table.set("enabled", controller.enabled)?;
            table.set("radius", settings.map_or(controller.radius, |s| s.radius))?;
            table.set(
                "height",
                settings.map_or(
                    controller.half_height * 2.0 + controller.radius * 2.0,
                    |s| s.total_height(),
                ),
            )?;
            Ok(table)
        })?,
    )?;

    let w = world.clone();
    character.set(
        "camera_pose",
        lua.create_function(
            move |lua,
                  (id, distance, height, yaw_offset, pitch): (
                i64,
                Option<f32>,
                Option<f32>,
                Option<f32>,
                Option<f32>,
            )| {
                let id = entity_from_lua(id)?;
                let distance = finite(distance.unwrap_or(6.0), "camera_pose distance")?;
                let height = finite(height.unwrap_or(1.2), "camera_pose height")?;
                let yaw_offset = finite(yaw_offset.unwrap_or(0.0), "camera_pose yaw_offset")?;
                let pitch = finite(pitch.unwrap_or(0.35), "camera_pose pitch")?;
                if distance <= 0.0 {
                    return Err(api_error("character.camera_pose distance must be > 0"));
                }
                let world = w.borrow()?;
                require_alive(&world, id)?;
                let controller = world
                    .get::<CharacterController3d>(id)
                    .map_err(|error| api_error(error.to_string()))?
                    .ok_or_else(|| api_error("entity has no CharacterController3d"))?;
                let feet = world
                    .get::<Transform3D>(id)
                    .map_err(|error| api_error(error.to_string()))?
                    .copied()
                    .unwrap_or_default()
                    .position;
                let yaw = controller.yaw + yaw_offset;
                let horizontal = distance * pitch.cos();
                let vertical = distance * pitch.sin();
                let target = Vec3::new(feet.x, feet.y + height, feet.z);
                let table = lua.create_table()?;
                // 相机在角色**背后**：forward = (sin yaw, cos yaw)，相机沿反方向退开。
                // 此前的 `+` 把相机放到角色正前方、镜头对着脸（M92-07 验收发现）。
                table.set("px", target.x - yaw.sin() * horizontal)?;
                table.set("py", target.y + vertical)?;
                table.set("pz", target.z - yaw.cos() * horizontal)?;
                table.set("tx", target.x)?;
                table.set("ty", target.y)?;
                table.set("tz", target.z)?;
                table.set("yaw", yaw)?;
                table.set("distance", distance)?;
                Ok(table)
            },
        )?,
    )?;

    let p = state.clone();
    character.set(
        "teleport",
        lua.create_function(move |_, (id, x, y, z): (i64, f32, f32, f32)| {
            let id = entity_from_lua(id)?;
            let position = Vec3::new(
                finite(x, "teleport x")?,
                finite(y, "teleport y")?,
                finite(z, "teleport z")?,
            );
            p.borrow_mut()?
                .world3d_mut()
                .teleport_character(id, position)
                .map_err(|error| api_error(error.to_string()))?;
            Ok(true)
        })?,
    )?;

    let p = state.clone();
    character.set(
        "events",
        lua.create_function(move |lua, ()| {
            let events = p.borrow_mut()?.world3d_mut().drain_character_events();
            let result = lua.create_table()?;
            for (index, event) in events.into_iter().enumerate() {
                let entry = lua.create_table()?;
                entry.set("entity", event.entity.to_lua_i64())?;
                entry.set("other", event.other.map(EntityId::to_lua_i64).unwrap_or(0))?;
                entry.set("nx", event.normal.x)?;
                entry.set("ny", event.normal.y)?;
                entry.set("nz", event.normal.z)?;
                result.set(index + 1, entry)?;
            }
            Ok(result)
        })?,
    )?;

    lua.globals().set("character", character)?;
    Ok(())
}

/// Inherent helper used by the runtime when it needs the controller's
/// transient command state without going through Lua.
pub fn controller_component(world: &World, id: EntityId) -> Option<CharacterController3d> {
    world
        .get::<CharacterController3d>(id)
        .ok()
        .flatten()
        .cloned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use mlua::Table;
    use rustlua_lua_api::Handle;

    fn harness() -> (Lua, Handle<PhysicsState>, Handle<World>, EntityId) {
        let lua = Lua::new();
        let state = PhysicsState::handle();
        let world = Handle::new(World::new(), "world");
        let id = world.with_mut(|world| {
            let id = world.spawn();
            world.insert(id, CharacterController3d::default()).unwrap();
            world.insert(id, Transform3D::default()).unwrap();
            id
        });
        state.with_mut(|state| {
            state
                .world3d_mut()
                .add_character(
                    id,
                    Vec3::new(0.0, 0.0, 0.0),
                    crate::physics3d::CharacterSettings3d::default(),
                )
                .unwrap()
        });
        install(&lua, &state, &world).unwrap();
        (lua, state, world, id)
    }

    #[test]
    fn commands_validate_and_reach_the_component() {
        let (lua, _, world, id) = harness();
        lua.load(format!(
            "assert(character.set_move({}, 3, 4, true)); assert(character.look({}, 1.5)); \
             assert(character.jump({}))",
            id.to_lua_i64(),
            id.to_lua_i64(),
            id.to_lua_i64(),
        ))
        .exec()
        .unwrap();
        let controller = controller_component(&world.borrow().unwrap(), id).unwrap();
        assert!(controller.sprint);
        assert!(controller.jump_requested);
        assert!((controller.move_input.x - 0.6).abs() < 1e-6);
        assert!((controller.move_input.y - 0.8).abs() < 1e-6);
        assert_eq!(controller.desired_yaw, Some(1.5));
    }

    #[test]
    fn missing_controller_and_bad_values_are_lua_errors() {
        let (lua, _, world, _) = harness();
        let other = world.with_mut(|world| world.spawn());
        let message = lua
            .load(format!("character.jump({})", other.to_lua_i64()))
            .exec()
            .unwrap_err()
            .to_string();
        assert!(message.contains("no CharacterController3d"), "{message}");
        let message = lua
            .load("character.set_move(1, 0/0, 0)")
            .exec()
            .unwrap_err()
            .to_string();
        assert!(message.contains("finite"), "{message}");
    }

    #[test]
    fn state_and_camera_pose_are_plain_tables() {
        let (lua, _, _, id) = harness();
        let state: Table = lua
            .load(format!("return character.state({})", id.to_lua_i64()))
            .eval()
            .unwrap();
        assert!(!state.get::<bool>("grounded").unwrap());
        assert_eq!(state.get::<f32>("x").unwrap(), 0.0);

        let pose: Table = lua
            .load(format!(
                "return character.camera_pose({}, 4.0, 1.0, 0.0, 0.0)",
                id.to_lua_i64()
            ))
            .eval()
            .unwrap();
        assert!((pose.get::<f32>("px").unwrap()).abs() < 1e-5);
        assert!((pose.get::<f32>("py").unwrap() - 1.0).abs() < 1e-5);
        // yaw = 0 ⇒ forward = +z，第三人称相机必须退到 -z（角色背后）。
        assert!((pose.get::<f32>("pz").unwrap() + 4.0).abs() < 1e-5);
        assert!((pose.get::<f32>("tx").unwrap()).abs() < 1e-5);
    }
}
