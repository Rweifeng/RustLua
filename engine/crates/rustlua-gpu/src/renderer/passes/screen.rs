//! 渲染通道 `RenderPass::Legacy2DOverlay` + `RenderPass::ScreenUI`（2D 叠加与屏幕 UI；两者共用一次
//! `begin_render_pass`，因此在一个文件、一个方法里）。函数体自 `render_passes` 逐行原样搬来（WP12
//! 留下的另开工作包，见 `passes.rs` 文件头）：`plan.contains` 守卫仍在 `render_passes` 里。

use super::context::PassContext;
use super::*;

impl Renderer {
    /// `Legacy2DOverlay` / `ScreenUI`：按 `RenderLayer` 分桶并做保序合并后绘制。
    pub(super) fn pass_screen(
        &mut self,
        ctx: &mut PassContext<'_>,
        pass_timestamps: &mut PassTimestamps<'_>,
    ) {
        let encoder = &mut *ctx.encoder;
        let mut metrics = std::mem::take(&mut ctx.metrics);
        let PassContext {
            mesh,
            plan,
            executed,
            ..
        } = ctx;
        let draw_target = &ctx.draw_target;
        let include_ui = ctx.include_ui;
        let overlay_viewport = ctx.overlay_viewport;
        let target = ctx.target;
        let bytes = bytemuck::cast_slice(&mesh.vertices);
        // 2D 顶点缓冲按需增长。此前是固定 1 MiB + `if bytes.len() <= size`
        // **没有 else 分支**：超限时整个 2D 层（含 UI/文字）静默消失，日志里
        // 什么线索都没有。现在超限即扩容并留下可诊断的计数与日志。
        self.ensure_2d_vertex_capacity(bytes.len() as u64);
        self.queue.write_buffer(&self.vertex_buffer, 0, bytes);
        pass_timestamps.begin(encoder);
        // G12 P2 原型（候选 B 的深度测试面）：默认 `None`，与改前逐字一致；
        // 开关打开时复用 `self.depth_view`（Depth32Float，与 draw_target 按尺寸同源，
        // 见 targets.rs 的 ensure_depth_view）并 Load 既有深度、不写回覆盖世界 Sprite 的深度。
        let depth_attachment =
            self.g12_depth_ui_probe
                .then_some(wgpu::RenderPassDepthStencilAttachment {
                    view: &self.depth_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                });
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("rustlua-scene-pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: draw_target,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: depth_attachment,
            timestamp_writes: None,
            occlusion_query_set: None,
        });
        pass.set_pipeline(if self.g12_depth_ui_probe {
            &self.pipeline_depth
        } else {
            &self.pipeline
        });
        record_set_pass(&mut metrics);
        pass.set_vertex_buffer(0, self.vertex_buffer.slice(..));
        apply_declared_viewport(&mut pass, overlay_viewport, target);
        if let Some(font) = &mesh.font_atlas
            && self.ensure_font_atlas(font).is_none()
        {
            // 原来是 `let _ = ...`：上传失败的后果是 `font_atlas_bind` 一直为 None，
            // 于是**下面每一个 SDF 文字 draw 都被静默丢弃**——根因必须留在这里。
            tracing::warn!(
                target: "render",
                "[runtime] font atlas upload failed; SDF text draws will be dropped this frame"
            );
        }
        for font in &mesh.custom_font_atlases {
            if self.ensure_custom_font(&font.key, &font.pixels).is_none() {
                tracing::warn!(
                    target: "render",
                    key = %font.key,
                    "[runtime] custom font upload failed; its text draws will be dropped this frame"
                );
            }
        }
        // docs/54 §8-⑤：2D 叠加通道按 `RenderLayer` **分桶**后绘制
        // （World2D → WorldUI → Overlay2D → ScreenUI；G09 起为四层）。宿主本来就按这个顺序
        // 产出顶点，因此像素与"照缓冲顺序画"逐字节一致；但层的先后从此由渲染器保证——HUD
        // 不会再被一段插到它后面的调试线盖住，而这类错序类型检查抓不到。
        //
        // docs/54 §4.3：`Legacy2DOverlay`（World2D + WorldUI + Overlay2D 三个桶）与 `ScreenUI` 是计划里
        // 两条**独立通道**，因此这里按通道分桶；两者共用一次 `begin_render_pass`（同一条管线，
        // 拆成两个 pass 只多 CPU 开销、不写像素）。
        //
        // **保序合并（本片新增）**：相邻的、贴图与管线完全相同的 draw 合成**一次** `pass.draw`。
        // 能合的前提只有一条硬事实：顶点在同一个缓冲里**首尾相接**（
        // `start + count == 下一个 draw 的 start`），且键 =（贴图下标, 是否 SDF, 是否位图）相等。
        // 满足时合并后的光栅化与逐个画**逐字节相同**：三角形顺序、混合顺序都没变，
        // 所以这不是"为了快牺牲正确性"，而是把本来就该是一次提交的东西合成一次。
        // 为什么值得：2D 主路径原来**每个 `SceneDraw` 一次 draw call**，一千个相邻精灵就是
        // 一千次提交。`draw_calls` 与设备无关，软件光栅上也能量（本片读数就是这么取的）。
        for stage in [RenderPass::Legacy2DOverlay, RenderPass::ScreenUI] {
            if !plan.contains(stage) || !include_ui {
                continue;
            }
            let mut batch: Option<OverlayBatch> = None;
            // 上面已经绑了普通管线；只有真的切到 SDF 管线（或切回来）才计一次 SetPass。
            let mut overlay_pipeline_sdf = false;
            for layer in stage.overlay_layers() {
                for index in layer_indices(&mesh.draws, |draw| draw.render_layer, *layer) {
                    let draw = &mesh.draws[index];
                    // 解析绑定组可能**改变贴图缓存**（异步加载在这一帧内完成上传）。键相同但
                    // 缓存变了，两次解析结果就可能是"白兜底"与"真贴图"两种——合并会把后者画成
                    // 前者。所以纪元一变就先冲刷批次：批次内的 draw 保证在同一个解析纪元里，
                    // 于是键相同 ⇒ 绑定的贴图内容相同。
                    let epoch = self.texture_epoch();
                    if batch.as_ref().is_some_and(|batch| batch.epoch != epoch) {
                        flush_overlay_batch(&mut pass, &mut metrics, &mut batch);
                    }
                    let (key, bind) = if draw.sdf {
                        // 文本绘制：共用 pipeline_sdf（shader 按顶点 sdf 值分支）。
                        // bitmap（sdf=2）：Nearest 采样 + MSDF 阈值化，小字号清晰。
                        // MSDF（sdf=1）：Linear 采样 + smoothstep AA，大字号平滑。
                        let bind = if draw.bitmap {
                            self.bind_group_for(draw.texture, &mesh.paths, &mesh.path_handles)
                        } else {
                            self.sdf_bind_for(draw.texture, &mesh.paths)
                        };
                        let Some(bind) = bind else {
                            // 画不出来必须留痕（见 `RenderFrameMetrics::dropped_draws`）：
                            // 静默 `continue` 的后果是"屏幕少一块、日志一个字没有"。
                            record_dropped_draw(&mut metrics);
                            tracing::warn!(
                                target: "render",
                                texture = draw.texture,
                                bitmap = draw.bitmap,
                                "[runtime] SDF text draw dropped: bind group unavailable"
                            );
                            continue;
                        };
                        (
                            OverlayBatchKey {
                                texture: draw.texture,
                                sdf: true,
                                bitmap: draw.bitmap,
                            },
                            bind,
                        )
                    } else {
                        let Some(bind) =
                            self.bind_group_for(draw.texture, &mesh.paths, &mesh.path_handles)
                        else {
                            record_dropped_draw(&mut metrics);
                            tracing::warn!(
                                target: "render",
                                texture = draw.texture,
                                path = ?draw
                                    .texture
                                    .checked_sub(1)
                                    .and_then(|index| mesh.paths.get(index as usize)),
                                layer = ?draw.render_layer,
                                "[runtime] draw dropped: bind group unavailable"
                            );
                            continue;
                        };
                        (
                            OverlayBatchKey {
                                texture: draw.texture,
                                sdf: false,
                                bitmap: draw.bitmap,
                            },
                            bind,
                        )
                    };
                    let extends = batch.as_ref().is_some_and(|batch| {
                        batch.key == key && batch.start + batch.count == draw.start
                    });
                    if !extends {
                        flush_overlay_batch(&mut pass, &mut metrics, &mut batch);
                        if overlay_pipeline_sdf != key.sdf {
                            pass.set_pipeline(if key.sdf {
                                if self.g12_depth_ui_probe {
                                    &self.pipeline_sdf_depth
                                } else {
                                    &self.pipeline_sdf
                                }
                            } else if self.g12_depth_ui_probe {
                                &self.pipeline_depth
                            } else {
                                &self.pipeline
                            });
                            record_set_pass(&mut metrics);
                            overlay_pipeline_sdf = key.sdf;
                        }
                        pass.set_bind_group(0, &bind, &[]);
                        batch = Some(OverlayBatch {
                            key,
                            start: draw.start,
                            count: draw.count,
                            epoch,
                        });
                    } else if let Some(batch) = batch.as_mut() {
                        batch.count += draw.count;
                    }
                }
            }
            flush_overlay_batch(&mut pass, &mut metrics, &mut batch);
            executed.push(stage);
        }
        drop(pass);
        // Legacy2DOverlay 与 ScreenUI 共用这一次 pass：ScreenUI 不单列，整段记在 overlay 上。
        pass_timestamps.end(encoder, RenderPass::Legacy2DOverlay);
        ctx.metrics = metrics;
    }
}
