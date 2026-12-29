//! G12 P0 只读证伪实验：世界 UI 是否按深度被世界 Sprite 遮挡。
//!
//! 装置为 64×64 离屏 `Rgba8UnormSrgb` 目标：一块全屏 `WorldSprite` quad（世界坐标、
//! `SpriteDrawBatch::opaque` 不透明分段写深度、绿）与两块全屏 overlay quad（`World2D` 蓝、
//! `WorldUI` 红）。两组自变量是 sprite 的 z 由近改远、2D `draws` 发射顺序正/倒，共 4 组。
//! 若 `WorldUI` 参与深度测试，sprite 更近时中心像素会翻成绿；若只由画家顺序决定，
//! 4 组中心恒为 `WorldUI` 红且整图逐像素差为 0。读数以 `G12_P0` 前缀打印，供
//! `cargo test … -- --nocapture` 抓进报告；本测试只做取证，不改渲染器。

use super::*;
use rustlua_camera::camera::{Camera2D, Viewport};
use rustlua_render::frame::{
    OverlayVertex, SceneDraw, SceneMesh, WHITE_TEXTURE_PATH, WorldSpriteVertex,
};
use rustlua_render::layer::RenderLayer;
use rustlua_render::sprite_batch::SpriteDrawBatch;

const SIZE: u32 = 64;

fn sprite_quad(z: f32) -> Vec<WorldSpriteVertex> {
    let mut vertices = Vec::new();
    for (x, y) in [
        (-0.5_f32, -0.5_f32),
        (0.5, -0.5),
        (-0.5, 0.5),
        (0.5, -0.5),
        (0.5, 0.5),
        (-0.5, 0.5),
    ] {
        vertices.push(WorldSpriteVertex {
            position: [x, y, z],
            uv: [0.5, 0.5],
            color: [0.0, 1.0, 0.0, 1.0],
        });
    }
    vertices
}

fn overlay_quad(color: [f32; 4]) -> Vec<OverlayVertex> {
    let at = |x: f32, y: f32| OverlayVertex {
        position: [x, y],
        uv: [0.0, 0.0],
        color,
        sdf: 0,
        depth: 0.0,
    };
    vec![
        at(-1.0, -1.0),
        at(1.0, -1.0),
        at(-1.0, 1.0),
        at(1.0, -1.0),
        at(1.0, 1.0),
        at(-1.0, 1.0),
    ]
}

/// 4 组自变量下的中心像素、整图差异与渲染计划/指标。
#[test]
fn g12_world_ui_is_not_depth_occluded_by_world_sprite() {
    let (adapter, mode) = crate::test_adapter::request_test_adapter();
    let Some(adapter) = adapter else {
        return gpu_skipped("request_adapter");
    };
    let (device, queue) = pollster::block_on(adapter.request_device(&DeviceDescriptor {
        label: Some("rustlua-g12-depth-ui-device"),
        required_features: wgpu::Features::empty(),
        experimental_features: wgpu::ExperimentalFeatures::disabled(),
        required_limits: wgpu::Limits::default(),
        memory_hints: wgpu::MemoryHints::Performance,
        trace: wgpu::Trace::Off,
    }))
    .expect("request test device");
    let mut renderer = Renderer::new_offscreen(device.clone(), queue, None, false, false)
        .expect("offscreen renderer");
    let viewport = Viewport::new(SIZE as f32, SIZE as f32).expect("viewport");
    let camera =
        Camera2D::new(rustlua_ecs::transform::Vec2::new(0.0, 0.0), SIZE as f32).expect("camera");
    renderer.set_world_sprite_camera(camera.view_projection(viewport, -1.0, 1.0).expect("vp"));

    let target = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("rustlua-g12-depth-ui-target"),
        size: wgpu::Extent3d {
            width: SIZE,
            height: SIZE,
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

    let mut vertices = overlay_quad([0.0, 0.0, 1.0, 1.0]); // 0..6  蓝：World2D
    vertices.extend(overlay_quad([1.0, 0.0, 0.0, 1.0])); // 6..12 红：WorldUI
    let make_draws = || vec![SceneDraw::world(0, 0, 6), SceneDraw::world_ui(0, 6, 6)];
    let mut mesh = SceneMesh {
        spines: rustlua_render::spine_mesh::SpineMesh::default(),
        vertices,
        draws: make_draws(),
        world_sprites: sprite_quad(-0.5),
        world_sprite_draws: vec![SpriteDrawBatch::opaque(0, 0, RenderLayer::World2D, 0, 6)],
        paths: vec![WHITE_TEXTURE_PATH.to_owned()],
        path_handles: Vec::new(),
        font_atlas: None,
        custom_font_atlases: Vec::new(),
        vector_vertices: Vec::new(),
        vector_glyphs: Vec::new(),
        vector_segments: Vec::new(),
    };
    let center = (((SIZE / 2) * SIZE + SIZE / 2) * 4) as usize;
    let mut baseline: Option<Vec<u8>> = None;
    let mut centers = Vec::new();

    eprintln!(
        "G12_P0 layout mode={mode} overlay_vertex_bytes={} initial_2d_vertex_buffer_bytes={} all_shaders={} render_pass_all={}",
        std::mem::size_of::<OverlayVertex>(),
        INITIAL_2D_VERTEX_BUFFER_BYTES,
        crate::shader::ALL_SHADERS.len(),
        RenderPass::ALL.len()
    );

    for (z, reversed) in [(-0.5_f32, false), (0.5, false), (-0.5, true), (0.5, true)] {
        mesh.world_sprites = sprite_quad(z);
        let mut draws = make_draws();
        if reversed {
            draws.reverse();
        }
        mesh.draws = draws;
        let outcome = renderer.render_into_texture(&mesh, None, &view, SIZE, SIZE, true);
        assert!(matches!(outcome, RenderOutcome::Presented));
        let plan = renderer.last_frame_plan().passes().to_vec();
        let executed = renderer.last_frame_passes().to_vec();
        assert_eq!(executed, plan, "执行必须与计划逐条一致");
        let sprite_at = plan
            .iter()
            .position(|p| *p == RenderPass::WorldSprite)
            .expect("WorldSprite 通道应出现");
        let overlay_at = plan
            .iter()
            .position(|p| *p == RenderPass::Legacy2DOverlay)
            .expect("Legacy2DOverlay 通道应出现");
        assert!(
            sprite_at < overlay_at,
            "世界 Sprite 必须先于 2D overlay：{plan:?}"
        );
        let metrics = renderer.last_frame_metrics();
        assert_eq!(metrics.dropped_draws, 0);
        let pixels = renderer
            .copy_texture_to_cpu(&target, SIZE, SIZE)
            .expect("离屏读回");
        let center_px: [u8; 4] = pixels[center..center + 4].try_into().expect("RGBA8");
        let delta_px = baseline
            .as_ref()
            .map(|base| {
                pixels
                    .chunks_exact(4)
                    .zip(base.chunks_exact(4))
                    .filter(|(a, b)| a != b)
                    .count()
            })
            .unwrap_or(0);
        if baseline.is_none() {
            baseline = Some(pixels);
        }
        eprintln!(
            "G12_P0 case mode={mode} z={z} reversed={reversed} center={center_px:?} delta_px={delta_px} plan={plan:?} passes={} draw_calls={} dropped_draws={}",
            plan.len(),
            metrics.draw_calls,
            metrics.dropped_draws
        );
        centers.push(center_px);
    }

    // 4 组中心恒为 WorldUI 红：sprite 写深度、z 由近改远、发射顺序倒置都不改变结果。
    for (index, px) in centers.iter().enumerate() {
        assert!(
            px[0] > 200 && px[1] < 32 && px[2] < 32,
            "第 {index} 组中心应为 WorldUI 红（未被深度遮挡），实际 {px:?}"
        );
    }
    assert_eq!(centers[0], centers[1], "z 由近改远不应改变中心像素");
    assert_eq!(centers[0], centers[2], "发射顺序倒置不应改变中心像素");
    assert_eq!(centers[0], centers[3], "两自变量同时改变不应改变中心像素");
}
