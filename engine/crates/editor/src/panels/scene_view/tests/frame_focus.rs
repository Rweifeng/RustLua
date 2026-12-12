//! F 聚焦（`Frame Selected`）的世界坐标语义。
//!
//! 这两条守的是"框在人不在的地方"这一类错误：文档里存的是**局部**变换，而渲染与拾取用的是
//! 父链组合后的世界变换。聚焦若按局部值算，带父级的子实体会被框到错误位置。

use super::*;
use editor::open_project;
use rustlua_infra::logging::LogSink;
use rustlua_scene::scene::Scene;

/// 造一个"父在 (200,0)、子在局部 (100,0)"的 2D 场景 → 子实体的世界位置是 (300,0)。
fn scene_with_child() -> Scene {
    let mut scene = Scene::new("frame-world");
    scene.metadata.insert("spatial".into(), "local".into());
    scene.add_entity(SceneEntityId(1), "Parent", None).unwrap();
    scene
        .add_entity(SceneEntityId(2), "Child", Some(SceneEntityId(1)))
        .unwrap();
    for (id, x) in [(1_u64, 200.0_f32), (2, 100.0)] {
        let entity = scene.entities.get_mut(&SceneEntityId(id)).unwrap();
        entity.components.insert(
            "Transform".into(),
            format!("position={x},0,0;rotation=0,0,0,1;scale=1,1,1"),
        );
        entity.components.insert(
            "Sprite".into(),
            "texture=assets/textures/player.png;size=32x32".into(),
        );
    }
    scene
}

fn app_with_scene(label: &str) -> (EditorApp, PathBuf) {
    let root = copy_sample_project(label);
    let project = open_project(&root).expect("打开工程");
    let mut app = EditorApp::new(project, None, LogSink::new(64));
    app.project_loaded = true;
    let mut document = editor::SceneDocument::new_scene("frame-world");
    document.scene = scene_with_child();
    app.document.current_scene = Some(document);
    app.scene_view_mode = crate::SceneViewMode::View2D;
    app.scene_canvas_rect =
        egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1280.0, 720.0));
    (app, root)
}

/// 聚焦子实体：平移必须按**世界**位置 (300,0) 算，而不是局部 (100,0)。
#[test]
fn focusing_a_child_uses_its_world_position() {
    let (mut app, root) = app_with_scene("focus-world");
    // F 聚焦走文档侧的世界变换（纯函数），不需要先渲染一帧、也不依赖 GPU/字体。
    app.selection
        .set_single(SceneEntityId(2), editor::SelectionSource::Hierarchy);
    let status = app.frame_selection_in_scene_view();
    assert!(status.contains("2D"), "应走 2D 聚焦分支：{status}");

    let zoom = app.scene_zoom;
    // pan = -center * zoom，center 应为世界 (300, 0)。
    assert!(
        (app.scene_state.pan.x + 300.0 * zoom).abs() < 0.5,
        "子实体应按世界 x=300 聚焦，实际 pan={:?} zoom={zoom}",
        app.scene_state.pan
    );
    assert!(
        app.scene_state.pan.y.abs() < 0.5,
        "世界 y=0 应落在面板中心，实际 pan={:?}",
        app.scene_state.pan
    );

    let _ = fs::remove_dir_all(root);
}

/// 3D 聚焦读的是**网格包围盒**而不是固定立方：这条在 `frame.rs` 的纯函数测试里钉住了
/// （`focus_bounds_3d_uses_the_mesh_extent` / `..._unions_every_selected_entity`）。
/// 这里只守一个入口层不变量：选择为空时不能悄悄把相机推到原点。
#[test]
fn framing_without_a_selection_leaves_the_camera_alone() {
    let (mut app, root) = app_with_scene("focus-empty");
    let pan_before = app.scene_state.pan;
    let zoom_before = app.scene_zoom;
    app.selection.clear(editor::SelectionSource::Command);

    let status = app.frame_selection_in_scene_view();

    assert!(status.contains("请先选择"), "{status}");
    assert_eq!(app.scene_state.pan, pan_before, "空选择不得移动视图");
    assert_eq!(app.scene_zoom, zoom_before);

    let _ = fs::remove_dir_all(root);
}
