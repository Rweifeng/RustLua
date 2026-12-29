//! `runtime_scene` 的测试集合：WP12 阶段 1 从 `runtime_scene.rs` 原样搬来的 4 个
//! `#[cfg(test)] mod`（100 项测试）。断言、造数据与读盘路径一律没改——测试走
//! `rustlua_infra::games_dir()`（= `CARGO_MANIFEST_DIR` 向上三级 = 仓库根），与源文件位置无关。
//!
//! 可见性依据（`tasks/done/WP12-host拆分.md` §3.1.5）：本目录里的每个模块都是
//! `runtime_scene` 的后代，`use super::*;` 的 glob 会把父模块的**私有项**一并带下来，
//! 所以搬迁没有把任何私有 helper 改成 `pub`。原 `mod sdf_tests` 顶部三个被多个域文件
//! 共用的 helper 提到本模块，域文件同样靠 `use super::*;` 取到它们。

use super::*;

// WP12 阶段 3b：这些名字原先由 `runtime_scene.rs` 顶部的 use 块带进来（测试靠 glob 取用）。
// 生产代码搬走后父模块的导入被裁掉，这里改由测试自己声明——断言与造数据的路径一字未改。
use rustlua_assets::resource_kind::ResourceKind;
use rustlua_ecs::scheduler::{ScheduleStage, SchedulerError, System};
use rustlua_ecs::transform::Transform3D;
use rustlua_math::math3d::Vec3;
use rustlua_render::frame::SceneMesh;
use rustlua_render::layer::RenderLayer;
use rustlua_render::quad::Quad;
use rustlua_render::sprite::Sprite;
use rustlua_scripting::script::ScriptErrorPolicy;
use rustlua_ui::ui::{UiImage, UiText};
use rustlua_ui::ui_layout::UiRect;

// 示例重组后，展示工程从 examples/ 迁入 examples/game_api/（多项目布局）；
// 此处路径同步修正，恢复 showcase/ui_test 等测试的真实覆盖（M18-03）。
/// 测试直接调提取子步骤（`push_*` / 候选表）时，仍要走与 `vertices()` 相同的只读输入。
pub(crate) fn extract_input(scene: &RuntimeScene, width: u32, height: u32) -> FrameExtractInput {
    FrameExtractInput::capture(
        scene,
        Viewport::new(width.max(1) as f32, height.max(1) as f32).expect("viewport"),
    )
}
fn game_root() -> std::path::PathBuf {
    rustlua_infra::games_dir().join("examples").join("game_api")
}

// 示例工程"逐场景实例化 + 步进"的门已迁到 `host::sample_project`
// （`sample_project_runs_every_scene_headless`）：它**从 scenes/ 目录读**场景清单，
// 因此新增/改名场景不再需要在这里手抄一份名单（名单漂移过：M18-03 与示例工程重建都踩过）。
// 那一组门还一并覆盖脚本编译、API 覆盖率、组件覆盖率与入口菜单接线。

fn production_sample_root() -> std::path::PathBuf {
    rustlua_infra::games_dir().join("examples").join("game_api")
}

/// 写一个只含 `update()` 的临时工程脚本，返回路径（文件名带测试名，避免并行互踩）。
fn write_guard_script(name: &str, body: &str) -> std::path::PathBuf {
    let path = std::env::temp_dir().join(format!("rustlua-{name}-{}.lua", std::process::id()));
    std::fs::write(&path, body).unwrap();
    path
}

/// 拆分批 8 的场景夹具：一台透视相机 + 一个网格（`scene_3d` 以 drawable 为准，没有网格就
/// 直接返回 `None`），可选第二台相机与 `pose=transform`。
fn frame_view_scene(
    name: &str,
    second_camera: Option<&str>,
    camera_payload: &str,
) -> rustlua_scene::scene::Scene {
    let mut scene = rustlua_scene::scene::Scene::new(name);
    let camera = rustlua_scene::scene::SceneEntityId(1);
    let mesh = rustlua_scene::scene::SceneEntityId(2);
    scene.add_entity(camera, "Camera", None).unwrap();
    scene.add_entity(mesh, "Mesh", None).unwrap();
    scene
        .entities
        .get_mut(&camera)
        .unwrap()
        .components
        .insert("Camera".into(), camera_payload.into());
    let entity = scene.entities.get_mut(&mesh).unwrap();
    entity.components.insert(
        "Transform".into(),
        "position=0,0,0;rotation=0,0,0,1;scale=1,1,1".into(),
    );
    entity
        .components
        .insert("MeshRenderer".into(), "mesh=assets/models/test.glb".into());
    if let Some(payload) = second_camera {
        let second = rustlua_scene::scene::SceneEntityId(3);
        scene.add_entity(second, "Camera2", None).unwrap();
        scene
            .entities
            .get_mut(&second)
            .unwrap()
            .components
            .insert("Camera".into(), payload.into());
    }
    scene
}

mod animation_layers;
mod animation_player;
mod camera_physics;
mod character;
mod custom_fonts;
mod dynamic_ui;
mod frame_extraction;
mod frame_ledger;
mod frame_view;
mod gamepad_input;
mod gpu_motion;
mod import_settings;
mod match3_gpu_golden;
mod particle_streams;
mod render_channels;
mod runner_gpu_golden;
mod runtime_snapshot;
mod scene_instantiation;
mod scene_time_parity;
mod scenes_and_clicks;
mod schedule;
mod script_policy;
mod spatial;
mod tilemap;
mod transforms;
mod ui;
mod ui_bindings;
mod ui_controls;
mod ui_interaction;
mod ui_layout;
mod ui_mask_group;
mod ui_scroll;
mod ui_state_transition;
mod ui_text_layout;
mod ui_virtual_list;
mod world_depth;
