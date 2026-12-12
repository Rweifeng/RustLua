//! M92-02 阶段 4：多选批量增删组件（一次提交 = 一条 Undo）。
//!
//! 这一组测试守的是"看起来支持、实际只改主选中"那类缺陷：Inspector 在多选时也显示
//! "添加/移除"按钮，如果命令层仍只作用于主选中，用户会以为改了整批。
//!
//! 目标集合的语义与批量字段编辑同口径：
//! - 添加：选中集合里**还没有**该组件的实体；全都有 ⇒ `NoOp`；
//! - 移除：选中集合里**拥有**该组件的实体；全都没有 ⇒ `NoOp`；
//! - 两类都是"整批一条历史"，`Undo` 一步把整批回滚。

use super::*;

/// 取场景里前 `count` 个实体 id（不写死具体 id，示例工程的实体随演示变化）。
fn first_entities(app: &EditorApp, count: usize) -> Vec<SceneEntityId> {
    let scene = app.document.current_scene.as_ref().expect("应有打开的文档");
    scene.scene.entities.keys().copied().take(count).collect()
}

fn has_component(app: &EditorApp, id: SceneEntityId, name: &str) -> bool {
    app.document
        .current_scene
        .as_ref()
        .and_then(|document| document.scene.entities.get(&id))
        .is_some_and(|entity| entity.components.contains_key(name))
}

/// 用 `Persistent`（无载荷标记组件）做批量添加的载体：它的默认载荷是空串，不依赖
/// 任何字段缓冲，能干净地证明"目标集合 + 一条历史"这两件事。
const MARKER: &str = "Persistent";

#[test]
fn batch_add_component_hits_every_selected_entity_in_one_undo() {
    let (mut app, root) = open_sample_production("batch-add");
    let targets = first_entities(&app, 3);
    assert_eq!(targets.len(), 3, "夹具场景至少要有 3 个实体");
    app.selection.set_many(
        targets.iter().copied(),
        Some(targets[0]),
        editor::SelectionSource::Hierarchy,
    );
    let before = app.history.undo_len();

    let result = app.dispatch(editor::EditorCommand::AddComponentOnSelection {
        component: MARKER.to_owned(),
    });
    assert_eq!(result, CommandResult::Applied, "{}", app.status);
    for id in &targets {
        assert!(
            has_component(&app, *id, MARKER),
            "实体 {} 应被加上组件",
            id.0
        );
    }
    assert_eq!(
        app.history.undo_len(),
        before + 1,
        "整批添加只能产生一条历史"
    );

    let after_batch = app.history.undo_len();
    let undone = app.dispatch(editor::EditorCommand::Undo);
    assert_eq!(
        undone,
        CommandResult::Applied,
        "Undo 被拒绝：{}",
        app.status
    );
    assert_eq!(
        app.history.undo_len(),
        after_batch - 1,
        "Undo 没有消耗场景历史（说明被路由到别的归属）：status={}",
        app.status
    );
    for id in &targets {
        assert!(
            !has_component(&app, *id, MARKER),
            "Undo 一步必须把整批一起回滚（实体 {} 还留着组件）",
            id.0
        );
    }

    let _ = fs::remove_dir_all(root);
}

#[test]
fn batch_add_skips_entities_that_already_have_the_component() {
    let (mut app, root) = open_sample_production("batch-add-skip");
    let targets = first_entities(&app, 3);
    // 先给第一个实体单独加好：批量时它应被跳过，而不是整批被拒绝。
    app.dispatch(editor::EditorCommand::AddComponent {
        entity: targets[0],
        component: MARKER.to_owned(),
    });
    assert!(has_component(&app, targets[0], MARKER));
    let before = app.history.undo_len();

    app.selection.set_many(
        targets.iter().copied(),
        Some(targets[1]),
        editor::SelectionSource::Hierarchy,
    );
    let result = app.dispatch(editor::EditorCommand::AddComponentOnSelection {
        component: MARKER.to_owned(),
    });

    assert_eq!(result, CommandResult::Applied, "{}", app.status);
    assert!(
        app.status.contains('2'),
        "状态栏应说明只改了两处：{}",
        app.status
    );
    for id in &targets[1..] {
        assert!(has_component(&app, *id, MARKER));
    }
    assert_eq!(app.history.undo_len(), before + 1);

    let _ = fs::remove_dir_all(root);
}

#[test]
fn batch_add_is_a_noop_when_every_target_already_has_it() {
    let (mut app, root) = open_sample_production("batch-add-noop");
    let targets = first_entities(&app, 2);
    for id in &targets {
        app.dispatch(editor::EditorCommand::AddComponent {
            entity: *id,
            component: MARKER.to_owned(),
        });
    }
    app.selection.set_many(
        targets.iter().copied(),
        Some(targets[0]),
        editor::SelectionSource::Hierarchy,
    );
    let before = app.history.undo_len();

    let result = app.dispatch(editor::EditorCommand::AddComponentOnSelection {
        component: MARKER.to_owned(),
    });

    assert_eq!(result, CommandResult::NoOp, "{}", app.status);
    assert_eq!(app.history.undo_len(), before, "无变化不得产生历史");

    let _ = fs::remove_dir_all(root);
}

#[test]
fn batch_remove_removes_from_every_selected_entity_in_one_undo() {
    let (mut app, root) = open_sample_production("batch-remove");
    let targets = first_entities(&app, 3);
    for id in &targets {
        app.dispatch(editor::EditorCommand::AddComponent {
            entity: *id,
            component: MARKER.to_owned(),
        });
    }
    app.selection.set_many(
        targets.iter().copied(),
        Some(targets[0]),
        editor::SelectionSource::Hierarchy,
    );
    let before = app.history.undo_len();

    let result = app.dispatch(editor::EditorCommand::RemoveComponentOnSelection {
        component: MARKER.to_owned(),
    });
    assert_eq!(result, CommandResult::Applied, "{}", app.status);
    for id in &targets {
        assert!(
            !has_component(&app, *id, MARKER),
            "实体 {} 的组件应被移除",
            id.0
        );
    }
    assert_eq!(app.history.undo_len(), before + 1);

    app.dispatch(editor::EditorCommand::Undo);
    for id in &targets {
        assert!(has_component(&app, *id, MARKER), "Undo 必须把整批一起恢复");
    }

    let _ = fs::remove_dir_all(root);
}

#[test]
fn batch_remove_skips_entities_without_the_component() {
    let (mut app, root) = open_sample_production("batch-remove-skip");
    let targets = first_entities(&app, 3);
    app.dispatch(editor::EditorCommand::AddComponent {
        entity: targets[0],
        component: MARKER.to_owned(),
    });
    app.selection.set_many(
        targets.iter().copied(),
        Some(targets[0]),
        editor::SelectionSource::Hierarchy,
    );

    let result = app.dispatch(editor::EditorCommand::RemoveComponentOnSelection {
        component: MARKER.to_owned(),
    });

    assert_eq!(result, CommandResult::Applied, "{}", app.status);
    assert!(!has_component(&app, targets[0], MARKER));
    assert!(
        app.status.contains('1'),
        "状态栏应说明只改了一处：{}",
        app.status
    );

    let _ = fs::remove_dir_all(root);
}

#[test]
fn batch_component_ops_are_refused_while_playing() {
    let (mut app, root) = open_sample_production("batch-while-playing");
    let targets = first_entities(&app, 2);
    app.selection.set_many(
        targets.iter().copied(),
        Some(targets[0]),
        editor::SelectionSource::Hierarchy,
    );
    app.play.set_state_for_test(editor::PlayState::Playing);
    let before = app.history.undo_len();

    let add = app.dispatch(editor::EditorCommand::AddComponentOnSelection {
        component: MARKER.to_owned(),
    });
    let remove = app.dispatch(editor::EditorCommand::RemoveComponentOnSelection {
        component: MARKER.to_owned(),
    });

    assert!(
        matches!(add, CommandResult::Rejected(_)),
        "Play 中批量添加必须被拒绝：{add:?}"
    );
    assert!(
        matches!(remove, CommandResult::Rejected(_)),
        "Play 中批量移除必须被拒绝：{remove:?}"
    );
    for id in &targets {
        assert!(!has_component(&app, *id, MARKER));
    }
    assert_eq!(app.history.undo_len(), before, "被拒绝的操作不得写历史");

    let _ = fs::remove_dir_all(root);
}
