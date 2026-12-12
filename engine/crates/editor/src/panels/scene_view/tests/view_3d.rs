//! 3D 场景视图的覆盖层：实体标记/名字的显示开关只影响画层，不动物体列表。

use super::super::view_3d::{VIEW_GIZMO_RADIUS, view_gizmo_axes, view_gizmo_hit};
use super::*;

/// 画一帧 3D 场景视图（不经过 dock，避免层级面板里的同名文本混进读数），
/// 返回这一帧画出的所有文本。
fn draw_3d_view_texts(app: &mut EditorApp) -> Vec<String> {
    let ctx = egui::Context::default();
    let raw = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(800.0, 600.0),
        )),
        ..Default::default()
    };
    let output = ctx.run(raw, |ctx| {
        egui::CentralPanel::default().show(ctx, |ui| app.draw_scene_view_3d(ui));
    });
    output
        .shapes
        .iter()
        .filter_map(|clipped| match &clipped.shape {
            egui::Shape::Text(text) => Some(text.galley.text().to_string()),
            _ => None,
        })
        .collect()
}

#[test]
fn entity_label_overlay_toggle_hides_3d_names_only() {
    let root = copy_sample_project("entity-labels");
    let project = open_project(&root).unwrap();
    let mut app = EditorApp::new(project, None, LogSink::new(64));
    app.refresh_resources();
    app.open_scene_resource(PathBuf::from("scenes/demo3d.scene"));
    app.scene_view_mode = crate::SceneViewMode::View3D;

    let shown = draw_3d_view_texts(&mut app);
    let entities = app.scene_view_3d_typed.entities.len();
    assert!(entities >= 2, "样例 3D 场景必须有可标名的实体");
    assert!(
        shown.iter().any(|text| text == "SkeletonWarrior"),
        "默认应画出实体名：{shown:?}"
    );

    app.show_entity_labels = false;
    let hidden = draw_3d_view_texts(&mut app);
    assert!(
        !hidden.iter().any(|text| text == "SkeletonWarrior"),
        "关掉覆盖层后不应再画实体名：{hidden:?}"
    );
    // 画层关掉不动数据源：点选与 Gizmo 仍吃这一份列表。
    assert_eq!(app.scene_view_3d_typed.entities.len(), entities);
    let _ = fs::remove_dir_all(root);
}
/// 视图 Gizmo 的药丸位置跟相机朝向走：yaw=0/pitch=0（看向 -Z）时，
/// X 在右、Y 在上、Z 几乎压在中心（正对镜头）。
#[test]
fn view_gizmo_axes_follow_the_camera_orientation() {
    let center = egui::pos2(200.0, 200.0);
    let axes = view_gizmo_axes(0.0, 0.0, center, VIEW_GIZMO_RADIUS);
    let pill = |axis: GizmoAxis| {
        axes.iter()
            .find(|(candidate, _, _)| *candidate == axis)
            .map(|(_, pos, _)| *pos)
            .expect("三个轴都应画出来")
    };
    assert!(pill(GizmoAxis::X).x > center.x + 10.0, "X 在右");
    assert!(pill(GizmoAxis::Y).y < center.y - 10.0, "Y 在上");
    assert!(
        (pill(GizmoAxis::Z) - center).length() < 1.0,
        "正对镜头时 Z 应压在中心：{:?}",
        pill(GizmoAxis::Z)
    );
}

/// 点 X 药丸 = 相机转到 +X 轴上正视；点空白不改变视角。
#[test]
fn clicking_an_axis_pill_snaps_the_camera_onto_that_axis() {
    let center = egui::pos2(200.0, 200.0);
    let (yaw, pitch) = (0.0_f32, 0.0_f32);
    let x_pill = view_gizmo_axes(yaw, pitch, center, VIEW_GIZMO_RADIUS)
        .into_iter()
        .find(|(axis, _, _)| *axis == GizmoAxis::X)
        .map(|(_, pos, _)| pos)
        .expect("X 药丸");
    let (next_yaw, next_pitch) =
        view_gizmo_hit((yaw, pitch), center, VIEW_GIZMO_RADIUS, x_pill).expect("应命中 X 药丸");
    assert!((next_yaw - std::f32::consts::FRAC_PI_2).abs() < 1e-4);
    assert!(next_pitch.abs() < 1e-4);

    // 用这对角度算出的相机位置应落在 +X 上看回目标。
    let mut app = interaction_app();
    app.editor_camera.yaw = next_yaw;
    app.editor_camera.pitch = next_pitch;
    let camera = app.editor_camera();
    let offset = camera.position - camera.target;
    assert!(
        (offset.x - offset.length()).abs() < 1.0e-3 && offset.y.abs() < 1.0e-3,
        "相机应位于目标 +X 方向：{offset:?}"
    );

    assert!(
        view_gizmo_hit(
            (yaw, pitch),
            center,
            VIEW_GIZMO_RADIUS,
            center + egui::vec2(0.0, 0.0)
        )
        .is_some(),
        "中心命中的是正对镜头的 Z 药丸"
    );
    assert!(
        view_gizmo_hit(
            (yaw, pitch),
            center,
            VIEW_GIZMO_RADIUS,
            center + egui::vec2(-100.0, 0.0)
        )
        .is_none(),
        "圆盘之外不应命中药丸"
    );
}
/// 相机切换是**单一判定点**：默认编辑器轨道相机，打开后渲染不传覆盖相机（宿主按
/// `enabled`/`set_active` 选场景相机），再点一次切回来。
#[test]
fn scene_camera_switch_changes_the_render_override() {
    let mut app = interaction_app();
    assert!(
        app.scene3d_camera_override().is_some(),
        "默认用编辑器轨道相机"
    );

    app.run_menu_action(crate::menu::MenuAction::ToggleSceneCamera);
    assert!(
        app.scene3d_camera_override().is_none(),
        "开启后应由宿主按场景相机选帧"
    );
    assert!(
        app.status.contains("场景相机"),
        "状态栏要说明切换：{}",
        app.status
    );

    app.run_menu_action(crate::menu::MenuAction::ToggleSceneCamera);
    assert!(
        app.scene3d_camera_override().is_some(),
        "再点一次切回轨道相机"
    );
}
