//! 3D character controller component (M92-05 stage 1).
//!
//! The component carries the **authoring configuration** plus the one-frame
//! command buffer (`move`, `look`, `jump`). The actual sweep/collision work
//! lives in `rustlua-physics`; the runtime fixed step reads this component,
//! calls the controller, and writes the resulting pose back into `Transform`.
//!
//! The component string deliberately excludes command fields: saving a scene
//! must never persist "the player held W on the frame the scene was saved".
//! Inputs are therefore transient and reset by the fixed-step system.

use rustlua_math::math2d::Vec2;

/// Defaults match a roughly human-scale capsule: 1.8 m tall, 0.7 m wide.
pub const DEFAULT_CHARACTER_RADIUS: f32 = 0.35;
pub const DEFAULT_CHARACTER_HALF_HEIGHT: f32 = 0.55;

/// Errors while parsing or validating a `CharacterController3d` component.
#[derive(Clone, Debug, Eq, PartialEq, thiserror::Error)]
pub enum CharacterControllerError {
    #[error("malformed CharacterController3d field: {0}")]
    Malformed(String),
    #[error("unknown CharacterController3d field: {0}")]
    UnknownField(String),
    #[error("CharacterController3d {field} must be finite and {rule} (got {value})")]
    Invalid {
        field: &'static str,
        rule: &'static str,
        value: String,
    },
}

/// Third-person / top-down character motor configuration and transient input.
#[derive(Clone, Debug, PartialEq)]
pub struct CharacterController3d {
    /// Capsule radius in world units.
    pub radius: f32,
    /// Capsule half-height (the cylindrical part); total height is
    /// `2 * (half_height + radius)`.
    pub half_height: f32,
    /// Walk speed in units/second.
    pub speed: f32,
    /// Multiplier applied while `sprint` is held.
    pub sprint_multiplier: f32,
    /// Upward launch speed for a jump.
    pub jump_speed: f32,
    /// Downward acceleration in units/second².
    pub gravity: f32,
    /// Yaw turn rate in radians/second.
    pub turn_speed: f32,
    /// Maximum walkable slope in degrees.
    pub max_slope_degrees: f32,
    /// Maximum step height the controller may climb automatically.
    pub step_height: f32,
    /// Ground snap distance while descending.
    pub snap_to_ground: f32,
    /// Fraction of horizontal input retained while airborne.
    pub air_control: f32,
    /// Disabled controllers keep their body but do not move or consume input.
    pub enabled: bool,

    /// XZ input direction (world space). Transient, never serialized.
    pub move_input: Vec2,
    /// Sprint modifier. Transient, never serialized.
    pub sprint: bool,
    /// Jump request, consumed by the next fixed step. Transient.
    pub jump_requested: bool,
    /// Explicit facing target in radians. `None` faces the movement direction.
    /// Transient.
    pub desired_yaw: Option<f32>,

    /// Whether the controller touched ground on the last sweep. Runtime state.
    pub grounded: bool,
    /// Vertical velocity carried between fixed steps. Runtime state.
    pub velocity_y: f32,
    /// Current visual yaw in radians. Runtime state.
    pub yaw: f32,
}

impl Default for CharacterController3d {
    fn default() -> Self {
        Self {
            radius: DEFAULT_CHARACTER_RADIUS,
            half_height: DEFAULT_CHARACTER_HALF_HEIGHT,
            speed: 6.0,
            sprint_multiplier: 1.6,
            jump_speed: 5.0,
            gravity: 18.0,
            turn_speed: 12.0,
            max_slope_degrees: 45.0,
            step_height: 0.3,
            snap_to_ground: 0.25,
            air_control: 0.35,
            enabled: true,
            move_input: Vec2::zero(),
            sprint: false,
            jump_requested: false,
            desired_yaw: None,
            grounded: false,
            velocity_y: 0.0,
            yaw: 0.0,
        }
    }
}

impl CharacterController3d {
    /// Parses `radius=…;half_height=…;speed=…;…`. Unknown keys are rejected
    /// so a typo in a scene cannot silently fall back to a default.
    pub fn from_component_str(value: &str) -> Result<Self, CharacterControllerError> {
        let mut controller = Self::default();
        if value.trim().is_empty() {
            return Ok(controller);
        }
        for field in value.split(';') {
            if field.trim().is_empty() {
                continue;
            }
            let (key, raw) = field
                .split_once('=')
                .ok_or_else(|| CharacterControllerError::Malformed(field.to_owned()))?;
            let key = key.trim();
            let raw = raw.trim();
            match key {
                "radius" => controller.radius = parse_float(key, raw)?,
                "half_height" => controller.half_height = parse_float(key, raw)?,
                "speed" => controller.speed = parse_float(key, raw)?,
                "sprint" => controller.sprint_multiplier = parse_float("sprint_multiplier", raw)?,
                "jump" => controller.jump_speed = parse_float("jump_speed", raw)?,
                "gravity" => controller.gravity = parse_float(key, raw)?,
                "turn_speed" => controller.turn_speed = parse_float(key, raw)?,
                "max_slope" => controller.max_slope_degrees = parse_float(key, raw)?,
                "step_height" => controller.step_height = parse_float(key, raw)?,
                "snap" => controller.snap_to_ground = parse_float("snap_to_ground", raw)?,
                "air_control" => controller.air_control = parse_float(key, raw)?,
                "enabled" => {
                    controller.enabled = match raw {
                        "true" => true,
                        "false" => false,
                        _ => {
                            return Err(CharacterControllerError::Malformed(format!(
                                "enabled must be true/false, got {raw}"
                            )));
                        }
                    };
                }
                other => {
                    return Err(CharacterControllerError::UnknownField(other.to_owned()));
                }
            }
        }
        controller.validate()?;
        Ok(controller)
    }

    /// Emits only persistent configuration. Transient input and runtime state
    /// are intentionally omitted.
    #[must_use]
    pub fn to_component_str(&self) -> String {
        format!(
            "radius={};half_height={};speed={};sprint={};jump={};gravity={};turn_speed={};\
             max_slope={};step_height={};snap={};air_control={};enabled={}",
            self.radius,
            self.half_height,
            self.speed,
            self.sprint_multiplier,
            self.jump_speed,
            self.gravity,
            self.turn_speed,
            self.max_slope_degrees,
            self.step_height,
            self.snap_to_ground,
            self.air_control,
            self.enabled,
        )
    }

    pub fn validate(&self) -> Result<(), CharacterControllerError> {
        check_finite("radius", self.radius, "> 0", self.radius > 0.0)?;
        check_finite(
            "half_height",
            self.half_height,
            ">= 0",
            self.half_height >= 0.0,
        )?;
        check_finite("speed", self.speed, ">= 0", self.speed >= 0.0)?;
        check_finite(
            "sprint_multiplier",
            self.sprint_multiplier,
            "> 0",
            self.sprint_multiplier > 0.0,
        )?;
        check_finite(
            "jump_speed",
            self.jump_speed,
            ">= 0",
            self.jump_speed >= 0.0,
        )?;
        check_finite("gravity", self.gravity, ">= 0", self.gravity >= 0.0)?;
        check_finite(
            "turn_speed",
            self.turn_speed,
            ">= 0",
            self.turn_speed >= 0.0,
        )?;
        check_finite(
            "max_slope_degrees",
            self.max_slope_degrees,
            "in 0..=90",
            (0.0..=90.0).contains(&self.max_slope_degrees),
        )?;
        check_finite(
            "step_height",
            self.step_height,
            ">= 0",
            self.step_height >= 0.0,
        )?;
        check_finite(
            "snap_to_ground",
            self.snap_to_ground,
            ">= 0",
            self.snap_to_ground >= 0.0,
        )?;
        check_finite(
            "air_control",
            self.air_control,
            "in 0..=1",
            (0.0..=1.0).contains(&self.air_control),
        )?;
        Ok(())
    }

    /// Sets the world-space XZ movement direction. The vector is clamped to
    /// unit length so a diagonal key combination cannot move faster than a
    /// cardinal one.
    pub fn set_move(&mut self, x: f32, z: f32) -> Result<(), CharacterControllerError> {
        if !x.is_finite() || !z.is_finite() {
            return Err(CharacterControllerError::Invalid {
                field: "move_input",
                rule: "finite",
                value: format!("{x},{z}"),
            });
        }
        let length_squared = x * x + z * z;
        if length_squared > 1.0 {
            let length = length_squared.sqrt();
            self.move_input = Vec2::new(x / length, z / length);
        } else {
            self.move_input = Vec2::new(x, z);
        }
        Ok(())
    }

    /// Requests a jump on the next fixed step. Holding the key does not
    /// auto-bunny-hop: the runtime consumes the flag.
    pub fn request_jump(&mut self) {
        self.jump_requested = true;
    }

    /// Requests an explicit facing yaw. `None` restores "face movement".
    pub fn look(&mut self, yaw: f32) -> Result<(), CharacterControllerError> {
        if !yaw.is_finite() {
            return Err(CharacterControllerError::Invalid {
                field: "yaw",
                rule: "finite",
                value: yaw.to_string(),
            });
        }
        self.desired_yaw = Some(yaw);
        Ok(())
    }

    /// Clears one-frame commands after the fixed step has consumed them.
    ///
    /// `move_input` and `sprint` are **held**, not one-frame: a script that
    /// sets a direction once keeps walking until it calls [`Self::stop`] or
    /// sets a new direction. This matches the "input state" shape used by
    /// `input.move` and avoids a missed call becoming a frozen character.
    pub fn clear_commands(&mut self) {
        self.jump_requested = false;
        self.desired_yaw = None;
    }

    /// Stops horizontal movement (clears held direction and sprint).
    pub fn stop(&mut self) {
        self.move_input = Vec2::zero();
        self.sprint = false;
    }
}

fn parse_float(field: &str, raw: &str) -> Result<f32, CharacterControllerError> {
    raw.parse::<f32>()
        .map_err(|_| CharacterControllerError::Malformed(format!("{field}={raw}")))
}

fn check_finite(
    field: &'static str,
    value: f32,
    rule: &'static str,
    valid: bool,
) -> Result<(), CharacterControllerError> {
    if value.is_finite() && valid {
        Ok(())
    } else {
        Err(CharacterControllerError::Invalid {
            field,
            rule,
            value: value.to_string(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_round_trip_and_inputs_are_not_serialized() {
        let mut controller = CharacterController3d::default();
        controller.set_move(3.0, 4.0).unwrap();
        controller.request_jump();
        controller.look(1.25).unwrap();
        controller.grounded = true;
        controller.velocity_y = -2.0;

        let encoded = controller.to_component_str();
        assert!(!encoded.contains("move"));
        assert!(!encoded.contains("jump_requested"));
        assert!(!encoded.contains("grounded"));
        let parsed = CharacterController3d::from_component_str(&encoded).unwrap();
        assert_eq!(parsed.radius, controller.radius);
        assert_eq!(parsed.speed, controller.speed);
        assert_eq!(parsed.move_input, Vec2::zero());
        assert!(!parsed.jump_requested);
        assert_eq!(parsed.desired_yaw, None);
        assert!(!parsed.grounded);
    }

    #[test]
    fn parser_rejects_typos_and_out_of_range_values() {
        assert!(matches!(
            CharacterController3d::from_component_str("speeed=4"),
            Err(CharacterControllerError::UnknownField(_))
        ));
        assert!(matches!(
            CharacterController3d::from_component_str("radius=0"),
            Err(CharacterControllerError::Invalid {
                field: "radius",
                ..
            })
        ));
        assert!(matches!(
            CharacterController3d::from_component_str("max_slope=91"),
            Err(CharacterControllerError::Invalid {
                field: "max_slope_degrees",
                ..
            })
        ));
        assert!(matches!(
            CharacterController3d::from_component_str("enabled=yes"),
            Err(CharacterControllerError::Malformed(_))
        ));
        assert!(CharacterController3d::from_component_str("").is_ok());
    }

    #[test]
    fn movement_is_clamped_to_unit_length_and_commands_clear() {
        let mut controller = CharacterController3d::default();
        controller.set_move(3.0, 4.0).unwrap();
        let input = controller.move_input;
        assert!((input.length() - 1.0).abs() < 1e-6);
        assert!((input.x - 0.6).abs() < 1e-6);
        assert!((input.y - 0.8).abs() < 1e-6);

        controller.request_jump();
        controller.look(0.5).unwrap();
        controller.stop();
        controller.clear_commands();
        assert_eq!(controller.move_input, Vec2::zero());
        assert!(!controller.jump_requested);
        assert_eq!(controller.desired_yaw, None);
    }
}
