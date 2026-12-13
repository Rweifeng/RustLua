//! Kinematic capsule character controller for 3D (M92-05 stage 1).
//!
//! The controller is a thin, deterministic wrapper around Rapier's
//! [`KinematicCharacterController`]. The engine's fixed-step system owns the
//! *motor* (gravity, jump, yaw, input); this module owns the *sweep*
//! (shape-cast, slide, slope limit, step, ground snap, collision reporting).
//!
//! Coordinates follow the engine's 3D convention (`+Y` up). The entity
//! position is the capsule's **feet**, matching how a scene places a
//! character on the ground; the capsule centre is offset by
//! `half_height + radius`.

use rapier3d::control::{
    CharacterAutostep, CharacterCollision, CharacterLength, KinematicCharacterController,
};
use rapier3d::prelude::*;

use rustlua_ecs::entity::EntityId;
use rustlua_math::math3d::Vec3;

use crate::physics::PhysicsError;
use crate::physics3d::PhysicsWorld3d;

/// Tunable sweep parameters for one character.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CharacterSettings3d {
    pub radius: f32,
    pub half_height: f32,
    pub max_slope_degrees: f32,
    pub step_height: f32,
    pub snap_to_ground: f32,
    /// Skin width kept between the capsule and geometry.
    pub offset: f32,
}

impl Default for CharacterSettings3d {
    fn default() -> Self {
        Self {
            radius: 0.35,
            half_height: 0.55,
            max_slope_degrees: 45.0,
            step_height: 0.3,
            snap_to_ground: 0.25,
            offset: 0.01,
        }
    }
}

impl CharacterSettings3d {
    /// Total standing height (capsule cylinder + both caps).
    #[must_use]
    pub fn total_height(self) -> f32 {
        2.0 * (self.half_height + self.radius)
    }

    /// Distance from the feet to the capsule centre.
    #[must_use]
    pub fn center_offset(self) -> f32 {
        self.half_height + self.radius
    }

    pub fn validate(self) -> Result<(), PhysicsError> {
        if !self.radius.is_finite()
            || self.radius <= 0.0
            || !self.half_height.is_finite()
            || self.half_height < 0.0
            || !self.max_slope_degrees.is_finite()
            || !(0.0..=90.0).contains(&self.max_slope_degrees)
            || !self.step_height.is_finite()
            || self.step_height < 0.0
            || !self.snap_to_ground.is_finite()
            || self.snap_to_ground < 0.0
            || !self.offset.is_finite()
            || self.offset < 0.0
        {
            return Err(PhysicsError::Malformed(
                "character radius/height/slopes/step/snap/offset are invalid".to_owned(),
            ));
        }
        Ok(())
    }

    fn controller(self) -> KinematicCharacterController {
        KinematicCharacterController {
            up: Vector::y_axis(),
            offset: CharacterLength::Absolute(self.offset.max(1.0e-4)),
            slide: true,
            max_slope_climb_angle: self.max_slope_degrees.to_radians(),
            min_slope_slide_angle: self.max_slope_degrees.to_radians(),
            snap_to_ground: (self.snap_to_ground > 0.0)
                .then_some(CharacterLength::Absolute(self.snap_to_ground)),
            autostep: (self.step_height > 0.0).then_some(CharacterAutostep {
                max_height: CharacterLength::Absolute(self.step_height),
                min_width: CharacterLength::Absolute(self.radius * 0.5),
                include_dynamic_bodies: false,
            }),
            ..KinematicCharacterController::default()
        }
    }
}

/// Result of one character sweep.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CharacterMove3d {
    /// New feet position.
    pub position: Vec3,
    /// Translation actually applied after sliding/stepping.
    pub translation: Vec3,
    pub grounded: bool,
    pub sliding_down_slope: bool,
}

/// One environment contact reported by a character sweep.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CharacterContact3d {
    pub entity: EntityId,
    pub other: Option<EntityId>,
    /// World-space contact normal (pointing away from the hit collider).
    pub normal: Vec3,
}

pub(crate) struct CharacterRuntime3d {
    pub collider: ColliderHandle,
    pub settings: CharacterSettings3d,
    pub position: Vec3,
    pub grounded: bool,
}

impl PhysicsWorld3d {
    /// Registers a kinematic capsule at `feet`. The entity must not already
    /// own a body (the dynamic `Collider3d` path owns that slot); a character
    /// is an alternative to a dynamic collider, not an add-on.
    pub fn add_character(
        &mut self,
        entity: EntityId,
        feet: Vec3,
        settings: CharacterSettings3d,
    ) -> Result<(), PhysicsError> {
        settings.validate()?;
        if !feet.is_finite() {
            return Err(PhysicsError::Malformed(
                "character position must be finite".to_owned(),
            ));
        }
        if self.entity_bodies.contains_key(&entity) {
            return Err(PhysicsError::DuplicateBody(entity));
        }
        let body = RigidBodyBuilder::kinematic_position_based()
            .translation(Vector::new(feet.x, feet.y, feet.z))
            .build();
        let body_handle = self.bodies.insert(body);
        let collider = ColliderBuilder::capsule_y(settings.half_height, settings.radius)
            .translation(Vector::new(0.0, settings.center_offset(), 0.0))
            .active_events(ActiveEvents::COLLISION_EVENTS)
            .build();
        let collider_handle =
            self.colliders
                .insert_with_parent(collider, body_handle, &mut self.bodies);
        self.entity_bodies.insert(entity, body_handle);
        self.collider_entities.insert(collider_handle, entity);
        self.characters.insert(
            entity,
            CharacterRuntime3d {
                collider: collider_handle,
                settings,
                position: feet,
                grounded: false,
            },
        );
        self.query_dirty = true;
        Ok(())
    }

    /// Replaces the sweep settings (radius changes rebuild the attached
    /// collider so queries/debug drawing agree with the controller).
    pub fn set_character_settings(
        &mut self,
        entity: EntityId,
        settings: CharacterSettings3d,
    ) -> Result<(), PhysicsError> {
        settings.validate()?;
        let Some(runtime) = self.characters.get(&entity) else {
            return Err(PhysicsError::UnknownBody(entity));
        };
        let collider_handle = runtime.collider;
        let Some(collider) = self.colliders.get_mut(collider_handle) else {
            return Err(PhysicsError::UnknownBody(entity));
        };
        *collider = ColliderBuilder::capsule_y(settings.half_height, settings.radius)
            .translation(Vector::new(0.0, settings.center_offset(), 0.0))
            .active_events(ActiveEvents::COLLISION_EVENTS)
            .build();
        self.characters
            .get_mut(&entity)
            .expect("character was checked above")
            .settings = settings;
        self.query_dirty = true;
        Ok(())
    }

    /// Sweeps the capsule by `desired_translation` (world units, already
    /// scaled by the fixed delta) and commits the resulting feet position.
    pub fn move_character(
        &mut self,
        entity: EntityId,
        desired_translation: Vec3,
        delta_seconds: f32,
    ) -> Result<CharacterMove3d, PhysicsError> {
        if !desired_translation.is_finite() || !delta_seconds.is_finite() || delta_seconds < 0.0 {
            return Err(PhysicsError::Malformed(
                "character move needs a finite translation and delta".to_owned(),
            ));
        }
        let Some(runtime) = self.characters.get(&entity) else {
            return Err(PhysicsError::UnknownBody(entity));
        };
        let settings = runtime.settings;
        let start = runtime.position;
        let collider_handle = runtime.collider;
        let body_handle = *self
            .entity_bodies
            .get(&entity)
            .ok_or(PhysicsError::UnknownBody(entity))?;
        self.refresh_queries();

        let capsule = Capsule::new_y(settings.half_height, settings.radius);
        let shape_position =
            Isometry::translation(start.x, start.y + settings.center_offset(), start.z);
        let filter = QueryFilter::new()
            .exclude_collider(collider_handle)
            .exclude_rigid_body(body_handle)
            .exclude_sensors();
        let mut collisions = Vec::new();
        let movement = settings.controller().move_shape(
            delta_seconds,
            &self.bodies,
            &self.colliders,
            &self.query_pipeline,
            &capsule,
            &shape_position,
            Vector::new(
                desired_translation.x,
                desired_translation.y,
                desired_translation.z,
            ),
            filter,
            |collision| collisions.push(collision),
        );
        let applied = movement.translation;
        let position = Vec3::new(
            start.x + applied.x,
            start.y + applied.y,
            start.z + applied.z,
        );
        if let Some(body) = self.bodies.get_mut(body_handle) {
            let translation = Vector::new(position.x, position.y, position.z);
            body.set_translation(translation, false);
            body.set_next_kinematic_translation(translation);
        }
        if let Some(runtime) = self.characters.get_mut(&entity) {
            runtime.position = position;
            runtime.grounded = movement.grounded;
        }
        self.push_character_collisions(entity, &collisions);
        Ok(CharacterMove3d {
            position,
            translation: Vec3::new(applied.x, applied.y, applied.z),
            grounded: movement.grounded,
            sliding_down_slope: movement.is_sliding_down_slope,
        })
    }

    /// Current feet position, grounded flag and settings for a character.
    #[must_use]
    pub fn character_state(&self, entity: EntityId) -> Option<(Vec3, bool, CharacterSettings3d)> {
        self.characters
            .get(&entity)
            .map(|runtime| (runtime.position, runtime.grounded, runtime.settings))
    }

    /// Teleports a character to `feet` and clears its ground flag until the
    /// next sweep proves contact.
    pub fn teleport_character(&mut self, entity: EntityId, feet: Vec3) -> Result<(), PhysicsError> {
        if !feet.is_finite() {
            return Err(PhysicsError::Malformed(
                "character position must be finite".to_owned(),
            ));
        }
        let Some(runtime) = self.characters.get_mut(&entity) else {
            return Err(PhysicsError::UnknownBody(entity));
        };
        runtime.position = feet;
        runtime.grounded = false;
        let Some(body_handle) = self.entity_bodies.get(&entity).copied() else {
            return Err(PhysicsError::UnknownBody(entity));
        };
        if let Some(body) = self.bodies.get_mut(body_handle) {
            let translation = Vector::new(feet.x, feet.y, feet.z);
            body.set_translation(translation, false);
            body.set_next_kinematic_translation(translation);
        }
        Ok(())
    }

    /// Drains character sweep contacts for Lua `character.events()`.
    #[must_use]
    pub fn drain_character_events(&mut self) -> Vec<CharacterContact3d> {
        std::mem::take(&mut self.character_events)
    }

    /// Takes a copy of this step's contacts for entity `on_collision`
    /// dispatch. Independent from [`Self::drain_character_events`] so a Lua
    /// consumer cannot starve entity callbacks (same rule as physics events).
    #[must_use]
    pub fn take_character_event_contacts(&mut self) -> Vec<CharacterContact3d> {
        std::mem::take(&mut self.character_event_contacts)
    }

    pub(crate) fn forget_character(&mut self, entity: EntityId) {
        self.characters.remove(&entity);
    }

    fn push_character_collisions(&mut self, entity: EntityId, collisions: &[CharacterCollision]) {
        for collision in collisions {
            let other = self.collider_entities.get(&collision.handle).copied();
            let normal = collision.hit.normal2.into_inner();
            let contact = CharacterContact3d {
                entity,
                other,
                normal: Vec3::new(normal.x, normal.y, normal.z),
            };
            self.character_events.push(contact);
            self.character_event_contacts.push(contact);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::physics3d::ColliderDesc3d;

    fn entity(index: u32) -> EntityId {
        EntityId::from_raw(index, 1)
    }

    fn floor(world: &mut PhysicsWorld3d) {
        world
            .add_body(
                entity(99),
                Vec3::new(0.0, -0.5, 0.0),
                false,
                vec![ColliderDesc3d {
                    shape: crate::physics3d::ColliderShape3d::Cuboid(Vec3::new(50.0, 0.5, 50.0)),
                    ..ColliderDesc3d::default()
                }],
            )
            .unwrap();
    }

    #[test]
    fn character_falls_lands_and_reports_ground() {
        let mut world = PhysicsWorld3d::new();
        floor(&mut world);
        world
            .add_character(
                entity(1),
                Vec3::new(0.0, 2.0, 0.0),
                CharacterSettings3d::default(),
            )
            .unwrap();
        for _ in 0..120 {
            let result = world
                .move_character(entity(1), Vec3::new(0.0, -0.2, 0.0), 1.0 / 60.0)
                .unwrap();
            if result.grounded {
                break;
            }
        }
        let (position, grounded, _) = world.character_state(entity(1)).unwrap();
        assert!(grounded, "character should land on the floor");
        assert!(
            position.y <= 0.02,
            "feet should rest near the floor: {position:?}"
        );
        assert!(
            world.drain_character_events().iter().any(|contact| {
                contact.entity == entity(1) && contact.other == Some(entity(99))
            })
        );
    }

    #[test]
    fn character_slides_along_a_wall_instead_of_stopping() {
        let mut world = PhysicsWorld3d::new();
        floor(&mut world);
        world
            .add_body(
                entity(50),
                Vec3::new(2.0, 1.0, 0.0),
                false,
                vec![ColliderDesc3d {
                    shape: crate::physics3d::ColliderShape3d::Cuboid(Vec3::new(0.5, 1.0, 5.0)),
                    ..ColliderDesc3d::default()
                }],
            )
            .unwrap();
        world
            .add_character(
                entity(1),
                Vec3::new(0.0, 0.0, 0.0),
                CharacterSettings3d::default(),
            )
            .unwrap();
        // First settle onto the floor, then walk diagonally into the wall.
        for _ in 0..20 {
            world
                .move_character(entity(1), Vec3::new(0.0, -0.1, 0.0), 1.0 / 60.0)
                .unwrap();
        }
        let start = world.character_state(entity(1)).unwrap().0;
        for _ in 0..60 {
            world
                .move_character(entity(1), Vec3::new(0.1, -0.05, 0.1), 1.0 / 60.0)
                .unwrap();
        }
        let end = world.character_state(entity(1)).unwrap().0;
        assert!(
            end.z > start.z + 1.0,
            "should slide along +Z: {start:?} -> {end:?}"
        );
        assert!(end.x < 2.0, "should not pass through the wall: {end:?}");
    }

    #[test]
    fn character_steps_over_a_low_curb() {
        let mut world = PhysicsWorld3d::new();
        floor(&mut world);
        world
            .add_body(
                entity(60),
                Vec3::new(1.0, 0.1, 0.0),
                false,
                vec![ColliderDesc3d {
                    shape: crate::physics3d::ColliderShape3d::Cuboid(Vec3::new(0.4, 0.1, 4.0)),
                    ..ColliderDesc3d::default()
                }],
            )
            .unwrap();
        world
            .add_character(
                entity(1),
                Vec3::new(0.0, 0.0, 0.0),
                CharacterSettings3d::default(),
            )
            .unwrap();
        for _ in 0..20 {
            world
                .move_character(entity(1), Vec3::new(0.0, -0.1, 0.0), 1.0 / 60.0)
                .unwrap();
        }
        let mut on_top = None;
        for _ in 0..60 {
            let result = world
                .move_character(entity(1), Vec3::new(0.1, -0.05, 0.0), 1.0 / 60.0)
                .unwrap();
            if (0.5..1.5).contains(&result.position.x) && result.position.y > 0.1 {
                on_top = Some(result.position);
            }
        }
        let end = world.character_state(entity(1)).unwrap().0;
        assert!(end.x > 1.6, "autostep should climb the 0.2 curb: {end:?}");
        assert!(
            on_top.is_some(),
            "feet should stand on top of the curb while crossing: {end:?}"
        );
    }

    #[test]
    fn settings_and_teleport_validate() {
        let mut world = PhysicsWorld3d::new();
        floor(&mut world);
        assert!(
            world
                .add_character(
                    entity(1),
                    Vec3::new(0.0, 0.0, 0.0),
                    CharacterSettings3d {
                        radius: -1.0,
                        ..CharacterSettings3d::default()
                    },
                )
                .is_err()
        );
        world
            .add_character(
                entity(1),
                Vec3::new(0.0, 0.0, 0.0),
                CharacterSettings3d::default(),
            )
            .unwrap();
        assert!(world.character_state(entity(2)).is_none());
        world
            .teleport_character(entity(1), Vec3::new(3.0, 1.0, 4.0))
            .unwrap();
        assert_eq!(
            world.character_state(entity(1)).unwrap().0,
            Vec3::new(3.0, 1.0, 4.0)
        );
    }
}
