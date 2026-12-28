//! 动态 UI 的锚点与层级入口（G04 / G06 / G09）：`ui.anchor` / `ui.layer` / `ui.render_layer`。
//!
//! 与 `ui_lua` / `ui_panel_lua` 共享同一张 `ui` 表与 `Handle<UiState>`：
//! - `ui.anchor(id, ax, ay [, dx [, dy [, space]]])` 决定元素随视口缩放/贴边的规则；
//! - `ui.layer(id, layer [, order])` 决定桶内的绘制子序；
//! - `ui.render_layer(id, "world_ui" | "screen_ui")` 决定落进哪个 `RenderLayer` 桶。
//!
//! 三者都只改 `DynamicUiPlacement` 里的字段，互不覆盖，且**不改任何既有 Lua 签名**，
//! 因此旧脚本零改动、旧画面逐字一致（默认 `Screen` + `[0,0]` + `0,0` + `ScreenUI`）。

use crate::ui::{DynamicUiPlacement, UiLayoutSpace, UiRenderLayer};
use crate::ui_state::UiState;
use mlua::{Lua, Result as LuaResult, Table};
use rustlua_lua_api::{Handle, api_error};

pub fn install(lua: &Lua, table: Table, state: &Handle<UiState>) -> LuaResult<()> {
    let ui = table;
    let s = state.clone();
    ui.set(
        "anchor",
        lua.create_function(
            move |_,
                  (id, ax, ay, dx, dy, space): (
                String,
                f32,
                f32,
                Option<f32>,
                Option<f32>,
                Option<String>,
            )| {
                if !ax.is_finite()
                    || !ay.is_finite()
                    || !(0.0..=1.0).contains(&ax)
                    || !(0.0..=1.0).contains(&ay)
                {
                    return Err(api_error("ui.anchor ax/ay must be finite and in 0..=1"));
                }
                let dx = dx.unwrap_or(0.0);
                let dy = dy.unwrap_or(0.0);
                if !dx.is_finite() || !dy.is_finite() {
                    return Err(api_error("ui.anchor dx/dy must be finite"));
                }
                let space = match space.as_deref() {
                    None | Some("canvas") => UiLayoutSpace::Canvas,
                    Some("screen") => UiLayoutSpace::Screen,
                    Some(other) => {
                        return Err(api_error(format!(
                            "ui.anchor space must be canvas/screen, got {other}"
                        )));
                    }
                };
                let mut ui = s.borrow_mut()?;
                // 只改 anchor/space/position，保留 layer/order：`ui.anchor` 与 `ui.layer`
                // 可以按任意顺序调用。
                let mut updated = 0;
                let mut patch = |placement: &mut DynamicUiPlacement| {
                    placement.space = space;
                    placement.anchor = [ax, ay];
                    updated += 1;
                };
                if let Some(text) = ui.texts_mut().get_mut(&id) {
                    text.position = [dx, dy];
                    patch(&mut text.placement);
                }
                if let Some(bar) = ui.bars_mut().get_mut(&id) {
                    bar.position = [dx, dy];
                    patch(&mut bar.placement);
                }
                if let Some(panel) = ui.panels_mut().get_mut(&id) {
                    panel.position = [dx, dy];
                    patch(&mut panel.placement);
                }
                if let Some(image) = ui.images_mut().get_mut(&id) {
                    image.position = [dx, dy];
                    patch(&mut image.placement);
                }
                if let Some(grid) = ui.grids_mut().get_mut(&id) {
                    grid.position = [dx, dy];
                    patch(&mut grid.placement);
                }
                Ok(updated > 0)
            },
        )?,
    )?;
    let s = state.clone();
    ui.set(
        "layer",
        lua.create_function(move |_, (id, layer, order): (String, i64, Option<i64>)| {
            let layer =
                i32::try_from(layer).map_err(|_| api_error("ui.layer layer out of i32 range"))?;
            let order = order.unwrap_or(0);
            let order =
                i32::try_from(order).map_err(|_| api_error("ui.layer order out of i32 range"))?;
            let mut ui = s.borrow_mut()?;
            let patch = |placement: &mut DynamicUiPlacement| {
                placement.layer = layer;
                placement.order = order;
            };
            let mut updated = false;
            if let Some(text) = ui.texts_mut().get_mut(&id) {
                patch(&mut text.placement);
                updated = true;
            }
            if let Some(bar) = ui.bars_mut().get_mut(&id) {
                patch(&mut bar.placement);
                updated = true;
            }
            if let Some(panel) = ui.panels_mut().get_mut(&id) {
                patch(&mut panel.placement);
                updated = true;
            }
            if let Some(image) = ui.images_mut().get_mut(&id) {
                patch(&mut image.placement);
                updated = true;
            }
            if let Some(grid) = ui.grids_mut().get_mut(&id) {
                patch(&mut grid.placement);
                updated = true;
            }
            Ok(updated)
        })?,
    )?;
    let s = state.clone();
    ui.set(
        "render_layer",
        lua.create_function(move |_, (id, layer): (String, String)| {
            let layer = match layer.as_str() {
                "world_ui" => UiRenderLayer::WorldUI,
                "screen_ui" => UiRenderLayer::ScreenUI,
                other => {
                    return Err(api_error(format!(
                        "ui.render_layer must be world_ui/screen_ui, got {other}"
                    )));
                }
            };
            let mut ui = s.borrow_mut()?;
            // 只改 render_layer，保留 space/anchor/layer/order：三个入口可以按任意顺序调用。
            let patch = |placement: &mut DynamicUiPlacement| {
                placement.render_layer = layer;
            };
            let mut updated = false;
            if let Some(text) = ui.texts_mut().get_mut(&id) {
                patch(&mut text.placement);
                updated = true;
            }
            if let Some(bar) = ui.bars_mut().get_mut(&id) {
                patch(&mut bar.placement);
                updated = true;
            }
            if let Some(panel) = ui.panels_mut().get_mut(&id) {
                patch(&mut panel.placement);
                updated = true;
            }
            if let Some(image) = ui.images_mut().get_mut(&id) {
                patch(&mut image.placement);
                updated = true;
            }
            if let Some(grid) = ui.grids_mut().get_mut(&id) {
                patch(&mut grid.placement);
                updated = true;
            }
            Ok(updated)
        })?,
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui_lua;
    use crate::ui_panel_lua;

    fn installed() -> (Lua, Table, Handle<UiState>) {
        let lua = Lua::new();
        let ui = lua.create_table().unwrap();
        let state = UiState::handle();
        ui_lua::install(&lua, ui.clone(), &state).unwrap();
        ui_panel_lua::install(&lua, ui.clone(), &state).unwrap();
        install(&lua, ui.clone(), &state).unwrap();
        lua.globals().set("ui", &ui).unwrap();
        (lua, ui, state)
    }

    #[test]
    fn anchor_and_layer_compose_and_validate() {
        let (lua, _ui, state) = installed();
        lua.load(
            r#"
            ui.panel("card", 10, 20, 100, 50, 1, 1, 1, 1)
            ui.text_at("card", 12, 24, "HP", 1.0, 14, "right")
            assert(ui.layer("card", 7, 2) == true)
            assert(ui.anchor("card", 1, 0.5, -12, 4) == true)
            assert(ui.render_layer("card", "world_ui") == true)
            assert(ui.anchor("ghost", 1, 0) == false)
            assert(ui.layer("ghost", 1) == false)
            assert(ui.render_layer("ghost", "screen_ui") == false)
            assert(not pcall(function() ui.anchor("card", 1.5, 0) end))
            assert(not pcall(function() ui.layer("card", 1, 1 << 40) end))
            assert(not pcall(function() ui.render_layer("card", "overlay") end))
            assert(not pcall(function() ui.text_at("bad", 0, 0, "x", 1, 12, "justify") end))
            "#,
        )
        .exec()
        .unwrap();
        state.with(|ui| {
            let panel = ui.panels().get("card").expect("panel");
            assert_eq!(panel.placement.anchor, [1.0, 0.5]);
            assert_eq!(panel.placement.space, UiLayoutSpace::Canvas);
            assert_eq!(panel.position, [-12.0, 4.0]);
            assert_eq!((panel.placement.layer, panel.placement.order), (7, 2));
            assert_eq!(panel.placement.render_layer, UiRenderLayer::WorldUI);
            let text = ui.texts().get("card").expect("text");
            assert_eq!(text.placement.anchor, [1.0, 0.5]);
            assert_eq!(text.align, crate::ui::TextAlign::Right);
            assert_eq!((text.placement.layer, text.placement.order), (7, 2));
            assert_eq!(text.placement.render_layer, UiRenderLayer::WorldUI);
        });
    }
}
