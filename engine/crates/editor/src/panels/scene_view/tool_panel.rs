//! 场景工具面板：网格/吸附/视图开关，以及碰撞体叠加显示。

use super::*;

impl EditorApp {
    /// Scene 视图右上角的小工具面板：选择/移动/旋转/缩放（+2D 的 Tile 画笔）。
    ///
    /// E11：面板只**收集**用户意图，最后一次性交给状态机（`set_scene_tool`），
    /// 因此这里不再有 5 处 `self.scene_tool = …` 的散落赋值。
    ///
    /// docs/55 阶段 2：按钮集合与 tooltip 由当前视图模式的**能力表**
    /// （`crate::scene_tools::ToolMode`）给出——3D 模式下不再显示一个"点了没反应"的
    /// Tile 画笔。
    pub(crate) fn draw_scene_tool_panel(&mut self, ui: &mut egui::Ui, rect: egui::Rect) {
        let width = 430.0;
        // 画布矩形在窄叶子下可能溢出本标签的裁剪框（见 `dock::show` 里钉宽的那段）：
        // 工具条若贴着 `rect.right()` 摆放，右侧的 缩放/▦ 会落到裁剪框外、被属性面板盖住。
        // 贴右边界改按裁剪框取，保证整条工具条始终落在可见区内。
        let right_edge = rect.right().min(ui.clip_rect().right());
        let tools_rect = egui::Rect::from_min_size(
            egui::pos2(right_edge - width - 4.0, rect.top() + 4.0),
            egui::vec2(width, 26.0),
        );
        // 本帧工具条的屏幕矩形：性能面板的默认位置与它**不得相交**（用户报的重叠就是这两块
        // 文字/控件叠在同一角落）。生产路径每帧一次 `Rect` 写入，与 `scene_canvas_rect` 同源。
        self.scene_tools_rect = tools_rect;
        let tool = self.scene_tool();
        let mode = self.tool_mode();
        let mut requested: Option<SceneTool> = None;
        // 量工具条的**真实占用宽度**，不能用 `ui.min_rect().width()`：right_to_left 布局下
        // `min_rect` 会包含整条 430 宽的分配矩形（剩余空白也算进去），于是在窄画布里
        // 被误判成「状态胶囊 + 工具条装不下」，把「世界/轴心」挤到第二行、分辨率 HUD
        // 再掉到第三行（用户截图反馈）。逐个取按钮 rect 的最左边缘才是它实际占的宽度。
        let mut tools_left = tools_rect.right();
        ui.scope_builder(egui::UiBuilder::new().max_rect(tools_rect), |ui| {
            // right_to_left：先画的 widget 贴右边缘，保证工具条紧贴视图右边界。
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                // 世界/轴心不在这里——它们在左上角状态胶囊那一行（见下方）。
                // 工具按钮：rev() 后视觉顺序仍是 选择|移动|旋转|缩放|▦（从左到右）
                for candidate in mode.tools().iter().rev() {
                    let label = match candidate {
                        SceneTool::TilePaint => "▦",
                        other => match other {
                            SceneTool::Select => "选择",
                            SceneTool::Move => "移动",
                            SceneTool::Rotate => "旋转",
                            SceneTool::Scale => "缩放",
                            SceneTool::TilePaint => "▦",
                        },
                    };
                    let response =
                        icon_toggle(ui, tool == *candidate, label, mode.tool_hint(*candidate));
                    tools_left = tools_left.min(response.rect.left());
                    if response.clicked() {
                        requested = Some(*candidate);
                    }
                }
            });
        });
        let tools_content_width = tools_rect.right() - tools_left;
        if let Some(tool) = requested {
            self.set_scene_tool(tool);
        }
        let tools_row_width = tools_content_width;
        // RustLua-②c：左上角状态胶囊只回显**已开启**的辅助状态（吸附 / 像素网格），
        // 关闭态不再用「无吸附 / 无网格」占字；Gizmo 空间/轴心切换与 3D 的 IBL 档位
        // 跟在后面。2D/3D 本身由顶栏的 3D/UI 开关表达，这里不重复。
        let gizmo_toggle_visible = matches!(
            self.scene_tool(),
            SceneTool::Move | SceneTool::Rotate | SceneTool::Scale | SceneTool::Select
        );
        let is_2d = self.scene_view_mode == crate::SceneViewMode::View2D;
        let has_status_content =
            gizmo_toggle_visible || (is_2d && (self.snap_enabled || self.show_pixel_grid));
        if has_status_content {
            // 两条带子一个贴左一个贴右、宽度按内容走：画布窄到装不下两者时，
            // 「轴心」会和「选择」叠成乱码（1024 窗实测）。装不下就把状态行下移一行
            // （与 TilePaint 第二行的 +32 同构）。工具条宽度本帧量得到，状态行宽度用
            // 上一帧量到的值（首帧按 0 算、走单行，下一帧收敛）。
            let needed = 4.0 + self.scene_status_row_width + 8.0 + tools_row_width + 4.0;
            let status_top = if rect.width() < needed {
                rect.top() + 32.0
            } else {
                rect.top() + 4.0
            };
            let status_rect = egui::Rect::from_min_size(
                egui::pos2(rect.left() + 4.0, status_top),
                egui::vec2(380.0, 26.0),
            );
            let status_content_width = ui
                .scope_builder(egui::UiBuilder::new().max_rect(status_rect), |ui| {
                    // `horizontal_centered` 而不是 `horizontal`：后者只按 `interact_size.y`（18）
                    // 起行，18 高的标签会贴在这条 26 高带子的顶上，比右侧真正居中的 24 高
                    // 图标按钮高 4px。前者按整条带子居中，两组才在同一条水平线上。
                    ui.horizontal_centered(|ui| {
                        let mut any = false;
                        if is_2d {
                            if self.snap_enabled {
                                // 位移步长与**角度**步长各报各的（M27-02）：一个 0.5 不代表旋转也吸附。
                                ui.label(format!(
                                    "吸附 {} · {:.0}°",
                                    self.snap_step, self.snap_angle_step
                                ));
                                any = true;
                            }
                            if self.show_pixel_grid {
                                if any {
                                    ui.separator();
                                }
                                ui.label("像素网格");
                                any = true;
                            }
                        }
                        if gizmo_toggle_visible {
                            if any {
                                ui.separator();
                            }
                            if ui
                                .selectable_label(
                                    self.gizmo_space == crate::scene_interaction::GizmoSpace::Local,
                                    self.gizmo_space.label(),
                                )
                                .on_hover_text("变换控件空间：世界轴 / 实体局部轴（点击切换）")
                                .clicked()
                            {
                                self.gizmo_space = self.gizmo_space.toggled();
                            }
                            if ui
                                .selectable_label(
                                    self.gizmo_pivot
                                        == crate::scene_interaction::GizmoPivot::Center,
                                    self.gizmo_pivot.label(),
                                )
                                .on_hover_text(
                                    "变换控件轴心：实体原点 / 选中内容包围盒中心（点击切换）",
                                )
                                .clicked()
                            {
                                self.gizmo_pivot = self.gizmo_pivot.toggled();
                            }
                            any = true;
                        }
                        // P3-R03-4：3D 状态行尾挂 IBL 档位（计划 §6.4「场景视图显示当前 tier」）。
                        if !is_2d {
                            if any {
                                ui.separator();
                            }
                            let label = self
                                .scene_view_ibl_label()
                                .unwrap_or_else(|| "IBL 未就绪".to_owned());
                            ui.label(egui::RichText::new(label).size(11.0)).on_hover_text(
                                "环境 IBL 的实际档位：Tier A=浮点 cubemap+线性过滤，\
                                 B=浮点无线性过滤，C=只有 SH9 漫反射；模式是策略×环境×能力解析的结果",
                            );
                        }
                    });
                    ui.min_rect().width()
                })
                .inner;
            self.scene_status_row_width = status_content_width;
            self.scene_status_rect = egui::Rect::from_min_size(
                status_rect.min,
                egui::vec2(status_content_width, status_rect.height()),
            );
            self.scene_overlay_bottom_offset = status_top - rect.top() + 26.0;
        } else {
            self.scene_status_rect = egui::Rect::NOTHING;
            self.scene_overlay_bottom_offset = 0.0;
        }
        // M19-03 Tile 生产工具第二行：编辑模式 + 区域剪贴板状态（仅 TilePaint 工具下显示）。
        if self.scene_tool() != SceneTool::TilePaint {
            return;
        }
        let tile_tools_rect = egui::Rect::from_min_size(
            egui::pos2(right_edge - width - 4.0, rect.top() + 32.0),
            egui::vec2(width, 26.0),
        );
        let picker_width = 300.0_f32.min(rect.width().max(120.0));
        let picker_rect = egui::Rect::from_min_max(
            egui::pos2(rect.left() + 6.0, rect.top() + 6.0),
            egui::pos2(rect.left() + 6.0 + picker_width, rect.top() + 190.0),
        );
        let options_rect = egui::Rect::from_min_size(
            egui::pos2(rect.left() + 6.0, rect.top() + 198.0),
            egui::vec2(picker_width, 30.0),
        );
        self.tilemap.tools_rect = tile_tools_rect;
        self.tilemap.picker_rect = picker_rect;
        self.tilemap.options_rect = options_rect;
        // 工具行、tileset 选择器与当前刷子选项都占用画布顶部。
        self.scene_overlay_bottom_offset = self.scene_overlay_bottom_offset.max(232.0);
        ui.scope_builder(egui::UiBuilder::new().max_rect(tile_tools_rect), |ui| {
            ui.horizontal(|ui| {
                for mode in [
                    TileEditMode::Point,
                    TileEditMode::Stamp,
                    TileEditMode::BucketFill,
                    TileEditMode::RectFill,
                    TileEditMode::RegionCopy,
                    TileEditMode::RegionPaste,
                ] {
                    if icon_toggle(ui, self.tilemap.mode == mode, mode.label(), mode.label())
                        .clicked()
                    {
                        self.tilemap.mode = mode;
                        self.scene_state.tile_rect_anchor = None;
                        self.scene_state.tile_rect_current = None;
                    }
                }
                let clipboard = self.tilemap.clipboard.as_ref().map_or_else(
                    || "图章：空".to_owned(),
                    |region| format!("图章：{}", region.label()),
                );
                ui.label(egui::RichText::new(clipboard).size(11.0));
                let has_clipboard = self.tilemap.clipboard.is_some();
                if ui
                    .add_enabled(has_clipboard, egui::Button::new("×"))
                    .on_hover_text("清空复制的图章")
                    .clicked()
                {
                    self.tilemap.clipboard = None;
                }
            });
        });
        self.draw_tileset_picker(ui, picker_rect);
        self.draw_tilemap_canvas_options(ui, options_rect);
    }

    /// 在 Scene View 画布内显示 tileset 网格，点击图格切换当前笔刷。
    fn draw_tileset_picker(&mut self, ui: &mut egui::Ui, rect: egui::Rect) {
        let painter = ui.painter();
        painter.rect_filled(
            rect,
            4.0,
            egui::Color32::from_rgba_unmultiplied(18, 22, 29, 235),
        );
        painter.rect_stroke(
            rect,
            4.0,
            egui::Stroke::new(1.0_f32, egui::Color32::from_gray(100)),
            egui::StrokeKind::Inside,
        );
        painter.text(
            rect.left_top() + egui::vec2(8.0, 6.0),
            egui::Align2::LEFT_TOP,
            "Tileset · 点击选瓦片 / 拖拽框选后 Ctrl+C 复制图章",
            egui::FontId::proportional(11.0),
            egui::Color32::LIGHT_GRAY,
        );

        let texture_path = self.tilemap.map.texture.trim().to_owned();
        if texture_path.is_empty() {
            painter.text(
                rect.left_top() + egui::vec2(8.0, 30.0),
                egui::Align2::LEFT_TOP,
                "先在 Inspector 的 Tilemap 配置纹理路径",
                egui::FontId::proportional(11.0),
                egui::Color32::YELLOW,
            );
            return;
        }
        if self.tilemap.tileset_texture_key.as_deref() != Some(texture_path.as_str()) {
            let path = self.project.root.join(&texture_path);
            match rustlua_render::texture::TextureAsset::load_png(
                &path,
                rustlua_render::texture::TextureColorSpace::Srgb,
            ) {
                Ok(asset) => {
                    let width = asset.width() as usize;
                    let height = asset.height() as usize;
                    let image =
                        egui::ColorImage::from_rgba_unmultiplied([width, height], asset.pixels());
                    self.tilemap.tileset_alpha = asset
                        .pixels()
                        .chunks_exact(4)
                        .map(|pixel| pixel[3])
                        .collect();
                    self.tilemap.tileset_pixel_size = [width, height];
                    self.tilemap.tileset_texture = Some(ui.ctx().load_texture(
                        format!("tilemap-tileset:{texture_path}"),
                        image,
                        egui::TextureOptions::NEAREST,
                    ));
                    self.tilemap.tileset_texture_key = Some(texture_path.clone());
                }
                Err(error) => {
                    self.tilemap.tileset_alpha.clear();
                    self.tilemap.tileset_pixel_size = [0, 0];
                    self.tilemap.tileset_texture = None;
                    self.tilemap.tileset_texture_key = Some(texture_path.clone());
                    painter.text(
                        rect.left_top() + egui::vec2(8.0, 30.0),
                        egui::Align2::LEFT_TOP,
                        format!("Tileset 加载失败：{error}"),
                        egui::FontId::proportional(11.0),
                        egui::Color32::LIGHT_RED,
                    );
                    return;
                }
            }
        }
        let Some(texture) = self.tilemap.tileset_texture.as_ref() else {
            return;
        };
        let cols = self.tilemap.map.atlas_cols.max(1);
        let rows = self.tilemap.map.atlas_rows.max(1);
        let tex_size = texture.size_vec2();
        let cell_w = tex_size.x / cols as f32;
        let cell_h = tex_size.y / rows as f32;
        if cell_w <= 0.0 || cell_h <= 0.0 {
            return;
        }
        let grid_origin = rect.left_top() + egui::vec2(8.0, 26.0);
        let scale = ((rect.width() - 16.0) / tex_size.x)
            .min((rect.height() - 34.0) / tex_size.y)
            .clamp(0.05, 1.0);
        let image_size = tex_size * scale;
        let image_rect = egui::Rect::from_min_size(grid_origin, image_size);
        let visible_rect = image_rect.intersect(rect.shrink2(egui::vec2(4.0, 24.0)));
        painter.image(
            texture.id(),
            visible_rect,
            egui::Rect::from_min_max(
                egui::pos2(
                    (visible_rect.left() - image_rect.left()) / image_rect.width(),
                    (visible_rect.top() - image_rect.top()) / image_rect.height(),
                ),
                egui::pos2(
                    (visible_rect.right() - image_rect.left()) / image_rect.width(),
                    (visible_rect.bottom() - image_rect.top()) / image_rect.height(),
                ),
            ),
            egui::Color32::WHITE,
        );
        let grid_stroke = egui::Stroke::new(
            0.7_f32,
            egui::Color32::from_rgba_unmultiplied(230, 230, 240, 150),
        );
        for col in 0..=cols {
            let x = image_rect.left() + col as f32 * cell_w * scale;
            painter.line_segment(
                [
                    egui::pos2(x, image_rect.top()),
                    egui::pos2(x, image_rect.bottom()),
                ],
                grid_stroke,
            );
        }
        for row in 0..=rows {
            let y = image_rect.top() + row as f32 * cell_h * scale;
            painter.line_segment(
                [
                    egui::pos2(image_rect.left(), y),
                    egui::pos2(image_rect.right(), y),
                ],
                grid_stroke,
            );
        }
        let logical = self.tilemap.map.autotile || self.tilemap.map.variant_count > 1;
        if !logical && self.tilemap.brush > 0 {
            let entry = self.tilemap.brush as usize - 1;
            let col = entry % cols;
            let row = entry / cols;
            let tile_rect = egui::Rect::from_min_size(
                egui::pos2(
                    image_rect.left() + col as f32 * cell_w * scale,
                    image_rect.top() + row as f32 * cell_h * scale,
                ),
                egui::vec2(cell_w * scale, cell_h * scale),
            );
            painter.rect_stroke(
                tile_rect,
                0.0,
                egui::Stroke::new(2.0_f32, egui::Color32::YELLOW),
                egui::StrokeKind::Inside,
            );
        }
        let response = ui.interact(
            rect,
            ui.id().with("tileset_picker"),
            egui::Sense::click_and_drag(),
        );
        if let Some(pos) = response.interact_pointer_pos()
            && image_rect.contains(pos)
        {
            let local_x = ((pos.x - image_rect.left()) / scale / cell_w).floor() as usize;
            let local_y = ((pos.y - image_rect.top()) / scale / cell_h).floor() as usize;
            let index = local_y
                .saturating_mul(cols)
                .saturating_add(local_x)
                .saturating_add(1);
            let max = crate::panels::tilemap_tools::max_brush(&self.tilemap.map) as usize;
            if !logical && index <= max {
                if response.clicked() {
                    self.tilemap.brush = index as u8;
                }
                if response.drag_started() {
                    self.tilemap.tileset_drag_anchor = Some((local_x, local_y));
                    self.tilemap.tileset_drag_current = Some((local_x, local_y));
                } else if response.dragged()
                    && let Some(anchor) = self.tilemap.tileset_drag_anchor
                {
                    self.tilemap.tileset_drag_current = Some((local_x, local_y));
                    let rect = CellRect::normalize(anchor, (local_x, local_y));
                    let stroke = egui::Stroke::new(2.0_f32, egui::Color32::LIGHT_BLUE);
                    for y in rect.min_y..=rect.max_y {
                        for x in rect.min_x..=rect.max_x {
                            let selection_cell = egui::Rect::from_min_size(
                                egui::pos2(
                                    image_rect.left() + x as f32 * cell_w * scale,
                                    image_rect.top() + y as f32 * cell_h * scale,
                                ),
                                egui::vec2(cell_w * scale, cell_h * scale),
                            );
                            painter.rect_stroke(
                                selection_cell,
                                0.0,
                                stroke,
                                egui::StrokeKind::Inside,
                            );
                        }
                    }
                }
                if response.drag_stopped() {
                    if let (Some(anchor), Some(current)) = (
                        self.tilemap.tileset_drag_anchor,
                        self.tilemap.tileset_drag_current,
                    ) {
                        let selected = CellRect::normalize(anchor, current);
                        self.tilemap.clipboard = tileset_region_with_alpha(
                            cols,
                            rows,
                            selected,
                            &self.tilemap.tileset_alpha,
                            self.tilemap.tileset_pixel_size[0],
                            self.tilemap.tileset_pixel_size[1],
                        );
                        if let Some(region) = self.tilemap.clipboard.as_ref() {
                            self.status = format!("已从 Tileset 复制图章 {}", region.label());
                            self.tilemap.mode = TileEditMode::Stamp;
                        }
                    }
                    self.tilemap.tileset_drag_anchor = None;
                    self.tilemap.tileset_drag_current = None;
                }
            }
        }
    }

    fn draw_tilemap_canvas_options(&mut self, ui: &mut egui::Ui, rect: egui::Rect) {
        ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
            ui.horizontal(|ui| {
                ui.checkbox(&mut self.tilemap.paint_collision, "编辑碰撞层");
                ui.checkbox(&mut self.tilemap.preview_collision, "显示碰撞");
                if self.tilemap.map.autotile || self.tilemap.map.variant_count > 1 {
                    ui.label("选逻辑瓦：");
                    let max = crate::panels::tilemap_tools::max_brush(&self.tilemap.map);
                    for kind in 1..=max.min(12) {
                        if ui
                            .selectable_label(self.tilemap.brush == kind, format!("瓦 {kind}"))
                            .clicked()
                        {
                            self.tilemap.brush = kind;
                        }
                    }
                } else {
                    ui.label(format!("笔刷 {}", self.tilemap.brush));
                }
            });
        });
    }

    /// 调试覆盖层：把当前场景里**所有**碰撞区域画在 2D Scene 视图上。
    ///
    /// 与只画选中图、且要开 `preview_collision` 的 [`Self::draw_tilemap_overlay`] 不同，
    /// 这里遍历整张场景、与选中无关，一次看清"哪里会挡人"：
    /// ① 每个 `Tilemap` 实体的 solid 格（红色实心）；
    /// ② 每个带 `Collider` 组件实体的 2D 碰撞体轮廓（sensor 蓝、普通橙）。
    /// 碰撞体轮廓按实体姿态（平移 + 旋转）变换到世界，与运行时 debug_draw 同口径
    /// （不叠加 scale——和 `ColliderDebugShape::wireframe_segments` 一致）。
    pub(crate) fn draw_collision_overlay(
        &self,
        painter: &egui::Painter,
        rect: egui::Rect,
        ppp: f32,
    ) {
        if !self.show_collision_overlay {
            return;
        }
        let Some(scene) = self.current_scene() else {
            return;
        };
        let pan = self.scene_state.pan;
        let zoom = self.scene_zoom;
        let ppp = ppp.max(1.0e-3);

        let solid_fill = egui::Color32::from_rgba_unmultiplied(220, 70, 70, 70);
        let solid_stroke = egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(255, 110, 110));

        for entity in scene.scene.entities.values() {
            let transform = self
                .scene_state
                .preview
                .get(&entity.id)
                .copied()
                .or_else(|| {
                    entity
                        .components
                        .get("Transform")
                        .and_then(|value| parse_transform(value))
                })
                .unwrap_or_default();

            // ① Tilemap 的 solid 层（地图碰撞格）。旋转的 Tilemap 暂不画（与 TilePaint 同限制）。
            if let Some(raw) = entity.components.get("Tilemap")
                && let Ok(map) = Tilemap::from_component_str(raw)
                && transform.rotation.abs() <= 0.001
            {
                for y in 0..map.height {
                    for x in 0..map.width {
                        if !map.solid[y * map.width + x] {
                            continue;
                        }
                        let cell =
                            tilemap_cell_screen_rect(rect, pan, zoom, ppp, transform, &map, x, y);
                        painter.rect_filled(cell, 0.0, solid_fill);
                        painter.rect_stroke(cell, 0.0, solid_stroke, egui::StrokeKind::Inside);
                    }
                }
            }

            // ② 实体 Collider（2D 物理碰撞体轮廓）。
            if let Some(raw) = entity.components.get("Collider")
                && let Ok(desc) = ColliderDesc::from_component_str(raw)
            {
                let (sin, cos) = transform.rotation.to_radians().sin_cos();
                // 世界点 = 实体平移 + 旋转 ·（碰撞体 offset + 局部轮廓点）。只取 f32 分量重建
                // 本地 `Vec2`，避免 physics 与 engine 两处 `Vec2` 别名在签名上打架。
                let to_world = |lx: f32, ly: f32| -> Vec2 {
                    let ox = desc.offset.x + lx;
                    let oy = desc.offset.y + ly;
                    Vec2::new(
                        transform.position_x + ox * cos - oy * sin,
                        transform.position_y + ox * sin + oy * cos,
                    )
                };
                let stroke = egui::Stroke::new(
                    1.5_f32,
                    if desc.sensor {
                        egui::Color32::from_rgb(120, 200, 240)
                    } else {
                        egui::Color32::from_rgb(240, 170, 80)
                    },
                );
                for (a, b) in desc.shape.wireframe_edges() {
                    let pa = scene_view_world_to_panel(rect, pan, zoom, ppp, to_world(a.x, a.y));
                    let pb = scene_view_world_to_panel(rect, pan, zoom, ppp, to_world(b.x, b.y));
                    painter.line_segment([pa, pb], stroke);
                }
            }
        }
    }
}
