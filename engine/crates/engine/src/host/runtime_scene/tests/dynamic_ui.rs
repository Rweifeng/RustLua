//! M92-11 / M92-15：动态 UI 三件套（G04 锚点 / G05 文本对齐 / G06 显式层级）与
//! G09 世界 UI 桶的像素/顶点 golden。
//!
//! 全部走无项目根 `from_scene_edit(None, _)`：内置 5×7 点阵字体、SDF/矢量档均不可用，
//! 顶点坐标是确定量（ASCII 每字符 advance=6+1=7px，字号 12 ⇒ scale=1）。

use super::*;
use rustlua_render::layer::{OVERLAY_DRAW_ORDER, layered_indices};
use rustlua_render::render_plan::{FrameFacts, RenderPass, RenderPlan};
use rustlua_scene::scene::Scene;

fn pixel_bounds(vertices: &[OverlayVertex], width: u32, height: u32) -> [f32; 4] {
    let w = width.max(1) as f32;
    let h = height.max(1) as f32;
    vertices.iter().fold(
        [
            f32::INFINITY,
            f32::INFINITY,
            f32::NEG_INFINITY,
            f32::NEG_INFINITY,
        ],
        |mut bounds, vertex| {
            let x = (vertex.position[0] + 1.0) * 0.5 * w;
            let y = (1.0 - vertex.position[1]) * 0.5 * h;
            bounds[0] = bounds[0].min(x);
            bounds[1] = bounds[1].min(y);
            bounds[2] = bounds[2].max(x);
            bounds[3] = bounds[3].max(y);
            bounds
        },
    )
}

/// 只提动态 UI 的 draw 段（按发出顺序）及其像素包围盒。
fn dynamic_draws(
    runtime: &mut RuntimeScene,
    width: u32,
    height: u32,
) -> Vec<(RenderLayer, [f32; 4], [f32; 4])> {
    let input = extract_input(runtime, width, height);
    let mut vertices = Vec::new();
    let mut draws = Vec::new();
    let mut vector_vertices = Vec::new();
    let mut vector_glyphs = Vec::new();
    let mut vector_segments = Vec::new();
    runtime
        .push_dynamic_ui(
            &mut vertices,
            &mut draws,
            &mut vector_vertices,
            &mut vector_glyphs,
            &mut vector_segments,
            width,
            height,
            &input,
        )
        .expect("push_dynamic_ui");
    draws
        .iter()
        .map(|draw| {
            let start = draw.start as usize;
            let range = &vertices[start..start + draw.count as usize];
            (
                draw.render_layer,
                range.first().map_or([0.0; 4], |v| v.color),
                pixel_bounds(range, width, height),
            )
        })
        .collect()
}

/// 找第一块颜色匹配 `rgba` 的动态 draw（用于按颜色识别元素）。
fn draw_by_color(draws: &[(RenderLayer, [f32; 4], [f32; 4])], rgba: [f32; 4]) -> [f32; 4] {
    draws
        .iter()
        .find(|(_, color, _)| color.iter().zip(rgba).all(|(a, b)| (a - b).abs() < 1e-3))
        .map(|(_, _, bounds)| *bounds)
        .unwrap_or_else(|| panic!("找不到颜色 {rgba:?} 对应的动态 draw"))
}

/// G04：锚点 + Canvas 设计分辨率下，同一界面在两档分辨率的归一化矩形完全一致。
#[test]
fn anchor_keeps_relative_rect_across_resolutions() {
    let mut runtime =
        RuntimeScene::from_scene_edit(None, Scene::new("g04_anchor")).expect("runtime");
    runtime.set_ui_reference([720.0, 1280.0]);
    runtime
        .with_script(|lua| {
            lua.execute_console(
                r#"
                ui.panel("bottom_card", 0, 0, 360, 120, 1, 0, 0, 1)
                ui.anchor("bottom_card", 0.5, 1.0, 0, -20)
                ui.panel("top_right", 0, 0, 100, 40, 0, 1, 0, 1)
                ui.anchor("top_right", 1.0, 0.0, -16, 16)
                ui.bar("hp", 0, 0, 200, 12, 0.5, 0, 0, 1)
                ui.anchor("hp", 1.0, 1.0, -16, -16)
                assert(ui.panel_get("bottom_card").anchor_x == 0.5)
                assert(ui.panel_get("bottom_card").space == 'canvas')
                "#,
            )
        })
        .expect("g04 script");

    let small = dynamic_draws(&mut runtime, 720, 1280);
    let large = dynamic_draws(&mut runtime, 1440, 2560);
    assert_eq!(small.len(), large.len());

    for ((_, _, s), (_, _, l)) in small.iter().zip(large.iter()) {
        let normalized_s = [s[0] / 720.0, s[1] / 1280.0, s[2] / 720.0, s[3] / 1280.0];
        let normalized_l = [l[0] / 1440.0, l[1] / 2560.0, l[2] / 1440.0, l[3] / 2560.0];
        for (a, b) in normalized_s.iter().zip(normalized_l.iter()) {
            assert!(
                (a - b).abs() < 1e-3,
                "锚定元素在 720x1280 与 1440x2560 的归一化矩形不一致：{normalized_s:?} vs {normalized_l:?}"
            );
        }
    }
    // bottom_card 在 720x1280 下应为 x=180..540, y=1140..1260。
    let card = draw_by_color(&small, [1.0, 0.0, 0.0, 1.0]);
    assert!((card[0] - 180.0).abs() < 1e-3, "{card:?}");
    assert!((card[2] - 540.0).abs() < 1e-3, "{card:?}");
    assert!((card[1] - 1140.0).abs() < 1e-3, "{card:?}");
    assert!((card[3] - 1260.0).abs() < 1e-3, "{card:?}");
}

/// G05：`ui.text_at` 第 7 参 align 用与渲染同口径的 measure 平移字形。
/// "AB" 在内置点阵字体下宽 14px（2 × (6+1)），故 center 左移 7px、right 左移 14px。
#[test]
fn text_at_align_shifts_glyphs_by_measured_width() {
    let mut runtime =
        RuntimeScene::from_scene_edit(None, Scene::new("g05_align")).expect("runtime");
    runtime
        .with_script(|lua| {
            lua.execute_console(
                r#"
                ui.text_at("left", 100, 20, "AB", 1.0, 12, "left")
                ui.text_at("center", 100, 40, "AB", 1.0, 12, "center")
                ui.text_at("right", 100, 60, "AB", 1.0, 12, "right")
                assert(ui.text_get("center").align == 'center')
                assert(not pcall(function() ui.text_at("bad", 0, 0, "x", 1, 12, "justify") end))
                "#,
            )
        })
        .expect("g05 script");

    let draws = dynamic_draws(&mut runtime, 320, 180);
    assert_eq!(draws.len(), 3);
    // 三条文本按 id 字典序发射：center / left / right。
    let bounds: Vec<[f32; 4]> = draws.iter().map(|(_, _, b)| *b).collect();
    assert!(
        (bounds[0][0] - 93.0).abs() < 1e-3,
        "center: {:?}",
        bounds[0]
    );
    assert!((bounds[1][0] - 100.0).abs() < 1e-3, "left: {:?}", bounds[1]);
    assert!((bounds[2][0] - 86.0).abs() < 1e-3, "right: {:?}", bounds[2]);
    for b in &bounds {
        assert!((b[2] - b[0] - 12.0).abs() < 1e-3, "字形宽度应一致: {b:?}");
    }
}

/// G06：`ui.layer` / `order` 在 `RenderLayer::ScreenUI` 桶内重排绘制次序，不新增 pass。
#[test]
fn explicit_layer_reorders_screen_ui_without_new_pass() {
    let mut runtime =
        RuntimeScene::from_scene_edit(None, Scene::new("g06_layer")).expect("runtime");
    runtime
        .with_script(|lua| {
            lua.execute_console(
                r#"
                ui.panel("base", 0, 0, 80, 40, 1, 0, 0, 1)
                ui.bar("hp", 0, 0, 80, 8, 0.5, 0, 1, 0)
                ui.text_at("title", 0, 0, "AB", 1.0, 12)
                assert(ui.layer("base", 0, 0) == true)
                assert(ui.layer("hp", 0, 0) == true)
                assert(ui.layer("title", 0, 0) == true)
                "#,
            )
        })
        .expect("g06 script");

    // 默认全 0：沿用旧五层顺序 panel → bar → text。
    let colors_of = |draws: &[(RenderLayer, [f32; 4], [f32; 4])]| -> Vec<[f32; 4]> {
        draws
            .iter()
            .filter_map(|(layer, color, _)| {
                assert_eq!(*layer, RenderLayer::ScreenUI, "不得新增 pass");
                // bar 的底色+填充打包在同一个 draw 里，首顶点是底色 [0.12,0.12,0.15,0.75]。
                if color[0] == 1.0 && color[1] == 0.0 {
                    Some([1.0, 0.0, 0.0, 1.0])
                } else if (color[0] - 0.12).abs() < 1e-3 && (color[3] - 0.75).abs() < 1e-3 {
                    Some([0.0, 1.0, 0.0, 1.0])
                } else if color == &[1.0, 1.0, 1.0, 1.0] {
                    Some([1.0, 1.0, 1.0, 1.0])
                } else {
                    None
                }
            })
            .collect()
    };
    let red = [1.0, 0.0, 0.0, 1.0];
    let green = [0.0, 1.0, 0.0, 1.0];
    let white = [1.0, 1.0, 1.0, 1.0];

    let initial = dynamic_draws(&mut runtime, 320, 180);
    assert_eq!(colors_of(&initial), vec![red, green, white]);

    // 显式层级：title 沉到最底，base 提到最顶。
    runtime
        .with_script(|lua| {
            lua.execute_console(
                r#"
                ui.layer("title", -1)
                ui.layer("base", 10)
                "#,
            )
        })
        .expect("g06 layer script");
    let reordered = dynamic_draws(&mut runtime, 320, 180);
    assert_eq!(colors_of(&reordered), vec![white, green, red]);

    // 同层 order 覆盖 kind_rank。
    runtime
        .with_script(|lua| lua.execute_console(r#"ui.layer("hp", 10, 1)"#))
        .expect("g06 order script");
    let with_order = dynamic_draws(&mut runtime, 320, 180);
    assert_eq!(colors_of(&with_order), vec![white, red, green]);

    // RenderPlan 仍规范；整帧提取不炸。
    assert!(RenderPlan::for_frame(FrameFacts::default()).is_canonical());
    let mesh = runtime.vertices(320, 180).expect("vertices");
    assert!(
        mesh.draws
            .iter()
            .all(|draw| draw.render_layer == RenderLayer::ScreenUI)
    );
}

/// G09：`ui.render_layer` 把动态 UI 拆进 `WorldUI` / `ScreenUI` 两个桶；
/// 渲染器分桶后世界 UI 必先于屏幕 UI，且不新增渲染通道。
#[test]
fn render_layer_splits_dynamic_ui_into_world_and_screen_buckets() {
    let mut runtime =
        RuntimeScene::from_scene_edit(None, Scene::new("g09_world_ui")).expect("runtime");
    runtime
        .with_script(|lua| {
            lua.execute_console(
                r#"
                ui.panel("nameplate", 0, 0, 80, 20, 1, 0, 0, 1)
                ui.panel("hud", 0, 0, 80, 20, 0, 1, 0, 1)
                ui.text_at("hp_text", 0, 0, "AB", 1.0, 12)
                assert(ui.render_layer("nameplate", "world_ui") == true)
                assert(ui.render_layer("hp_text", "world_ui") == true)
                assert(ui.render_layer("hud", "screen_ui") == true)
                assert(ui.render_layer("ghost", "world_ui") == false)
                assert(not pcall(function() ui.render_layer("hud", "overlay") end))
                "#,
            )
        })
        .expect("g09 script");

    let draws = dynamic_draws(&mut runtime, 320, 180);
    assert_eq!(draws.len(), 3, "两个面板 + 一条文本");
    let world: Vec<usize> = draws
        .iter()
        .enumerate()
        .filter(|(_, (layer, _, _))| *layer == RenderLayer::WorldUI)
        .map(|(i, _)| i)
        .collect();
    let screen: Vec<usize> = draws
        .iter()
        .enumerate()
        .filter(|(_, (layer, _, _))| *layer == RenderLayer::ScreenUI)
        .map(|(i, _)| i)
        .collect();
    assert_eq!(world.len(), 2, "nameplate 与 hp_text 落 WorldUI：{draws:?}");
    assert_eq!(screen.len(), 1, "hud 保持默认 ScreenUI：{draws:?}");

    // 渲染器按 OVERLAY_DRAW_ORDER 分桶：WorldUI 桶的 draw 全部先于 ScreenUI 桶。
    let order = layered_indices(&draws, |item| item.0);
    assert_eq!(order.len(), draws.len());
    let screen_pos = order
        .iter()
        .position(|index| screen.contains(index))
        .expect("ScreenUI draw 必须出现在分桶结果里");
    for index in &order[..screen_pos] {
        assert_eq!(draws[*index].0, RenderLayer::WorldUI, "WorldUI 必须先画");
    }
    assert_eq!(draws[*order.last().unwrap()].0, RenderLayer::ScreenUI);
    assert!(OVERLAY_DRAW_ORDER.contains(&RenderLayer::WorldUI));

    // 计划层：只有这两种桶时仍是 Legacy2DOverlay + ScreenUI 两条通道，ALL 不变。
    let plan = RenderPlan::for_frame(FrameFacts {
        world_ui_draws: 2,
        screen_ui_draws: 1,
        ..FrameFacts::default()
    });
    assert_eq!(
        plan.passes(),
        [RenderPass::Legacy2DOverlay, RenderPass::ScreenUI]
    );
    assert!(plan.is_canonical());
    assert_eq!(RenderPass::ALL.len(), 12, "G09 不得新增渲染通道");

    // 整帧提取同样把层带到 SceneMesh，供 GPU 侧 count_layer_draws 消费。
    let mesh = runtime.vertices(320, 180).expect("vertices");
    assert!(
        mesh.draws
            .iter()
            .any(|draw| draw.render_layer == RenderLayer::WorldUI)
    );
}
