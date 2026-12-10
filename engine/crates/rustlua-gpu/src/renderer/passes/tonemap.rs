//! Tonemap 一族：`RenderPass::Tonemap`（HDR → LDR 全屏三角形）与它前面的 SSAO/SSR 前置段。函数体自
//! `render_passes` 逐行原样搬来（WP12 留下的另开工作包，见 `passes.rs` 文件头）：`plan.contains`
//! 守卫仍在 `render_passes` 里，这里只录通道。

use super::context::PassContext;
use super::*;

impl Renderer {
    /// SSAO/SSR 前置段：不在计划通道之列、**不受 `plan.contains` 守卫**，只看 HDR 路径是否启用。
    pub(super) fn pass_ssao_ssr(&mut self, ctx: &mut PassContext<'_>) {
        let encoder = &mut *ctx.encoder;
        let PassContext {
            metrics, hdr_view, ..
        } = ctx;
        let hdr_active = ctx.hdr_active;
        let scene3d = ctx.scene3d;
        let target = ctx.target;
        // SSAO/SSR 只有在 HDR Tonemap 路径上才有消费者：Tonemap 负责升采样并乘回颜色。
        // LDR 帧没有 Tonemap，跑这两条 pass 只会白付两趟半分辨率填充率（指标也必须是 false）。
        if hdr_active
            && self.render_settings.ssr
            && let Some(scene) = scene3d
            && let Some(source) = hdr_view.as_ref()
        {
            metrics.ssr_active = self.draw_ssr(encoder, source, scene, target);
        }
        if hdr_active
            && self.render_settings.ssao
            && let Some(scene) = scene3d
        {
            let executed_ssao = self.draw_ssao(encoder, scene, target);
            metrics.ssao_active = executed_ssao;
        }
    }

    /// `RenderPass::Tonemap`：HDR 场景色经曝光与曲线写进 `draw_target`。
    pub(super) fn pass_tonemap(
        &mut self,
        ctx: &mut PassContext<'_>,
        pass_timestamps: &mut PassTimestamps<'_>,
    ) {
        let encoder = &mut *ctx.encoder;
        let mut metrics = std::mem::take(&mut ctx.metrics);
        let PassContext {
            hdr_view, executed, ..
        } = ctx;
        let draw_target = &ctx.draw_target;
        let post_process = ctx.post_process;
        let planar_reflection = ctx.planar_reflection;
        let scene3d = ctx.scene3d;
        let target = ctx.target;
        // P3-R01：Tonemap 必须在 3D/世界内容之后、所有 2D/UI/矢量文字之前执行，
        // 否则 ACES/Reinhard 会连带改掉 UI 颜色。HDR 关闭时计划里没有这条通道。
        // 原守卫的后半句（`&& let Some(source) = hdr_view.as_ref()`）借用上下文，留在方法里。
        if let Some(source) = hdr_view.as_ref() {
            let mut settings = post_process.unwrap_or_default();
            // 场景声明 Environment 时宿主给 RenderSettings 打开泛光；显式 PostProcess
            // 已经设了非零 bloom 时尊重显式值，避免两个入口互相覆盖。
            if self.render_settings.bloom && settings.bloom == 0.0 {
                settings.bloom = 0.18;
            }
            pass_timestamps.begin(encoder);
            let vertices = self.draw_tonemap(
                encoder,
                source,
                draw_target,
                settings,
                self.render_settings.fxaa,
                self.render_settings.ssao,
                self.render_settings.ssr,
                planar_reflection,
                self.render_settings.contact_shadows,
                self.render_settings.fog,
                self.render_settings.fog_density,
                self.render_settings.fog_color,
                self.render_settings.god_rays,
                self.render_settings.dof,
                self.render_settings.dof_focus,
                self.render_settings.dof_range,
                self.render_settings.dof_strength,
                self.render_settings.motion_blur,
                scene3d,
                target,
            );
            pass_timestamps.end(encoder, RenderPass::Tonemap);
            record_set_pass(&mut metrics);
            record_triangle_draw(&mut metrics, vertices as u32);
            executed.push(RenderPass::Tonemap);
        }
        ctx.metrics = metrics;
    }
}
