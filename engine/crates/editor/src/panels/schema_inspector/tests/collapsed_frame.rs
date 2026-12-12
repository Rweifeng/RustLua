//! 帧级自动门：点组件标题行后，**该组件的字段行真的不再画出来**。
//!
//! 折叠的开合语义另有纯函数单测（`toggled_collapse`），但那只证明"状态会翻转"，证明不了
//! "行停止绘制"。这条用真实的 egui 帧跑两遍：第一帧读标题行矩形与字段行计数 → 合成点击 →
//! 第二帧字段行计数必须归零 → 再点一次恢复。

use super::*;
use eframe::egui;

/// 跑一帧 Inspector 的 schema 字段区（带滚动区，贴近真实布局）。
fn frame(context: &egui::Context, app: &mut EditorApp, events: Vec<egui::Event>) {
    let raw = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(800.0, 600.0),
        )),
        events,
        ..Default::default()
    };
    let _ = context.run(raw, |context| {
        egui::CentralPanel::default().show(context, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| {
                app.draw_schema_driven_components(ui);
            });
        });
    });
}

fn rows_drawn(context: &egui::Context, entity: SceneEntityId) -> usize {
    context.data(|data| {
        data.get_temp::<usize>(egui::Id::new(("schema_rows_drawn", entity)))
            .unwrap_or(0)
    })
}

fn header_rect(
    context: &egui::Context,
    entity: SceneEntityId,
    component: &str,
) -> Option<egui::Rect> {
    context.data(|data| {
        data.get_temp::<egui::Rect>(egui::Id::new(("schema_header_rect", entity, component)))
    })
}

/// 合成的"移动到 → 按下 → 松开"，三帧。
fn click_at(context: &egui::Context, app: &mut EditorApp, pos: egui::Pos2) {
    frame(context, app, vec![egui::Event::PointerMoved(pos)]);
    frame(
        context,
        app,
        vec![egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::default(),
        }],
    );
    frame(
        context,
        app,
        vec![egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::default(),
        }],
    );
}

#[test]
fn collapsing_a_component_hides_its_rows_on_the_next_frame() {
    let mut app = app_with_quad();
    let context = egui::Context::default();
    let entity = SceneEntityId(1);

    // 第一帧：Quad 的字段行确实画出来了。
    frame(&context, &mut app, Vec::new());
    let rows_before = rows_drawn(&context, entity);
    assert!(rows_before > 0, "Quad 是 schema 组件，应有字段行");
    let header = header_rect(&context, entity, "Quad").expect("标题行矩形必须被记录");

    // 点标题行：字段行必须整组消失。
    click_at(&context, &mut app, header.center());
    frame(&context, &mut app, Vec::new());
    assert_eq!(
        rows_drawn(&context, entity),
        0,
        "折叠后不该再画任何字段行（折叠前 {rows_before} 行）"
    );
    assert!(
        header_rect(&context, entity, "Quad").is_some(),
        "折叠后标题行本身必须还在（否则没法展开）"
    );

    // 再点一次：恢复原行数。
    let header = header_rect(&context, entity, "Quad").expect("折叠后的标题行矩形");
    click_at(&context, &mut app, header.center());
    frame(&context, &mut app, Vec::new());
    assert_eq!(
        rows_drawn(&context, entity),
        rows_before,
        "再点一次应恢复全部字段行"
    );
}
