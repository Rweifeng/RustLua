//! 渲染通道 `RenderPass::DepthOpaque`（主视图不透明网格）。函数体自 `render_passes` 逐行原样搬来
//! （WP12 留下的另开工作包，见 `passes.rs` 文件头）：`plan.contains` 守卫仍在 `render_passes` 里，
//! 这里只录通道。

use super::context::PassContext;
use super::*;

impl Renderer {
    /// `RenderPass::DepthOpaque`：主视图的网格通道；深度按 `depth_cleared` 决定清还是只 Load。
    pub(super) fn pass_depth_opaque(
        &mut self,
        ctx: &mut PassContext<'_>,
        pass_timestamps: &mut PassTimestamps<'_>,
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
        let scene_target = &ctx.scene_target;
        let mut depth_cleared = ctx.depth_cleared;
        let shading = ctx.shading;
        let color_target = ctx.color_target;
        let cutaway_both_sides = ctx.cutaway_both_sides;
        let ibl = ctx.ibl;
        let main_viewport = ctx.main_viewport;
        let target = ctx.target;
        // P3-R285：主视图不透明网格录制 CPU 单列。
        let depth_record_started = Instant::now();
        self.ssao_depth_view = self.depth_view.clone();
        pass_timestamps.begin(encoder);
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("rustlua-mesh3d-pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: scene_target,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &self.depth_view,
                depth_ops: Some(wgpu::Operations {
                    // 不透明世界 Sprite 已经清过并写过这份深度；此时只 Load，网格与精灵
                    // 才在同一个深度空间里互相遮挡。
                    load: if depth_cleared {
                        wgpu::LoadOp::Load
                    } else {
                        wgpu::LoadOp::Clear(1.0)
                    },
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
        });
        depth_cleared = true;
        record_set_pass(&mut metrics);
        pass.set_bind_group(0, &self.camera_bind_group, &[]);
        // P3-R03：只有 PBR 管线布局含环境组；Legacy 布局两组，绑第三组会触发校验错误。
        if shading == Shading::Pbr {
            pass.set_bind_group(2, &self.environment_bind_group, &[]);
        }
        apply_declared_viewport(&mut pass, main_viewport, target);
        let mut bound_mesh_pipeline = None;
        for (index, draw) in frame_draws.iter().enumerate() {
            // P3-R211：主通道的双面轴必须和 `ensure_frame_pipelines` 的选键同式
            // （材质自身 || 本帧封口强制），少一边就会撞上未预编译的 panic。
            let key = ShaderVariantKey::mesh_with_alpha(
                shading,
                SkinMode::from(draw.material.skinned),
                color_target,
                draw.material.alpha_mode,
                draw.material.double_sided || cutaway_both_sides,
            )
            .with_ibl(ibl);
            if bound_mesh_pipeline != Some(key) {
                let pipeline = self
                    .pipelines
                    .get(&key)
                    .unwrap_or_else(|| panic!("3D 网格管线变体未在构造期预编译：{}", key.label()));
                pass.set_pipeline(pipeline.as_ref());
                bound_mesh_pipeline = Some(key);
            }
            pass.set_bind_group(1, &material_binds[index], &[]);
            pass.set_vertex_buffer(0, draw.geometry.vertex_buffer.slice(..));
            if shading == Shading::Pbr {
                let normals = normal_slices[index]
                    .as_ref()
                    .expect("PBR 网格通道缺少逐实例法线矩阵");
                pass.set_vertex_buffer(
                    1,
                    normals
                        .buffer
                        .slice(normals.offset..normals.offset + normals.size),
                );
            }
            pass.set_index_buffer(
                draw.geometry.index_buffer.slice(..),
                wgpu::IndexFormat::Uint32,
            );
            match &indirect_args[index] {
                Some(args) => pass.draw_indexed_indirect(args, 0),
                None => pass.draw_indexed(
                    0..draw.geometry.index_count,
                    0,
                    0..draw.instance_count() as u32,
                ),
            }
        }
        drop(pass);
        pass_timestamps.end(encoder, RenderPass::DepthOpaque);
        executed.push(RenderPass::DepthOpaque);
        metrics.record_depth_us += depth_record_started.elapsed().as_micros() as u64;
        ctx.depth_cleared = depth_cleared;
        ctx.metrics = metrics;
    }
}
