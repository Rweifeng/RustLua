//! `render_passes` 的准备段：`prepare_pass_frame`（函数入口到通道计划为止的全部 `let` 语句，末尾装进
//! [`PassContext`]）与 `prepare_material_binds`（不透明世界 Sprite 之后、阴影通道之前的材质绑定组
//! 段）。代码自 `render_passes` 逐行原样搬来（WP12 留下的另开工作包，见 `passes.rs` 文件头）：
//! 这里只算值、不录通道，`self.bake_frustum` 与各项 uniform 写入等副作用的顺序和位置一字未动。

use super::context::PassContext;
use super::*;

impl Renderer {
    /// `render_passes` 的准备段：入口 → `RenderPlan::for_frame` → 装进 `PassContext`。
    pub(super) fn prepare_pass_frame<'a>(
        &mut self,
        encoder: &'a mut wgpu::CommandEncoder,
        mesh: &'a SceneMesh,
        scene3d: Option<&'a Scene3d>,
        final_view: &'a wgpu::TextureView,
        target: (u32, u32),
        include_ui: bool,
    ) -> PassContext<'a> {
        // M91：有叠加层时整帧先渲到离屏场景色，再回拷目标、最后叠特效——
        // 这样叠加层能采样"画面"（折射/扭曲/热浪），而默认无叠加层的路径逐字节不变。
        let overlays_need_scene = self.effect_overlays_need_scene();
        let effect_scene_view = if overlays_need_scene {
            self.ensure_effect_scene_view(target.0, target.1);
            self.effect_scene_view.take()
        } else {
            None
        };
        let view: &wgpu::TextureView = effect_scene_view.as_ref().unwrap_or(final_view);
        // P3-R286：pass 前准备段计时起点（函数入口）。
        let prep_started = Instant::now();
        // 清屏：宿主声明了主视图就按声明走（`ClearPolicy::None` = 不清，叠在已有内容上）；
        // 没声明则保持收敛前的历史默认色，因此"不调用 set_frame_views"像素完全不变。
        let clear = match self.frame_views.clear() {
            Some(ClearPolicy::Color(color)) => Some(wgpu::Color {
                r: f64::from(color[0]),
                g: f64::from(color[1]),
                b: f64::from(color[2]),
                a: f64::from(color[3]),
            }),
            Some(ClearPolicy::None) => None,
            None => Some(wgpu::Color {
                r: f64::from(DEFAULT_3D_CLEAR[0]),
                g: f64::from(DEFAULT_3D_CLEAR[1]),
                b: f64::from(DEFAULT_3D_CLEAR[2]),
                a: f64::from(DEFAULT_3D_CLEAR[3]),
            }),
        };
        let main_viewport = self.frame_views.main.map(|declared| declared.viewport);
        let overlay_viewport = self.frame_views.overlay.map(|declared| declared.viewport);
        // docs/54 §8-③：本帧世界视图的投影矩阵**只有一份来源**——宿主声明的 `RenderView`。
        // 渲染器不再自己回查 `Camera3D`（那只是"宿主没声明"时的历史回退），回退吃的是
        // 场景提取时就已按视口烘焙好的 `Scene3d.view`（拆分批 7）。
        let main_matrix = self
            .frame_views
            .main
            .and_then(RenderView::matrix)
            .or_else(|| scene3d.and_then(|scene| scene.view.matrix()));
        // P3-R255：烘焙用的主视图视锥只在这里打包一次（与网格吃同一份 `main_matrix`）；
        // 关档时恒 `None`，arena 侧连视锥参数都不传。
        self.bake_frustum = if self.gpu_motion_frustum_cull {
            main_matrix.map(|matrix| {
                let mut packed = [[0.0_f32; 4]; 6];
                for (slot, plane) in Frustum::from_view_projection(matrix)
                    .planes()
                    .iter()
                    .enumerate()
                {
                    packed[slot] = [
                        plane.normal.x,
                        plane.normal.y,
                        plane.normal.z,
                        plane.distance,
                    ];
                }
                packed
            })
        } else {
            None
        };
        // 3D 网格/阴影两条路不再看设备能力：没有存储缓冲时（WebGL2）实例模型矩阵改走
        // `@binding(2)` 的 64 字节 uniform，`frame_3d_draws` 因实例化关闭本来就一条 draw
        // 一个模型（见 `construct.rs` 的 `InstanceMode`）。
        let frame_draws = if let Some(scene) = scene3d {
            self.update_3d_uniforms(scene, main_matrix);
            self.frame_3d_draws(scene)
        } else {
            // P3-R245：纯 2D 帧没有 3D 提取可认领暂存批次——直接丢弃，不跨帧残留。
            self.staged_motion.clear();
            Vec::new()
        };
        // P3-R02：着色轴由本帧设置决定。`set_render_settings` 已经负责在首次开启 PBR 时
        // 编译变体；这里再兜一次底，保证绕过 setter 直接改字段的实现路径也不会去查空缓存
        // （`ensure_pbr_pipelines` 是幂等的，重复调用只读一个 bool）。
        if self.render_settings.pbr {
            self.ensure_pbr_pipelines();
        }
        let shading = if self.render_settings.pbr {
            Shading::Pbr
        } else {
            Shading::Legacy
        };
        // P3-R03-2：IBL 档位是策略 × 环境 × 设备能力的纯解析结果，本帧所有网格共享同一档。
        let ibl = if shading == Shading::Pbr {
            self.ibl_mode()
        } else {
            IblMode::Off
        };
        // P3-R183：剔除计数来自刚结束的 `frame_3d_draws`（纯 2D 帧两者皆 0）。
        let mut metrics = RenderFrameMetrics {
            cull_candidates: self.frame_cull_candidates,
            cull_frustum: self.frame_cull_frustum,
            ..RenderFrameMetrics::default()
        };
        // P3-R256：阴影投射者的距离预算（只掐阴影链，0 = 关档）。参考点与逐实例距离
        // 剔除一致：本帧相机世界位置（`update_3d_uniforms` 写入）。
        let shadow_caster_budget = self.shadow_caster_max_distance;
        let shadow_caster_budget_sq = shadow_caster_budget * shadow_caster_budget;
        let shadow_caster_camera = self.camera_world_position;
        for draw in &frame_draws {
            record_indexed_draw(
                &mut metrics,
                draw.geometry.index_count,
                draw.geometry.vertex_count,
                draw.instance_count(),
                2,
            );
        }
        // 世界 Sprite 通道（docs/54 §8-④）：与网格**共用相机、视口与深度附件**。
        // 这一段只做 CPU 侧准备（uniform + 缓冲容量），不碰 encoder，因此可以排在清屏之前，
        // 好让下面的通道计划拿到 `shared_depth` 这个事实。
        // M74-03 P2：GPU 粒子复用同一份世界视图/相机 uniform，因此它单独存在时也要准备这份视图。
        let particles_active = self.compute_enabled()
            && self
                .gpu_particles
                .iter()
                .any(super::gpu_particles::GpuParticleSystem::is_active);
        // M84 P1：Spine 与普通 World Sprite 共用世界视图。纯 Spine 帧也必须准备视图，
        // 否则 Spine 几何不会上传，后面的 WorldSprite pass 也无法执行。
        let world_content_active =
            !mesh.world_sprites.is_empty() || !mesh.spines.is_empty() || particles_active;
        let world_view = if world_content_active {
            self.prepare_world_sprites(mesh, main_matrix, overlay_viewport, target)
        } else {
            None
        };
        // docs/54 §4.3：打开后处理时本帧所有场景通道都画进**离屏场景颜色纹理**，最后由
        // `PostProcess` 通道采样它写进目标附件。视图在这里"取出"、渲染完放回——这样渲染循环里
        // 不必同时持有 `&self`（画目标）与 `&mut self`（各通道的准备与状态）。
        let post_process = self.post_process;
        // P3-R312：`set_post_fx` 的暗角/颗粒在 LDR 帧只有 PostProcess 通道一个消费者；
        // HDR 帧已由 Tonemap 消费，不能再强制第二次后处理。是否走 LDR 离屏路线在
        // `hdr_active` 定案后决定。
        let script_fx_active = self.vignette > 0.0 || self.grain > 0.0;
        // P3-R01：HDR 是否真的启用由**策略 + 能力 + 本帧内容 + 曝光归属**四件事共同决定。
        // 纯 2D 帧不创建 HDR 目标；后处理自带曝光（`exposure != 1.0`）时回退 LDR，避免同一份
        // 曝光被 Tonemap 与后处理乘两次。降级必须留痕：策略允许却没能启用时告警一次。
        let scene_content =
            !frame_draws.is_empty() || !mesh.world_sprites.is_empty() || particles_active;
        let hdr_capable = self.capabilities.hdr_usable()
            && self
                .pipelines
                .get(&ShaderVariantKey::mesh(
                    shading,
                    SkinMode::Off,
                    ColorTarget::Hdr,
                ))
                .is_some()
            && self.hdr_world_sprite_pipeline.is_some()
            && self.hdr_world_sprite_opaque_pipeline.is_some()
            && self.tonemap_pipeline.is_some();
        let mut hdr_active = hdr_activation(
            self.render_settings,
            hdr_capable,
            scene_content,
            post_process.map(|settings| settings.exposure),
        );
        if self.render_settings.hdr_allowed()
            && scene_content
            && !hdr_active
            && !self.hdr_warning_logged
        {
            self.hdr_warning_logged = true;
            let reason = if !self.capabilities.hdr_usable() {
                self.capabilities
                    .hdr_unavailable_reason()
                    .unwrap_or_else(|| "HDR 能力不可用".to_owned())
            } else if post_process.is_some_and(|settings| settings.exposure != 1.0) {
                "HDR 模式要求 PostProcess.exposure == 1.0（曝光只走 exposure_ev）；本帧回退 LDR"
                    .to_owned()
            } else {
                "HDR 管线未构造".to_owned()
            };
            tracing::warn!(
                target: "render",
                reason = %reason,
                "[runtime] HDR 未启用，本帧回退 LDR"
            );
        }
        let hdr_view = if hdr_active {
            self.ensure_hdr_scene_view(target.0, target.1);
            self.hdr_scene_view.take()
        } else {
            None
        };
        if hdr_active && hdr_view.is_none() {
            hdr_active = false;
            tracing::warn!(
                target: "render",
                "[runtime] HDR 场景视图缺失，本帧回退 LDR"
            );
        }
        // LDR 的脚本暗角/颗粒需要离屏 PostProcess；HDR 已在 Tonemap 消费，不重复走一遍。
        let post_route = post_process.is_some() || (!hdr_active && script_fx_active);
        let scene_view = if post_route {
            self.ensure_post_process_scene_view(target.0, target.1);
            self.post_process_scene_view.take()
        } else {
            None
        };
        let draw_target: &wgpu::TextureView = scene_view.as_ref().unwrap_or(view);
        // 3D / 世界 Sprite / 粒子写 `scene_target`；Tonemap 之后再写 `draw_target`（LDR）。
        let scene_target: &wgpu::TextureView = if hdr_active {
            hdr_view.as_ref().expect("HDR view checked above")
        } else {
            draw_target
        };
        let color_target = if hdr_active {
            ColorTarget::Hdr
        } else {
            ColorTarget::Ldr
        };
        // P3-R211：封口要不要把单面网格也切成双面变体——只有本帧真挂了会话裁剪平面才算。
        // 判据和 `mesh3d_pbr.wgsl` 的裁剪分支同一口径（法线模长平方 > 1e-8），否则会出现
        // 「换了管线却没有切面」的空付背面。Legacy 着色下选键会自己把双面轴归零（P3-R02-4），
        // 所以 pbr=off 时这条档也是空操作。
        let cutaway_both_sides = self.clip_cap_both_sides
            && scene3d.is_some_and(|scene| {
                let clip = scene.camera.clip_plane;
                let normal_sq = clip[0] * clip[0] + clip[1] * clip[1] + clip[2] * clip[2];
                normal_sq > 1e-8
            });
        // P3-R02-4 / P3-R03-2：只为本帧真正出现的 alpha/双面/IBL 组合补编译管线（每个组合一次）。
        self.ensure_frame_pipelines(&frame_draws, shading, color_target, ibl, cutaway_both_sides);
        self.write_environment_uniform(ibl);
        // docs/54 §4.3：打开后处理后场景先画进**离屏**附件，那张附件上没有"上一帧留下的内容"
        // 可叠；HDR 目标同理（未覆盖区域会是上一帧的残留）。这里显式改成历史默认清屏色并告警
        // ——静默把 `None` 当 `Color(默认)` 会让"我声明了不清屏却没生效"变成无从查起的问题。
        let clear = match clear {
            None if post_route || hdr_active => {
                tracing::warn!(
                    target: "render",
                    "[runtime] post-process/HDR 需要确定的基色：本帧的 ClearPolicy::None 按默认清屏色执行"
                );
                Some(wgpu::Color {
                    r: f64::from(DEFAULT_3D_CLEAR[0]),
                    g: f64::from(DEFAULT_3D_CLEAR[1]),
                    b: f64::from(DEFAULT_3D_CLEAR[2]),
                    a: f64::from(DEFAULT_3D_CLEAR[3]),
                })
            }
            clear => clear,
        };
        metrics.hdr_active = hdr_active;
        metrics.tonemap = hdr_active.then(|| post_process.unwrap_or_default().tonemap);
        let post = post_process.unwrap_or_default();
        metrics.bloom_active = hdr_active && (post.bloom > 0.0 || self.render_settings.bloom);
        metrics.fxaa_active = hdr_active && self.render_settings.fxaa;
        // SSAO/SSR 的 `*_active` 只由**本帧真的执行**来置位（见下方执行段）：
        // 默认 false，LDR 帧或没有 3D 场景时不会因为"开关打开"就谎报生效。
        // 旧实现先按开关置 true，仅在有场景时覆盖——`scene=None` 的测试把
        // 「开关打开但没跑」钉成了「生效」，与 docs/24 §3.1 的语义相反。
        metrics.contact_shadows_active = hdr_active && self.render_settings.contact_shadows;
        metrics.fog_active = hdr_active
            && self.render_settings.fog
            && self.render_settings.fog_density.is_finite()
            && self.render_settings.fog_density > 0.0;
        // 天空与距离雾同一开关：HDR + 雾 + 有场景相机时，Tonemap 把 depth=1 的
        // 背景替换成程序化天空（地平线/天顶/太阳盘）；没有相机时保持清屏色。
        metrics.sky_active = metrics.fog_active && scene3d.is_some();
        metrics.god_rays_active = hdr_active && self.render_settings.god_rays;
        metrics.dof_active = hdr_active && self.render_settings.dof;
        metrics.soft_shadows_active = self.render_settings.soft_shadows;
        metrics.scene_format = if hdr_active {
            SceneColorFormat::Rgba16Float
        } else if self.config.format.is_srgb() {
            SceneColorFormat::Rgba8UnormSrgb
        } else {
            SceneColorFormat::Rgba8Unorm
        };
        // P3-R170：平面反射只在 HDR + PBR + SSR + 水面 + 有网格时出现；水的平面直接取
        // 第一块 `__water__`（与 Tonemap 用的是同一份数据，两处不能各自解析）。
        let water_plane = scene3d.and_then(|scene| water_plane_from_drawables(&scene.drawables));
        let planar_reflection = matches!(shading, Shading::Pbr)
            && hdr_active
            && self.render_settings.ssr
            && water_plane.is_some()
            && !frame_draws.is_empty();
        // docs/54 §4.3：本帧跑哪些通道由**计划**决定，而不是散在下面的 `if` 里。
        // 计划是纯函数（`RenderPlan::for_frame`）⇒ 顺序与取舍可以在不启动 GPU 的单测里断言。
        let plan = RenderPlan::for_frame(FrameFacts {
            clear: clear.is_some(),
            has_3d_draws: !frame_draws.is_empty(),
            planar_reflection,
            // M84 P1：Spine 与 world sprite 共用同一条世界通道与深度附件，
            // 因此 Spine draw 计入「世界 2D 内容」事实，保证纯 Spine 场景也会跑该 pass。
            world_sprites: mesh.world_sprites.len() + mesh.spines.draws.len(),
            world_sprite_opaque_segment: mesh
                .world_sprite_draws
                .iter()
                .any(|draw| draw.depth_write),
            world_sprite_shared_depth: world_view.is_some_and(|world| world.shared_depth),
            gpu_particles: particles_active && world_view.is_some(),
            world_2d_draws: count_layer_draws(mesh, RenderLayer::World2D),
            world_ui_draws: count_layer_draws(mesh, RenderLayer::WorldUI),
            overlay_2d_draws: count_layer_draws(mesh, RenderLayer::Overlay2D),
            screen_ui_draws: count_layer_draws(mesh, RenderLayer::ScreenUI),
            vector_text: !mesh.vector_vertices.is_empty() && self.storage_capable,
            tonemap: hdr_active,
            post_process: post_route,
        });
        // 矢量文字同理：能力不足时不声明该通道（计划里没有 ⇒ 不会绑占位管线），
        // 但顶点数要记成丢弃，否则就是"屏幕上少了字、日志里一个字都没有"。
        if !self.storage_capable && !mesh.vector_vertices.is_empty() {
            metrics.dropped_draws += 1;
        }
        // 上下文只存自有句柄（见 `PassContext` 的说明）：三个借来的视图在这里各克隆一份，
        // 原先的借用随之结束，上面的 `effect_scene_view` / `scene_view` / `hdr_view` 才能移进结构体。
        let view: wgpu::TextureView = view.clone();
        let draw_target: wgpu::TextureView = draw_target.clone();
        let scene_target: wgpu::TextureView = scene_target.clone();
        PassContext {
            encoder,
            mesh,
            scene3d,
            final_view,
            target,
            include_ui,
            overlays_need_scene,
            effect_scene_view,
            view,
            prep_started,
            clear,
            main_viewport,
            overlay_viewport,
            main_matrix,
            frame_draws,
            shading,
            ibl,
            metrics,
            shadow_caster_budget,
            shadow_caster_budget_sq,
            shadow_caster_camera,
            world_view,
            post_process,
            post_route,
            scene_view,
            draw_target,
            hdr_active,
            hdr_view,
            scene_target,
            color_target,
            cutaway_both_sides,
            water_plane,
            planar_reflection,
            // 原 `let mut executed: Vec<RenderPass> = Vec::with_capacity(plan.len());`
            executed: Vec::with_capacity(plan.len()),
            depth_cleared: false,
            material_binds: Vec::new(),
            normal_slices: Vec::new(),
            indirect_args: Vec::new(),
            plan,
        }
    }

    /// 材质绑定组段：不透明世界 Sprite 之后、阴影通道之前，**不受通道守卫约束**（阴影、平面反射、
    /// 不透明网格共用这一份），所以由 `render_passes` 无条件调用。
    pub(super) fn prepare_material_binds(&mut self, ctx: &mut PassContext<'_>) {
        let PassContext {
            metrics,
            plan,
            frame_draws,
            ..
        } = ctx;
        let shading = ctx.shading;
        let prep_started = ctx.prep_started;
        // P0-①：本帧的材质 bind group 在进入任何 pass 前一次性建好（阴影与网格共用同一份），
        // 环形缓冲先复位再填。此前是"每 Draw Call 每 Pass"分配 GPU buffer + bind group。
        // P3-R02：法线矩阵只在 PBR 网格通道需要；旧路径不写这份数据、不占顶点槽。
        let want_normals = shading == Shading::Pbr && plan.contains(RenderPass::DepthOpaque);
        // P3-R251：第三条并列表是"压缩档的 indirect 参数缓冲"（`Some` = 该 draw 的实例
        // 已压进前缀，按参数里的存活数绘制；`None` = 沿用 `draw.instance_count()`）。
        metrics.record_prep_us += prep_started.elapsed().as_micros() as u64;
        // P3-R288：绑定组整段计时（与只包住单次调用的 `bind_build` 对照）。
        let binds_started = Instant::now();
        let (material_binds, normal_slices, indirect_args): (
            Vec<wgpu::BindGroup>,
            Vec<Option<super::arena::NormalMatrixSlice>>,
            Vec<Option<wgpu::Buffer>>,
        ) = if !frame_draws.is_empty()
            && (plan.contains(RenderPass::Shadow) || plan.contains(RenderPass::DepthOpaque))
        {
            self.material_arena_used = 0;
            self.instance_arena_used = 0;
            self.material_bind_created = 0;
            self.material_bind_reused = 0;
            let mut material_binds = Vec::with_capacity(frame_draws.len());
            let mut normal_slices = Vec::with_capacity(frame_draws.len());
            let mut indirect_args = Vec::with_capacity(frame_draws.len());
            for (index, draw) in frame_draws.iter().enumerate() {
                let (bind, slice, args) =
                    self.material_bind_group_for_draw(index, draw, want_normals);
                material_binds.push(bind);
                normal_slices.push(slice);
                indirect_args.push(args);
            }
            self.note_material_bind_frame(frame_draws.len() as u64);
            (material_binds, normal_slices, indirect_args)
        } else {
            (Vec::new(), Vec::new(), Vec::new())
        };
        metrics.record_binds_us += binds_started.elapsed().as_micros() as u64;
        ctx.material_binds = material_binds;
        ctx.normal_slices = normal_slices;
        ctx.indirect_args = indirect_args;
    }
}
