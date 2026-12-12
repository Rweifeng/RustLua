//! 3D 场景视图的覆盖层：实体标记/名字的显示开关只影响画层，不动物体列表。

use super::super::view_3d::{
    VIEW_GIZMO_RADIUS, cull_metrics_text, view_gizmo_axes, view_gizmo_hit,
};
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
/// 视锥角点：近/远平面各 4 个，半宽半高由 `fov_y` 与比例推出。
#[test]
fn frustum_corners_sit_at_the_near_and_far_planes() {
    let camera = rustlua_camera::camera::Camera3D::perspective(
        Vec3::new(0.0, 0.0, 0.0),
        Vec3::new(0.0, 0.0, -1.0),
        std::f32::consts::FRAC_PI_2,
        1.0,
        10.0,
    )
    .expect("90° 视锥相机");
    let corners = camera_frustum_corners(&camera, 1.0).expect("有效视锥");
    // 90° 竖直 FOV + 1:1 比例：半宽 = 半高 = tan(45°) × 距离 = 距离。
    for corner in &corners[..4] {
        assert!((corner.z + 1.0).abs() < 1e-4, "近平面 z=-1：{corner:?}");
        assert!(
            (corner.x.abs() - 1.0).abs() < 1e-3,
            "近平面半宽 1：{corner:?}"
        );
    }
    for corner in &corners[4..] {
        assert!((corner.z + 10.0).abs() < 1e-4, "远平面 z=-10：{corner:?}");
        assert!(
            (corner.x.abs() - 10.0).abs() < 1e-2,
            "远平面半宽 10：{corner:?}"
        );
    }
}

/// 退化输入不画：near<=0、far<=near、比例<=0、fov 越界都返回 None。
#[test]
fn degenerate_frustum_inputs_are_refused() {
    let mut camera = rustlua_camera::camera::Camera3D::perspective(
        Vec3::ZERO,
        Vec3::new(0.0, 0.0, -1.0),
        1.0,
        0.1,
        10.0,
    )
    .expect("相机");
    assert!(camera_frustum_corners(&camera, 0.0).is_none(), "比例为 0");
    camera.near = 0.0;
    assert!(camera_frustum_corners(&camera, 1.0).is_none(), "near=0");
    camera.near = 0.1;
    camera.far = 0.05;
    assert!(camera_frustum_corners(&camera, 1.0).is_none(), "far<near");
    camera.far = 10.0;
    camera.fov_y = std::f32::consts::PI;
    assert!(camera_frustum_corners(&camera, 1.0).is_none(), "fov 越界");
    assert_eq!(FRUSTUM_EDGES.len(), 12, "视锥有 12 条棱");
    assert!(
        FRUSTUM_EDGES
            .iter()
            .all(|(from, to)| *from < 8 && *to < 8 && from != to),
        "棱必须连接 8 个角点中的两个"
    );
}
/// 「显示相机视锥（3D）」是菜单开关：开/关只改视图态并回显状态栏。
#[test]
fn camera_frustum_overlay_toggles_from_the_menu() {
    let mut app = interaction_app();
    assert!(!app.show_camera_frustum, "默认不画视锥");
    app.run_menu_action(crate::menu::MenuAction::ToggleCameraFrustum);
    assert!(app.show_camera_frustum);
    assert!(
        app.status.contains("视锥"),
        "状态栏要说明切换：{}",
        app.status
    );
    app.run_menu_action(crate::menu::MenuAction::ToggleCameraFrustum);
    assert!(!app.show_camera_frustum);
}
/// 剔除读数的一行文本：候选为 0 时不说百分比（纯 2D 帧别误读成"没剔除"）。
#[test]
fn cull_metrics_text_reports_ratio_and_handles_empty_candidates() {
    assert_eq!(cull_metrics_text(10, 4, 6), "剔除：视锥 4/10（40%） draw 6");
    assert_eq!(cull_metrics_text(0, 0, 12), "剔除：无 3D 候选（draw 12）");
    // 全部剔掉也不除以零/越界。
    assert_eq!(cull_metrics_text(3, 3, 0), "剔除：视锥 3/3（100%） draw 0");
}

/// 「显示剔除读数（3D）」是菜单开关：开/关只改视图态并回显状态栏。
#[test]
fn cull_metrics_overlay_toggles_from_the_menu() {
    let mut app = interaction_app();
    assert!(!app.show_cull_metrics, "默认不显示剔除读数");
    app.run_menu_action(crate::menu::MenuAction::ToggleCullMetrics);
    assert!(app.show_cull_metrics);
    assert!(
        app.status.contains("剔除读数"),
        "状态栏要说明切换：{}",
        app.status
    );
    app.run_menu_action(crate::menu::MenuAction::ToggleCullMetrics);
    assert!(!app.show_cull_metrics);
}
