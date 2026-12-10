//! SSAO-lite 的像素级门：在前后两个不透明世界 Sprite 的深度断层处，开启 SSAO 后
//! 背景像素必须比关闭时更暗；平坦区域不能被整体压暗。
//!
//! 这里故意不走 3D 网格，只用一个全屏背景 + 一个小前景四边形：深度断层、遮挡方向
//! 和采样半径都可控，失败时能直接判断是 SSAO 没执行、还是法线/深度重建符号错了。

use super::*;
use rustlua_render::frame::{SceneMesh, WHITE_TEXTURE_PATH, WorldSpriteVertex};
use rustlua_render::layer::RenderLayer;
use rustlua_render::render_settings::{RenderSettings, ToggleMode};
use rustlua_render::sprite_batch::SpriteDrawBatch;

const SIZE: u32 = 128;
const BACKGROUND_Z: f32 = -1.0;
const FOREGROUND_Z: f32 = 0.0;

fn target(device: &wgpu::Device) -> (wgpu::Texture, wgpu::TextureView) {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("rustlua-test-ssao-target"),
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
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    (texture, view)
}

fn quad(half: f32, z: f32) -> Vec<WorldSpriteVertex> {
    quad_at(half, z, (0.0, 0.0))
}

fn quad_at(half: f32, z: f32, center: (f32, f32)) -> Vec<WorldSpriteVertex> {
    [
        (-half, -half),
        (half, -half),
        (-half, half),
        (half, -half),
        (half, half),
        (-half, half),
    ]
    .into_iter()
    .map(|(x, y)| WorldSpriteVertex {
        position: [x + center.0, y + center.1, z],
        uv: [0.5, 0.5],
        color: [1.0, 1.0, 1.0, 1.0],
    })
    .collect()
}

fn scene_mesh() -> SceneMesh {
    scene_mesh_with((0.0, 0.0), 1.5)
}

/// 同一张深度断层夹具，只把前景挪到指定世界位置/大小——用来量「AO 落在哪个屏幕区域」。
fn scene_mesh_with(center: (f32, f32), foreground_half: f32) -> SceneMesh {
    let mut mesh = SceneMesh {
        spines: rustlua_render::spine_mesh::SpineMesh::default(),
        vertices: Vec::new(),
        draws: Vec::new(),
        world_sprites: Vec::new(),
        world_sprite_draws: Vec::new(),
        paths: vec![WHITE_TEXTURE_PATH.to_owned()],
        path_handles: Vec::new(),
        font_atlas: None,
        custom_font_atlases: Vec::new(),
        vector_vertices: Vec::new(),
        vector_glyphs: Vec::new(),
        vector_segments: Vec::new(),
    };
    // 背景占大部分视口；前景占中间约 32%，两者都写深度，形成一条清晰的深度断层。
    mesh.world_sprites.extend(quad(4.0, BACKGROUND_Z));
    mesh.world_sprites
        .extend(quad_at(foreground_half, FOREGROUND_Z, center));
    mesh.world_sprite_draws = vec![
        SpriteDrawBatch::opaque(0, 0, RenderLayer::World2D, 0, 6),
        SpriteDrawBatch::opaque(0, 1, RenderLayer::World2D, 6, 6),
    ];
    mesh
}

fn pixel(pixels: &[u8], x: u32, y: u32) -> [u8; 4] {
    let offset = ((y * SIZE + x) * 4) as usize;
    [
        pixels[offset],
        pixels[offset + 1],
        pixels[offset + 2],
        pixels[offset + 3],
    ]
}

fn render_with(
    renderer: &mut Renderer,
    target: &wgpu::Texture,
    mesh: &SceneMesh,
    scene: &Scene3d,
    ssao: bool,
) -> Vec<u8> {
    renderer.set_render_settings(
        RenderSettings::default()
            .with_hdr(ToggleMode::On)
            .with_ssao(ssao),
    );
    renderer.render_into_texture(
        mesh,
        Some(scene),
        &target.create_view(&wgpu::TextureViewDescriptor::default()),
        SIZE,
        SIZE,
        true,
    );
    renderer
        .copy_texture_to_cpu(target, SIZE, SIZE)
        .expect("readback")
}

/// 半球 SSAO 必须真的用重建法线生成 12 个样本，同时保留深度断层回退。
#[test]
fn ssao_shader_builds_a_normal_oriented_hemisphere() {
    let source = include_str!("../../../shaders/ssao.wgsl");
    assert!(source.contains("fn fs_main"));
    assert!(source.contains("let tangent = normalize(cross(reference, normal))"));
    assert!(source.contains("let bitangent = cross(normal, tangent)"));
    assert!(source.contains("for (var i: i32 = 0; i < 12; i = i + 1)"));
    assert!(source.contains("edge_dirs"));
}

/// 双边模糊必须按深度差加权，且 8 个邻域都用 AO 图。
#[test]
fn ssao_blur_shader_weights_neighbours_by_depth() {
    let source = include_str!("../../../shaders/ssao_blur.wgsl");
    assert!(source.contains("exp(-abs(sample_depth - center_depth) * 240.0)"));
    assert!(source.contains("array<vec2<f32>, 8>"));
    assert!(source.contains("textureLoad(ao_source"));
}

/// P3-R310：半分辨率 pass 的 UV 必须按**目标尺寸**反算；遮挡阈值必须是视空间米。
///
/// 旧的 `position.xy / textureDimensions(depth)` 把整张 AO 压进屏幕左上四分之一（再被
/// Tonemap 当全屏拉伸）；旧的常数 NDC 阈值在 20 m 处等价 6 m 的遮挡量。两者合起来就是
/// 平坦地形上的大片条带。这里钉住口径，防止有人「顺手」改回去。
#[test]
fn ssao_uses_target_texel_and_linear_depth_thresholds() {
    let source = include_str!("../../../shaders/ssao.wgsl");
    assert!(
        source.contains("let uv = position.xy * params.frame.zw;"),
        "UV 必须由半分辨率 texel 反算：除以深度图尺寸会丢掉 3/4 的屏幕"
    );
    assert!(
        !source.contains("position.xy / dimensions"),
        "不能再出现按全分辨率深度尺寸归一化的写法"
    );
    assert!(
        source.contains("fn view_depth(ndc_z: f32) -> f32")
            && source.contains("const OCCLUSION_BIAS: f32 = 0.03;")
            && source.contains("const EDGE_BIAS: f32 = 0.05;"),
        "遮挡/断层判定必须换算成米"
    );
    assert!(
        !source.contains("ndc.z - 0.0015") && !source.contains("depth - 0.003"),
        "不能再用 NDC 常数阈值：它的世界尺度随距离平方增长"
    );
    assert!(
        source.contains("clamp(1.0 - occlusion * 0.075, 0.62, 1.0)"),
        "AO 强度上限是 0.62（最多压暗 38%）：0.52 在连续权重下过狠"
    );
    let host = include_str!("../passes.rs");
    assert!(
        host.contains("params[36] = scene.camera.near;")
            && host.contains("params[37] = scene.camera.far;")
            && host.contains("params[38] = 1.0 / self.ssao_size.0 as f32;")
            && host.contains("params[39] = 1.0 / self.ssao_size.1 as f32;"),
        "宿主必须写 near/far 与半分辨率 texel"
    );
    let post_process = include_str!("../construct/post_process.rs").replace("\r\n", "\n");
    assert!(
        post_process.contains("label: Some(\"rustlua-ssao-params\"),\n        size: 160,"),
        "SSAO uniform 扩到 40 个 f32（160 B）"
    );
}

/// 两条 SSAO 像素门共用：离屏渲染器 + 平视相机 + 128² 目标。
fn setup() -> Option<(Renderer, wgpu::Texture, Scene3d)> {
    let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor::default());
    let Some(adapter) =
        pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::LowPower,
            compatible_surface: None,
            force_fallback_adapter: true,
        }))
        .ok()
    else {
        gpu_skipped("request_adapter");
        return None;
    };
    let (device, queue) = pollster::block_on(adapter.request_device(&DeviceDescriptor {
        label: Some("rustlua-test-ssao-device"),
        required_features: wgpu::Features::empty(),
        experimental_features: wgpu::ExperimentalFeatures::disabled(),
        required_limits: wgpu::Limits::default(),
        memory_hints: wgpu::MemoryHints::Performance,
        trace: wgpu::Trace::Off,
    }))
    .expect("request test device");
    let mut renderer =
        Renderer::new_offscreen(device.clone(), queue, None, false, false).expect("renderer");
    if !renderer.capabilities().hdr_usable() {
        gpu_skipped("hdr_usable");
        return None;
    }
    let viewport = Viewport::new(SIZE as f32, SIZE as f32).expect("viewport");
    let camera = Camera3D::perspective(
        Vec3::new(0.0, 0.0, 4.0),
        Vec3::ZERO,
        std::f32::consts::FRAC_PI_2,
        0.1,
        100.0,
    )
    .expect("camera");
    let view = RenderView::main_3d(camera, viewport, DEFAULT_3D_CLEAR);
    renderer.set_frame_views(FrameViews {
        main: Some(view),
        overlay: None,
    });
    let scene = Scene3d {
        camera,
        view,
        light: Light::default(),
        point_lights: Vec::new(),
        drawables: Vec::new(),
    };
    let (target, _view) = target(&device);
    Some((renderer, target, scene))
}

#[test]
fn ssao_darkens_background_next_to_a_depth_discontinuity() {
    let Some((mut renderer, target, scene)) = setup() else {
        return;
    };
    let mesh = scene_mesh();

    let off = render_with(&mut renderer, &target, &mesh, &scene, false);
    let on = render_with(&mut renderer, &target, &mesh, &scene, true);
    assert!(
        renderer.last_frame_metrics().ssao_active,
        "HDR + SSAO 必须报告生效"
    );

    // 前景右边界在 x≈89；采样 x=95 仍在背景上，但落在 22 px 采样半径内。
    let off_pixel = pixel(&off, 95, 64);
    let on_pixel = pixel(&on, 95, 64);
    assert!(
        on_pixel[0] < off_pixel[0].saturating_sub(2),
        "深度断层旁的背景必须被 SSAO 压暗：off={off_pixel:?} on={on_pixel:?}"
    );

    // 远离前景的平坦背景不能被整体压暗。
    let flat_off = pixel(&off, 8, 8);
    let flat_on = pixel(&on, 8, 8);
    assert!(
        flat_on[0].abs_diff(flat_off[0]) <= 2,
        "平坦区域不应被 SSAO 整体压暗：off={flat_off:?} on={flat_on:?}"
    );
}

/// P3-R310：AO 必须落在**它自己**那块屏幕区域上。
///
/// 夹具把前景挪到右上角（世界 x≈1.3..4.5、y≈0.8..4.0 ⇒ 屏幕 x≥85、y≤51）。半分辨率 pass
/// 若把 `position.xy` 除以全分辨率深度尺寸，AO 图只覆盖深度图左上四分之一、再被 Tonemap
/// 拉伸成整屏：屏幕 (80, 30) 会去读深度图 (40, 15) 的 AO —— 那里离前景 45 px，超出 36 px
/// 回退半径，于是右上角这块前景在屏幕上得不到任何 AO。本门在旧写法下必须红。
#[test]
fn ssao_keeps_ao_on_the_screen_region_it_was_computed_for() {
    let Some((mut renderer, target, scene)) = setup() else {
        return;
    };
    let mesh = scene_mesh_with((2.9, 2.4), 1.6);

    let off = render_with(&mut renderer, &target, &mesh, &scene, false);
    let on = render_with(&mut renderer, &target, &mesh, &scene, true);
    assert!(
        renderer.last_frame_metrics().ssao_active,
        "HDR + SSAO 必须报告生效，否则下面量的是别的通道"
    );

    // 前景左边界在 x≈85；取它左侧 5 px、垂直居中的背景像素。
    let (x, y) = (80, 30);
    let base = pixel(&off, x, y);
    let shaded = pixel(&on, x, y);
    assert!(
        shaded[0] < base[0].saturating_sub(2),
        "前景旁的背景必须被 SSAO 压暗（AO 落点错了就会完全没有）：off={base:?} on={shaded:?}"
    );

    // 对角线另一侧（左下）远离遮挡物：不能被整体压暗。
    let (cx, cy) = (30, 100);
    let far_off = pixel(&off, cx, cy);
    let far_on = pixel(&on, cx, cy);
    assert!(
        far_on[0].abs_diff(far_off[0]) <= 2,
        "远离遮挡物的背景不应被 SSAO 压暗：off={far_off:?} on={far_on:?}"
    );
}
