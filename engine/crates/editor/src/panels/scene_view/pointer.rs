//! 指针交互：按下/拖动/松开的状态机、拖动读数、2D 旋转环、选中框与容器内边距命中。
//! 交互结果写回 `scene_interaction::ToolPhase`，文档改动统一经 `actions` 提交。

use super::*;

impl EditorApp {
    /// 开始一趟框选：清掉上一趟的命中/新增账本。
    pub(crate) fn begin_marquee_selection(&mut self) {
        self.scene_state.marquee_hits.clear();
        self.scene_state.marquee_added.clear();
    }

    /// 框选的每帧选择结算（2D/3D 共用）：把命中集差分成对 `selection` 的增删。
    ///
    /// - 本帧新命中且原本未选中 → 加入，并记进"框选新增"账本；
    /// - 上一帧命中、本帧不再命中、且**是框选自己加进去的** → 撤掉；
    /// - 框选前就已选中的实体不记入账本，离开框子时也不会被撤（加选语义）。
    pub(crate) fn sync_marquee_selection(
        &mut self,
        hits: Vec<SceneEntityId>,
        source: SelectionSource,
    ) {
        let previous = std::mem::take(&mut self.scene_state.marquee_hits);
        // 先把"离开框且由框选加入"的撤掉。
        for id in &previous {
            if hits.contains(id) {
                continue;
            }
            if let Some(index) = self
                .scene_state
                .marquee_added
                .iter()
                .position(|added| added == id)
            {
                self.scene_state.marquee_added.swap_remove(index);
                self.selection.toggle(*id, source);
            }
        }
        // 再加入本帧新命中。
        for id in &hits {
            if previous.contains(id) || self.selection.contains(*id) {
                continue;
            }
            self.selection.add(*id, source);
            self.scene_state.marquee_added.push(*id);
        }
        self.scene_state.marquee_hits = hits;
    }

    /// 2D 变换手柄的锚点（面板坐标）：`Pivot` = 主选中实体中心，`Center` = 选中实体中心均值。
    ///
    /// 与旋转环共用同一口径；选中集合为空或全部锁定时返回 `None`（没有手柄可拖）。
    pub(crate) fn scene_2d_gizmo_anchor(
        &self,
        entities: &[SceneBoxedEntity],
    ) -> Option<egui::Pos2> {
        let selected: Vec<&SceneBoxedEntity> = entities
            .iter()
            .filter(|entity| {
                self.selection.contains(entity.id) && !self.scene_state.locked.contains(&entity.id)
            })
            .collect();
        if selected.is_empty() {
            return None;
        }
        match self.gizmo_pivot {
            crate::scene_interaction::GizmoPivot::Pivot => self
                .selection
                .primary()
                .and_then(|id| {
                    selected
                        .iter()
                        .find(|entity| entity.id == id)
                        .map(|entity| entity.center)
                })
                .or_else(|| selected.first().map(|entity| entity.center)),
            crate::scene_interaction::GizmoPivot::Center => {
                let sum = selected.iter().fold(egui::Vec2::ZERO, |acc, entity| {
                    acc + entity.center.to_vec2()
                });
                Some((sum / selected.len() as f32).to_pos2())
            }
        }
    }

    /// 画 2D 变换手柄：Move/Select 是 X/Y 两臂 + 中心自由手柄，Scale 是 X/Y 两根缩放臂。
    ///
    /// 手柄颜色与 3D gizmo 的轴配色对齐（X 红 / Y 绿 / 自由 黄），作者不用记两套。
    pub(crate) fn draw_scene_2d_transform_handles(
        &self,
        painter: &egui::Painter,
        anchor: egui::Pos2,
    ) {
        let handles = scene_2d_gizmo_handles(anchor, self.scene_tool());
        for (axis, center) in handles {
            let color = match axis {
                GizmoAxis::X => egui::Color32::from_rgb(220, 80, 80),
                GizmoAxis::Y => egui::Color32::from_rgb(90, 200, 120),
                _ => egui::Color32::from_rgb(230, 200, 80),
            };
            painter.line_segment([anchor, center], egui::Stroke::new(2.0_f32, color));
            let rect = egui::Rect::from_center_size(
                center,
                egui::Vec2::splat(SCENE_2D_HANDLE_RADIUS * 1.6),
            );
            if matches!(axis, GizmoAxis::Free) {
                painter.rect_filled(rect, 1.0, color);
            } else {
                painter.rect_stroke(
                    rect,
                    1.0,
                    egui::Stroke::new(1.5_f32, color),
                    egui::StrokeKind::Outside,
                );
                painter.rect_filled(rect.shrink(2.0), 1.0, color);
            }
        }
    }
    /// 指针按下：喂状态机 → 按相位决定"开始拖动"（命中实体）还是"开始框选"（空白处）。
    ///
    /// 返回按下后的相位，便于调用方/测试直接断言。
    pub(crate) fn scene_pointer_down(
        &mut self,
        pos: egui::Pos2,
        entities: &[SceneBoxedEntity],
        additive: bool,
    ) -> ToolPhase {
        // 2D 变换手柄优先于实体拾取：压在手柄上起拖是"约束拖动"，不改变选区。
        let gizmo_anchor = self.scene_2d_gizmo_anchor(entities);
        let handle_axis =
            gizmo_anchor.and_then(|anchor| scene_2d_gizmo_hit(anchor, pos, self.scene_tool()));
        let hit = if handle_axis.is_some() {
            None
        } else {
            pick_scene_2d_entity(entities, pos, &self.scene_state.locked)
        };
        // E11：把指针事件交给交互状态机，由它决定阶段（拖动 / 框选）。
        // 手柄也算"命中"：压在手柄上绝不能进入框选。
        self.interaction.handle(InteractionEvent::PointerDown {
            pos: [pos.x, pos.y],
            hit: hit.is_some() || handle_axis.is_some(),
        }); // 阶段语义由状态机给出：`affects_selection()` = 框选（起点在阶段里），
        // 否则就是拖动（按在实体上）。这里不再自己判断"有没有 box_select_start"。
        if self.interaction.phase().affects_selection() {
            if !additive {
                self.selection.clear(SelectionSource::SceneView2D);
            }
            self.begin_marquee_selection();
        } else if let Some(axis) = handle_axis {
            // 手柄拖动：对**当前选中集合**起拖，轴由手柄决定；不改选区、不同步 Inspector。
            let ids: Vec<_> = self
                .selection
                .ids()
                .into_iter()
                .filter(|selected| !self.scene_state.locked.contains(selected))
                // 只拖**画出来的**实体：`drag.initial[id]` 在提交时要按下标取初值。
                .filter(|selected| entities.iter().any(|entity| entity.id == *selected))
                .collect();
            let initial = entities
                .iter()
                .filter(|entity| ids.contains(&entity.id))
                .map(|entity| (entity.id, entity.transform))
                .collect();
            let ui_initial = entities
                .iter()
                .filter(|entity| ids.contains(&entity.id))
                .filter_map(|entity| {
                    entity.ui.as_ref().map(|ui| {
                        (
                            entity.id,
                            UiDragInitial {
                                offsets: ui.layout.offsets,
                            },
                        )
                    })
                })
                .collect();
            self.scene_state.drag = Some(SceneDrag {
                ids,
                start: pos,
                pivot_panel: gizmo_anchor.unwrap_or(pos),
                axis: Some(axis),
                initial,
                ui_initial,
            });
        } else if let Some(hit_id) = hit {
            let source = SelectionSource::SceneView2D;
            if additive {
                self.selection.add(hit_id, source);
            } else if !self.selection.contains(hit_id) {
                self.selection.set_single(hit_id, source);
            }
            self.sync_inspector(hit_id);
            let ids: Vec<_> = self
                .selection
                .ids()
                .into_iter()
                .filter(|selected| !self.scene_state.locked.contains(selected))
                // 只拖**画出来的**实体：`drag.initial[id]` 在提交时要按下标取初值。
                .filter(|selected| entities.iter().any(|entity| entity.id == *selected))
                .collect();
            let initial = entities
                .iter()
                .filter(|entity| ids.contains(&entity.id))
                .map(|entity| (entity.id, entity.transform))
                .collect();
            let ui_initial: std::collections::BTreeMap<SceneEntityId, UiDragInitial> = entities
                .iter()
                .filter(|entity| ids.contains(&entity.id))
                .filter_map(|entity| {
                    entity.ui.as_ref().map(|ui| {
                        (
                            entity.id,
                            UiDragInitial {
                                offsets: ui.layout.offsets,
                            },
                        )
                    })
                })
                .collect();
            // 旋转/缩放的轴心（面板坐标），与画出来的环同心：`Pivot` 用主选中实体的绘制中心，
            // `Center` 用选中实体绘制中心的均值。此前 2D 旋转只按"水平位移 × 0.5°/点"算，
            // 环画在轴心上却和指针绕没绕轴心毫无关系。
            let pivot_panel = match self.gizmo_pivot {
                crate::scene_interaction::GizmoPivot::Pivot => {
                    let primary = self.selection.primary().unwrap_or(hit_id);
                    entities
                        .iter()
                        .find(|entity| entity.id == primary)
                        .map(|entity| entity.center)
                        .unwrap_or(pos)
                }
                crate::scene_interaction::GizmoPivot::Center => {
                    let mut sum = egui::Vec2::ZERO;
                    let mut count = 0_u32;
                    for entity in entities.iter().filter(|entity| ids.contains(&entity.id)) {
                        sum += entity.center.to_vec2();
                        count += 1;
                    }
                    if count == 0 {
                        pos
                    } else {
                        (sum / count as f32).to_pos2()
                    }
                }
            };
            self.scene_state.drag = Some(SceneDrag {
                ids,
                start: pos,
                pivot_panel,
                axis: None,
                initial,
                ui_initial,
            });
        }
        self.interaction.phase()
    }

    /// 指针拖动：推进状态机（相位里的 `current` 就是框选矩形的另一端）。
    pub(crate) fn scene_pointer_drag(&mut self, pos: egui::Pos2) -> ToolPhase {
        self.interaction.handle(InteractionEvent::PointerDrag {
            pos: [pos.x, pos.y],
        });
        self.interaction.phase()
    }

    /// 拖动中的**预览推进**（从 `draw_scene_2d` 抽出）：按拖动起点与当前指针算出每个选中
    /// 实体的预览变换 / UiLayout offsets，然后**只**推进运行时 ECS——文档与历史不动，
    /// 提交在 [`Self::scene_pointer_up`]。
    ///
    /// 抽出来的理由与按下/拖动/释放三个入口相同（docs/55 阶段 2 验收："绘制与交互可独立
    /// 测试"）：整条拖动序列可以在没有 egui 帧、没有 GPU 的情况下合成出来并断言。
    /// `scale` = `ui.ctx().pixels_per_point()`。
    pub(crate) fn scene_pointer_drag_apply(&mut self, pos: egui::Pos2, scale: f32) {
        let Some(drag) = self.scene_state.drag.as_ref() else {
            return;
        };
        let delta = pos - drag.start;
        let mut preview = std::collections::BTreeMap::new();
        let mut preview_ui = std::collections::BTreeMap::new();
        let pivot = scene_drag_pivot(self.gizmo_pivot, self.selection.primary(), &drag.initial);
        // 转角与轨道**共用同一个数**：吸附生效时两者一起跳，不会出现"框在转、人没转到那个角度"。
        // 单位是**度**的步长（`snap_angle_step`），不是位置的 `snap_step`——把 0.5 个世界单位
        // 当成 0.5° 用不叫吸附。
        let raw_angle = (|| {
            // 优先按"指针绕轴心扫过的角"算（与旋转环同一圆心）。屏幕 Y 向下，取反后
            // 逆时针为正，与文档里的 rotation 同向。
            let from = drag.start - drag.pivot_panel;
            let to = pos - drag.pivot_panel;
            if from.length() < 1.0 || to.length() < 1.0 {
                // 退化：从轴心本身起拖（或指针压在轴心上）时角度无定义，退回水平增量。
                return (delta.x * 0.5).to_radians();
            }
            let start_angle = (-from.y).atan2(from.x);
            let current_angle = (-to.y).atan2(to.x);
            let mut sweep = current_angle - start_angle;
            // 归一化到 (-π, π]：跨过 ±180° 时不能突然倒转一整圈。
            while sweep > std::f32::consts::PI {
                sweep -= std::f32::consts::TAU;
            }
            while sweep <= -std::f32::consts::PI {
                sweep += std::f32::consts::TAU;
            }
            sweep
        })();
        let angle =
            crate::gizmo::snap_angle(raw_angle, self.snap_enabled.then_some(self.snap_angle_step));
        // 缩放因子沿**手柄轴**投影：X 手柄往右变大、Y 手柄往上变大，另一根轴不参与。
        let factor = match drag.axis {
            Some(GizmoAxis::X) => crate::gizmo::scale_factor(delta, egui::vec2(1.0, 0.0)),
            Some(GizmoAxis::Y) => crate::gizmo::scale_factor(delta, egui::vec2(0.0, -1.0)),
            _ => crate::gizmo::scale_factor(delta, egui::vec2(1.0, 0.0)),
        };
        for id in &drag.ids {
            // UI 组件拖拽：只预览 UiLayout offsets，不写 Transform。
            if let Some(ui) = drag.ui_initial.get(id) {
                let per_axis = egui::vec2(self.scene_zoom / scale, self.scene_zoom / scale);
                preview_ui.insert(
                    *id,
                    [
                        ui.offsets[0] + delta.x / per_axis.x,
                        ui.offsets[1] + delta.y / per_axis.y,
                        ui.offsets[2] + delta.x / per_axis.x,
                        ui.offsets[3] + delta.y / per_axis.y,
                    ],
                );
                continue;
            }
            let initial = drag.initial[id];
            let next = scene_drag_transform(
                initial,
                pivot,
                delta,
                self.scene_tool(),
                self.snap_enabled,
                self.snap_step,
                scale,
                self.scene_zoom,
                angle,
                factor,
                drag.axis,
            );
            preview.insert(*id, next);
        }
        self.scene_state.preview = preview;
        self.scene_state.preview_ui = preview_ui;
        // 拖动中只把预览写入运行时 ECS，避免每帧重建 Lua/ECS；松手时由
        // finish_scene_drag 事务化写入文档，生成单条 Undo + 单次保存。
        self.apply_drag_preview_to_runtime();
    }

    /// 指针释放：提交拖动（一条 Undo）并让状态机回到 Idle。
    pub(crate) fn scene_pointer_up(&mut self, pos: egui::Pos2) -> ToolPhase {
        self.finish_scene_drag();
        self.scene_state.drag = None;
        self.interaction.handle(InteractionEvent::PointerUp {
            pos: [pos.x, pos.y],
        });
        self.interaction.phase()
    }

    /// M27-02（缺项 3）：绘制 2D 旋转工具的**圆环 + 朝向把手**。
    ///
    /// 圆心不是另挑的一个参考点，而是这一趟拖拽**真实的转轴**（[`scene_drag_pivot`]：
    /// `Pivot` = 主选实体自身，`Center` = 拖动集合的均值），所以切换轴心模式时环会跟着
    /// 挪动，用户看到的圆心就是角度绕着转的那个点。转角本身也按**指针绕这个圆心扫过的角**
    /// 计算（见 [`Self::scene_pointer_drag_apply`]）——环、朝向把手与实际旋转三者同源；
    /// 此前只有环画在轴心上，转角却是"水平位移 × 0.5°/点"，绕圈拖和横拖给出两套结果。
    pub(crate) fn draw_scene_2d_rotation_ring(
        &self,
        painter: &egui::Painter,
        rect: egui::Rect,
        pixels_per_point: f32,
        entities: &[SceneBoxedEntity],
    ) {
        // 空闲时环跟着当前选中集合走；拖动中必须用**拖拽初始**变换——预览后的位置会绕
        // 圆心公转，用预览值算圆心会让环自己转着跑。
        let idle: std::collections::BTreeMap<SceneEntityId, TransformFields> =
            if self.scene_state.drag.is_none() {
                entities
                    .iter()
                    .filter(|entity| {
                        self.selection.contains(entity.id)
                            && !self.scene_state.locked.contains(&entity.id)
                    })
                    .map(|entity| (entity.id, entity.transform))
                    .collect()
            } else {
                std::collections::BTreeMap::new()
            };
        let initial: &std::collections::BTreeMap<SceneEntityId, TransformFields> =
            match &self.scene_state.drag {
                Some(drag) => &drag.initial,
                None => &idle,
            };
        if initial.is_empty() {
            return;
        }
        let (px, py) = scene_drag_pivot(self.gizmo_pivot, self.selection.primary(), initial);
        let center = design_to_panel_pos(
            rect,
            self.scene_state.pan,
            self.scene_zoom,
            pixels_per_point,
            self.game_camera_center_egui(),
            self.preview_resolution,
            egui::pos2(px, py),
        );
        let radius = entities
            .iter()
            .filter(|entity| initial.contains_key(&entity.id))
            .map(|entity| (entity.center - center).length() + entity.size.length() * 0.5)
            .fold(28.0_f32, f32::max);
        let color = egui::Color32::from_rgb(230, 160, 60);
        painter.circle_stroke(center, radius, egui::Stroke::new(2.0_f32, color));
        let knob = self
            .selection
            .primary()
            .and_then(|id| entities.iter().find(|entity| entity.id == id))
            .or_else(|| {
                entities
                    .iter()
                    .find(|entity| initial.contains_key(&entity.id))
            });
        if let Some(knob) = knob {
            // 设计分辨率 y 向上、面板 y 向下，所以屏幕角取负。
            let theta = knob.transform.rotation.to_radians();
            let point = center + egui::vec2(theta.cos(), -theta.sin()) * radius;
            painter.line_segment([center, point], egui::Stroke::new(1.0_f32, color));
            painter.circle_filled(point, 5.0, color);
        }
    }

    /// M27-02（缺项 7）：在指针旁绘制本次拖动的即时数值（位置 / 角度 / 缩放）。
    ///
    /// 只读**已生效**的包围框变换（`collect_scene_2d_entities` 已经把 in-flight 预览叠加
    /// 进去了），所以浮标和画面上的框永远一致；差值相对拖拽初值，与 Inspector 里的绝对值
    /// 互补——这里回答的是"我刚才转了多少度"。
    pub(crate) fn draw_scene_2d_drag_readout(
        &self,
        painter: &egui::Painter,
        pointer: egui::Pos2,
        entities: &[SceneBoxedEntity],
    ) {
        let Some(drag) = self.scene_state.drag.as_ref() else {
            return;
        };
        let Some(primary) = self.selection.primary() else {
            return;
        };
        // 主选实体不在这一趟拖拽集合里（按下空白后框选到别的实体）→ 没有差值可报。
        let Some(initial) = drag.initial.get(&primary) else {
            return;
        };
        let Some(entity) = entities.iter().find(|entity| entity.id == primary) else {
            return;
        };
        let current = entity.transform;
        let text = crate::gizmo::readout_2d(
            self.scene_tool(),
            (current.position_x, current.position_y),
            current.rotation - initial.rotation,
            (current.scale_x, current.scale_y),
        );
        if text.is_empty() {
            return;
        }
        painter.text(
            pointer + egui::vec2(14.0, 14.0),
            egui::Align2::LEFT_TOP,
            text,
            egui::FontId::proportional(13.0),
            egui::Color32::from_rgb(240, 220, 120),
        );
    }
}
