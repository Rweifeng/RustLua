//! 渲染通道 `RenderPass::VectorText`（矢量文字）。函数体自 `render_passes` 逐行原样搬来（WP12 留下的
//! 另开工作包，见 `passes.rs` 文件头）：`plan.contains` 与三份顶点非空的守卫仍在 `render_passes` 里。

use super::context::PassContext;
use super::*;

impl Renderer {
    /// `RenderPass::VectorText`：上传字形/线段缓存后画全屏矢量文字。
    pub(super) fn pass_vector_text(
        &mut self,
        ctx: &mut PassContext<'_>,
        pass_timestamps: &mut PassTimestamps<'_>,
    ) {
        let encoder = &mut *ctx.encoder;
        let mut metrics = std::mem::take(&mut ctx.metrics);
        let PassContext { mesh, executed, .. } = ctx;
        let draw_target = &ctx.draw_target;
        let overlay_viewport = ctx.overlay_viewport;
        let target = ctx.target;
        let vertex_bytes = bytemuck::cast_slice(&mesh.vector_vertices);
        let glyph_bytes = bytemuck::cast_slice(&mesh.vector_glyphs);
        let segment_bytes = bytemuck::cast_slice(&mesh.vector_segments);
        self.ensure_vector_buffer_capacity(
            vertex_bytes.len() as u64,
            glyph_bytes.len() as u64,
            segment_bytes.len() as u64,
        );
        self.queue
            .write_buffer(&self.vector_vertex_buffer, 0, vertex_bytes);
        let glyph_hash = hash_bytes(glyph_bytes);
        if self.vector_glyph_hash != glyph_hash
            || self.vector_glyph_cache.len() != glyph_bytes.len()
        {
            self.queue
                .write_buffer(&self.vector_glyph_buffer, 0, glyph_bytes);
            self.vector_glyph_cache.clear();
            self.vector_glyph_cache.extend_from_slice(glyph_bytes);
            self.vector_glyph_hash = glyph_hash;
        }
        let segment_hash = hash_bytes(segment_bytes);
        if self.vector_segment_hash != segment_hash
            || self.vector_segment_cache.len() != segment_bytes.len()
        {
            self.queue
                .write_buffer(&self.vector_segment_buffer, 0, segment_bytes);
            self.vector_segment_cache.clear();
            self.vector_segment_cache.extend_from_slice(segment_bytes);
            self.vector_segment_hash = segment_hash;
        }
        if self.vector_bind_group.is_none() {
            self.vector_bind_group =
                Some(self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("rustlua-vector-text-bind-group"),
                    layout: &self.vector_bind_group_layout,
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 0,
                            resource: self.vector_glyph_buffer.as_entire_binding(),
                        },
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: self.vector_segment_buffer.as_entire_binding(),
                        },
                    ],
                }));
        }
        let bind = self.vector_bind_group.as_ref().expect("vector bind group");
        pass_timestamps.begin(encoder);
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("rustlua-vector-text-pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: draw_target,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
        });
        pass.set_pipeline(&self.vector_pipeline);
        record_set_pass(&mut metrics);
        pass.set_bind_group(0, bind, &[]);
        pass.set_vertex_buffer(0, self.vector_vertex_buffer.slice(..));
        apply_declared_viewport(&mut pass, overlay_viewport, target);
        pass.draw(0..mesh.vector_vertices.len() as u32, 0..1);
        record_triangle_draw(&mut metrics, mesh.vector_vertices.len() as u32);
        drop(pass);
        pass_timestamps.end(encoder, RenderPass::VectorText);
        executed.push(RenderPass::VectorText);
        ctx.metrics = metrics;
    }
}
