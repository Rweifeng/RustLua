//! M92-16《星轨跃迁》工程独立 GPU 渲染 golden。
//!
//! 与引擎级通用 golden（`rustlua-gpu/src/renderer/tests/passes.rs`）不同，本测试直接消费
//! `examples/runner/scripts/{main,runner_core,runner_game}.lua` 的落盘源码：经真实 `RuntimeScene`
//! 的 Lua 运行时执行工程入口与 `on_create()`，提取 `SceneMesh`，再由真实 wgpu 离屏目标
//! 渲染并读回像素。因此脚本色板、几何、G09 `world_ui`/`screen_ui` 分层任何一处漂移都会判红。
//!
//! 适配器策略统一走 `rustlua_gpu::test_adapter`：`RUSTLUA_TEST_GPU=strict` 可在真显卡上
//! 复跑同一份 golden（默认软件回退档保证 CI 可复现）；两档实测仅 1 LSB 量化差，故 golden
//! 采用逐通道 ±1 容差，仍逐点钉死 8 个纯色几何关键 RGBA 坐标（避开字体图集抗锯齿坐标，
//! 文本/HUD 层由真窗口截图与 G09 分层计数覆盖）。

use super::*;
use rustlua_gpu::{RenderOutcome, Renderer, test_adapter::request_test_adapter};

const WIDTH: u32 = 1280;
const HEIGHT: u32 = 720;

/// 关键坐标直接取自 `runner_core.lua` 的初始快照与 `runner_game.lua` 的 `paint()`：
/// player (90,400,26,34)、平台 1 (0,520,420,28)、移动平台 2 (480,460,150,20)、
/// 星星 1 (140,476,r=9)、危险区 0 (430,640,45,44)、敌人 1 (760,372,24,24)、
/// 检查点 1 (700,340,6,60,未激活)、玩家血条 (86,384,34,5,world_ui)。
const GOLDEN: [(&str, u32, u32, [u8; 4]); 8] = [
    ("player", 103, 417, [170, 221, 253, 255]),
    ("platform_solid", 100, 534, [158, 170, 197, 255]),
    ("platform_moving", 555, 470, [146, 211, 241, 255]),
    ("star", 140, 476, [253, 236, 144, 255]),
    ("hazard", 450, 660, [241, 142, 151, 255]),
    ("enemy", 772, 384, [248, 173, 134, 255]),
    ("checkpoint", 703, 370, [221, 206, 162, 255]),
    ("player_hp_world_ui", 103, 386, [246, 158, 166, 255]),
];

fn runner_project_root() -> std::path::PathBuf {
    rustlua_infra::games_dir().join("examples").join("runner")
}

/// 真实 Lua 运行时 + 工程脚本 + `SceneMesh` 提取。
fn runner_mesh() -> SceneMesh {
    let root = runner_project_root();
    let mut runtime = RuntimeScene::from_scene_edit(Some(root.as_path()), Scene::new("runner"))
        .expect("runner runtime scene");
    runtime.set_ui_reference([WIDTH as f32, HEIGHT as f32]);
    runtime.with_script(|lua| {
        lua.execute_project_script(&root.join("scripts/main.lua"))
            .expect("runner main.lua loads");
        lua.execute_console("on_create()")
            .expect("runner on_create");
    });
    runtime.vertices(WIDTH, HEIGHT).expect("runner scene mesh")
}

/// 离屏渲染 `mesh` 并读回整帧 RGBA8。
fn render_rgba(mesh: &SceneMesh) -> (Vec<u8>, rustlua_gpu::renderer::RenderFrameMetrics) {
    let (adapter, _) = request_test_adapter();
    let Some(adapter) = adapter else {
        panic!("runner GPU golden 需要可用 wgpu 适配器");
    };
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some("runner-gpu-golden-device"),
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
        label: Some("runner-gpu-golden-target"),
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
            "runner GPU golden 漂移 {name} ({x},{y})：got={got:?} expected={expected:?}"
        );
    }
}

#[test]
fn runner_project_offscreen_gpu_golden() {
    let mesh = runner_mesh();
    let (pixels, metrics) = render_rgba(&mesh);
    assert_eq!(metrics.dropped_draws, 0);
    assert_eq!(
        mesh.draws
            .iter()
            .filter(|d| d.render_layer == rustlua_render::layer::RenderLayer::WorldUI)
            .count(),
        2,
        "G09：玩家血条与名字牌落 world_ui 桶"
    );
    assert_eq!(
        mesh.draws
            .iter()
            .filter(|d| d.render_layer == rustlua_render::layer::RenderLayer::ScreenUI)
            .count(),
        3,
        "G09：顶层 HUD 落 screen_ui 桶"
    );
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
