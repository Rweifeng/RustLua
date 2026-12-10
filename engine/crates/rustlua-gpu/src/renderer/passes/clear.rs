//! 渲染通道 `RenderPass::Clear`（清屏）。函数体自 `render_passes` 逐行原样搬来（WP12 留下的另开
//! 工作包，见 `passes.rs` 文件头）：`plan.contains` 守卫仍在 `render_passes` 里，这里只录通道。

use super::context::PassContext;
use super::*;

impl Renderer {
    /// `RenderPass::Clear`：按准备段解析好的清屏色清 `scene_target`。
    pub(super) fn pass_clear(
        &mut self,
        ctx: &mut PassContext<'_>,
        pass_timestamps: &mut PassTimestamps<'_>,
        clear: wgpu::Color,
    ) {
        let encoder = &mut *ctx.encoder;
        let PassContext { executed, .. } = ctx;
        let scene_target = &ctx.scene_target;
        pass_timestamps.begin(encoder);
        let clear_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("rustlua-clear-pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: scene_target,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(clear),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
        });
        drop(clear_pass);
        pass_timestamps.end(encoder, RenderPass::Clear);
        executed.push(RenderPass::Clear);
    }
}
