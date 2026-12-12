//! 阶段 5 验收：**热重载不重置 Play 期间的编辑改动**。
//!
//! Play 里改的字段落在运行时 ECS 上（`set_scene_entity_transform_preview` 是编辑器拖拽预览
//! 与 Play 编辑共用的写入口）。热重载只换脚本 VM、不重建世界——这条把该不变量钉住：
//! 改磁盘上的 Lua → `reload_scripts` 真的报告 `Reloaded` → 之前写进运行时世界的姿态还在。
//!
//! 用一个**自带的最小工程**而不是示例工程：示例场景的脚本在 `on_create` 里会给实体摆位，
//! 重载会重跑生命周期回调，那种位移是脚本行为，测不出"重载机制有没有清编辑"。

use super::*;
use rustlua_ecs::transform::Vec2;
use rustlua_scripting::script::ReloadStatus;

#[test]
fn hot_reload_keeps_play_time_edits_in_the_runtime_world() {
    engine::host::scene_codecs::install();

    let root = std::env::temp_dir().join(format!(
        "rustlua-hot-reload-edits-{}-{}",
        std::process::id(),
        unique_token()
    ));
    fs::create_dir_all(root.join("scripts")).expect("造工程目录");
    fs::write(root.join("scripts/main.lua"), "function update() end\n").expect("写入口脚本");

    let mut scene = rustlua_scene::scene::Scene::new("probe");
    scene
        .add_entity(SceneEntityId(1), "Probe", None)
        .expect("加实体");
    scene
        .entities
        .get_mut(&SceneEntityId(1))
        .unwrap()
        .components
        .insert(
            "Transform".into(),
            rustlua_ecs::transform::Transform3D::identity().to_component_str(),
        );
    let mut runtime =
        engine::host::RuntimeScene::from_scene(Some(&root), scene).expect("构建运行时");

    // 模拟 Play 期间的编辑：直接写运行时 ECS（与拖拽预览/运行中调参同一条路径）。
    runtime.propagate_spatial_now();
    let before_edit = runtime
        .world_transform_2d_of(SceneEntityId(1))
        .expect("编辑前世界变换");
    let edited = Vec2::new(123.0, 45.0);
    assert!(
        runtime.set_scene_entity_transform_preview(
            SceneEntityId(1),
            edited,
            0.0,
            Vec2::new(1.0, 1.0)
        ),
        "运行时映射里应能找到探针实体"
    );
    runtime.propagate_spatial_now();
    let after_edit = runtime
        .world_transform_2d_of(SceneEntityId(1))
        .expect("编辑后世界变换");
    assert_ne!(
        after_edit.position, before_edit.position,
        "编辑必须真的落到运行时世界（否则后面的断言没有意义）"
    );

    // 改磁盘脚本，让热重载真的发生（否则测的只是 "Unchanged" 分支）。
    fs::write(
        root.join("scripts/main.lua"),
        "function update() return 1 end\n",
    )
    .expect("改写入口脚本");
    let (status, _) = runtime.reload_scripts().expect("热重载脚本");
    assert_eq!(
        status,
        ReloadStatus::Reloaded,
        "脚本内容变了必须真的重载（不是 Unchanged）"
    );

    runtime.propagate_spatial_now();
    let after_reload = runtime
        .world_transform_2d_of(SceneEntityId(1))
        .expect("热重载后实体仍在运行时里");
    assert_eq!(
        after_reload.position, after_edit.position,
        "热重载不得重置 Play 期间的编辑改动：编辑后 {:?}，重载后 {:?}",
        after_edit.position, after_reload.position
    );
    assert_eq!(after_reload.rotation, after_edit.rotation);
    assert_eq!(after_reload.scale, after_edit.scale);

    let _ = fs::remove_dir_all(root);
}
