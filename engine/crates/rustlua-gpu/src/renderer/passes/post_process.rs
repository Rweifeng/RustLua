//! 渲染通道 `RenderPass::PostProcess`（把离屏场景颜色按曝光/色调/暗角写进最终目标）。函数体自
//! `render_passes` 逐行原样搬来（WP12 留下的另开工作包，见 `passes.rs` 文件头）：`plan.contains`
//! 守卫仍在 `render_passes` 里；「离屏视图与后处理参数都在」这半个条件要借用上下文，留在方法里。

use super::context::PassContext;
use super::*;

impl Renderer {
    /// `RenderPass::PostProcess`：HDR 帧的曝光已由 Tonemap 消费，这里把 EV 归零。
    pub(super) fn pass_post_process(
        &mut self,
        ctx: &mut PassContext<'_>,
        pass_timestamps: &mut PassTimestamps<'_>,
    ) {
        let encoder = &mut *ctx.encoder;
        let mut metrics = std::mem::take(&mut ctx.metrics);
        let PassContext {
            scene_view,
            executed,
            ..
        } = ctx;
        let view = &ctx.view;
        let post_process = ctx.post_process;
        let post_route = ctx.post_route;
        let hdr_active = ctx.hdr_active;
        let target = ctx.target;
        // docs/54 §4.3：最后一条通道——把离屏场景颜色按曝光/色调/暗角写进**目标附件**。
        // P3-R01：HDR 帧的曝光已经由 Tonemap 消费，这里把 EV 归零，避免乘两次。
        if let (Some(source), Some(mut settings)) = (
            scene_view.as_ref(),
            post_process.or(post_route.then(PostProcess::default)),
        ) {
            if hdr_active {
                settings.exposure_ev = 0.0;
            } else {
                // LDR：PostProcess 显式设了非零暗角时以它为准，否则用脚本给的值。
                if settings.vignette == 0.0 {
                    settings.vignette = self.vignette;
                }
            }
            // HDR 的脚本暗角/颗粒已由 Tonemap 消费，这里只保留显式 PostProcess 暗角，
            // grain 不再重复叠加。
            let grain = if hdr_active { 0.0 } else { self.grain };
            pass_timestamps.begin(encoder);
            let vertices = self.draw_post_process(encoder, source, view, settings, grain, target);
            pass_timestamps.end(encoder, RenderPass::PostProcess);
            record_set_pass(&mut metrics);
            record_triangle_draw(&mut metrics, vertices as u32);
            executed.push(RenderPass::PostProcess);
        }
        ctx.metrics = metrics;
    }
}
