//! Fixed-step 3D character motor (M92-05 stage 1).
//!
//! The sweep lives in `rustlua-physics`; this file owns the **motor**:
//! turn-towards, gravity/jump integration, air control and the ECS write-back.
//! Running only in the fixed step is deliberate: 30/60/144 Hz runs consume the
//! same simulated time and therefore produce the same trajectory.

use rustlua_ecs::character_controller::CharacterController3d;
use rustlua_ecs::entity::EntityId;
use rustlua_ecs::transform::{Transform3D, Vec2};
use rustlua_ecs::world::World;
use rustlua_math::math3d::{Quat, Vec3};

use super::RuntimeScene;

/// Downward speed kept while grounded. Rapier's character controller detects
/// the floor from the **sweep**; a zero desired translation can report
/// "not grounded" and flip the motor into air-control on alternating steps.
/// A small constant downward probe keeps ground contact stable without
/// visibly sinking (the sweep stops at the contact offset).
const GROUNDED_PROBE_SPEED: f32 = 2.0;

/// Shortest-arc approach of `current` toward `target`, capped by `max_delta`.
fn turn_towards(current: f32, target: f32, max_delta: f32) -> f32 {
    if max_delta <= 0.0 {
        return current;
    }
    let mut delta = (target - current).rem_euclid(std::f32::consts::TAU);
    if delta > std::f32::consts::PI {
        delta -= std::f32::consts::TAU;
    }
    current + delta.clamp(-max_delta, max_delta)
}

fn yaw_quaternion(yaw: f32) -> Quat {
    Quat::from_axis_angle(Vec3::new(0.0, 1.0, 0.0), yaw).unwrap_or_else(|_| Quat::identity())
}

fn step_one(
    world: &mut World,
    physics: &rustlua_lua_api::Handle<rustlua_physics::physics_state::PhysicsState>,
    id: EntityId,
    delta_seconds: f32,
) -> bool {
    let Some(mut controller) = world
        .get::<CharacterController3d>(id)
        .ok()
        .flatten()
        .cloned()
    else {
        return false;
    };
    let Some(mut transform) = world.get::<Transform3D>(id).ok().flatten().copied() else {
        return false;
    };
    if !controller.enabled {
        controller.clear_commands();
        let _ = world.insert(id, controller);
        return false;
    }

    let input = controller.move_input;
    let moving = input.length() > 1.0e-4;
    // Decide ground control from the state at the **start** of the step. A
    // single sweep that loses contact on a stair/curb must not halve the
    // horizontal speed for that frame; real airborne state is reflected on
    // the next step.
    let ground_control = controller.grounded && !controller.jump_requested;
    let target_speed = controller.speed
        * if controller.sprint {
            controller.sprint_multiplier
        } else {
            1.0
        };
    if moving || controller.desired_yaw.is_some() {
        let target_yaw = controller
            .desired_yaw
            // move_input 是 (x, z)；朝向约定是 "forward = (sin yaw, cos yaw)"，因此
            // yaw = atan2(x, z)。这里曾写成 atan2(z, x)：按 W（+z）时角色朝向 +x，
            // 模型、攻击射线和相机一起偏 90°（M92-07 验收发现）。
            .unwrap_or_else(|| input.x.atan2(input.y));
        controller.yaw = turn_towards(
            controller.yaw,
            target_yaw,
            controller.turn_speed * delta_seconds,
        );
    }
    if controller.grounded && controller.jump_requested {
        controller.velocity_y = controller.jump_speed;
        controller.grounded = false;
    } else if !controller.grounded {
        controller.velocity_y -= controller.gravity * delta_seconds;
    } else {
        controller.velocity_y = -GROUNDED_PROBE_SPEED;
    }

    let control = if ground_control {
        1.0
    } else {
        controller.air_control
    };
    let horizontal = Vec2::new(
        input.x * target_speed * control * delta_seconds,
        input.y * target_speed * control * delta_seconds,
    );
    let vertical = controller.velocity_y * delta_seconds;
    let desired = Vec3::new(horizontal.x, vertical, horizontal.y);
    let Ok(moved) = physics.with_mut(|state| {
        state
            .world3d_mut()
            .move_character(id, desired, delta_seconds)
    }) else {
        controller.clear_commands();
        let _ = world.insert(id, controller);
        return false;
    };

    // Report actual vertical velocity rather than desired: a ceiling or the
    // floor may have cancelled it. Ground contact always zeroes it.
    if moved.grounded {
        controller.velocity_y = -GROUNDED_PROBE_SPEED;
    } else if delta_seconds > 0.0 {
        controller.velocity_y = moved.translation.y / delta_seconds;
    }
    controller.grounded = moved.grounded;
    transform.position = moved.position;
    transform.rotation = yaw_quaternion(controller.yaw);
    controller.clear_commands();
    let _ = world.insert(id, controller);
    let _ = world.insert(id, transform);
    true
}

impl RuntimeScene {
    /// Advances every enabled `CharacterController3d` exactly one fixed step.
    pub(super) fn step_characters(&mut self, delta_seconds: f32) -> usize {
        let physics = self.physics_state.clone();
        let mut moved = 0;
        self.script.with_world_mut(|world| {
            let ids = world.entities_with::<CharacterController3d>();
            for id in ids {
                if step_one(world, &physics, id, delta_seconds) {
                    moved += 1;
                }
            }
        });
        moved
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn yaw_turns_the_short_way_and_respects_a_zero_rate() {
        let almost = std::f32::consts::TAU - 0.1;
        let turned = turn_towards(almost, 0.1, 0.05);
        assert!(turned >= almost || turned <= 0.1 + 1e-5);
        assert_eq!(turn_towards(0.5, 3.0, 0.0), 0.5);
        let full = turn_towards(0.0, std::f32::consts::PI, 10.0);
        assert!((full - std::f32::consts::PI).abs() < 1e-5);
    }

    #[test]
    fn yaw_quaternion_rotates_plus_z_forward() {
        let forward = yaw_quaternion(0.0)
            .rotate(Vec3::new(0.0, 0.0, 1.0))
            .unwrap();
        assert!((forward.z - 1.0).abs() < 1e-5);
        let side = yaw_quaternion(std::f32::consts::FRAC_PI_2)
            .rotate(Vec3::new(0.0, 0.0, 1.0))
            .unwrap();
        assert!((side.x - 1.0).abs() < 1e-5, "{side:?}");
    }
}
