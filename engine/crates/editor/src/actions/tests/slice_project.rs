//! M92-07 垂直切片（`examples/game_slice`）的**编辑器制作 / 保存 / 重开**门。
//!
//! 这一条证的不是"运行时能玩"（那在 `engine::host::slice_project`），而是编辑器侧：
//! 打开工程与场景 → 实体/组件结构对得上 → Inspector 改字段 → Undo/Redo →
//! 保存落盘 → 关掉编辑器重开工程 → 内容恢复一致。

use super::*;
use editor::{CommandResult, EditorCommand};
use rustlua_scene::scene::SceneEntityId;

fn slice_project_root() -> PathBuf {
    rustlua_infra::games_dir()
        .join("examples")
        .join("game_slice")
}

fn copy_slice_project(label: &str) -> PathBuf {
    let source = slice_project_root();
    assert!(
        source.join("project.toml").is_file(),
        "slice project missing: {}",
        source.display()
    );
    let root = temp_root(label);
    fs::create_dir_all(&root).unwrap();
    fs::copy(source.join("project.toml"), root.join("project.toml")).unwrap();
    for dir in ["scenes", "scripts", "assets"] {
        copy_dir(&source.join(dir), &root.join(dir));
    }
    root
}

fn open_slice(root: &Path, scene: &str) -> EditorApp {
    let project = open_project(root).expect("open slice project");
    let mut app = EditorApp::new(project, None, LogSink::new(64));
    app.project_loaded = true;
    app.open_scene_resource(PathBuf::from(scene));
    assert!(
        app.document.current_scene.is_some(),
        "open {scene} failed: {}",
        app.status
    );
    app
}

fn named(app: &EditorApp, name: &str) -> SceneEntityId {
    app.document
        .current_scene
        .as_ref()
        .expect("scene open")
        .scene
        .entities
        .values()
        .find(|entity| entity.name == name)
        .unwrap_or_else(|| panic!("entity {name} missing"))
        .id
}

fn component(app: &EditorApp, id: SceneEntityId, name: &str) -> String {
    app.document
        .current_scene
        .as_ref()
        .expect("scene open")
        .scene
        .entities
        .get(&id)
        .unwrap_or_else(|| panic!("entity {id:?} missing"))
        .components
        .get(name)
        .unwrap_or_else(|| panic!("entity {id:?} has no {name}"))
        .clone()
}

fn nested_prefab_roots(app: &EditorApp) -> usize {
    app.document
        .current_scene
        .as_ref()
        .expect("scene open")
        .scene
        .entities
        .values()
        .filter(|entity| entity.metadata.contains_key("prefab.outer_id"))
        .count()
}

#[test]
fn slice_project_opens_edits_saves_and_reopens_without_losing_content() {
    let root = copy_slice_project("slice-editor");

    // ① 打开：结构要与场景文件一致（玩家、守卫、碎片、嵌套实例、UI 根）。
    let mut app = open_slice(&root, "scenes/arena.scene");
    {
        let scene = &app.document.current_scene.as_ref().unwrap().scene;
        assert_eq!(scene.entities.len(), 19, "arena 场景实体数");
        let player = named(&app, "Player");
        for component_name in [
            "Transform",
            "MeshRenderer",
            "Animation3D",
            "CharacterController3d",
            "Script",
        ] {
            assert!(
                !component(&app, player, component_name).is_empty(),
                "Player should carry {component_name}"
            );
        }
        assert_eq!(
            nested_prefab_roots(&app),
            4,
            "两座哨站各嵌一个守卫与一枚碎片"
        );
        for name in ["ShardA", "ShardB", "ShardC"] {
            named(&app, name);
        }
    }

    // ② Inspector 改字段：角色速度 5 → 6.5，Undo/Redo 都要真的作用在组件串上。
    let player = named(&app, "Player");
    assert_eq!(
        app.dispatch(EditorCommand::SetComponentField {
            entity: player,
            component: "CharacterController3d".to_owned(),
            field: "speed".to_owned(),
            value: "6.5".to_owned(),
        }),
        CommandResult::Applied,
        "set speed: {}",
        app.status
    );
    assert!(
        component(&app, player, "CharacterController3d").contains("speed=6.5"),
        "speed edit should land in the component string"
    );
    assert_eq!(app.dispatch(EditorCommand::Undo), CommandResult::Applied);
    assert!(
        component(&app, player, "CharacterController3d").contains("speed=5"),
        "undo should restore the original speed"
    );
    assert_eq!(app.dispatch(EditorCommand::Redo), CommandResult::Applied);
    assert!(component(&app, player, "CharacterController3d").contains("speed=6.5"));

    // ③ 保存落盘：磁盘上必须是新值（编辑器自己的序列化路径，不是测试里手写）。
    assert!(
        app.save_scene(),
        "save_scene should succeed: {}",
        app.status
    );
    let saved = fs::read_to_string(root.join("scenes/arena.scene")).expect("read saved scene");
    assert!(
        saved.contains("speed=6.5"),
        "saved scene should keep the edit"
    );
    let title = fs::read_to_string(root.join("scenes/title.scene")).expect("read title scene");
    assert!(title.contains("StartButton") && title.contains("UiEvents"));

    // ④ 关掉编辑器、重开工程：内容恢复一致（不是"文件还在"而已，是文档解出来一样）。
    drop(app);
    let reopened = open_slice(&root, "scenes/arena.scene");
    let player = named(&reopened, "Player");
    assert!(
        component(&reopened, player, "CharacterController3d").contains("speed=6.5"),
        "reopened project must show the saved speed"
    );
    assert_eq!(
        reopened
            .document
            .current_scene
            .as_ref()
            .unwrap()
            .scene
            .entities
            .len(),
        19,
        "reopened arena keeps every entity"
    );
    assert_eq!(nested_prefab_roots(&reopened), 4);

    // ⑤ 标题场景也能在编辑器里打开（同一份工程、另一张文档）。
    let mut title_app = open_slice(&root, "scenes/title.scene");
    assert!(
        title_app
            .document
            .current_scene
            .as_ref()
            .unwrap()
            .scene
            .entities
            .len()
            >= 10
    );
    let start = named(&title_app, "StartButton");
    assert!(
        component(&title_app, start, "UiEvents").contains("click"),
        "main-menu button should have a click binding"
    );
    // Play/Stop 的文档隔离由 M92-02 的 Play 状态机与 GUI smoke 覆盖；这里只确认
    // Stop 在未开跑时是安全 no-op（不会改文档），避免把无 GPU 的 CI 变成假红。
    let before = title_app
        .document
        .current_scene
        .as_ref()
        .unwrap()
        .scene
        .to_text();
    title_app.stop();
    let after = title_app
        .document
        .current_scene
        .as_ref()
        .unwrap()
        .scene
        .to_text();
    assert_eq!(
        before, after,
        "Stop without Play must not touch the document"
    );

    let _ = fs::remove_dir_all(&root);
}
