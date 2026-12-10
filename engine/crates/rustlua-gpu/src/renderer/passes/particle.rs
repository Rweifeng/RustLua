//! 渲染通道 `RenderPass::Particle`（GPU 粒子：只把 compute 已写好的顶点缓冲画出来）。函数体自
//! `render_passes` 逐行原样搬来（WP12 留下的另开工作包，见 `passes.rs` 文件头）：`plan.contains`
//! 守卫仍在 `render_passes` 里，这里只录通道。

use super::super::world_sprite::WorldSpriteView;
use super::context::PassContext;
use super::*;

impl Renderer {
    /// `RenderPass::Particle`：最终没画出来时丢弃已写的时间戳起点（`abandon`）。
    pub(super) fn pass_particle(
        &mut self,
        ctx: &mut PassContext<'_>,
        pass_timestamps: &mut PassTimestamps<'_>,
        world: WorldSpriteView,
    ) {
        let encoder = &mut *ctx.encoder;
        let mut metrics = std::mem::take(&mut ctx.metrics);
        let PassContext { executed, .. } = ctx;
        let scene_target = &ctx.scene_target;
        let hdr_active = ctx.hdr_active;
        let target = ctx.target;
        let depth_cleared = ctx.depth_cleared;
        // M74-03 P2：GPU 粒子。compute 已在 `step_gpu_particles` 里提交（本帧 render 之前），
        // 这里只把顶点缓冲画出来——渲染侧零回读、零上传。
        pass_timestamps.begin(encoder);
        if self.draw_gpu_particles(
            encoder,
            scene_target,
            target,
            world,
            hdr_active,
            !depth_cleared,
            &mut metrics,
        ) {
            pass_timestamps.end(encoder, RenderPass::Particle);
            executed.push(RenderPass::Particle);
        } else {
            pass_timestamps.abandon();
        }
        ctx.metrics = metrics;
    }
}
