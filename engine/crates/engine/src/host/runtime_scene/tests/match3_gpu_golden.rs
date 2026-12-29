//! M92-18《星糖消消乐》工程独立 GPU 渲染 golden。
//!
//! 与 M92-16 的 `runner_gpu_golden.rs` 同范式、不同体裁：直接消费
//! `examples/match3/scripts/{main,match3_core,match3_game}.lua` 的落盘源码，经真实
//! `RuntimeScene` 的 Lua 运行时执行工程入口与 `on_create()`（其中 `core.reset()` 生成确定性初始棋盘，
//! `paint()` 用动态 UI 画整盘 8×8 糖果、棋盘框、HUD 文本），提取 `SceneMesh`，再由真实 wgpu
//! 离屏目标渲染并读回像素。棋盘种子、色板、几何、动态 UI 图层任何一处漂移都会判红。
//!
//! 适配器策略统一走 `rustlua_gpu::test_adapter`：`RUSTLUA_TEST_GPU=strict` 可在真显卡上复跑
//! 同一份 golden（默认软件回退档保证 CI 可复现）；两档实测仅 1 LSB 量化差，故 golden 采用
//! 逐通道 ±1 容差，逐点钉死 15 个纯色关键 RGBA 坐标（4 个底色/棋盘底 + 11 颗确定性糖果；
//! 文本与 HUD 由 M92-14 的真窗口 GUI Play 像素证据覆盖）。

use super::*;
use rustlua_gpu::{RenderOutcome, Renderer, test_adapter::request_test_adapter};

const WIDTH: u32 = 1280;
const HEIGHT: u32 = 720;

/// 初始棋盘由 `match3_core.lua` 的 LCG 种子 20261228 唯一决定（前两行与末行节选）：
/// row1 = 4 4 5 6 4 6 5 5、row2 = 4 6 2 1 3 5 4 5、row8 = 6 5 1 2 3 6 1 6。
/// 采样点统一取「格心 + (12, 0)」：落在半径 21 的糖果实心区内，避开半径 5 的高光圆
/// （在格心 -(6,6) 处）；格底取样点取格子左上角 (x+4, y+4)，避开糖果抗锯齿边缘。
const GOLDEN: [(&str, u32, u32, [u8; 4]); 15] = [
    ("backdrop", 40, 40, [66, 75, 99, 255]),
    ("board_frame", 396, 166, [93, 105, 134, 255]),
    ("cell_even_shade", 406, 176, [111, 118, 144, 255]),
    ("cell_odd_shade", 466, 176, [97, 118, 144, 255]),
    ("candy_1_1_green", 441, 199, [158, 234, 173, 255]),
    ("candy_1_3_blue", 561, 199, [149, 206, 253, 255]),
    ("candy_1_4_purple", 621, 199, [221, 173, 250, 255]),
    ("candy_1_6_purple", 741, 199, [221, 173, 250, 255]),
    ("candy_2_3_orange", 561, 259, [254, 206, 129, 255]),
    ("candy_2_4_red", 621, 259, [250, 149, 162, 255]),
    ("candy_2_5_yellow", 681, 259, [253, 239, 144, 255]),
    ("candy_5_2_red", 501, 439, [250, 149, 162, 255]),
    ("candy_5_5_blue", 681, 439, [149, 206, 253, 255]),
    ("candy_7_1_red", 441, 559, [250, 149, 162, 255]),
    ("candy_8_8_purple", 861, 619, [221, 173, 250, 255]),
];

fn match3_project_root() -> std::path::PathBuf {
    rustlua_infra::games_dir().join("examples").join("match3")
}

/// 真实 Lua 运行时 + 工程脚本 + `SceneMesh` 提取。
fn match3_mesh() -> SceneMesh {
    let root = match3_project_root();
    let mut runtime = RuntimeScene::from_scene_edit(Some(root.as_path()), Scene::new("match3"))
        .expect("match3 runtime scene");
    runtime.set_ui_reference([WIDTH as f32, HEIGHT as f32]);
    runtime.with_script(|lua| {
        lua.execute_project_script(&root.join("scripts/main.lua"))
            .expect("match3 main.lua loads");
        lua.execute_console("on_create()")
            .expect("match3 on_create");
    });
    runtime.vertices(WIDTH, HEIGHT).expect("match3 scene mesh")
}

/// 离屏渲染 `mesh` 并读回整帧 RGBA8。
fn render_rgba(mesh: &SceneMesh) -> (Vec<u8>, rustlua_gpu::renderer::RenderFrameMetrics) {
    let (adapter, _) = request_test_adapter();
    let Some(adapter) = adapter else {
        panic!("match3 GPU golden 需要可用 wgpu 适配器");
    };
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some("match3-gpu-golden-device"),
        required_features: wgpu::Features::empty(),
        experimental_features: wgpu::ExperimentalFeatures::disabled(),
        required_limits: wgpu::Limits::default(),
        memory_hints: wgpu::MemoryHints::Performance,
        trace: wgpu::Trace::Off,
    }))
    .expect("request device");
    let mut renderer = Renderer::new_offscreen(device.clone(), queue, None, false, false)
        .expect("offscreen renderer");
    let target = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("match3-gpu-golden-target"),
        size: wgpu::Extent3d {
            width: WIDTH,
            height: HEIGHT,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8UnormSrgb,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = target.create_view(&wgpu::TextureViewDescriptor::default());
    let outcome = renderer.render_into_texture(mesh, None, &view, WIDTH, HEIGHT, true);
    assert!(matches!(outcome, RenderOutcome::Presented));
    let pixels = renderer
        .copy_texture_to_cpu(&target, WIDTH, HEIGHT)
        .expect("readback");
    (pixels, renderer.last_frame_metrics())
}

fn at(pixels: &[u8], x: u32, y: u32) -> [u8; 4] {
    let i = ((y * WIDTH + x) * 4) as usize;
    pixels[i..i + 4].try_into().expect("RGBA8")
}

fn assert_golden(pixels: &[u8]) {
    for &(name, x, y, expected) in &GOLDEN {
        let got = at(pixels, x, y);
        assert!(
            got.iter().zip(expected).all(|(g, e)| g.abs_diff(e) <= 1),
            "match3 GPU golden 漂移 {name} ({x},{y})：got={got:?} expected={expected:?}"
        );
    }
}

#[test]
fn match3_project_offscreen_gpu_golden() {
    let mesh = match3_mesh();
    let (pixels, metrics) = render_rgba(&mesh);
    assert_eq!(metrics.dropped_draws, 0);
    // G09：消消乐全部内容由 Lua 动态 UI（ui.panel / ui.circle / ui.text_at）发射，
    // 统一落 screen_ui 桶（相邻同材质元素会被 `merge_adjacent_draws` 合批，故看桶不看条数）。
    let screen_ui = mesh
        .draws
        .iter()
        .filter(|d| d.render_layer == rustlua_render::layer::RenderLayer::ScreenUI)
        .count();
    let world_ui = mesh
        .draws
        .iter()
        .filter(|d| d.render_layer == rustlua_render::layer::RenderLayer::WorldUI)
        .count();
    assert!(
        screen_ui >= 2,
        "G09：动态 UI 绘制应落 screen_ui 桶，实际 {screen_ui}"
    );
    assert_eq!(world_ui, 0, "消消乐工程不发射 world_ui draw");
    assert_golden(&pixels);

    // 打乱 draws 发射顺序：Renderer 按 OVERLAY_DRAW_ORDER 分桶，工程像素必须逐点不变。
    let mut reversed = mesh;
    reversed.draws.reverse();
    let (reversed_pixels, reversed_metrics) = render_rgba(&reversed);
    assert_eq!(reversed_metrics.dropped_draws, 0);
    assert_golden(&reversed_pixels);
    for &(name, x, y, _) in &GOLDEN {
        assert_eq!(
            at(&pixels, x, y),
            at(&reversed_pixels, x, y),
            "倒序发射后 {name} 像素漂移"
        );
    }
}
