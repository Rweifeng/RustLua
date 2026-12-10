//! 特效叠加层（M86/M91，`effect.play` 与工程级常驻层）：不在计划通道之列、**没有 `plan.contains`
//! 守卫**，有叠加层时走「离屏 → 恒等后处理回拷 → 叠特效」，否则走直接叠加的快路径。代码自
//! `render_passes` 逐行原样搬来（WP12 留下的另开工作包，见 `passes.rs` 文件头）。

use super::context::PassContext;
use super::*;

impl Renderer {
    /// 特效叠加层：离屏路线（采样画面）与快路径（不采样场景）两条互斥的分支。
    pub(super) fn pass_effect_overlay(&mut self, ctx: &mut PassContext<'_>) {
        let encoder = &mut *ctx.encoder;
        let mut metrics = std::mem::take(&mut ctx.metrics);
        let PassContext {
            mesh,
            scene3d,
            effect_scene_view,
            ..
        } = ctx;
        let final_view = ctx.final_view;
        let overlays_need_scene = ctx.overlays_need_scene;
        let target = ctx.target;
        // M86/M91：自定义特效叠加层。有叠加层时画面已在离屏目标里：
        // 先用恒等后处理把它回拷到最终目标（等价于逐像素复制），再叠特效并采样那份画面。
        //
        // M96：`effect_scene_view` 存在只说明"走了离屏路线"，不代表真有层要画——只有命名层
        // 且它不采样场景时，离屏是空跑的，这里必须自己判空，否则记录一次空 pass 的统计。
        if let Some(scene) = effect_scene_view
            .as_ref()
            .filter(|_| self.effect_overlay_active())
        {
            let vertices = self.draw_post_process(
                encoder,
                scene,
                final_view,
                rustlua_render::post_process::PostProcess::default(),
                0.0,
                target,
            );
            record_set_pass(&mut metrics);
            record_triangle_draw(&mut metrics, vertices as u32);
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("rustlua-effect-overlay-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: final_view,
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
            // 多层按挂载顺序叠加：后一层画在前一层之上。
            // M96：工程级常驻层（`effect_overlays`）先画，`effect.play` 挂上的命名层后画——
            // 逻辑触发的特效压在常驻氛围特效之上，符合"招式盖过环境"的直觉。
            for overlay in &mut self.effect_overlays {
                overlay.prepare(
                    &self.queue,
                    target.0,
                    target.1,
                    Some((scene, &self.depth_view)),
                );
                overlay.draw(&mut pass);
            }
            for (_, overlay) in &mut self.named_effect_overlays {
                overlay.prepare(
                    &self.queue,
                    target.0,
                    target.1,
                    Some((scene, &self.depth_view)),
                );
                overlay.draw(&mut pass);
            }
            drop(pass);
            record_set_pass(&mut metrics);
            let layers = self.effect_overlays.len() + self.named_effect_overlays.len();
            record_triangle_draw(&mut metrics, 3 * layers as u32);
        }
        // 快路径：叠加层不采样场景色/深度时直接叠在最终目标上，省掉离屏 + 回拷。
        //
        // M96：判定必须用 `effect_overlay_active()` 而不是只看 `effect_overlays`——
        // 否则只有脚本层（`effect.play`）时整段快路径被跳过，挂上去的层一帧都不画。
        if self.effect_overlay_active() && !overlays_need_scene {
            let depth_written = scene3d.is_some() || !mesh.draws.is_empty();
            if !depth_written {
                // 没有 3D 写入时深度是上一帧残留：先清成远平面，避免深度类模板串帧。
                let clear = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("rustlua-effect-depth-clear"),
                    color_attachments: &[],
                    depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                        view: &self.depth_view,
                        depth_ops: Some(wgpu::Operations {
                            load: wgpu::LoadOp::Clear(1.0),
                            store: wgpu::StoreOp::Store,
                        }),
                        stencil_ops: None,
                    }),
                    timestamp_writes: None,
                    occlusion_query_set: None,
                });
                drop(clear);
            }
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("rustlua-effect-overlay-direct-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: final_view,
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
            for overlay in &mut self.effect_overlays {
                overlay.prepare(&self.queue, target.0, target.1, None);
                overlay.draw(&mut pass);
            }
            // M96：命名层与常驻层走同一条快路径（都不采样场景色/深度时才到达这里，
            // 由 `effect_overlays_need_scene` 统一判定）。
            for (_, overlay) in &mut self.named_effect_overlays {
                overlay.prepare(&self.queue, target.0, target.1, None);
                overlay.draw(&mut pass);
            }
            drop(pass);
            record_set_pass(&mut metrics);
            let layers = self.effect_overlays.len() + self.named_effect_overlays.len();
            record_triangle_draw(&mut metrics, 3 * layers as u32);
        }
        ctx.metrics = metrics;
    }
}
