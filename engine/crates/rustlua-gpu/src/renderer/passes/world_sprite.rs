//! 渲染通道 `RenderPass::WorldSprite`（半透明世界 Sprite：在网格通道**之后**按画家顺序画）。函数体自
//! `render_passes` 逐行原样搬来（WP12 留下的另开工作包，见 `passes.rs` 文件头）：`plan.contains`
//! 守卫仍在 `render_passes` 里，这里只录通道。

use super::super::world_sprite::WorldSpriteView;
use super::context::PassContext;
use super::*;

impl Renderer {
    /// `RenderPass::WorldSprite`：共用视图时画半透明段（测深度不写深度），否则整段照顺序画。
    pub(super) fn pass_world_sprite(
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
        let mut depth_cleared = ctx.depth_cleared;
        // ② 共用视图：半透明精灵在网格之后按画家顺序画，测深度但不写深度。
        // ③ 纯 2D / 宿主未声明视图（回滚档）：只有精灵之间的顺序，深度策略不参与，
        //    因此整段照旧按宿主排好的顺序画。
        let filter = if world.shared_depth {
            SpritePassFilter::Translucent
        } else {
            SpritePassFilter::All
        };
        let clear_world_depth = !depth_cleared;
        pass_timestamps.begin(encoder);
        self.draw_world_sprites(
            encoder,
            scene_target,
            target,
            world,
            DepthPass::WorldSprite,
            hdr_active,
            &mesh.world_sprite_draws,
            &mesh.spines,
            &mesh.paths,
            &mesh.path_handles,
            filter,
            clear_world_depth,
            &mut metrics,
        );
        pass_timestamps.end(encoder, RenderPass::WorldSprite);
        if clear_world_depth {
            depth_cleared = true;
        }
        executed.push(RenderPass::WorldSprite);
        ctx.depth_cleared = depth_cleared;
        ctx.metrics = metrics;
    }
}
