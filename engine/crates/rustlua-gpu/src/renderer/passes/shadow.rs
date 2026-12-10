//! 渲染通道 `RenderPass::Shadow`（方向光级联阴影 + ESM 滤波 + 点光立方体阴影）。函数体自
//! `render_passes` 逐行原样搬来（WP12 留下的另开工作包，见 `passes.rs` 文件头）：`plan.contains`
//! 守卫仍在 `render_passes` 里，这里只录通道。

use super::context::PassContext;
use super::*;

impl Renderer {
    /// `RenderPass::Shadow`：方向光 CSM（逐级联剔除）、ESM 滤波、点光阴影三条链。
    pub(super) fn pass_shadow(
        &mut self,
        ctx: &mut PassContext<'_>,
        pass_timestamps: &mut PassTimestamps<'_>,
    ) {
        let encoder = &mut *ctx.encoder;
        let mut metrics = std::mem::take(&mut ctx.metrics);
        let PassContext {
            frame_draws,
            material_binds,
            indirect_args,
            executed,
            ..
        } = ctx;
        let shading = ctx.shading;
        let scene3d = ctx.scene3d;
        let shadow_caster_budget = ctx.shadow_caster_budget;
        let shadow_caster_budget_sq = ctx.shadow_caster_budget_sq;
        let shadow_caster_camera = ctx.shadow_caster_camera;
        pass_timestamps.begin(encoder);
        // P3-R180：阴影链是 pass 数的最大乘数（4 级联 + 4 ESM + 最多 8×6 点光面，每面把
        // 全部 drawable 重画一遍）。先把它的录制 CPU 单列，再决定砍哪一刀。
        let shadow_started = Instant::now();
        // P3-R189：方向光逐级联剔除。级联盒 = 阴影相机的裁剪体，盒外几何 GPU 本来
        // 也会按 z/xy 裁掉 ⇒ 按组包围球提前跳过整组，像素不变。矩阵与 uniform 同源。
        let cascade_frusta = scene3d.map(|scene| {
            let distance = (scene.camera.position - scene.camera.target).length();
            shadow_view_projections(
                scene.light,
                scene.camera.target,
                distance,
                self.shadow_resolution,
            )
            .map(Frustum::from_view_projection)
        });
        for cascade in 0..self.shadow_cascade_limit as usize {
            let mut shadow_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("rustlua-shadow-pass"),
                color_attachments: &[],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &self.shadow_views[cascade],
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            shadow_pass.set_bind_group(0, &self.shadow_pass_bind_groups[cascade], &[]);
            record_set_pass(&mut metrics);
            metrics.shadow_passes_recorded += 1;
            let mut bound_shadow_pipeline = None;
            for (index, draw) in frame_draws.iter().enumerate() {
                // blend 材质不投影；mask 走带 alpha 剔除的阴影变体，双面走独立剔除状态。
                let (key, skip) = if shading == Shading::Pbr {
                    (
                        ShaderVariantKey::shadow_with_alpha(
                            SkinMode::from(draw.material.skinned),
                            draw.material.alpha_mode,
                            draw.material.double_sided,
                        ),
                        draw.material.alpha_mode == MaterialAlphaMode::Blend,
                    )
                } else {
                    (
                        ShaderVariantKey::shadow(SkinMode::from(draw.material.skinned)),
                        false,
                    )
                };
                if skip {
                    continue;
                }
                if let Some(frusta) = cascade_frusta
                    && !frustum_may_contain(frusta[cascade], &draw.bounds)
                {
                    metrics.shadow_cascade_draws_culled += 1;
                    continue;
                }
                // P3-R248：分类排除档只掐阴影链（主视图/平面反射照旧）。放在视锥剔除
                // **之后**：只有"本来会提交"的那几条才计入 skipped，于是
                // `提交 + 剔除 + 排除 = drawable × 级联` 仍然可对账。单独计数——
                // 这是观感取舍，不混进"视锥剔除只省不丢"的分子。
                if !draw.cast_shadow {
                    metrics.shadow_draws_skipped += 1;
                    continue;
                }
                // P3-R256：距离预算档——按包围盒到相机的**最近**距离判（与
                // `max_draw_distance` 同形），远处 caster 不进阴影链，主视图/planar 照旧。
                // 放在分类排除之后：两档可叠加，计数分开，守恒式仍按"本应提交"计。
                if shadow_caster_budget > 0.0
                    && point_to_aabb_distance_sq(&draw.bounds, shadow_caster_camera)
                        > shadow_caster_budget_sq
                {
                    metrics.shadow_distance_skipped += 1;
                    continue;
                }
                // P3-R247：只有真录进去的才算提交——与上面的剔除计数同帧可对账。
                metrics.shadow_draws_drawn += 1;
                metrics.shadow_instances_drawn += draw.instance_count() as u64;
                if bound_shadow_pipeline != Some(key) {
                    let pipeline = self
                        .pipelines
                        .get(&key)
                        .unwrap_or_else(|| panic!("阴影管线变体未在构造期预编译：{}", key.label()));
                    shadow_pass.set_pipeline(pipeline.as_ref());
                    bound_shadow_pipeline = Some(key);
                }
                shadow_pass.set_bind_group(1, &material_binds[index], &[]);
                shadow_pass.set_vertex_buffer(0, draw.geometry.vertex_buffer.slice(..));
                shadow_pass.set_index_buffer(
                    draw.geometry.index_buffer.slice(..),
                    wgpu::IndexFormat::Uint32,
                );
                match &indirect_args[index] {
                    Some(args) => shadow_pass.draw_indexed_indirect(args, 0),
                    None => shadow_pass.draw_indexed(
                        0..draw.geometry.index_count,
                        0,
                        0..draw.instance_count() as u32,
                    ),
                }
            }
            drop(shadow_pass);
        }
        if self.render_settings.filtered_shadows
            && let (Some(esm_pipeline), Some(esm_bind_groups)) =
                (&self.esm_pipeline, &self.esm_bind_groups)
        {
            // P3-R310：迭代而不是 `0..limit` 下标（clippy `needless_range_loop`）；绑定组
            // 数量不足时跳过，而不是越界 panic。
            for (cascade, bind_group) in esm_bind_groups
                .iter()
                .take(self.shadow_cascade_limit as usize)
                .enumerate()
            {
                let mut esm_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("rustlua-esm-shadow-pass"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &self.esm_layer_views[cascade],
                        resolve_target: None,
                        depth_slice: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::WHITE),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                });
                esm_pass.set_pipeline(esm_pipeline);
                esm_pass.set_bind_group(0, bind_group, &[]);
                metrics.shadow_passes_recorded += 1;
                esm_pass.draw(0..3, 0..1);
            }
            metrics.filtered_shadows_active = true;
        }
        metrics.record_shadow_us += shadow_started.elapsed().as_micros() as u64;
        let point_shadow_started = Instant::now();
        // 前八盏（最多 8 盏）点光：每盏 6 个立方体面各一次深度 pass；主着色器按光源位置找槽位、
        // 主着色器按 cube array 方向交给硬件跨面过滤。
        // P3-R202：盏数预算——只在预算内给最近的 N 盏点光录阴影；选择结果与
        // write_light_uniforms 同源（同函数、同排序键），槽位与 uniform 一一对应。
        //
        // WebGL2（wasm）没有 cube map array：绑定组与着色器声明都被裁掉，48 个面
        // 录了也没有消费者（还要付 192 MiB 纹理初始化）。这里按平台短路，只告警一次。
        let point_shadows_usable = super::construct::platform_keeps_point_shadow_cube();
        if self.render_settings.point_shadows
            && !point_shadows_usable
            && !self.point_shadow_unsupported_warned
        {
            self.point_shadow_unsupported_warned = true;
            tracing::warn!(
                target: "render",
                "[render] 当前平台不支持 cube map array：point_shadows 已忽略（方向光 CSM 不受影响）"
            );
        }
        let point_shadow_selection: Vec<usize> =
            if self.render_settings.point_shadows && point_shadows_usable {
                scene3d
                    .map(|scene| {
                        point_shadow_light_indices(scene, self.point_shadow_light_budget as usize)
                    })
                    .unwrap_or_default()
            } else {
                Vec::new()
            };
        let point_shadow_active = !point_shadow_selection.is_empty();
        metrics.point_shadows_active = point_shadow_active;
        if point_shadow_active {
            let point_lights = scene3d
                .map(|scene| scene.point_lights.as_slice())
                .unwrap_or(&[]);
            // P3-R194：每盏灯六个面的视锥一次建好——面视锥 = 该面相机的裁剪体，
            // 盒外几何 GPU 本来也会裁掉 ⇒ 逐面剔除像素不变。
            let face_frusta: Vec<[Frustum; 6]> = point_shadow_selection
                .iter()
                .map(|&index| {
                    let light = &point_lights[index];
                    point_shadow_view_projections(light.position, point_shadow_far(light.range))
                        .map(Frustum::from_view_projection)
                })
                .collect();
            for layer in 0..point_shadow_selection.len() * 6 {
                // P3-R188：range 外的投射者不可能遮挡 range 内的接收者（比它更近的
                // 遮挡体也必在 range 内）⇒ 按组包围盒到灯的距离整组剔除，像素不变。
                let light = &point_lights[point_shadow_selection[layer / 6]];
                let range_sq = light.range.max(1e-4) * light.range.max(1e-4);
                let mut point_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("rustlua-point-shadow-pass"),
                    color_attachments: &[],
                    depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                        view: &self.point_shadow_face_views[layer],
                        depth_ops: Some(wgpu::Operations {
                            load: wgpu::LoadOp::Clear(1.0),
                            store: wgpu::StoreOp::Store,
                        }),
                        stencil_ops: None,
                    }),
                    timestamp_writes: None,
                    occlusion_query_set: None,
                });
                point_pass.set_bind_group(0, &self.point_shadow_bind_groups[layer], &[]);
                record_set_pass(&mut metrics);
                metrics.point_shadow_passes_recorded += 1;
                let mut bound_shadow_pipeline = None;
                for (index, draw) in frame_draws.iter().enumerate() {
                    let (key, skip) = if shading == Shading::Pbr {
                        (
                            ShaderVariantKey::shadow_with_alpha(
                                SkinMode::from(draw.material.skinned),
                                draw.material.alpha_mode,
                                draw.material.double_sided,
                            ),
                            draw.material.alpha_mode == MaterialAlphaMode::Blend,
                        )
                    } else {
                        (
                            ShaderVariantKey::shadow(SkinMode::from(draw.material.skinned)),
                            false,
                        )
                    };
                    if skip {
                        continue;
                    }
                    if point_to_aabb_distance_sq(&draw.bounds, light.position) >= range_sq {
                        metrics.point_shadow_draws_culled += 1;
                        continue;
                    }
                    if self.point_face_cull_enabled
                        && !frustum_may_contain(face_frusta[layer / 6][layer % 6], &draw.bounds)
                    {
                        metrics.point_shadow_face_draws_culled += 1;
                        continue;
                    }
                    // P3-R249：分类排除档同样掐点光链（主视图/planar 照旧）。位置在
                    // range 与面剔除之后 ⇒ 只有"本来会提交"的那几条计入；单独计数，
                    // 不与方向光的 `shadow_draws_skipped` 混账。
                    // P3-R265：改读点光专用位——`shadow_caster_skip` 两链一起掐，
                    // `point_shadow_caster_skip` 只清这一位、CSM 的 crowd 阴影保留。
                    if !draw.cast_point_shadow {
                        metrics.point_shadow_draws_skipped += 1;
                        continue;
                    }
                    // P3-R256：距离预算同样掐点光链（跨灯 × 面累计）。
                    if shadow_caster_budget > 0.0
                        && point_to_aabb_distance_sq(&draw.bounds, shadow_caster_camera)
                            > shadow_caster_budget_sq
                    {
                        metrics.point_shadow_distance_skipped += 1;
                        continue;
                    }
                    if bound_shadow_pipeline != Some(key) {
                        let pipeline = self.pipelines.get(&key).unwrap_or_else(|| {
                            panic!("阴影管线变体未在构造期预编译：{}", key.label())
                        });
                        point_pass.set_pipeline(pipeline.as_ref());
                        bound_shadow_pipeline = Some(key);
                    }
                    point_pass.set_bind_group(1, &material_binds[index], &[]);
                    point_pass.set_vertex_buffer(0, draw.geometry.vertex_buffer.slice(..));
                    point_pass.set_index_buffer(
                        draw.geometry.index_buffer.slice(..),
                        wgpu::IndexFormat::Uint32,
                    );
                    // P3-R261：点光链的提交也要进读数——§21.540 的「预算砍了 CSM 实例、
                    // shadow 时间不动」就是因为这条链从来不记 draw/实例。
                    metrics.point_shadow_draws_drawn += 1;
                    metrics.point_shadow_instances_drawn += draw.instance_count() as u64;
                    match &indirect_args[index] {
                        Some(args) => point_pass.draw_indexed_indirect(args, 0),
                        None => point_pass.draw_indexed(
                            0..draw.geometry.index_count,
                            0,
                            0..draw.instance_count() as u32,
                        ),
                    }
                }
                drop(point_pass);
            }
        }
        metrics.record_point_shadow_us += point_shadow_started.elapsed().as_micros() as u64;
        pass_timestamps.end(encoder, RenderPass::Shadow);
        executed.push(RenderPass::Shadow);
        ctx.metrics = metrics;
    }
}
