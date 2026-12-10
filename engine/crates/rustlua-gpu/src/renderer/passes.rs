//! 渲染通道的执行侧（WP12 阶段 4c 从 `renderer/mod.rs` 原样搬出）：`render`、
//! `render_into_texture`、后处理通道 `draw_post_process`，以及按通道编排的 `render_passes`。
//!
//! WP12 按计划 §5 的硬规矩 2「只搬位置、不在本工作包内拆函数体」把当时的 `render_passes`（446 行）
//! 整体搬到了这里，拆开留给另开工作包（`tasks/done/WP12-host拆分.md` §5 硬规矩 2、§8「不拆
//! 函数体」）。本工作包做的就是这件事：拆分前它已长到 1,452 行，这里按通道拆开，而且是**纯搬运**：
//! - `render_passes` 只剩编排层：取/还时间戳查询集 → `prepare_pass_frame`（准备段）→ 按原顺序
//!   逐通道 `if ctx.plan.contains(..) { self.pass_x(..) }` → 收尾；
//! - 各通道的函数体在 `passes/` 子目录里按通道一文件，搬走的行保持原文（只有缩进随层级变化，
//!   以及 rustfmt 因缩进变浅对 4 处链式调用 / 1 个 `if` 初始化式的重新折行）：
//!   `context.rs`（`PassContext`）、`setup.rs`（准备段 + 材质绑定组段）、`clear.rs`、
//!   `world_sprite_opaque.rs`、`shadow.rs`、`planar_reflection.rs`、`depth_opaque.rs`、
//!   `world_sprite.rs`、`particle.rs`、`tonemap.rs`（含 SSAO/SSR 前置段）、`screen.rs`
//!   （Legacy2DOverlay + ScreenUI 共用的一次 pass）、`vector_text.rs`、`post_process.rs`、
//!   `effect_overlay.rs`（M86/M91 特效叠加层）。
//!
//! `Renderer` 结构体与字段仍留在 `renderer/mod.rs`；被父模块调用的私有方法按编译器要求放宽。

use rustlua_camera::camera::{ClearPolicy, DEFAULT_3D_CLEAR, RenderView};
use rustlua_infra::logging::{EngineError, LogModule};
use rustlua_math::geom3d::Frustum;
use rustlua_math::math3d::{Aabb3, Vec3};
use rustlua_render::frame::{Scene3d, Scene3dDrawable, SceneMesh};
use rustlua_render::layer::{RenderLayer, layer_indices};
use rustlua_render::mesh3d::MaterialAlphaMode;
use rustlua_render::post_process::PostProcess;
use rustlua_render::render_plan::{FrameFacts, RenderPass, RenderPlan};
use rustlua_render::render_settings::{IblMode, SceneColorFormat, hdr_activation};
use rustlua_render::terrain::{TERRAIN_PREFIX, TerrainSpec};
use rustlua_render::water::WaterSpec;
// M73-00 WP5：时钟必须走 `web-time` 而不是 `std::time`。`wasm32-unknown-unknown` 的 std
// 落在 `sys/pal/unsupported` 上，`Instant::now()` 会**直接 panic**（"time not implemented on
// this platform"，见 std 源码 `sys/time/unsupported.rs`）——渲染器是第一个真在 wasm 上被调用的
// 引擎子系统，帧计时（`cpu_frame_us`）就会踩到它。`web-time` 在原生上**就是** `std::time::Instant`
// 的再导出（类型相同、行为为零变化），在 wasm 上换成 `performance.now()`。
use web_time::Instant;
use wgpu::SurfaceError;

use super::world_sprite::SpritePassFilter;

use super::pass_timestamps::{PassTimestampLayout, PassTimestamps};
use super::pipeline_cache::{ColorTarget, ShaderVariantKey, Shading, SkinMode};
use super::{
    DepthPass, RenderFrameMetrics, RenderOutcome, Renderer, apply_declared_viewport,
    count_layer_draws, hash_bytes, point_shadow_far, point_shadow_light_indices,
    point_shadow_view_projections, record_dropped_draw, record_indexed_draw, record_set_pass,
    record_triangle_draw, record_vertex_draw, shadow_view_projections,
};

// `render_passes` 的各通道函数体（按通道一文件，见文件头）。
mod clear;
mod context;
mod depth_opaque;
mod effect_overlay;
mod particle;
mod planar_reflection;
mod post_process;
mod screen;
mod setup;
mod shadow;
mod tonemap;
mod vector_text;
mod world_sprite;
mod world_sprite_opaque;

// `passes/*` 里的原样搬移代码仍写作 `super::arena::…`、`super::gpu_particles::…` 这类路径，而子模块
// 里的 `super` 指向**本模块**：把这几个名字接进本模块的命名空间，搬走的行才能一字不改
// （本文件自己不直接使用它们，它们只经 `passes/*` 的 `super::` 路径被引用）。
use super::{arena, camera_uniform, construct, gpu_particles, planar_reflection_view_projection};
use context::PassContext;

/// 程序化天空的太阳项强度。Tonemap 的 `params[57]` 与 SSR 天空回退的 `params.sky.w` 共用
/// 同一个数：两处各写一份会让反射里的太阳和天上的太阳亮度对不上，而这个值不来自
/// `RenderSettings`，只有一个真值。
const SKY_SUN_INTENSITY: f32 = 2.4;

/// P3-R189/R191：组包围盒是否与视锥相交（包围球保守判定）。阴影级联与平面反射共用。
fn frustum_may_contain(frustum: Frustum, bounds: &Aabb3) -> bool {
    let center = (bounds.min + bounds.max) * 0.5;
    let half = (bounds.max - bounds.min) * 0.5;
    let radius = (half.x * half.x + half.y * half.y + half.z * half.z).sqrt();
    frustum.contains_sphere(center, radius)
}
fn point_to_aabb_distance_sq(bounds: &Aabb3, point: Vec3) -> f32 {
    let dx = (bounds.min.x - point.x)
        .max(point.x - bounds.max.x)
        .max(0.0);
    let dy = (bounds.min.y - point.y)
        .max(point.y - bounds.max.y)
        .max(0.0);
    let dz = (bounds.min.z - point.z)
        .max(point.z - bounds.max.z)
        .max(0.0);
    dx * dx + dy * dy + dz * dz
}

pub(crate) fn water_plane_from_drawables(drawables: &[Scene3dDrawable]) -> Option<[f32; 4]> {
    for drawable in drawables {
        if !WaterSpec::is_water_path(&drawable.mesh_path) {
            continue;
        }
        let spec = WaterSpec::parse(&drawable.mesh_path).ok()?;
        let columns = &drawable.model.columns;
        let scale = |column: &[f32; 4]| {
            (column[0] * column[0] + column[1] * column[1] + column[2] * column[2]).sqrt()
        };
        let sx = scale(&columns[0]);
        let sy = scale(&columns[1]);
        let sz = scale(&columns[2]);
        return Some([
            columns[3][1] + spec.level * sy,
            spec.size * 0.5 * sx.max(sz),
            columns[3][0],
            columns[3][2],
        ]);
    }
    None
}

impl Renderer {
    /// 执行后处理通道：把离屏场景颜色按曝光/色调/暗角写进目标附件。
    fn draw_post_process(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        source: &wgpu::TextureView,
        target: &wgpu::TextureView,
        settings: PostProcess,
        grain: f32,
        target_size: (u32, u32),
    ) -> u64 {
        // P3-R312：grain 走 uniform 的槽 3。WGSL `struct Params` 第 4 个 f32 原本是 `_pad0`
        // （着色器从不读），改成 grain 后布局仍是 8 个 f32 / 32 字节，绑定尺寸不变。
        let mut uniform = settings.uniform();
        uniform[3] = grain.clamp(0.0, 1.0);
        self.queue
            .write_buffer(&self.post_process_params, 0, bytemuck::cast_slice(&uniform));
        let bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("rustlua-post-process-bind-group"),
            layout: &self.post_process_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(source),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.post_process_sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: self.post_process_params.as_entire_binding(),
                },
            ],
        });
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("rustlua-post-process-pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    // 全屏三角形覆盖整个附件，但 Load 会保留附件上原有内容；显式 Clear 让结果
                    // 与"上一帧残留"无关（同一张附件被复用时才看得出来）。
                    load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
        });
        pass.set_pipeline(&self.post_process_pipeline);
        pass.set_bind_group(0, &bind_group, &[]);
        // 整目标：场景离屏纹理与目标同尺寸，而场景本身的视口只影响它写进离屏的那部分。
        apply_declared_viewport(&mut pass, None, target_size);
        pass.draw(0..3, 0..1);
        3
    }

    /// P3-R01：把 HDR 场景颜色（线性、可 >1）经曝光与曲线写进 LDR 目标。
    ///
    /// Tonemap 专用布局：HDR 颜色 + 采样器 + 参数 + 深度 + 逆视图投影（SSAO）。
    /// 输出附件用 Clear 起步：全屏三角形覆盖整个目标，结果与"上一帧残留"无关。
    // 效果开关逐个传参：打包成结构体反而让调用点看不出这一帧到底开了哪些 pass。
    #[allow(clippy::too_many_arguments)]
    fn draw_tonemap(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        source: &wgpu::TextureView,
        target: &wgpu::TextureView,
        settings: PostProcess,
        fxaa: bool,
        ssao: bool,
        ssr: bool,
        planar_reflection: bool,
        contact_shadows: bool,
        fog: bool,
        fog_density: f32,
        fog_color: [f32; 3],
        god_rays: bool,
        dof: bool,
        dof_focus: f32,
        dof_range: f32,
        dof_strength: f32,
        motion_blur: f32,
        scene: Option<&Scene3d>,
        target_size: (u32, u32),
    ) -> u64 {
        // 384B：8 个标量 + 视图投影 + 逆视图投影 + 相机位置 + 指向光的方向 + 雾 + 景深 + 天空
        // + 水面反射 + 云层 + 剖面裁剪平面 + 世界→局部 + 地形范围（P3-R166）。
        // SSR/contact shadows/fog/天空用后几者把深度重建到世界空间；没有相机时保持全零，
        // shader 直接跳过。
        let mut params = [0.0_f32; super::TONEMAP_UNIFORM_FLOATS];
        params[0] = settings.exposure_ev + self.exposure_offset;
        params[1] = settings.tonemap.code();
        params[2] = settings.bloom;
        params[3] = if fxaa { 1.0 } else { 0.0 };
        params[4] = if ssao { 1.0 } else { 0.0 };
        params[5] = if ssr { 1.0 } else { 0.0 };
        params[6] = if contact_shadows { 1.0 } else { 0.0 };
        params[7] = if god_rays { 1.0 } else { 0.0 };
        // P3-R80：sky.w 携带云量（0..1），体积云密度阈值按它偏移。
        params[59] = self.cloud_coverage.clamp(0.0, 1.0);
        // P3-R82：water_params.w（保留槽）携带云速倍率。
        params[67] = self.cloud_speed.clamp(0.0, 4.0);
        params[68] = self.cloud_base.clamp(40.0, 200.0);
        params[69] = self.flash_intensity.clamp(0.0, 1.0);
        params[70] = self.vignette.clamp(0.0, 1.0);
        params[71] = self.grain.clamp(0.0, 1.0);
        // P3-R174：本帧视图投影要留到下一帧当「上一帧」，运动模糊按它重投影。
        let mut current_view_projection = None;
        if let Some(scene) = scene
            && let Ok(view_projection) = scene.camera.view_projection_matrix(scene.view.viewport)
        {
            current_view_projection = Some(view_projection);
            params[8..24].copy_from_slice(&view_projection.columns.concat());
            if let Ok(inverse) = view_projection.inverse() {
                params[24..40].copy_from_slice(&inverse.columns.concat());
            }
            params[40] = scene.camera.position.x;
            params[41] = scene.camera.position.y;
            params[42] = scene.camera.position.z;
            // PBR 用 `l = -light.direction`，这里存“指向光”的单位向量。
            params[44] = -scene.light.direction.x;
            params[45] = -scene.light.direction.y;
            params[46] = -scene.light.direction.z;
            params[47] = params[6];
        }
        if fog && fog_density.is_finite() && fog_density > 0.0 {
            params[48] = fog_density;
            params[49] = fog_color[0].clamp(0.0, 1.0);
            params[50] = fog_color[1].clamp(0.0, 1.0);
            params[51] = fog_color[2].clamp(0.0, 1.0);
        }
        if dof {
            params[52] = 1.0;
            params[53] = if dof_focus.is_finite() {
                dof_focus.max(0.0)
            } else {
                20.0
            };
            params[54] = if dof_range.is_finite() {
                dof_range.max(0.1)
            } else {
                30.0
            };
            params[55] = if dof_strength.is_finite() {
                dof_strength.clamp(0.0, 1.0)
            } else {
                1.0
            };
        }
        // 天空只在“有场景相机”的 HDR 帧启用；与雾共用开关。
        if fog && scene.is_some() {
            params[56] = 1.0;
            params[57] = SKY_SUN_INTENSITY;
            params[58] = 0.55;
        }
        // P3-R52：取第一块 `__water__` 的世界平面（level/半宽/中心）+ 时钟，
        // 让 Tonemap 能对水面像素做屏幕空间物体反射。没有水面时 enable=0。
        if let Some(plane) = scene.and_then(|scene| water_plane_from_drawables(&scene.drawables)) {
            params[60] = plane[0];
            params[61] = plane[1];
            params[62] = plane[2];
            params[63] = plane[3];
            params[64] = 1.0;
            params[65] = self.clock_secs();
            params[66] = 0.55;
            // P3-R171：逐通道消光系数（线性 RGB，每米）+ 强度。红光衰减最快、
            // 蓝光最慢，所以浅滩透亮、深水收向青蓝；没有水面时 w=0，着色器整段跳过。
            params[100] = 0.55;
            params[101] = 0.20;
            params[102] = 0.14;
            params[103] = 1.0;
            // P3-R172：水体散射色（线性 RGB）+ 强度。吸收把河床乘暗，散射把深水拉回
            // 水体自身的颜色；权重是 1 − T，浅滩几乎不受影响。
            params[104] = 0.004;
            params[105] = 0.030;
            params[106] = 0.040;
            params[107] = 1.0;
            // P3-R173：相机在水面矩形内且低于水位 ⇒ 整帧隔着水，光程取相机到该像素
            // 世界点的距离（与 P3-R171 的河床深度不同）。上限 40 m 防止天空像素被
            // 反投影到远点后把整帧压成纯水体色。
            let underwater = params[41] < plane[0]
                && (params[40] - plane[2]).abs() <= plane[1]
                && (params[42] - plane[3]).abs() <= plane[1];
            params[108] = if underwater { 1.0 } else { 0.0 };
            params[109] = 40.0;
            // P3-R207：深度加权折射档。关闭时 z=0 ⇒ 着色器仍用旧常数 0.0035（默认像素逐字节不变）；
            // 开档后基准沿用同一个常数，只叠加「光程 × 掠射角」那一项，保证两档差异只来自深度。
            if self.water_refraction_gain > 0.0 {
                params[110] = 0.0035;
                params[111] = self.water_refraction_gain;
            }
            // P3-R208：水下视角的界面档。只有相机入水（上面那个开关）且档位 > 0 才写，
            // 默认四个槽恒零 ⇒ 着色器走回 P3-R173 的原式，像素逐字节不变。
            // y = 水 → 空气的折射率比（1/1.333 ⇒ 临界角约 48.6°），
            // z = 界面替换强度，w = 临界角的过渡带宽（按余弦，0.06 ≈ ±10°）。
            if underwater && self.submerged_view_gain > 0.0 {
                params[132] = 1.0;
                params[133] = 1.0 / 1.333;
                params[134] = self.submerged_view_gain;
                params[135] = 0.06;
            }
            // P3-R241：水面折射的屏幕空间 Snell 步进。只在档位 > 0 时写；默认四槽恒零 ⇒
            // 着色器走 R207 的偏移近似，像素逐字节不变。y = 空气 → 水的折射率比，
            // z = 首步步长（米，水柱里步长按 1 + 0.35·i 递增），w = 命中过冲的厚度容差（米）。
            if self.water_refract_steps > 0 {
                params[136] = self.water_refract_steps as f32;
                params[137] = 1.0 / 1.333;
                params[138] = 0.35;
                params[139] = 1.0;
            }
        }
        // P3-R170：平面反射图可用时，着色器优先按投影 uv 采样它（真实镜像场景），
        // 未命中再回退到 `water_reflection` 的屏幕空间步进。
        if planar_reflection {
            params[96] = 1.0;
            params[97] = 0.55;
        }
        // P3-R166：`sect=1` 地形 + 相机裁剪平面 ⇒ Tonemap 把切口封成实体土壤剖面。
        // 只在两者同时存在时启用；高度图随网格缓存（按资源身份取），这里只克隆视图句柄。
        let mut section_view: Option<wgpu::TextureView> = None;
        if let Some(scene) = scene {
            let clip = scene.camera.clip_plane;
            if clip[0] * clip[0] + clip[1] * clip[1] + clip[2] * clip[2] > 1e-8 {
                for drawable in &scene.drawables {
                    if !TerrainSpec::is_terrain_path(&drawable.mesh_path) {
                        continue;
                    }
                    let Some(cached) = self.cached_mesh(drawable.mesh_handle, &drawable.mesh_path)
                    else {
                        continue;
                    };
                    let Some(map) = cached.section_height.as_ref() else {
                        continue;
                    };
                    let Ok(mut world_to_local) = drawable.model.inverse() else {
                        continue;
                    };
                    // 分块地形的高度图烘的是整张地形：把块心补回平移列后，
                    // 世界点才落在 `h=height_map(u=x/size+0.5)` 的同一套局部坐标里。
                    world_to_local.columns[3][0] += map.origin[0];
                    world_to_local.columns[3][2] += map.origin[1];
                    params[72..76].copy_from_slice(&clip);
                    params[76..92].copy_from_slice(&world_to_local.columns.concat());
                    params[92] = map.min_y;
                    params[93] = map.span;
                    params[94] = map.half;
                    params[95] = 1.0;
                    section_view = Some(map.view.clone());
                    break;
                }
            }
        }
        // P3-R174：相机运动模糊。上一帧的视图投影把当前像素的世界点投回屏幕，与当前 uv
        // 的差就是这一像素一帧内扫过的屏幕距离。没有上一帧（首帧/刚打开）或强度 0 时
        // 整段不写，着色器跳过 —— 相机静止时重投影回同一点，帧逐字节不变。
        // x = 强度，y = 屏幕速度上限（uv，防止大位移抽到画面另一侧），w = 开关。
        if motion_blur > 0.0
            && let Some(previous) = self.tonemap_prev_view_projection
        {
            params[112..128].copy_from_slice(&previous.columns.concat());
            params[128] = motion_blur.clamp(0.0, 1.0);
            params[129] = 0.02;
            params[131] = 1.0;
        }
        self.tonemap_prev_view_projection = current_view_projection;
        let section_height_view = section_view.as_ref().unwrap_or(&self.section_height_white);
        self.queue
            .write_buffer(&self.tonemap_params, 0, bytemuck::cast_slice(&params));
        let bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("rustlua-tonemap-bind-group"),
            layout: &self.tonemap_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(source),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.post_process_sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: self.tonemap_params.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(&self.ssao_depth_view),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::TextureView(&self.ssao_view),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: wgpu::BindingResource::Sampler(&self.post_process_sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 6,
                    resource: wgpu::BindingResource::TextureView(&self.ssr_view),
                },
                wgpu::BindGroupEntry {
                    binding: 7,
                    resource: wgpu::BindingResource::Sampler(&self.post_process_sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 8,
                    resource: wgpu::BindingResource::TextureView(section_height_view),
                },
                wgpu::BindGroupEntry {
                    binding: 9,
                    resource: wgpu::BindingResource::TextureView(&self.planar_reflection_view),
                },
                wgpu::BindGroupEntry {
                    binding: 10,
                    resource: wgpu::BindingResource::Sampler(&self.post_process_sampler),
                },
            ],
        });
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("rustlua-tonemap-pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
        });
        pass.set_pipeline(
            self.tonemap_pipeline
                .as_ref()
                .expect("tonemap pipeline checked at activation"),
        );
        pass.set_bind_group(0, &bind_group, &[]);
        apply_declared_viewport(&mut pass, None, target_size);
        pass.draw(0..3, 0..1);
        3
    }

    pub fn render(&mut self, mesh: &SceneMesh, scene3d: Option<&Scene3d>) -> RenderOutcome {
        let Some(surface) = &self.surface else {
            tracing::warn!(target: "game", "[render] render() requires a window surface; use render_into_texture");
            return RenderOutcome::Skipped;
        };
        // P3-R180：acquire 单列计时。它是宿主 `submit` 阶段的第一段。
        let acquire_started = Instant::now();
        let output = match surface.get_current_texture() {
            Ok(output) => output,
            Err(SurfaceError::Lost | SurfaceError::Outdated) => {
                surface.configure(&self.device, &self.config);
                tracing::info!(target: "game", "[render] surface reconfigured after transient error");
                return RenderOutcome::Retry;
            }
            Err(SurfaceError::Timeout) => {
                tracing::info!(target: "game", "[render] surface acquire timed out; skipping frame");
                return RenderOutcome::Skipped;
            }
            Err(SurfaceError::OutOfMemory) => {
                tracing::error!(target: "engine", error = %EngineError::new(LogModule::Engine, "render frame", "GPU is out of memory").with_suggestion("close other GPU applications or reduce resource usage"), "GPU out of memory; requesting shutdown");
                return RenderOutcome::Fatal;
            }
            Err(SurfaceError::Other) => {
                tracing::info!(target: "game", "[render] surface acquire failed with an unknown error");
                return RenderOutcome::Skipped;
            }
        };
        let view = output
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("rustlua-clear-encoder"),
            });
        let acquire_us = acquire_started.elapsed().as_micros() as u64;
        let started = Instant::now();
        let completed_gpu_us = self.poll_gpu_timestamp();
        let timestamp_slot = self.acquire_timestamp_slot();
        if timestamp_slot.is_some()
            && let Some(query_set) = &self.timestamp_query_set
        {
            encoder.write_timestamp(query_set, 0);
        }
        let record_started = Instant::now();
        let (mut metrics, timestamp_layout) = self.render_passes(
            &mut encoder,
            mesh,
            scene3d,
            &view,
            (self.config.width, self.config.height),
            true,
        );
        metrics.cpu_record_us = record_started.elapsed().as_micros() as u64;
        if let Some(slot) = timestamp_slot {
            self.finish_gpu_timestamp(&mut encoder, slot, &timestamp_layout);
        }
        let submit_started = Instant::now();
        let submission = self.submit_frame_commands(encoder);
        metrics.cpu_submit_us = submit_started.elapsed().as_micros() as u64;
        if let Some(slot) = timestamp_slot {
            self.arm_timestamp_slot(slot, submission, timestamp_layout);
        }
        // `cpu_frame_us` 保持历史口径（acquire + 录制 + submit，不含 present）：改它会让
        // docs/53 与既有基准的读数失去可比性。present 单列在 `cpu_present_us`。
        metrics.cpu_frame_us = started.elapsed().as_micros() as u64;
        metrics.gpu_frame_us = completed_gpu_us;
        metrics.cpu_acquire_us = acquire_us;
        self.last_frame_metrics = metrics;
        let present_started = Instant::now();
        output.present();
        self.last_frame_metrics.cpu_present_us = present_started.elapsed().as_micros() as u64;
        RenderOutcome::Presented
    }

    /// Renders the current frame into an offscreen texture view (no present).
    /// The caller owns the target texture and supplies its view + dimensions;
    /// the depth attachment is rebuilt to match the target size.
    /// 半分辨率 SSAO 目标随渲染尺寸重建；1×1 白图是关闭/未执行时的安全默认。
    fn ensure_ssao_target(&mut self, width: u32, height: u32) {
        let size = (width.max(1).div_ceil(2), height.max(1).div_ceil(2));
        if self.ssao_size == size {
            return;
        }
        let create = |label: &str| {
            self.device
                .create_texture(&wgpu::TextureDescriptor {
                    label: Some(label),
                    size: wgpu::Extent3d {
                        width: size.0,
                        height: size.1,
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: wgpu::TextureFormat::R8Unorm,
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                        | wgpu::TextureUsages::TEXTURE_BINDING,
                    view_formats: &[],
                })
                .create_view(&wgpu::TextureViewDescriptor::default())
        };
        self.ssao_raw_view = create("rustlua-ssao-raw");
        self.ssao_view = create("rustlua-ssao-blur");
        self.ssao_size = size;
    }

    fn ensure_ssr_target(&mut self, width: u32, height: u32) {
        let size = (width.max(1).div_ceil(2), height.max(1).div_ceil(2));
        if self.ssr_size == size {
            return;
        }
        let create = |label: &str, _copy_src: bool| {
            self.device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d {
                    width: size.0,
                    height: size.1,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba16Float,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING
                    | wgpu::TextureUsages::COPY_SRC
                    | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            })
        };
        let raw = create("rustlua-ssr-raw", false);
        let current = create("rustlua-ssr-current", true);
        let history = create("rustlua-ssr-history", true);
        self.ssr_raw_view = raw.create_view(&wgpu::TextureViewDescriptor::default());
        self.ssr_view = current.create_view(&wgpu::TextureViewDescriptor::default());
        self.ssr_history_view = history.create_view(&wgpu::TextureViewDescriptor::default());
        self.ssr_texture = current;
        self.ssr_history_texture = history;
        self.ssr_prev_view_projection = None;
        self.ssr_size = size;
    }

    /// 半分辨率 SSR：读 HDR 场景颜色与深度，写 `ssr_view`。
    fn draw_ssr(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        source: &wgpu::TextureView,
        scene: &Scene3d,
        target: (u32, u32),
    ) -> bool {
        let Ok(view_projection) = scene.camera.view_projection_matrix(scene.view.viewport) else {
            return false;
        };
        let Ok(inverse) = view_projection.inverse() else {
            return false;
        };
        self.ensure_ssr_target(target.0, target.1);
        // P3-R310：48 槽。0..36 矩阵/相机，36..40 天空方向与强度，40..44 云，44..48 flags。
        let mut params = [0.0_f32; 48];
        params[0..16].copy_from_slice(&inverse.columns.concat());
        params[16..32].copy_from_slice(&view_projection.columns.concat());
        params[32] = scene.camera.position.x;
        params[33] = scene.camera.position.y;
        params[34] = scene.camera.position.z;
        // P3-R310：场景里有地形时，着色器拒绝朝天面的反射（粗地形的 SSR 就是「镜面地面」）。
        // 只认 `__terrain__` 哨兵——`__ground_plane__` 之类的水平面在无地形场景里仍走老路径。
        // flags = (有地形, near, far, 保留)：near/far 给着色器把「米」换算成 NDC 命中窗。
        params[44] = if scene
            .drawables
            .iter()
            .any(|drawable| drawable.mesh_path.starts_with(TERRAIN_PREFIX))
        {
            1.0
        } else {
            0.0
        };
        params[45] = scene.camera.near;
        params[46] = scene.camera.far;
        // P3-R176：天空回退的方向源。指向光的单位向量与 Tonemap 的 `params[44..47]` 同一口径；
        // 太阳强度同时是开关——天空关掉时写 0，未命中的反射保持「零 = 黑」的旧行为。
        if self.render_settings.fog {
            let direction = scene.light.direction;
            let length =
                (direction.x * direction.x + direction.y * direction.y + direction.z * direction.z)
                    .sqrt()
                    .max(1e-6);
            params[36] = -direction.x / length;
            params[37] = -direction.y / length;
            params[38] = -direction.z / length;
            params[39] = SKY_SUN_INTENSITY;
            // P3-R178：云量/云速/时间/云底，与 Tonemap 体积云读的四个值同源
            // （`params[59]/[67]/[65]/[68]`），反射的天空才有同一片云。
            params[40] = self.cloud_coverage.clamp(0.0, 1.0);
            params[41] = self.cloud_speed.clamp(0.0, 4.0);
            params[42] = self.clock_secs();
            params[43] = self.cloud_base.clamp(40.0, 200.0);
        }
        self.queue
            .write_buffer(&self.ssr_params, 0, bytemuck::cast_slice(&params));
        let bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("rustlua-ssr-bind-group"),
            layout: &self.ssr_bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(source),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.post_process_sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&self.ssao_depth_view),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: self.ssr_params.as_entire_binding(),
                },
            ],
        });
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("rustlua-ssr-pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &self.ssr_raw_view,
                resolve_target: None,
                depth_slice: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
        });
        pass.set_pipeline(&self.ssr_pipeline);
        pass.set_bind_group(0, &bind_group, &[]);
        pass.draw(0..3, 0..1);
        drop(pass);
        let mut blur_params = [0.0_f32; 36];
        blur_params[0] = 1.0 / self.ssr_size.0 as f32;
        blur_params[1] = 1.0 / self.ssr_size.1 as f32;
        blur_params[3] = if self.ssr_prev_view_projection.is_some() {
            1.0
        } else {
            0.0
        };
        blur_params[4..20].copy_from_slice(&inverse.columns.concat());
        let previous = self.ssr_prev_view_projection.unwrap_or(view_projection);
        blur_params[20..36].copy_from_slice(&previous.columns.concat());
        self.queue
            .write_buffer(&self.ssr_blur_params, 0, bytemuck::cast_slice(&blur_params));
        let blur_bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("rustlua-ssr-blur-bind-group"),
            layout: &self.ssr_blur_bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&self.ssr_raw_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&self.ssao_depth_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: self.ssr_blur_params.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(&self.ssr_history_view),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::Sampler(&self.post_process_sampler),
                },
            ],
        });
        let mut blur_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("rustlua-ssr-blur-pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &self.ssr_view,
                resolve_target: None,
                depth_slice: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
        });
        blur_pass.set_pipeline(&self.ssr_blur_pipeline);
        blur_pass.set_bind_group(0, &blur_bind_group, &[]);
        blur_pass.draw(0..3, 0..1);
        self.ssr_prev_view_projection = Some(view_projection);
        true
    }

    /// 在 Tonemap 前把半分辨率 AO 写进 `ssao_view`；没有相机/尺寸时跳过。
    fn draw_ssao(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        scene: &Scene3d,
        target: (u32, u32),
    ) -> bool {
        let Ok(view_projection) = scene.camera.view_projection_matrix(scene.view.viewport) else {
            return false;
        };
        let Ok(inverse) = view_projection.inverse() else {
            return false;
        };
        self.ensure_ssao_target(target.0, target.1);
        // P3-R310：40 槽。0..36 是矩阵/相机，36..40 是 near/far 与半分辨率 texel——
        // 着色器要靠 near/far 把 NDC 深度换成米，靠 texel 从半分辨率像素坐标反算 UV。
        let mut params = [0.0_f32; 40];
        params[0..16].copy_from_slice(&inverse.columns.concat());
        params[16..32].copy_from_slice(&view_projection.columns.concat());
        params[32] = scene.camera.position.x;
        params[33] = scene.camera.position.y;
        params[34] = scene.camera.position.z;
        params[36] = scene.camera.near;
        params[37] = scene.camera.far;
        params[38] = 1.0 / self.ssao_size.0 as f32;
        params[39] = 1.0 / self.ssao_size.1 as f32;
        self.queue
            .write_buffer(&self.ssao_params, 0, bytemuck::cast_slice(&params));
        let bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("rustlua-ssao-bind-group"),
            layout: &self.ssao_bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&self.ssao_depth_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: self.ssao_params.as_entire_binding(),
                },
            ],
        });
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("rustlua-ssao-pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &self.ssao_raw_view,
                resolve_target: None,
                depth_slice: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::WHITE),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
        });
        pass.set_pipeline(&self.ssao_pipeline);
        pass.set_bind_group(0, &bind_group, &[]);
        pass.draw(0..3, 0..1);
        drop(pass);
        let blur_params = [
            1.0 / self.ssao_size.0 as f32,
            1.0 / self.ssao_size.1 as f32,
            0.0,
            0.0,
        ];
        self.queue.write_buffer(
            &self.ssao_blur_params,
            0,
            bytemuck::cast_slice(&blur_params),
        );
        let blur_bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("rustlua-ssao-blur-bind-group"),
            layout: &self.ssao_blur_bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&self.ssao_raw_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&self.ssao_depth_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: self.ssao_blur_params.as_entire_binding(),
                },
            ],
        });
        let mut blur_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("rustlua-ssao-blur-pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &self.ssao_view,
                resolve_target: None,
                depth_slice: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::WHITE),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
        });
        blur_pass.set_pipeline(&self.ssao_blur_pipeline);
        blur_pass.set_bind_group(0, &blur_bind_group, &[]);
        blur_pass.draw(0..3, 0..1);
        true
    }

    pub fn render_into_texture(
        &mut self,
        mesh: &SceneMesh,
        scene3d: Option<&Scene3d>,
        view: &wgpu::TextureView,
        width: u32,
        height: u32,
        include_ui: bool,
    ) -> RenderOutcome {
        self.ensure_depth_view(width, height);
        if self.render_settings.ssao {
            self.ensure_ssao_target(width, height);
        }
        if self.render_settings.ssr {
            self.ensure_ssr_target(width, height);
        }
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("rustlua-offscreen-encoder"),
            });
        let started = Instant::now();
        let completed_gpu_us = self.poll_gpu_timestamp();
        let timestamp_slot = self.acquire_timestamp_slot();
        if timestamp_slot.is_some()
            && let Some(query_set) = &self.timestamp_query_set
        {
            encoder.write_timestamp(query_set, 0);
        }
        let record_started = Instant::now();
        let (mut metrics, timestamp_layout) = self.render_passes(
            &mut encoder,
            mesh,
            scene3d,
            view,
            (width, height),
            include_ui,
        );
        metrics.cpu_record_us = record_started.elapsed().as_micros() as u64;
        if self.render_settings.ssr {
            encoder.copy_texture_to_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &self.ssr_texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                wgpu::TexelCopyTextureInfo {
                    texture: &self.ssr_history_texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                wgpu::Extent3d {
                    width: self.ssr_size.0,
                    height: self.ssr_size.1,
                    depth_or_array_layers: 1,
                },
            );
        }
        if let Some(slot) = timestamp_slot {
            self.finish_gpu_timestamp(&mut encoder, slot, &timestamp_layout);
        }
        let submit_started = Instant::now();
        let submission = self.submit_frame_commands(encoder);
        metrics.cpu_submit_us = submit_started.elapsed().as_micros() as u64;
        if let Some(slot) = timestamp_slot {
            self.arm_timestamp_slot(slot, submission, timestamp_layout);
        }
        metrics.cpu_frame_us = started.elapsed().as_micros() as u64;
        metrics.gpu_frame_us = completed_gpu_us;
        self.last_frame_metrics = metrics;
        RenderOutcome::Presented
    }

    /// Shared pass rendering into a given color view (window surface or
    /// offscreen target): clears the view, draws 3D (shadow + mesh into the
    /// depth view), then the 2D overlay.
    ///
    /// WP5：清屏与视口不再由本函数写死——它们来自宿主声明的 [`rustlua_camera::camera::FrameViews`]。
    fn render_passes(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        mesh: &SceneMesh,
        scene3d: Option<&Scene3d>,
        final_view: &wgpu::TextureView,
        target: (u32, u32),
        include_ui: bool,
    ) -> (RenderFrameMetrics, PassTimestampLayout) {
        // E06-3：查询集暂时移出字段，避免 `&mut self` 的借用与跨通道写入冲突；函数末尾归还。
        let timestamp_query_set = self.timestamp_query_set.take();
        let mut pass_timestamps = PassTimestamps::new(timestamp_query_set.as_ref());
        // 准备段（入口到通道计划为止的那一长串 `let`，含 M91 的离屏特效视图选择）在
        // `prepare_pass_frame` 里；下面只按原顺序逐通道调用，每个 `plan.contains` 守卫的位置不变。
        let mut ctx =
            self.prepare_pass_frame(encoder, mesh, scene3d, final_view, target, include_ui);
        if ctx.plan.contains(RenderPass::Clear)
            && let Some(clear) = ctx.clear
        {
            self.pass_clear(&mut ctx, &mut pass_timestamps, clear);
        }
        if ctx.plan.contains(RenderPass::WorldSpriteOpaque)
            && let Some(world) = ctx.world_view.filter(|world| world.shared_depth)
        {
            self.pass_world_sprite_opaque(&mut ctx, &mut pass_timestamps, world);
        }
        self.prepare_material_binds(&mut ctx);
        if ctx.plan.contains(RenderPass::Shadow) {
            self.pass_shadow(&mut ctx, &mut pass_timestamps);
        }
        if ctx.plan.contains(RenderPass::PlanarReflection)
            && let (Some(scene), Some(plane)) = (ctx.scene3d, ctx.water_plane)
            && let Some(matrix) = ctx.main_matrix.or_else(|| scene.view.matrix())
        {
            self.pass_planar_reflection(&mut ctx, &mut pass_timestamps, scene, plane, matrix);
        }
        if ctx.plan.contains(RenderPass::DepthOpaque) {
            self.pass_depth_opaque(&mut ctx, &mut pass_timestamps);
        }
        // P3-R286：3D 之后的尾段（2D/HUD/后处理）计时起点。
        let tail_started = Instant::now();
        if ctx.plan.contains(RenderPass::WorldSprite)
            && let Some(world) = ctx.world_view
        {
            self.pass_world_sprite(&mut ctx, &mut pass_timestamps, world);
        }
        if ctx.plan.contains(RenderPass::Particle)
            && let Some(world) = ctx.world_view
        {
            self.pass_particle(&mut ctx, &mut pass_timestamps, world);
        }
        self.pass_ssao_ssr(&mut ctx);
        if ctx.plan.contains(RenderPass::Tonemap) {
            self.pass_tonemap(&mut ctx, &mut pass_timestamps);
        }
        if ctx.plan.contains(RenderPass::Legacy2DOverlay) || ctx.plan.contains(RenderPass::ScreenUI)
        {
            self.pass_screen(&mut ctx, &mut pass_timestamps);
        }
        if ctx.plan.contains(RenderPass::VectorText)
            && !ctx.mesh.vector_vertices.is_empty()
            && !ctx.mesh.vector_glyphs.is_empty()
            && !ctx.mesh.vector_segments.is_empty()
        {
            self.pass_vector_text(&mut ctx, &mut pass_timestamps);
        }
        if ctx.plan.contains(RenderPass::PostProcess) {
            self.pass_post_process(&mut ctx, &mut pass_timestamps);
        }
        self.pass_effect_overlay(&mut ctx);
        // 收尾要用的几样从上下文里取回所有权（视图句柄放回 `self`，计划与已执行通道留给核对）。
        let PassContext {
            effect_scene_view,
            scene_view,
            hdr_view,
            plan,
            executed,
            prep_started,
            mut metrics,
            ..
        } = ctx;
        // 离屏视图放回（纹理本体一直在 `self` 里，视图只是个句柄）。
        self.effect_scene_view = effect_scene_view;
        // 把离屏视图放回（下一帧复用；纹理本体一直在 `self` 里，视图只是个句柄）。
        self.post_process_scene_view = scene_view;
        self.hdr_scene_view = hdr_view;
        // 计划与执行核对（docs/54 §4.3）：计划驱动的开关如果被运行时条件绕开，就在这里留下
        // 明确的告警与可断言的差异。`last_frame_passes` 与 `last_frame_plan` 都是公开的，
        // 因此"这一帧到底跑了哪些通道"可以在测试里直接断言，不用去数 draw call 反推。
        if let Some(mismatch) = plan.mismatch(&executed) {
            tracing::warn!(
                target: "render",
                "[runtime] render plan mismatch: {mismatch}"
            );
        }
        metrics.record_tail_us += tail_started.elapsed().as_micros() as u64;
        // P3-R288：逐帧残差。`prep_started` 就在函数入口，这里的 elapsed 即总时长。
        metrics.record_other_us = (prep_started.elapsed().as_micros() as u64).saturating_sub(
            metrics.record_prep_us
                + metrics.record_binds_us
                + metrics.record_shadow_us
                + metrics.record_point_shadow_us
                + metrics.record_planar_us
                + metrics.record_depth_us
                + metrics.record_tail_us,
        );
        self.last_frame_plan = plan;
        self.last_frame_passes = executed;
        let timestamp_layout = pass_timestamps.finish();
        self.timestamp_query_set = timestamp_query_set;
        (metrics, timestamp_layout)
    }
    /// 贴图**解析纪元**：这一组计数只要不变，同一个贴图键在这帧里就解析到同一份内容。
    ///
    /// 为什么需要它（而不是直接比较 `wgpu::BindGroup`）：wgpu 27 的 `BindGroup` 没有身份查询
    /// （`global_id` 是更晚版本才有的），而"同键同绑定"恰恰是 2D 保序合并的安全前提。
    /// 换个角度想：绑定组只可能因为**缓存被写入**而改变——异步解码完成后的上传（`textures` 变长）、
    /// 自定义字体图集上传（`custom_fonts` 变长）、内建字体图集首次绑定（布尔翻转）。
    /// 这三件事覆盖了 `bind_group_for`/`sdf_bind_for` 的全部可变来源，所以把它们当纪元就够：
    /// 纪元不变 ⇒ 键相同 ⇒ 内容相同。
    ///
    /// 第四项 `sampling_epoch` 是 M79 P1-3c 加的：改导入设置会**就地换掉某个槽位的绑定组**
    /// 而不动 `textures.len()`（`reload_import_settings`），前三项全都看不见它。少了它，
    /// "把这张图改成线性"要等下一批纹理进来才生效——表现为改了没反应。
    ///
    /// 注意这里**故意**不含 `texture_identity_hits/misses`：那两个是诊断计数，命中与否不改变结果。
    pub(super) fn texture_epoch(&self) -> (usize, usize, bool, u64) {
        (
            self.textures.len(),
            self.custom_fonts.len(),
            self.font_atlas_bind.is_some(),
            self.sampling_epoch,
        )
    }
}

/// 2D 保序合并的键：**决定管线与绑定组的那几项**。
///
/// 只有这三项相同、且顶点首尾相接，两次 draw 才能合成一次提交。`bitmap` 与 `sdf` 都必须在键里：
/// 前者换绑定组（Nearest vs Linear 采样），后者换管线（SDF shader vs 普通 2D shader）。
#[derive(Clone, Copy, PartialEq, Eq)]
struct OverlayBatchKey {
    texture: u32,
    sdf: bool,
    bitmap: bool,
}

/// 当前正在累积的 2D 批次：键 + 顶点区间 + **解析纪元**。
///
/// 纪元是安全的另一半：同一个键在不同纪元下可能解析到不同内容（异步贴图恰好在这一帧完成上传，
/// 前一次拿到白兜底、后一次拿到真贴图）。批次内只允许同一纪元，于是"键相同"就真的意味着
/// "绑定的贴图内容相同"。
struct OverlayBatch {
    key: OverlayBatchKey,
    start: u32,
    count: u32,
    epoch: (usize, usize, bool, u64),
}

/// 冲刷当前 2D 批次：一次 `pass.draw` 覆盖整段**连续**顶点，并记一次 draw call。
///
/// 注意管线/绑定组是在**开批**时设的（见调用点），这里只提交绘制——所以冲刷本身不改状态，
/// 这也是"合并不改像素"的实现保证：状态切换只发生在键变化处，而那些位置本来就要切。
fn flush_overlay_batch(
    pass: &mut wgpu::RenderPass<'_>,
    metrics: &mut RenderFrameMetrics,
    batch: &mut Option<OverlayBatch>,
) {
    if let Some(batch) = batch.take() {
        pass.draw(batch.start..batch.start + batch.count, 0..1);
        record_vertex_draw(metrics, batch.count);
    }
}
