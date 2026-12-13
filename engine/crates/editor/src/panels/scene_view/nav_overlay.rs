//! M92-05: editor-side navigation bake preview.
//!
//! The debug overlay is **read-only**: it rasterizes the current scene's
//! static `Collider3d` boxes with the same `NavBakeConfig` used by the runtime
//! (`nav.bake_grid`), then paints blocked cells in the 3D view. This is the
//! editor visualisation of the lightweight navigation volume; it deliberately
//! does not write a new component or cache into the document.

use super::*;
use rustlua_navigation::{NavBakeConfig, NavObstacle};
use rustlua_physics::physics3d::{ColliderDesc3d, ColliderShape3d};

impl EditorApp {
    pub(crate) fn draw_nav_overlay_3d(&self, painter: &egui::Painter, rect: egui::Rect) {
        if !self.show_nav_mesh {
            return;
        }
        let Some(scene) = self.current_scene() else {
            return;
        };
        let mut obstacles = Vec::new();
        let mut min = Vec2::new(f32::INFINITY, f32::INFINITY);
        let mut max = Vec2::new(f32::NEG_INFINITY, f32::NEG_INFINITY);
        for entity in scene.scene.entities.values() {
            let Some(raw) = entity.components.get("Collider3d") else {
                continue;
            };
            let Ok(collider) = ColliderDesc3d::from_component_str(raw) else {
                continue;
            };
            if collider.dynamic {
                continue;
            }
            let transform = entity
                .components
                .get("Transform")
                .and_then(|value| Transform3D::from_component_str(value).ok())
                .unwrap_or_default();
            let center = transform.position + collider.offset;
            let (half_x, half_z) = match collider.shape {
                ColliderShape3d::Cuboid(half) => (half.x, half.z),
                ColliderShape3d::Ball(radius) => (radius, radius),
                ColliderShape3d::Capsule { radius, .. } => (radius, radius),
                ColliderShape3d::Heightfield { .. } => continue,
            };
            if half_x <= 0.0 || half_z <= 0.0 {
                continue;
            }
            let low = Vec2::new(center.x - half_x, center.z - half_z);
            let high = Vec2::new(center.x + half_x, center.z + half_z);
            min = Vec2::new(min.x.min(low.x), min.y.min(low.y));
            max = Vec2::new(max.x.max(high.x), max.y.max(high.y));
            if let Ok(obstacle) = NavObstacle::new(low, high) {
                obstacles.push(obstacle);
            }
        }
        if obstacles.is_empty() || !min.is_finite() || !max.is_finite() {
            return;
        }
        let padding = 3.0;
        let config = NavBakeConfig {
            min: Vec2::new(min.x - padding, min.y - padding),
            max: Vec2::new(max.x + padding, max.y + padding),
            cell_size: 1.0,
            agent_radius: 0.4,
        };
        let Ok(grid) = config.bake(&obstacles) else {
            return;
        };
        let half = grid.cell_size() * 0.5;
        let y = 0.03;
        let fill = egui::Color32::from_rgba_unmultiplied(220, 70, 70, 38);
        let stroke = egui::Stroke::new(
            1.0_f32,
            egui::Color32::from_rgba_unmultiplied(255, 120, 120, 110),
        );
        for (x, z) in grid.blocked_cells().into_iter().take(4096) {
            let center = grid.cell_center((x, z));
            let corners = [
                Vec3::new(center.x - half, y, center.y - half),
                Vec3::new(center.x + half, y, center.y - half),
                Vec3::new(center.x + half, y, center.y + half),
                Vec3::new(center.x - half, y, center.y + half),
            ];
            let mut screen = Vec::with_capacity(4);
            for corner in corners {
                let Some(point) = self.project_to_screen(corner, rect) else {
                    screen.clear();
                    break;
                };
                screen.push(point);
            }
            if screen.len() == 4 {
                painter.add(egui::Shape::convex_polygon(screen, fill, stroke));
            }
        }
        painter.text(
            rect.left_top() + egui::vec2(12.0, 12.0),
            egui::Align2::LEFT_TOP,
            format!(
                "导航烘焙 {}×{} · 阻挡 {} 格 · 红色=阻挡",
                grid.width(),
                grid.height(),
                grid.blocked_cells().len()
            ),
            egui::FontId::proportional(11.0),
            egui::Color32::from_rgba_unmultiplied(220, 180, 120, 210),
        );
    }
}
