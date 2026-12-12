//! 「添加组件」必须对**每一个** schema 组件都可用（M92-02 阶段 2：
//! 新增组件不得强制先手写一整套面板；同理也不得强制先手写一张默认值表才加得进去）。
//!
//! 这张测试同时守两件事：
//! 1. `COMPONENT_REGISTRY` 覆盖 schema 里的全部组件（否则 Add Component 菜单里根本没有它）；
//! 2. `insert_default_component` 写出的默认载荷能被引擎编译器接受（否则"加上了"但加载即报错）。
//!
//! 它刻意用 `builtin_registry()` 作为唯一事实源，而不是再抄一份名单：抄的那份就是会漂移的那份。

use super::*;

/// 一份只有单个实体的场景，专门用来试"默认载荷能不能被接受"。
fn single_entity_document() -> editor::SceneDocument {
    let mut document = editor::SceneDocument::new_scene("defaults");
    document
        .scene
        .add_entity(SceneEntityId(1), "Probe", None)
        .expect("空场景里加实体");
    document
}

#[test]
fn every_schema_component_has_a_default_payload_the_engine_accepts() {
    // 表现层组件的文法由归属 crate 的 codec 提供；不装表时 `Sprite`/`Text` 这类会被
    // 报成"codec 未安装"，测的就不是默认值本身了。编辑器启动时也装同一张表。
    engine::host::scene_codecs::install();
    let registry = rustlua_ecs::component_schema::builtin_registry();
    let inspector = editor::InspectorState::new();
    let mut failures = Vec::new();
    for name in registry.keys().copied() {
        let mut document = single_entity_document();
        match EditorApp::insert_default_component(&mut document, &inspector, SceneEntityId(1), name)
        {
            Ok(()) => {}
            Err(error) => {
                failures.push(format!("{name}: 写入默认值失败：{error}"));
                continue;
            }
        }
        let payload = document.scene.entities[&SceneEntityId(1)]
            .components
            .get(name)
            .cloned()
            .unwrap_or_default();
        match rustlua_scene::typed_scene::validate_component_payload(name, &payload) {
            Some(Ok(())) => {}
            Some(Err(error)) => {
                failures.push(format!("{name}: 默认载荷被拒绝（{payload:?}）：{error}"))
            }
            None => failures.push(format!("{name}: 引擎不认识这个组件名")),
        }
    }
    assert!(
        failures.is_empty(),
        "有 schema 组件加不进去或默认值非法：\n{}",
        failures.join("\n")
    );
}

/// Add Component 的名单必须覆盖 schema 的全部组件（含标记组件 `Persistent`）。
#[test]
fn add_component_registry_covers_every_schema_component() {
    let registry = rustlua_ecs::component_schema::builtin_registry();
    let missing: Vec<&str> = registry
        .keys()
        .copied()
        .filter(|name| !crate::panels::inspector::add_component_registry_has(name))
        .collect();
    assert!(
        missing.is_empty(),
        "这些组件在「添加组件」菜单里不存在：{missing:?}"
    );
}
