//! 渲染通道 `RenderPass::WorldSpriteOpaque`（不透明世界 Sprite：在网格通道**之前**写深度）。函数体自
//! `render_passes` 逐行原样搬来（WP12 留下的另开工作包，见 `passes.rs` 文件头）：`plan.contains`
//! 守卫与「共用深度」的筛选仍在 `render_passes` 里，这里只录通道。

use super::super::world_sprite::WorldSpriteView;
use super::context::PassContext;
use super::*;

impl Renderer {
    /// `RenderPass::WorldSpriteOpaque`：共用深度时不透明精灵先写深度，因而可以遮挡网格。
    pub(super) fn pass_world_sprite_opaque(
        &mut self,
        ctx: &mut PassContext<'_>,
        pass_timestamps: &mut PassTimestamps<'_>,
        world: WorldSpriteView,
    ) {
        let encoder = &mut *ctx.encoder;
        let mut metrics = std::mem::take(&mut ctx.metrics);
        let PassContext { mesh, executed, .. } = ctx;
        let scene_target = &ctx.scene_target;
        let hdr_active = ctx.hdr_active;
        let target = ctx.target;
        // ① 不透明世界 Sprite：在网格 pass **之前**写深度 ⇒ 不透明精灵可以遮挡网格。
        pass_timestamps.begin(encoder);
        self.draw_world_sprites(
            encoder,
            scene_target,
            target,
            world,
            DepthPass::WorldSpriteOpaque,
            hdr_active,
            &mesh.world_sprite_draws,
            &mesh.spines,
            &mesh.paths,
            &mesh.path_handles,
            SpritePassFilter::Opaque,
            true,
            &mut metrics,
        );
        pass_timestamps.end(encoder, RenderPass::WorldSpriteOpaque);
        ctx.depth_cleared = true;
        executed.push(RenderPass::WorldSpriteOpaque);
        ctx.metrics = metrics;
    }
}
