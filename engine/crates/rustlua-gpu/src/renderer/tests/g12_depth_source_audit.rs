//! G12 P1 前置（裁定问题 ②）只读审计：深度附件与 `draw_target` 形态解耦。
//!
//! 结论（本测试可复现钉死）：`Renderer` 只维护一份按**尺寸**索引的 `Depth32Float`
//! 深度视图（`targets.rs` 的 `ensure_depth_view`），`render_into_texture` 与 `resize`
//! 都调它；HDR `Rgba16Float` / 后处理 / 叠加层的离屏目标都是**只有颜色**的附件，
//! 不另带深度。因此候选 B 复用现有深度附件不需要在 HDR/后处理链上分裂第二套布局，
//! §1 止损的「为拿深度附件而分裂第二套附件布局」不触发。
//!
//! 口径提醒：纯世界 Sprite 回滚档（`shared_depth=false`）另有 `world_sprite_depth_view`，
//! 但它由同一个 `create_depth_view` 按同一 `(width,height)` 口径创建（`world_sprite.rs:161`）；
//! `planar_reflection_depth`（半分辨率）与 `effect_overlay.rs` 的 1×1 `dummy_depth_view`
//! 属独立通道/绑定占位，不在主链。本测试只取证，不改渲染器、不实现 G12。

use super::*;
use rustlua_camera::camera::{Camera2D, Viewport};
use rustlua_ecs::transform::Vec2;
use rustlua_render::frame::{SceneMesh, WHITE_TEXTURE_PATH, WorldSpriteVertex};
use rustlua_render::layer::RenderLayer;
use rustlua_render::post_process::{PostProcess, Tonemap};
use rustlua_render::render_settings::{RenderSettings, ToggleMode};
use rustlua_render::sprite_batch::SpriteDrawBatch;

const SIZE: u32 = 64;

fn world_quad() -> Vec<WorldSpriteVertex> {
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
            position: [x, y, 0.0],
            uv: [0.5, 0.5],
            color: [8.0, 8.0, 8.0, 1.0],
        });
    }
    vertices
}

fn sprite_mesh() -> SceneMesh {
    SceneMesh {
        spines: rustlua_render::spine_mesh::SpineMesh::default(),
        vertices: Vec::new(),
        draws: Vec::new(),
        world_sprites: world_quad(),
        // 半透明分段 = 未声明视图的回滚档，走 shared_depth=false 的独立深度视图。
        world_sprite_draws: vec![SpriteDrawBatch::translucent(
            0,
            0,
            RenderLayer::World2D,
            0,
            6,
        )],
        paths: vec![WHITE_TEXTURE_PATH.to_owned()],
        path_handles: Vec::new(),
        font_atlas: None,
        custom_font_atlases: Vec::new(),
        vector_vertices: Vec::new(),
        vector_glyphs: Vec::new(),
        vector_segments: Vec::new(),
    }
}

/// 深度附件的格式/比较/写开关由 `depth_stencil_state` 单一函数决定，与颜色目标格式无关。
/// 三种 `draw_target` 形态（LDR / HDR / HDR+后处理）下深度视图始终按同一尺寸同源维护。
#[test]
fn g12_depth_attachment_is_draw_target_independent() {
    let (adapter, mode) = crate::test_adapter::request_test_adapter();
    let Some(adapter) = adapter else {
        return gpu_skipped("request_adapter");
    };
    let (device, queue) = pollster::block_on(adapter.request_device(&DeviceDescriptor {
        label: Some("rustlua-g12-depth-source-device"),
        required_features: wgpu::Features::empty(),
        experimental_features: wgpu::ExperimentalFeatures::disabled(),
        required_limits: wgpu::Limits::default(),
        memory_hints: wgpu::MemoryHints::Performance,
        trace: wgpu::Trace::Off,
    }))
    .expect("request test device");
    let mut renderer = Renderer::new_offscreen(device.clone(), queue, None, false, false)
        .expect("offscreen renderer");
    let target = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("rustlua-g12-depth-source-target"),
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
    let viewport = Viewport::new(SIZE as f32, SIZE as f32).expect("viewport");
    let camera = Camera2D::new(Vec2::new(0.0, 0.0), SIZE as f32).expect("camera");
    renderer.set_world_sprite_camera(camera.view_projection(viewport, -1.0, 1.0).expect("vp"));

    for pass in [
        DepthPass::Mesh3d,
        DepthPass::Shadow,
        DepthPass::WorldSprite,
        DepthPass::WorldSpriteOpaque,
    ] {
        let state = depth_stencil_state(pass, wgpu::DepthBiasState::default());
        assert_eq!(state.format, wgpu::TextureFormat::Depth32Float);
        assert_eq!(state.depth_compare, wgpu::CompareFunction::LessEqual);
    }
    assert!(
        !depth_stencil_state(DepthPass::WorldSprite, wgpu::DepthBiasState::default())
            .depth_write_enabled,
        "B 方案的 depth_write_enabled=false 已有现成档位可对齐"
    );

    let mesh = sprite_mesh();
    let cases: [(&str, RenderSettings, Option<PostProcess>); 3] = [
        ("ldr", RenderSettings::default(), None),
        (
            "hdr",
            RenderSettings::default().with_hdr(ToggleMode::On),
            None,
        ),
        (
            "post",
            RenderSettings::default().with_hdr(ToggleMode::On),
            Some(PostProcess::new_hdr(Tonemap::Reinhard, 1.0, [1.0; 4], 0.0).expect("hdr pp")),
        ),
    ];
    for (name, settings, post) in cases {
        renderer.set_render_settings(settings);
        renderer.set_post_process(post);
        let outcome = renderer.render_into_texture(&mesh, None, &view, SIZE, SIZE, true);
        assert!(matches!(outcome, RenderOutcome::Presented));
        assert_eq!(
            renderer.depth_size,
            (SIZE, SIZE),
            "{name}: 深度视图必须按尺寸同源维护，不随颜色目标变化"
        );
        assert_eq!(
            renderer.world_sprite_depth_size,
            (SIZE, SIZE),
            "{name}: 独立档也由同一 create_depth_view 按同一尺寸口径创建"
        );
        assert_eq!(RenderPass::ALL.len(), 12, "{name}: 深度面未新增通道");
        let metrics = renderer.last_frame_metrics();
        let plan = renderer.last_frame_plan().passes().to_vec();
        eprintln!(
            "G12_P1 case mode={mode} target={name} depth_size={:?} world_sprite_depth_size={:?} scene_format={:?} hdr_active={} passes={} draw_calls={} dropped_draws={}",
            renderer.depth_size,
            renderer.world_sprite_depth_size,
            metrics.scene_format,
            metrics.hdr_active,
            plan.len(),
            metrics.draw_calls,
            metrics.dropped_draws
        );
    }
}
