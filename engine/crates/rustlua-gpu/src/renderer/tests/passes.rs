//! 原 `renderer/mod.rs` 的 `mod tests`（WP12 阶段 4a 纯搬运）。渲染通道计划与实际执行逐通道对齐、后处理通道对像素的作用。

use super::*;

#[test]
fn water_plane_is_extracted_from_scene_drawables() {
    use rustlua_ecs::spatial_transform::SceneEntityId;
    use rustlua_math::math3d::{Aabb3, Mat4, Vec3};
    use rustlua_render::frame::{BoundsSource, Scene3dBounds, Scene3dDrawable};

    let drawable = Scene3dDrawable {
        entity: SceneEntityId(7),
        name: "Water".to_owned().into(),
        mesh_path: "__water__?size=100&res=8&y=-0.5".to_owned().into(),
        material: None,
        mesh_handle: None,
        model: Mat4::translation(Vec3::new(10.0, 5.0, -20.0))
            * Mat4::scale(Vec3::new(2.0, 1.0, 2.0)),
        palette: Vec::new(),
        instances: Vec::new(),
        bounds: Scene3dBounds {
            local_aabb: Aabb3 {
                min: Vec3::new(-50.0, -1.0, -50.0),
                max: Vec3::new(50.0, 1.0, 50.0),
            },
            source: BoundsSource::Fallback,
        },
    };
    let plane = crate::renderer::passes::water_plane_from_drawables(&[drawable])
        .expect("water drawable must yield a plane");
    assert!((plane[0] - 4.5).abs() < 1e-5, "level {}", plane[0]);
    assert!((plane[1] - 100.0).abs() < 1e-5, "half {}", plane[1]);
    assert!((plane[2] - 10.0).abs() < 1e-5);
    assert!((plane[3] + 20.0).abs() < 1e-5);
    assert!(crate::renderer::passes::water_plane_from_drawables(&[]).is_none());
}

/// `docs/60` 复核（2026-10-06）：**画不出来的 draw 必须留痕**。
///
/// 通道级早有对账（`RenderPlan::mismatch` → 告警 + `last_frame_passes` 可断言），**draw 级此前是
/// 静默 `continue`**：症状是"屏幕上少一块、日志里一个字都没有"，而黄金门比的是布局矩形，比不出像素少一块。
///
/// 造法是**真的**走那条分支：`sdf = true` 但贴图指向普通资源路径 → `sdf_bind_for` 既不是字体图集、
/// 也不是 `font://` 路径，于是返回 `None`（**它不像 `bind_group_for` 那样回退白贴图**，所以这里丢得掉）。
/// `count = 0` 就够：bind 查询发生在 `pass.draw` **之前**，因此不必造合法顶点。
#[test]
fn dropped_draws_are_counted_and_stay_out_of_the_draw_call_count() {
    let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor::default());
    let Some(adapter) =
        pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::LowPower,
            compatible_surface: None,
            force_fallback_adapter: true,
        }))
        .ok()
    else {
        return gpu_skipped("request_adapter");
    };
    let (device, queue) = pollster::block_on(adapter.request_device(&DeviceDescriptor {
        label: Some("rustlua-test-drop-device"),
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
        label: Some("rustlua-test-drop"),
        size: wgpu::Extent3d {
            width: 32,
            height: 32,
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
    let mut mesh = rustlua_render::frame::SceneMesh {
        spines: rustlua_render::spine_mesh::SpineMesh::default(),
        vertices: Vec::new(),
        draws: vec![rustlua_render::frame::SceneDraw {
            texture: 1,
            start: 0,
            count: 0,
            sdf: true,
            bitmap: false,
            vector: false,
            render_layer: rustlua_render::layer::RenderLayer::ScreenUI,
        }],
        world_sprites: Vec::new(),
        world_sprite_draws: Vec::new(),
        paths: vec!["assets/textures/red-1x1.png".to_owned()],
        path_handles: Vec::new(),
        font_atlas: None,
        custom_font_atlases: Vec::new(),
        vector_vertices: Vec::new(),
        vector_glyphs: Vec::new(),
        vector_segments: Vec::new(),
    };
    let outcome = renderer.render_into_texture(&mesh, None, &view, 32, 32, true);
    assert!(
        matches!(outcome, RenderOutcome::Presented),
        "丢一个 draw 不该让整帧失败"
    );
    let metrics = renderer.last_frame_metrics();
    assert_eq!(
        metrics.dropped_draws, 1,
        "拿不到 bind group 的 SDF draw 必须被计数（此前是静默 continue）"
    );
    assert_eq!(
        metrics.draw_calls, 0,
        "丢弃不计入 draw_calls——两者分账才看得出'计划里有、实际没画'"
    );

    // 越界的 texture 下标：`bind_group_for` 以前是 `paths[texture - 1]` **直接下标** → panic；
    // 现在与隔壁 `sdf_bind_for` 同口径返回 None，于是**进 dropped_draws 而不是把整帧带走**。
    // （把 `sdf` 关掉才会走 `bind_group_for` 那条路；上面那条走的是 `sdf_bind_for`。）
    mesh.draws[0].sdf = false;
    mesh.draws[0].texture = 99;
    let outcome = renderer.render_into_texture(&mesh, None, &view, 32, 32, true);
    assert!(
        matches!(outcome, RenderOutcome::Presented),
        "越界下标不该 panic，整帧仍要出图"
    );
    let metrics = renderer.last_frame_metrics();
    assert_eq!(
        metrics.dropped_draws, 1,
        "越界下标必须被记账为丢弃（修前这里是 panic）"
    );
    assert_eq!(metrics.draw_calls, 0);
}

/// docs/54 §4.3：**计划就是实际执行的那一份**。    ///
/// 单测（`rustlua_render::render_plan`）只证明计划函数本身的顺序与取舍；这条测试在真实（离屏）渲染
/// 帧上证明渲染器跑的就是计划里列的通道，一条不多一条不少。此前"这一帧跑了哪些通道"只能
/// 靠读渲染循环的 `if` 猜——现在可以直接断言，而且漏跑会立刻在这里失败。
#[test]
fn render_plan_matches_the_executed_passes_on_a_real_frame() {
    let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor::default());
    let Some(adapter) =
        pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::LowPower,
            compatible_surface: None,
            force_fallback_adapter: true,
        }))
        .ok()
    else {
        return gpu_skipped("request_adapter");
    };
    let (device, queue) = pollster::block_on(adapter.request_device(&DeviceDescriptor {
        label: Some("rustlua-test-device"),
        required_features: wgpu::Features::empty(),
        experimental_features: wgpu::ExperimentalFeatures::disabled(),
        required_limits: wgpu::Limits::default(),
        memory_hints: wgpu::MemoryHints::Performance,
        trace: wgpu::Trace::Off,
    }))
    .expect("request test device");
    let mut renderer = Renderer::new_offscreen(device.clone(), queue.clone(), None, false, false)
        .expect("offscreen renderer");
    let size = 64u32;
    let target = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("rustlua-test-plan"),
        size: wgpu::Extent3d {
            width: size,
            height: size,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8UnormSrgb,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    });
    let view = target.create_view(&wgpu::TextureViewDescriptor::default());
    let empty_mesh = || rustlua_render::frame::SceneMesh {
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
    };
    // 空帧 + 未声明视图 ⇒ 只有回滚档的清屏（历史默认色）。
    renderer.render_into_texture(&empty_mesh(), None, &view, size, size, true);
    assert_eq!(
        renderer.last_frame_plan().passes(),
        [RenderPass::Clear],
        "空帧 + 未声明视图只应清屏"
    );
    assert_eq!(
        renderer.last_frame_passes(),
        renderer.last_frame_plan().passes(),
        "空帧：执行必须与计划逐条一致"
    );

    // 声明 `ClearPolicy::None` ⇒ 计划里连清屏都不该有（清屏也是一条被计划管着的通道）。
    let declared = RenderView::main_2d(
        Camera2D::new(Vec2::new(size as f32 / 2.0, size as f32 / 2.0), 1.0).expect("camera2d"),
        Viewport::new(size as f32, size as f32).expect("viewport"),
        [0.0, 0.0, 0.0, 1.0],
    );
    renderer.set_frame_views(FrameViews {
        main: Some(declared.with_clear(ClearPolicy::None)),
        overlay: Some(declared),
    });
    let quad = rustlua_render::frame::SceneMesh {
        spines: rustlua_render::spine_mesh::SpineMesh::default(),
        vertices: vec![
            OverlayVertex {
                position: [-1.0, -1.0],
                uv: [0.0, 1.0],
                color: [1.0, 1.0, 1.0, 1.0],
                sdf: 0,
                depth: 0.0,
            },
            OverlayVertex {
                position: [1.0, -1.0],
                uv: [1.0, 1.0],
                color: [1.0, 1.0, 1.0, 1.0],
                sdf: 0,
                depth: 0.0,
            },
            OverlayVertex {
                position: [-1.0, 1.0],
                uv: [0.0, 0.0],
                color: [1.0, 1.0, 1.0, 1.0],
                sdf: 0,
                depth: 0.0,
            },
            OverlayVertex {
                position: [1.0, -1.0],
                uv: [1.0, 1.0],
                color: [1.0, 1.0, 1.0, 1.0],
                sdf: 0,
                depth: 0.0,
            },
            OverlayVertex {
                position: [1.0, 1.0],
                uv: [1.0, 0.0],
                color: [1.0, 1.0, 1.0, 1.0],
                sdf: 0,
                depth: 0.0,
            },
            OverlayVertex {
                position: [-1.0, 1.0],
                uv: [0.0, 0.0],
                color: [1.0, 1.0, 1.0, 1.0],
                sdf: 0,
                depth: 0.0,
            },
        ],
        draws: vec![
            rustlua_render::frame::SceneDraw {
                texture: 0,
                start: 0,
                count: 6,
                sdf: false,
                bitmap: false,
                vector: false,
                render_layer: RenderLayer::World2D,
            },
            rustlua_render::frame::SceneDraw::screen_ui(0, 0, 6),
        ],
        ..empty_mesh()
    };
    renderer.render_into_texture(&quad, None, &view, size, size, true);
    assert_eq!(
        renderer.last_frame_plan().passes(),
        [RenderPass::Legacy2DOverlay, RenderPass::ScreenUI],
        "世界层与屏幕 UI 是两条独立通道，且不清屏时不该有 Clear"
    );
    assert_eq!(
        renderer.last_frame_passes(),
        renderer.last_frame_plan().passes(),
        "2D 帧：执行必须与计划逐条一致"
    );
    assert_eq!(
        renderer.last_frame_metrics().draw_calls,
        2,
        "两条通道各应产出一个 draw"
    );
}

/// M84 P1：纯 Spine 帧必须进入世界视图准备和 WorldSprite pass。
///
/// 这个用例只放入 Spine，不放普通世界 Sprite 或 GPU 粒子，专门锁定 world_view 门控：
/// 如果门控遗漏 Spine，`RenderPlan` 会声明 WorldSprite，但实际执行会漏掉该通道。
#[test]
fn pma_spine_frame_matches_straight_alpha_and_executes_world_sprite_pass() {
    let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor::default());
    let Some(adapter) =
        pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::LowPower,
            compatible_surface: None,
            force_fallback_adapter: true,
        }))
        .ok()
    else {
        return gpu_skipped("request_adapter");
    };
    let (device, queue) = pollster::block_on(adapter.request_device(&DeviceDescriptor {
        label: Some("rustlua-pure-spine-device"),
        required_features: wgpu::Features::empty(),
        experimental_features: wgpu::ExperimentalFeatures::disabled(),
        required_limits: wgpu::Limits::default(),
        memory_hints: wgpu::MemoryHints::Performance,
        trace: wgpu::Trace::Off,
    }))
    .expect("request test device");
    let mut renderer = Renderer::new_offscreen(device.clone(), queue, None, false, false)
        .expect("offscreen renderer");
    let size = 64u32;
    let target = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("rustlua-pure-spine-target"),
        size: wgpu::Extent3d {
            width: size,
            height: size,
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
    let mut mesh = rustlua_render::frame::SceneMesh {
        spines: rustlua_render::spine_mesh::SpineMesh {
            vertices: vec![
                rustlua_render::spine_mesh::SpineVertex {
                    position: [-0.5, -0.5, 0.0],
                    uv: [0.0, 1.0],
                    color: [1.0; 4],
                },
                rustlua_render::spine_mesh::SpineVertex {
                    position: [0.5, -0.5, 0.0],
                    uv: [1.0, 1.0],
                    color: [1.0; 4],
                },
                rustlua_render::spine_mesh::SpineVertex {
                    position: [0.0, 0.5, 0.0],
                    uv: [0.5, 0.0],
                    color: [1.0; 4],
                },
            ],
            indices: vec![0, 1, 2],
            draws: vec![rustlua_render::spine_mesh::SpineDraw {
                texture: 0,
                first_index: 0,
                index_count: 3,
                blend: rustlua_render::spine_mesh::SpineBlendMode::Normal,
                premultiplied_alpha: true,
                z: 0.0,
            }],
        },
        vertices: Vec::new(),
        draws: Vec::new(),
        world_sprites: Vec::new(),
        world_sprite_draws: Vec::new(),
        paths: vec![rustlua_render::frame::WHITE_TEXTURE_PATH.to_owned()],
        path_handles: Vec::new(),
        font_atlas: None,
        custom_font_atlases: Vec::new(),
        vector_vertices: Vec::new(),
        vector_glyphs: Vec::new(),
        vector_segments: Vec::new(),
    };

    let mut composite = |premultiplied: bool, color: [f32; 4]| {
        mesh.spines.draws[0].premultiplied_alpha = premultiplied;
        for vertex in &mut mesh.spines.vertices {
            vertex.color = color;
        }
        let outcome = renderer.render_into_texture(&mesh, None, &view, size, size, true);
        assert!(matches!(outcome, RenderOutcome::Presented));
        renderer
            .copy_texture_to_cpu(&target, size, size)
            .expect("Spine 像素读回")
    };
    // 同一白纹理隔离混合方程：顶点色在着色器输出前提供 straight/PMA 两种等价输入。
    let straight = composite(false, [1.0, 0.0, 0.0, 0.5]);
    let double_alpha = composite(false, [0.5, 0.0, 0.0, 0.5]);
    let pma = composite(true, [0.5, 0.0, 0.0, 0.5]);
    let center = ((size / 2 * size + size / 2) * 4) as usize;
    assert!(
        straight[center] > straight[0].saturating_add(32),
        "三角形中心必须有可见的红色贡献"
    );
    assert!(
        pma[center] > double_alpha[center].saturating_add(16),
        "误用 straight 混合必须明显变暗"
    );
    for (a, b) in straight[center..center + 4]
        .iter()
        .zip(&pma[center..center + 4])
    {
        assert!(
            a.abs_diff(*b) <= 2,
            "straight={:?}, PMA={:?}",
            &straight[center..center + 4],
            &pma[center..center + 4]
        );
    }
    assert!(
        renderer.last_frame_plan().contains(RenderPass::WorldSprite),
        "纯 Spine 帧必须计划 WorldSprite pass"
    );
    assert_eq!(
        renderer.last_frame_passes(),
        renderer.last_frame_plan().passes(),
        "纯 Spine 帧的计划和实际执行必须一致"
    );
    assert_eq!(
        renderer.last_frame_metrics().dropped_draws,
        0,
        "有效 Spine draw 不应被丢弃"
    );
    assert_eq!(
        renderer.last_frame_metrics().draw_calls,
        1,
        "纯 Spine 帧应提交一个索引 draw"
    );

    // G08：PMA + Additive 已有独立的 One / One 变体，不再明确拒绝。
    mesh.spines.draws[0].blend = rustlua_render::spine_mesh::SpineBlendMode::Additive;
    renderer.render_into_texture(&mesh, None, &view, size, size, true);
    assert_eq!(
        renderer.last_frame_metrics().dropped_draws,
        0,
        "PMA + Additive 不得计入 dropped_draws"
    );
    assert_eq!(
        renderer.last_frame_metrics().draw_calls,
        1,
        "PMA + Additive 必须提交索引 draw"
    );
}

/// G09：`WorldUI` 桶真的被 `Legacy2DOverlay` 消费，且必先于 `ScreenUI`。
///
/// 三块全屏 quad 分别是蓝（World2D）/ 红（WorldUI）/ 绿（ScreenUI）。第二帧把 `draws`
/// 的发射顺序整体倒过来：只有渲染器按 `OVERLAY_DRAW_ORDER` 分桶，中心像素才会两帧都是
/// 绿；若照 `draws` 顺序画，第二帧会变成蓝——这条断言能证伪"层只是注释"。
#[test]
fn world_ui_bucket_is_drawn_before_screen_ui_regardless_of_emit_order() {
    use rustlua_render::frame::{OverlayVertex, SceneDraw, SceneMesh};
    use rustlua_render::layer::RenderLayer;

    let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor::default());
    let Some(adapter) =
        pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::LowPower,
            compatible_surface: None,
            force_fallback_adapter: true,
        }))
        .ok()
    else {
        return gpu_skipped("request_adapter");
    };
    let (device, queue) = pollster::block_on(adapter.request_device(&DeviceDescriptor {
        label: Some("rustlua-world-ui-device"),
        required_features: wgpu::Features::empty(),
        experimental_features: wgpu::ExperimentalFeatures::disabled(),
        required_limits: wgpu::Limits::default(),
        memory_hints: wgpu::MemoryHints::Performance,
        trace: wgpu::Trace::Off,
    }))
    .expect("request test device");
    let mut renderer = Renderer::new_offscreen(device.clone(), queue, None, false, false)
        .expect("offscreen renderer");
    let size = 64u32;
    let target = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("rustlua-world-ui-target"),
        size: wgpu::Extent3d {
            width: size,
            height: size,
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

    let quad = |color: [f32; 4]| -> Vec<OverlayVertex> {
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
    };
    let mut vertices = Vec::new();
    vertices.extend(quad([0.0, 0.0, 1.0, 1.0])); // 0..6  蓝：World2D
    vertices.extend(quad([1.0, 0.0, 0.0, 1.0])); // 6..12 红：WorldUI
    vertices.extend(quad([0.0, 1.0, 0.0, 1.0])); // 12..18 绿：ScreenUI
    let make_draws = || {
        vec![
            SceneDraw::world(0, 0, 6),
            SceneDraw::world_ui(0, 6, 6),
            SceneDraw::screen_ui(0, 12, 6),
        ]
    };
    let mut mesh = SceneMesh {
        spines: rustlua_render::spine_mesh::SpineMesh::default(),
        vertices,
        draws: make_draws(),
        world_sprites: Vec::new(),
        world_sprite_draws: Vec::new(),
        paths: Vec::new(),
        path_handles: Vec::new(),
        font_atlas: None,
        custom_font_atlases: Vec::new(),
        vector_vertices: Vec::new(),
        vector_glyphs: Vec::new(),
        vector_segments: Vec::new(),
    };
    let center = ((size / 2 * size + size / 2) * 4) as usize;
    let mut sample = |draws: Vec<SceneDraw>| -> [u8; 4] {
        mesh.draws = draws;
        let outcome = renderer.render_into_texture(&mesh, None, &view, size, size, true);
        assert!(matches!(outcome, RenderOutcome::Presented));
        assert_eq!(
            renderer.last_frame_plan().passes(),
            [
                RenderPass::Clear,
                RenderPass::Legacy2DOverlay,
                RenderPass::ScreenUI
            ],
            "未声明视图 ⇒ 回滚档清屏；G09 不新增通道：WorldUI 并入 Legacy2DOverlay"
        );
        assert_eq!(
            renderer.last_frame_passes(),
            renderer.last_frame_plan().passes(),
            "执行必须与计划逐条一致"
        );
        assert_eq!(renderer.last_frame_metrics().dropped_draws, 0);
        let pixels = renderer
            .copy_texture_to_cpu(&target, size, size)
            .expect("WorldUI 像素读回");
        pixels[center..center + 4].try_into().expect("RGBA8")
    };

    let in_order = sample(make_draws());
    assert!(
        in_order[1] > 200 && in_order[0] < 32 && in_order[2] < 32,
        "规范发射顺序下中心应是 ScreenUI 绿，实际 {in_order:?}"
    );
    // 发射顺序倒过来：分桶保证仍是绿；不分桶则最后画的是蓝。
    let mut scrambled = make_draws();
    scrambled.reverse();
    assert_eq!(scrambled[0].render_layer, RenderLayer::ScreenUI);
    let out_of_order = sample(scrambled);
    assert_eq!(
        out_of_order, in_order,
        "层必须由渲染器分桶保证，不能依赖调用点排版：{out_of_order:?} vs {in_order:?}"
    );
}

/// G08：Spine 四种混合方程 × PMA 变体的像素方向性 golden。
///
/// 同一帧先铺一层不透明灰底，再在中央叠红色半透明三角形；逐模式读回中心像素，
/// 断言 Normal / Additive / Multiply / Screen 的结果可区分、都不进 `dropped_draws`，
/// 且 PMA Additive 与 straight Additive 等价、PMA Multiply/Screen 沿用 Spine 官方方程并保持方向性。
#[test]
fn spine_all_blend_modes_and_pma_variants_have_distinct_pixel_equations() {
    use rustlua_render::spine_mesh::{SpineBlendMode as B, SpineDraw, SpineVertex};

    let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor::default());
    let Some(adapter) =
        pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::LowPower,
            compatible_surface: None,
            force_fallback_adapter: true,
        }))
        .ok()
    else {
        return gpu_skipped("request_adapter");
    };
    let (device, queue) = pollster::block_on(adapter.request_device(&DeviceDescriptor {
        label: Some("rustlua-spine-blend-device"),
        required_features: wgpu::Features::empty(),
        experimental_features: wgpu::ExperimentalFeatures::disabled(),
        required_limits: wgpu::Limits::default(),
        memory_hints: wgpu::MemoryHints::Performance,
        trace: wgpu::Trace::Off,
    }))
    .expect("request test device");
    let mut renderer = Renderer::new_offscreen(device.clone(), queue, None, false, false)
        .expect("offscreen renderer");
    let size = 64u32;
    let target = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("rustlua-spine-blend-target"),
        size: wgpu::Extent3d {
            width: size,
            height: size,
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
    let mut mesh = rustlua_render::frame::SceneMesh {
        spines: rustlua_render::spine_mesh::SpineMesh {
            vertices: vec![
                // 0..3：覆盖全屏的不透明灰底。
                SpineVertex {
                    position: [-1.0, -1.0, 0.0],
                    uv: [0.0, 1.0],
                    color: [0.25, 0.25, 0.25, 1.0],
                },
                SpineVertex {
                    position: [3.0, -1.0, 0.0],
                    uv: [1.0, 1.0],
                    color: [0.25, 0.25, 0.25, 1.0],
                },
                SpineVertex {
                    position: [-1.0, 3.0, 0.0],
                    uv: [0.5, 0.0],
                    color: [0.25, 0.25, 0.25, 1.0],
                },
                // 3..6：中央半透明红色三角形（顶点色由闭包按 straight / PMA 切换）。
                SpineVertex {
                    position: [-0.5, -0.5, 0.0],
                    uv: [0.0, 1.0],
                    color: [1.0; 4],
                },
                SpineVertex {
                    position: [0.5, -0.5, 0.0],
                    uv: [1.0, 1.0],
                    color: [1.0; 4],
                },
                SpineVertex {
                    position: [0.0, 0.5, 0.0],
                    uv: [0.5, 0.0],
                    color: [1.0; 4],
                },
            ],
            indices: vec![0, 1, 2, 3, 4, 5],
            draws: vec![
                SpineDraw {
                    texture: 0,
                    first_index: 0,
                    index_count: 3,
                    blend: B::Normal,
                    premultiplied_alpha: false,
                    z: 0.0,
                },
                SpineDraw {
                    texture: 0,
                    first_index: 3,
                    index_count: 3,
                    blend: B::Normal,
                    premultiplied_alpha: false,
                    z: 0.0,
                },
            ],
        },
        vertices: Vec::new(),
        draws: Vec::new(),
        world_sprites: Vec::new(),
        world_sprite_draws: Vec::new(),
        paths: vec![rustlua_render::frame::WHITE_TEXTURE_PATH.to_owned()],
        path_handles: Vec::new(),
        font_atlas: None,
        custom_font_atlases: Vec::new(),
        vector_vertices: Vec::new(),
        vector_glyphs: Vec::new(),
        vector_segments: Vec::new(),
    };
    let center = ((size / 2 * size + size / 2) * 4) as usize;
    let corner = ((4 * size + 4) * 4) as usize;
    let mut sample = |blend: B, pma: bool| -> (Vec<u8>, Vec<u8>) {
        mesh.spines.draws[1].blend = blend;
        mesh.spines.draws[1].premultiplied_alpha = pma;
        let color = if pma {
            [0.5, 0.0, 0.0, 0.5]
        } else {
            [1.0, 0.0, 0.0, 0.5]
        };
        for vertex in &mut mesh.spines.vertices[3..6] {
            vertex.color = color;
        }
        let outcome = renderer.render_into_texture(&mesh, None, &view, size, size, true);
        assert!(matches!(outcome, RenderOutcome::Presented));
        assert_eq!(
            renderer.last_frame_metrics().dropped_draws,
            0,
            "blend={} pma={pma} 不得丢弃 draw",
            blend.as_str()
        );
        assert_eq!(
            renderer.last_frame_metrics().draw_calls,
            2,
            "blend={} pma={pma} 必须提交背景与前景两个 draw",
            blend.as_str()
        );
        let pixels = renderer
            .copy_texture_to_cpu(&target, size, size)
            .expect("Spine 像素读回");
        (
            pixels[center..center + 4].to_vec(),
            pixels[corner..corner + 4].to_vec(),
        )
    };

    let (normal, background) = sample(B::Normal, false);
    let (additive, _) = sample(B::Additive, false);
    let (pma_additive, _) = sample(B::Additive, true);
    let (multiply, _) = sample(B::Multiply, false);
    let (pma_multiply, _) = sample(B::Multiply, true);
    let (screen, _) = sample(B::Screen, false);
    let (pma_screen, _) = sample(B::Screen, true);

    assert!(
        normal[0] > background[0] && normal[1] < background[1],
        "Normal 应提亮红通道、压暗灰底: bg={background:?}, normal={normal:?}"
    );
    assert!(
        additive[0] > normal[0].saturating_add(16),
        "Additive 应比 Normal 更亮: normal={normal:?}, additive={additive:?}"
    );
    for (a, b) in additive.iter().zip(&pma_additive) {
        assert!(
            a.abs_diff(*b) <= 2,
            "PMA Additive 应与 straight Additive 等价: {additive:?} vs {pma_additive:?}"
        );
    }
    assert!(
        multiply[1].saturating_add(16) < background[1] && multiply[0] > background[0],
        "Multiply 应压暗非红通道并提亮红通道: bg={background:?}, multiply={multiply:?}"
    );
    // PMA 的 Multiply/Screen 沿用 Spine 官方方程（不额外反预乘）：因 PMA 输入 RGB 已含
    // alpha，结果与 straight 输入不等价，但必须保持 Multiply/Screen 的方向性，
    // 而不是误套 Normal PMA 的 One / OneMinusSrcAlpha。
    assert!(
        pma_multiply[1].saturating_add(16) < background[1]
            && pma_multiply[0] >= background[0].saturating_sub(2),
        "PMA Multiply 应压暗非红通道且不提亮红通道: bg={background:?}, pma_multiply={pma_multiply:?}"
    );
    assert!(
        screen[0] > normal[0].saturating_add(16) && screen[1] >= background[1].saturating_sub(2),
        "Screen 应饱和红通道且不压暗非红通道: bg={background:?}, normal={normal:?}, screen={screen:?}"
    );
    assert!(
        pma_screen[0] >= background[0].saturating_add(16)
            && pma_screen[1] >= background[1].saturating_sub(2),
        "PMA Screen 应提亮红通道且不压暗非红通道: bg={background:?}, pma_screen={pma_screen:?}"
    );
}

/// docs/54 §4.3：后处理通道写像素的**方向性**证据。
///
/// 恒等参数不该把画面弄花（离屏 sRGB 往返最多差几个 LSB），而曝光、色调与暗角三个参数各自
/// 必须产生**可判定方向**的变化——否则"通道跑了"与"通道真的生效"是两件事。
#[test]
fn post_process_pass_changes_pixels_in_the_documented_way() {
    let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor::default());
    let Some(adapter) =
        pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::LowPower,
            compatible_surface: None,
            force_fallback_adapter: true,
        }))
        .ok()
    else {
        return gpu_skipped("request_adapter");
    };
    let (device, queue) = pollster::block_on(adapter.request_device(&DeviceDescriptor {
        label: Some("rustlua-test-device"),
        required_features: wgpu::Features::empty(),
        experimental_features: wgpu::ExperimentalFeatures::disabled(),
        required_limits: wgpu::Limits::default(),
        memory_hints: wgpu::MemoryHints::Performance,
        trace: wgpu::Trace::Off,
    }))
    .expect("request test device");
    let mut renderer = Renderer::new_offscreen(device.clone(), queue.clone(), None, false, false)
        .expect("offscreen renderer");
    let size = 32u32;
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("rustlua-test-post-process"),
        size: wgpu::Extent3d {
            width: size,
            height: size,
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
    let mesh = rustlua_render::frame::SceneMesh {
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
    };
    let render_and_read = |renderer: &mut Renderer| -> Vec<u8> {
        renderer.render_into_texture(&mesh, None, &view, size, size, true);
        renderer
            .copy_texture_to_cpu(&texture, size, size)
            .expect("post-process readback")
    };
    let pixel = |pixels: &[u8], x: u32, y: u32| -> [u8; 4] {
        let offset = ((y * size + x) * 4) as usize;
        [
            pixels[offset],
            pixels[offset + 1],
            pixels[offset + 2],
            pixels[offset + 3],
        ]
    };

    // 回滚档：不开后处理时，计划里没有 PostProcess，整条离屏路径不存在。
    let baseline = render_and_read(&mut renderer);
    assert!(
        !renderer.last_frame_plan().contains(RenderPass::PostProcess),
        "没开后处理时计划里不该有 PostProcess"
    );
    assert_eq!(
        renderer.last_frame_passes(),
        renderer.last_frame_plan().passes()
    );

    // 恒等参数：画面必须基本不变（离屏 sRGB 往返允许多个 LSB 的量化差）。
    renderer.set_post_process(Some(PostProcess::default()));
    let identity = render_and_read(&mut renderer);
    assert!(
        renderer.last_frame_plan().contains(RenderPass::PostProcess),
        "开了后处理，计划必须多出 PostProcess"
    );
    assert_eq!(
        renderer.last_frame_passes(),
        renderer.last_frame_plan().passes()
    );
    assert_eq!(
        renderer.last_frame_passes().last(),
        Some(&RenderPass::PostProcess),
        "后处理永远是最后一条通道"
    );
    for (index, (before, after)) in baseline.iter().zip(&identity).enumerate() {
        assert!(
            before.abs_diff(*after) <= 2,
            "恒等参数不该改变像素（第 {index} 字节：{before} → {after}）"
        );
    }

    // 曝光 0.5：整体压暗。
    renderer.set_post_process(Some(
        PostProcess::new(0.5, [1.0; 4], 0.0).expect("exposure"),
    ));
    let darker = render_and_read(&mut renderer);
    let centre_before = pixel(&identity, size / 2, size / 2);
    let centre_darker = pixel(&darker, size / 2, size / 2);
    assert!(
        centre_darker[0] < centre_before[0] && centre_darker[2] < centre_before[2],
        "曝光 0.5 必须压暗：{centre_before:?} → {centre_darker:?}"
    );

    // 色调（只留红）：绿/蓝分量必须被压到接近 0。
    renderer.set_post_process(Some(
        PostProcess::new(1.0, [1.0, 0.0, 0.0, 1.0], 0.0).expect("tint"),
    ));
    let tinted = render_and_read(&mut renderer);
    let centre_tinted = pixel(&tinted, size / 2, size / 2);
    assert!(
        centre_tinted[1] <= 1 && centre_tinted[2] <= 1,
        "tint=[1,0,0] 必须把绿蓝压掉：{centre_tinted:?}"
    );
    assert!(centre_tinted[0] > 0, "红色分量必须保留：{centre_tinted:?}");

    // 暗角 1.0：四角全黑、中心不受影响。
    renderer.set_post_process(Some(
        PostProcess::new(1.0, [1.0; 4], 1.0).expect("vignette"),
    ));
    let vignetted = render_and_read(&mut renderer);
    let corner = pixel(&vignetted, 0, 0);
    let centre = pixel(&vignetted, size / 2, size / 2);
    assert_eq!(corner, [0, 0, 0, 255], "暗角 1.0 时角落必须是黑的");
    assert!(
        centre[0] > corner[0],
        "暗角只压边缘：centre={centre:?} corner={corner:?}"
    );
}

/// P3-R312（docs/86 D1）：`set_post_fx` 的暗角/颗粒在默认 LDR 帧上必须生效。
///
/// 旧实现只写 `self.vignette/self.grain`，离屏后处理路线只认 `PostProcess`，于是 LDR 帧上
/// 这两个开关静默无效。三条断言：
/// 1. `set_post_fx(0, 0)` 与从未调用过的基线逐字节一致（零强度不改像素）；
/// 2. `set_post_fx(1, 0)` 把角落压黑、中心保留（暗角真的进了 LDR 路线）；
/// 3. `set_post_fx(0, 1)` 改变中间像素（颗粒有消费者）。
#[test]
fn set_post_fx_takes_effect_on_default_ldr_frames() {
    let (adapter, _mode) = crate::test_adapter::request_test_adapter();
    let Some(adapter) = adapter else {
        return gpu_skipped("request_adapter");
    };
    let (device, queue) = pollster::block_on(adapter.request_device(&DeviceDescriptor {
        label: Some("rustlua-post-fx-ldr-device"),
        required_features: wgpu::Features::empty(),
        experimental_features: wgpu::ExperimentalFeatures::disabled(),
        required_limits: wgpu::Limits::default(),
        memory_hints: wgpu::MemoryHints::Performance,
        trace: wgpu::Trace::Off,
    }))
    .expect("request test device");
    let mut renderer = Renderer::new_offscreen(device.clone(), queue, None, false, false)
        .expect("offscreen renderer");
    let size = 64u32;
    let target = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("rustlua-post-fx-ldr-target"),
        size: wgpu::Extent3d {
            width: size,
            height: size,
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
    let mesh = rustlua_render::frame::SceneMesh {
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
    };
    let render_and_read = |renderer: &mut Renderer| -> Vec<u8> {
        renderer.render_into_texture(&mesh, None, &view, size, size, true);
        renderer
            .copy_texture_to_cpu(&target, size, size)
            .expect("post fx readback")
    };
    let pixel = |pixels: &[u8], x: u32, y: u32| -> [u8; 4] {
        let offset = ((y * size + x) * 4) as usize;
        [
            pixels[offset],
            pixels[offset + 1],
            pixels[offset + 2],
            pixels[offset + 3],
        ]
    };

    // 基线：从未调用 set_post_fx，LDR 直连写目标。
    let baseline = render_and_read(&mut renderer);
    assert!(
        !renderer.last_frame_plan().contains(RenderPass::PostProcess),
        "未设任何后处理时 LDR 帧不该走离屏路线"
    );

    // 1. 零强度：与基线逐字节一致。
    assert!(renderer.set_post_fx(0.0, 0.0));
    let zero = render_and_read(&mut renderer);
    assert_eq!(zero, baseline, "零强度 set_post_fx 必须与基线逐字节一致");

    // 2. 暗角 1.0：角落压黑，中心保留。
    assert!(renderer.set_post_fx(1.0, 0.0));
    let vignetted = render_and_read(&mut renderer);
    assert!(
        renderer.last_frame_plan().contains(RenderPass::PostProcess),
        "非零暗角必须让 LDR 帧走离屏后处理路线"
    );
    let corner = pixel(&vignetted, 0, 0);
    let centre = pixel(&vignetted, size / 2, size / 2);
    assert!(
        corner[0] < centre[0],
        "暗角 1.0 必须压暗角落：centre={centre:?} corner={corner:?}"
    );

    // 3. 颗粒 1.0（暗角关）：至少一个像素相对无颗粒有变化。
    assert!(renderer.set_post_fx(0.0, 1.0));
    let grained = render_and_read(&mut renderer);
    let differs = (0..size)
        .flat_map(|y| (0..size).map(move |x| (x, y)))
        .any(|(x, y)| pixel(&grained, x, y) != pixel(&zero, x, y));
    assert!(differs, "颗粒 1.0 必须改变至少一个像素");

    // ClearPolicy::None + LDR 脚本 fx：离屏路线必须补默认清屏，不能采样上一帧/未初始化内容。
    let declared = RenderView::main_2d(
        Camera2D::new(Vec2::new(size as f32 / 2.0, size as f32 / 2.0), 1.0).expect("camera2d"),
        Viewport::new(size as f32, size as f32).expect("viewport"),
        [0.0, 0.0, 0.0, 1.0],
    );
    renderer.set_frame_views(FrameViews {
        main: Some(declared.with_clear(ClearPolicy::None)),
        overlay: Some(declared),
    });
    assert!(renderer.set_post_fx(1.0, 0.0));
    renderer.render_into_texture(&mesh, None, &view, size, size, true);
    assert!(
        renderer.last_frame_plan().contains(RenderPass::Clear),
        "LDR 脚本 fx 开启离屏路线时，ClearPolicy::None 必须补默认清屏"
    );
    assert!(
        renderer.last_frame_plan().contains(RenderPass::PostProcess),
        "LDR 脚本 fx 仍应执行 PostProcess"
    );

    // 复位：不污染后续测试。
    assert!(renderer.set_post_fx(0.0, 0.0));
}

/// HDR 的脚本暗角/颗粒已由 Tonemap 消费，不能再强制 PostProcess 通道叠一次。
#[test]
fn hdr_post_fx_is_not_applied_twice() {
    let (adapter, _mode) = crate::test_adapter::request_test_adapter();
    let Some(adapter) = adapter else {
        return gpu_skipped("request_adapter");
    };
    let (device, queue) = pollster::block_on(adapter.request_device(&DeviceDescriptor {
        label: Some("rustlua-post-fx-hdr-device"),
        required_features: wgpu::Features::empty(),
        experimental_features: wgpu::ExperimentalFeatures::disabled(),
        required_limits: wgpu::Limits::default(),
        memory_hints: wgpu::MemoryHints::Performance,
        trace: wgpu::Trace::Off,
    }))
    .expect("request test device");
    let mut renderer = Renderer::new_offscreen(device.clone(), queue, None, false, false)
        .expect("offscreen renderer");
    let size = 64u32;
    let target = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("rustlua-post-fx-hdr-target"),
        size: wgpu::Extent3d {
            width: size,
            height: size,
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
    let viewport = Viewport::new(size as f32, size as f32).expect("viewport");
    let camera = Camera2D::new(Vec2::new(0.0, 0.0), size as f32).expect("camera");
    renderer.set_world_sprite_camera(
        camera
            .view_projection(viewport, -1.0, 1.0)
            .expect("view projection"),
    );
    let mesh = rustlua_render::frame::SceneMesh {
        spines: rustlua_render::spine_mesh::SpineMesh::default(),
        vertices: Vec::new(),
        draws: Vec::new(),
        world_sprites: vec![
            rustlua_render::frame::WorldSpriteVertex {
                position: [-0.5, -0.5, 0.0],
                uv: [0.5, 0.5],
                color: [1.0; 4],
            },
            rustlua_render::frame::WorldSpriteVertex {
                position: [0.5, -0.5, 0.0],
                uv: [0.5, 0.5],
                color: [1.0; 4],
            },
            rustlua_render::frame::WorldSpriteVertex {
                position: [0.5, 0.5, 0.0],
                uv: [0.5, 0.5],
                color: [1.0; 4],
            },
            rustlua_render::frame::WorldSpriteVertex {
                position: [-0.5, -0.5, 0.0],
                uv: [0.5, 0.5],
                color: [1.0; 4],
            },
            rustlua_render::frame::WorldSpriteVertex {
                position: [0.5, 0.5, 0.0],
                uv: [0.5, 0.5],
                color: [1.0; 4],
            },
            rustlua_render::frame::WorldSpriteVertex {
                position: [-0.5, 0.5, 0.0],
                uv: [0.5, 0.5],
                color: [1.0; 4],
            },
        ],
        world_sprite_draws: vec![rustlua_render::sprite_batch::SpriteDrawBatch::translucent(
            0,
            0,
            rustlua_render::layer::RenderLayer::World2D,
            0,
            6,
        )],
        paths: vec![rustlua_render::frame::WHITE_TEXTURE_PATH.to_owned()],
        path_handles: Vec::new(),
        font_atlas: None,
        custom_font_atlases: Vec::new(),
        vector_vertices: Vec::new(),
        vector_glyphs: Vec::new(),
        vector_segments: Vec::new(),
    };
    renderer.set_render_settings(
        RenderSettings::default()
            .with_hdr(rustlua_render::render_settings::ToggleMode::On)
            .with_pbr(false),
    );
    renderer.render_into_texture(&mesh, None, &view, size, size, true);
    assert!(renderer.last_frame_metrics().hdr_active, "夹具必须走 HDR");
    assert!(
        !renderer.last_frame_plan().contains(RenderPass::PostProcess),
        "HDR 无显式 PostProcess 时不应为脚本 fx 再开通道"
    );

    assert!(renderer.set_post_fx(1.0, 1.0));
    renderer.render_into_texture(&mesh, None, &view, size, size, true);
    assert!(
        renderer.last_frame_metrics().hdr_active,
        "fx 不应把 HDR 降级"
    );
    assert!(
        !renderer.last_frame_plan().contains(RenderPass::PostProcess),
        "HDR 脚本 fx 已由 Tonemap 消费，不能重复进入 PostProcess"
    );
}
