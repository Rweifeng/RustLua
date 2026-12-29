//! G12 P2 原型（候选 B）：在真实 `render_into_texture` 链路上取 GPU 帧时间读数。
//!
//! ## 这不是"实现 G12"
//! 运行期开关 `Renderer::g12_depth_ui_probe` 默认为 `false`，宿主生产路径不经过它；
//! 本测试是给 P1 评审提供**实测性能输入**的探针，G12 状态仍是「未实现」。
//!
//! ## 装置
//! 与 `g12_depth_ui_probe.rs`（P0）同一套 64×64 离屏设施：写深度的全屏 `WorldSprite`
//! + `World2D` 蓝 / `WorldUI` 红两块全屏 overlay quad。三个配置只改「开关」与
//!   `WorldUI` 顶点的 `OverlayVertex::depth`：
//!
//! | 配置 | 开关 | WorldUI depth | 预期 |
//! |---|---|---|---|
//! | `baseline` | false | 0.0 | 改前基线：无深度附件、无深度管线 |
//! | `b_passthrough` | true | 0.0（恒通过） | 挂深度附件 + 带深度管线；画面与基线逐字不变 |
//! | `b_occluded` | true | 0.95（远） | 逐像素遮挡生效：`WorldUI` 红被深度剔除，中心露出 `World2D` 蓝 |
//!
//! ## 真实性能读数口径
//! 用 `request_test_adapter()` + `TIMESTAMP_QUERY` 申请设备，交给 `new_offscreen`，
//! 每帧走完整 `render_into_texture`，再由 `wait_for_gpu_timestamp` / `gpu_pass_report()`
//! 回读**上一帧**的整帧与逐通道 GPU 微秒（与 `gpu_pass_timings.rs` 同一设施）。
//! 软件档没有 timestamp 能力时明确 `timestamp=unavailable`、`frame_us=None`，
//! **不拿 0 或 CPU 时间冒充 GPU 帧时间**。`≤5%` 是 `gpu_pass_timings.rs` 两个用例自身的
//! 通道和/整帧自洽门（已由全套 346 通过覆盖），**不是本探针的判据**：真显卡 64×64 低负载
//! 下整帧仅十几 µs，timestamp 量化分辨率令自洽度失真（`consistent=false`），本探针只如实
//! 打印 `delta_pct`/`consistent`，判据是「整帧与该通道时间必须可回读」。绝对 µs 在该档受
//! 分辨率限制，性能结论以同装置下的相对差值方向为主，不冒充精确基准测试。
//! 读数以 `G12_P2` 前缀打印，供 `cargo test … -- --nocapture` 抓进报告。

use super::*;
use rustlua_camera::camera::{Camera2D, Viewport};
use rustlua_render::frame::{SceneDraw, SceneMesh, WHITE_TEXTURE_PATH};
use rustlua_render::layer::RenderLayer;
use rustlua_render::sprite_batch::SpriteDrawBatch;

const SIZE: u32 = 64;
const WARMUP: usize = 2;
const SAMPLES: usize = 5;
const TIMESTAMP_FEATURES: wgpu::Features =
    wgpu::Features::TIMESTAMP_QUERY.union(wgpu::Features::TIMESTAMP_QUERY_INSIDE_ENCODERS);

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

fn overlay_quad(color: [f32; 4], depth: f32) -> Vec<OverlayVertex> {
    let at = |x: f32, y: f32| OverlayVertex {
        position: [x, y],
        uv: [0.0, 0.0],
        color,
        sdf: 0,
        depth,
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

/// 三个配置共用同一个 mesh 形状，只改 `WorldUI` quad 的 depth，
/// 因此 `passes` / `draw_calls` / 合批键完全可比。
fn probe_mesh(world_ui_depth: f32) -> SceneMesh {
    let mut vertices = overlay_quad([0.0, 0.0, 1.0, 1.0], 0.0); // 0..6 蓝：World2D
    vertices.extend(overlay_quad([1.0, 0.0, 0.0, 1.0], world_ui_depth)); // 6..12 红：WorldUI
    SceneMesh {
        spines: rustlua_render::spine_mesh::SpineMesh::default(),
        vertices,
        draws: vec![SceneDraw::world(0, 0, 6), SceneDraw::world_ui(0, 6, 6)],
        world_sprites: sprite_quad(-0.5),
        world_sprite_draws: vec![SpriteDrawBatch::opaque(0, 0, RenderLayer::World2D, 0, 6)],
        paths: vec![WHITE_TEXTURE_PATH.to_owned()],
        path_handles: Vec::new(),
        font_atlas: None,
        custom_font_atlases: Vec::new(),
        vector_vertices: Vec::new(),
        vector_glyphs: Vec::new(),
        vector_segments: Vec::new(),
    }
}

fn median(values: &[u64]) -> Option<u64> {
    let mut sorted = values.to_vec();
    sorted.sort_unstable();
    sorted.get(sorted.len() / 2).copied()
}

#[derive(Debug)]
struct CaseReading {
    name: &'static str,
    probe: bool,
    frame_us: Option<u64>,
    overlay_us: Option<u64>,
    cpu_frame_us: u64,
    passes: usize,
    draw_calls: u64,
    dropped_draws: u64,
    delta_pct: Option<f32>,
    consistent: Option<bool>,
    center: [u8; 4],
    pixels: Vec<u8>,
}

/// 单配置跑 `WARMUP + SAMPLES` 帧，取 GPU timestamp 的中位数与最后一帧像素/指标。
fn measure(
    renderer: &mut Renderer,
    target: &wgpu::Texture,
    view: &wgpu::TextureView,
    name: &'static str,
    probe: bool,
    world_ui_depth: f32,
) -> CaseReading {
    renderer.g12_depth_ui_probe = probe;
    let mesh = probe_mesh(world_ui_depth);
    let center = (((SIZE / 2) * SIZE + SIZE / 2) * 4) as usize;
    let mut frames = Vec::new();
    let mut overlays = Vec::new();
    let mut cpu_frames = Vec::new();
    let mut last = (0usize, 0u64, 0u64, None, None, [0u8; 4]);
    for frame in 0..WARMUP + SAMPLES {
        let outcome = renderer.render_into_texture(&mesh, None, view, SIZE, SIZE, true);
        assert!(
            matches!(outcome, RenderOutcome::Presented),
            "{name}: 离屏渲染失败"
        );
        // 软件档无 timestamp 能力时为 None：如实保留，不 expect、不拿 0 冒充。
        let frame_us = renderer.wait_for_gpu_timestamp(std::time::Duration::from_secs(5));
        let report = renderer.gpu_pass_report();
        let metrics = renderer.last_frame_metrics();
        let plan = renderer.last_frame_plan().passes().to_vec();
        assert_eq!(metrics.dropped_draws, 0, "{name}: 有 draw 被丢弃");
        assert_eq!(plan.len(), 3, "{name}: B 不应新增 pass，实际 {plan:?}");
        let pixels = renderer
            .copy_texture_to_cpu(target, SIZE, SIZE)
            .expect("离屏读回");
        let center_px: [u8; 4] = pixels[center..center + 4].try_into().expect("RGBA8");
        if frame >= WARMUP {
            if let Some(us) = frame_us {
                frames.push(us);
            }
            if let Some(us) = report.pass_us(RenderPass::Legacy2DOverlay) {
                overlays.push(us);
            }
            cpu_frames.push(metrics.cpu_frame_us);
        }
        last = (
            plan.len(),
            metrics.draw_calls,
            metrics.dropped_draws,
            report.delta_pct,
            report.consistent,
            center_px,
        );
        eprintln!(
            "G12_P2 frame name={name} probe={probe} frame={frame} gpu_frame_us={frame_us:?} gpu_overlay_us={:?} cpu_frame_us={} passes={} draw_calls={} center={center_px:?} delta_pct={:?}",
            report.pass_us(RenderPass::Legacy2DOverlay),
            metrics.cpu_frame_us,
            plan.len(),
            metrics.draw_calls,
            report.delta_pct
        );
    }
    let (passes, draw_calls, dropped_draws, delta_pct, consistent, center_px) = last;
    let pixels = renderer
        .copy_texture_to_cpu(target, SIZE, SIZE)
        .expect("离屏读回");
    CaseReading {
        name,
        probe,
        frame_us: median(&frames),
        overlay_us: median(&overlays),
        cpu_frame_us: median(&cpu_frames).unwrap_or(0),
        passes,
        draw_calls,
        dropped_draws,
        delta_pct,
        consistent,
        center: center_px,
        pixels,
    }
}

/// 候选 B 的真实 GPU 帧时间读数（software / strict 两档同一份代码）。
#[test]
fn g12_b_prototype_measures_real_gpu_frame_time() {
    let (adapter, mode) = crate::test_adapter::request_test_adapter();
    let Some(adapter) = adapter else {
        return gpu_skipped("request_adapter");
    };
    let features = if adapter.features().contains(TIMESTAMP_FEATURES) {
        TIMESTAMP_FEATURES
    } else {
        wgpu::Features::empty()
    };
    let (device, queue) = pollster::block_on(adapter.request_device(&DeviceDescriptor {
        label: Some("rustlua-g12-b-prototype-device"),
        required_features: features,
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
        label: Some("rustlua-g12-b-prototype-target"),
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

    assert_eq!(
        std::mem::size_of::<OverlayVertex>(),
        40,
        "B 的布局面：OverlayVertex 36 → 40 B"
    );
    let timestamp_supported = renderer.gpu_timestamp_supported();
    eprintln!(
        "G12_P2 layout mode={mode} timestamp_supported={timestamp_supported} overlay_vertex_bytes={} initial_2d_vertex_buffer_bytes={} all_shaders={} render_pass_all={} warmup={WARMUP} samples={SAMPLES}",
        std::mem::size_of::<OverlayVertex>(),
        INITIAL_2D_VERTEX_BUFFER_BYTES,
        crate::shader::ALL_SHADERS.len(),
        RenderPass::ALL.len()
    );

    let baseline = measure(&mut renderer, &target, &view, "baseline", false, 0.0);
    let passthrough = measure(&mut renderer, &target, &view, "b_passthrough", true, 0.0);
    let occluded = measure(&mut renderer, &target, &view, "b_occluded", true, 0.95);

    // 既有画面逐字不变：恒通过深度值与无深度附件的基线逐像素相同。
    let delta_px = passthrough
        .pixels
        .chunks_exact(4)
        .zip(baseline.pixels.chunks_exact(4))
        .filter(|(a, b)| a != b)
        .count();
    assert_eq!(delta_px, 0, "B 恒通过档不得改变既有画面任何像素");
    assert_eq!(baseline.passes, passthrough.passes, "B 不新增 pass");
    assert_eq!(
        baseline.draw_calls, passthrough.draw_calls,
        "B 不改变合批/draw_calls 基线"
    );

    for case in [&baseline, &passthrough, &occluded] {
        eprintln!(
            "G12_P2 case name={} probe={} gpu_frame_us={:?} gpu_overlay_us={:?} cpu_frame_us={} passes={} draw_calls={} dropped_draws={} delta_pct={:?} consistent={:?} center={:?}",
            case.name,
            case.probe,
            case.frame_us,
            case.overlay_us,
            case.cpu_frame_us,
            case.passes,
            case.draw_calls,
            case.dropped_draws,
            case.delta_pct,
            case.consistent,
            case.center
        );
        assert_eq!(case.passes, 3, "{}: passes 应为 3", case.name);
        assert_eq!(case.dropped_draws, 0, "{}: 不该丢 draw", case.name);
        if timestamp_supported {
            assert!(
                case.frame_us.is_some() && case.overlay_us.is_some(),
                "{}: 有 timestamp 能力时整帧与 2D 通道时间都必须可回读",
                case.name
            );
        }
    }

    // 逐像素遮挡生效：`WorldUI` 顶点给一个比 sprite 更远的深度 ⇒ 红 quad 被深度测试
    // 整块剔除，中心露出更早发射的 `World2D` 蓝（画家顺序里蓝先画、红覆盖蓝）。
    // 世界 Sprite 绿画在更早的 `WorldSprite` 通道，被 2D 蓝覆盖，因此不是「翻成绿」。
    let occluded_diff = occluded
        .pixels
        .chunks_exact(4)
        .zip(baseline.pixels.chunks_exact(4))
        .filter(|(a, b)| a != b)
        .count();
    assert!(
        occluded_diff > 0 && occluded.center[2] > 200 && occluded.center[0] < 32,
        "逐像素深度剔除应把中心从 WorldUI 红 [255,0,0,255] 变成 World2D 蓝 [0,0,255,255]，实际 center={:?} delta_px={occluded_diff}",
        occluded.center
    );

    if timestamp_supported {
        let b = baseline.frame_us.expect("基线帧时间");
        let p = passthrough.frame_us.expect("B 帧时间");
        let bo = baseline.overlay_us.expect("基线通道时间");
        let po = passthrough.overlay_us.expect("B 通道时间");
        let pct = (p as f64 - b as f64) * 100.0 / b as f64;
        let overlay_pct = (po as f64 - bo as f64) * 100.0 / bo as f64;
        eprintln!(
            "G12_P2 verdict mode={mode} baseline_frame_us={b} b_frame_us={p} delta_frame_us={} delta_frame_pct={pct:+.2} baseline_overlay_us={bo} b_overlay_us={po} delta_overlay_us={} delta_overlay_pct={overlay_pct:+.2} passthrough_delta_px={delta_px} occluded_delta_px={occluded_diff} occluded_center={:?}",
            p as i64 - b as i64,
            po as i64 - bo as i64,
            occluded.center
        );
    } else {
        eprintln!(
            "G12_P2 verdict mode={mode} timestamp=unavailable gpu_frame_us=None (不拿 0/CPU 时间冒充) cpu_frame_us={} passthrough_delta_px={delta_px} occluded_delta_px={occluded_diff} occluded_center={:?}",
            baseline.cpu_frame_us, occluded.center
        );
    }
}
