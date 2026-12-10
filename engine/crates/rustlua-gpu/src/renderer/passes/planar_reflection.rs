//! 渲染通道 `RenderPass::PlanarReflection`（水面平面反射：镜像相机把不透明网格再画一遍）。函数体自
//! `render_passes` 逐行原样搬来（WP12 留下的另开工作包，见 `passes.rs` 文件头）：`plan.contains`
//! 守卫（含水面平面与矩阵的解构）仍在 `render_passes` 里，这里只录通道。

use rustlua_math::math3d::Mat4;

use super::context::PassContext;
use super::*;

impl Renderer {
    /// `RenderPass::PlanarReflection`：双面管线 + 水位裁剪面，画进半分辨率的平面反射图。
    pub(super) fn pass_planar_reflection(
        &mut self,
        ctx: &mut PassContext<'_>,
        pass_timestamps: &mut PassTimestamps<'_>,
        scene: &Scene3d,
        plane: [f32; 4],
        matrix: Mat4,
    ) {
        let encoder = &mut *ctx.encoder;
        let mut metrics = std::mem::take(&mut ctx.metrics);
        let PassContext {
            frame_draws,
            material_binds,
            normal_slices,
            indirect_args,
            executed,
            ..
        } = ctx;
        let shading = ctx.shading;
        let ibl = ctx.ibl;
        let target = ctx.target;
        // P3-R170：水面平面反射。镜像相机把不透明网格再画一遍到半分辨率色图，Tonemap
        // 在水面像素上按投影 uv 采样。水面本身与 Blend 材质跳过（前者是镜面，后者会
        // 在镜像里留下半透明残影）。
        //
        // 两条与主通道不同的规则：
        // ① **双面管线**：镜像是保长反射（det = -1），同一三角形的屏幕绕序与主通道相反，
        //    单面管线会把它整片剔除（实测覆盖 0；双面 244 像素）。主通道的 alpha/skin/IBL
        //    档不变，只在构造期多预热一份双面变体。
        // ② **水面高度裁剪面**：`y >= level` 之外（水下的河床、埋在水里的几何）不属于
        //    反射内容，交给着色器的世界裁剪分支丢弃；否则它们会被镜像到水面之上。
        // P3-R285：planar 录制 CPU 单列（与 GPU 时间戳的 planar 桶同名不同口径）。
        let planar_record_started = Instant::now();
        self.ensure_planar_reflection_target(target.0, target.1);
        let reflected = super::planar_reflection_view_projection(&matrix, plane[0]);
        let mirrored_position = Vec3::new(
            scene.camera.position.x,
            2.0 * plane[0] - scene.camera.position.y,
            scene.camera.position.z,
        );
        let uniform = super::camera_uniform(
            &reflected,
            mirrored_position,
            self.clock_secs(),
            // 反射内容只在水平面之上；这条裁剪面同时替宿主省掉水下几何的填充。
            [0.0, 1.0, 0.0, -plane[0]],
            self.cloud_coverage,
            self.cloud_speed,
            self.cloud_base,
            self.cloud_shadow_strength,
            self.water_tint,
            self.surface_cover,
            [0.0, 0.0],
            [0.0; 4],
            // P3-R209：反射 pass 的这条裁剪面是**水位**，不是会话剖面。封口深度写死 0
            // ⇒ 水下几何照旧只是被丢弃，不会被当成实体土壤反射出来。
            0.0,
        );
        self.queue.write_buffer(
            &self.planar_camera_buffer,
            0,
            bytemuck::cast_slice(&uniform),
        );
        pass_timestamps.begin(encoder);
        let mut planar_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("rustlua-planar-reflection-pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &self.planar_reflection_view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    // 没被任何网格覆盖的像素保持全透明 = "这里没有反射"，Tonemap
                    // 用 alpha 掩码回退到屏幕空间反射。
                    load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &self.planar_reflection_depth,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(1.0),
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
        });
        planar_pass.set_bind_group(0, &self.planar_camera_bind_group, &[]);
        if shading == Shading::Pbr {
            planar_pass.set_bind_group(2, &self.environment_bind_group, &[]);
        }
        record_set_pass(&mut metrics);
        let mut bound_pipeline = None;
        // P3-R191：镜像相机视锥外的几何不进反射图（镜像图只由这些像素组成），
        // 逐组剔除零视觉变化——与阴影级联同一套保守判定。
        let planar_frustum = Frustum::from_view_projection(reflected);
        for (index, draw) in frame_draws.iter().enumerate() {
            if draw.water || draw.material.alpha_mode == MaterialAlphaMode::Blend {
                continue;
            }
            // P3-R275：平面反射排除档——先于视锥剔除判，跳过的 draw 不算"被剔除"。
            if !draw.cast_planar {
                metrics.planar_draws_skipped += 1;
                continue;
            }
            if self.planar_cull_enabled && !frustum_may_contain(planar_frustum, &draw.bounds) {
                metrics.planar_draws_culled += 1;
                continue;
            }
            let key = ShaderVariantKey::mesh_with_alpha(
                shading,
                SkinMode::from(draw.material.skinned),
                ColorTarget::Hdr,
                draw.material.alpha_mode,
                true,
            )
            .with_ibl(ibl);
            if bound_pipeline != Some(key) {
                let pipeline = self
                    .pipelines
                    .get(&key)
                    .unwrap_or_else(|| panic!("平面反射管线变体未在构造期预编译：{}", key.label()));
                planar_pass.set_pipeline(pipeline.as_ref());
                bound_pipeline = Some(key);
            }
            planar_pass.set_bind_group(1, &material_binds[index], &[]);
            planar_pass.set_vertex_buffer(0, draw.geometry.vertex_buffer.slice(..));
            if shading == Shading::Pbr
                && let Some(normals) = normal_slices[index].as_ref()
            {
                planar_pass.set_vertex_buffer(
                    1,
                    normals
                        .buffer
                        .slice(normals.offset..normals.offset + normals.size),
                );
            }
            planar_pass.set_index_buffer(
                draw.geometry.index_buffer.slice(..),
                wgpu::IndexFormat::Uint32,
            );
            match &indirect_args[index] {
                Some(args) => planar_pass.draw_indexed_indirect(args, 0),
                None => planar_pass.draw_indexed(
                    0..draw.geometry.index_count,
                    0,
                    0..draw.instance_count() as u32,
                ),
            }
            metrics.planar_reflection_draws += 1;
        }
        drop(planar_pass);
        pass_timestamps.end(encoder, RenderPass::PlanarReflection);
        metrics.planar_reflection_active = true;
        executed.push(RenderPass::PlanarReflection);
        metrics.record_planar_us += planar_record_started.elapsed().as_micros() as u64;
        ctx.metrics = metrics;
    }
}
