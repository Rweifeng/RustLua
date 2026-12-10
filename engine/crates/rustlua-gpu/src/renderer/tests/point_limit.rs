//! 点光数量上限的**默认路径**像素门。
//!
//! 背景：`MAX_POINT_LIGHTS` 早就涨到 16，PBR 着色器也读 16；但默认 `pbr=false` 走的
//! `mesh3d.wgsl` 曾把数组与循环都写死 8，于是第 9–16 盏在默认档被**静默丢弃**。
//! 文本对账（`shader::tests::both_mesh_shaders_declare_the_cpu_point_light_limit`）
//! 只能证明声明一致；本门用「前 8 盏零强度占位、第 9/10 盏真实发光」证明它们真的
//! 参与了像素——把循环改回 8 时，采样点会退回背景色，门红。

use super::*;

const SIZE: u32 = 128;

fn target(device: &wgpu::Device) -> (wgpu::Texture, wgpu::TextureView) {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("rustlua-test-point-limit-target"),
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

fn ground() -> rustlua_render::frame::Scene3dDrawable {
    rustlua_render::frame::Scene3dDrawable {
        entity: rustlua_scene::scene::SceneEntityId(1),
        name: "ground".to_owned().into(),
        mesh_path: rustlua_render::mesh3d::GROUND_PLANE_SENTINEL
            .to_owned()
            .into(),
        material: None,
        mesh_handle: None,
        model: Mat4::translation(Vec3::new(0.0, 0.0, -2.0))
            * Mat4::from_quat(
                Quat::from_axis_angle(Vec3::X, std::f32::consts::FRAC_PI_2).expect("quat"),
            )
            * Mat4::scale(Vec3::new(8.0, 8.0, 8.0)),
        palette: Vec::new(),
        instances: Vec::new(),
        bounds: rustlua_render::frame::Scene3dBounds {
            local_aabb: rustlua_math::math3d::Aabb3 {
                min: Vec3::new(-8.0, -8.0, -0.1),
                max: Vec3::new(8.0, 8.0, 0.1),
            },
            source: rustlua_render::frame::BoundsSource::Fallback,
        },
    }
}

fn empty_mesh() -> SceneMesh {
    SceneMesh {
        spines: rustlua_render::spine_mesh::SpineMesh::default(),
        vertices: Vec::new(),
        draws: Vec::new(),
        world_sprites: Vec::new(),
        world_sprite_draws: Vec::new(),
        paths: Vec::new(),
        path_handles: Vec::new(),
        font_atlas: None,
        custom_font_atlases: Vec::new(),
        vector_vertices: Vec::new(),
        vector_glyphs: Vec::new(),
        vector_segments: Vec::new(),
    }
}

fn pixel(pixels: &[u8], (x, y): (u32, u32)) -> [u8; 4] {
    let index = ((y * SIZE + x) * 4) as usize;
    [
        pixels[index],
        pixels[index + 1],
        pixels[index + 2],
        pixels[index + 3],
    ]
}

#[test]
fn legacy_shading_consumes_lights_past_the_old_eight_light_cap() {
    let (adapter, _mode) = crate::test_adapter::request_test_adapter();
    let Some(adapter) = adapter else {
        return gpu_skipped("request_adapter");
    };
    let (device, queue) = pollster::block_on(adapter.request_device(&DeviceDescriptor {
        label: Some("rustlua-point-limit-device"),
        required_features: wgpu::Features::empty(),
        experimental_features: wgpu::ExperimentalFeatures::disabled(),
        required_limits: wgpu::Limits::default(),
        memory_hints: wgpu::MemoryHints::Performance,
        trace: wgpu::Trace::Off,
    }))
    .expect("request test device");
    let mut renderer = Renderer::new_offscreen(device.clone(), queue, None, false, false)
        .expect("offscreen renderer");
    let camera = Camera3D::perspective(
        Vec3::new(0.0, 5.0, 4.0),
        Vec3::new(0.0, 0.0, -2.0),
        std::f32::consts::FRAC_PI_2,
        0.1,
        100.0,
    )
    .expect("camera");
    let viewport = Viewport::new(SIZE as f32, SIZE as f32).expect("viewport");
    // 前 8 盏 intensity=0 只占槽位；第 9/10 盏才是真实光源。
    let mut lights: Vec<PointLight> = (0..8)
        .map(|_| PointLight {
            position: Vec3::new(-6.0, 1.0, -2.0),
            color: [1.0, 1.0, 1.0],
            intensity: 0.0,
            range: 2.0,
        })
        .collect();
    for _ in 0..2 {
        lights.push(PointLight {
            position: Vec3::new(3.0, 1.0, -2.0),
            color: [1.0, 1.0, 1.0],
            intensity: 400.0,
            range: 2.0,
        });
    }
    assert!(
        lights.len() <= rustlua_render::light::MAX_POINT_LIGHTS,
        "本门要求上限至少 10 盏，当前 {}",
        rustlua_render::light::MAX_POINT_LIGHTS
    );
    let scene = |points: Vec<PointLight>| Scene3d {
        camera,
        view: RenderView::main_3d(camera, viewport, DEFAULT_3D_CLEAR),
        // 方向光颜色全 0 ⇒ 差异只可能来自点光。
        light: Light {
            color: [0.0, 0.0, 0.0],
            ..Light::default()
        },
        point_lights: points,
        drawables: vec![ground()],
    };
    let mesh = empty_mesh();
    let (texture, view) = target(&device);
    // 默认 RenderSettings：pbr=false，走 mesh3d.wgsl（历史 8 盏上限所在路径）。
    renderer.set_render_settings(RenderSettings::default());
    let ndc = camera
        .world_to_ndc(Vec3::new(3.0, 0.0, -2.0), viewport)
        .expect("ndc");
    let sample = (
        ((ndc.x * 0.5 + 0.5) * SIZE as f32).clamp(0.0, (SIZE - 1) as f32) as u32,
        ((0.5 - ndc.y * 0.5) * SIZE as f32).clamp(0.0, (SIZE - 1) as f32) as u32,
    );

    renderer.render_into_texture(&mesh, Some(&scene(lights)), &view, SIZE, SIZE, true);
    let on = renderer
        .copy_texture_to_cpu(&texture, SIZE, SIZE)
        .expect("readback on");
    renderer.render_into_texture(&mesh, Some(&scene(Vec::new())), &view, SIZE, SIZE, true);
    let off = renderer
        .copy_texture_to_cpu(&texture, SIZE, SIZE)
        .expect("readback off");

    let lit = pixel(&on, sample);
    let dark = pixel(&off, sample);
    assert!(
        lit[0] > dark[0].saturating_add(10),
        "第 9/10 盏点光必须参与默认（legacy）着色：lit={lit:?} dark={dark:?}；\
         若循环上限退回 8，这里会与无灯帧相同"
    );
}
