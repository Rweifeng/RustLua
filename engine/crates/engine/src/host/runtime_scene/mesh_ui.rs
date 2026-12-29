//! 屏幕 UI 与场景 UI：点击目标收集、UI 布局解析与 `push_ui_*` / `push_scene_ui` 顶点构建
//! （WP12 阶段 3b 从 `mod.rs` 原样搬出）。
//!
//! `compute_click_targets` 与 `text_hit_rect` 跟着进来：点击矩形与绘制矩形必须同源，
//! 分开两个模块就成了"同一事实两处算"（计划 §2.2 的那类病）。

use std::collections::BTreeMap;

use rustlua_camera::camera::{OrthoTerms, Viewport};
use rustlua_ecs::entity::EntityId;
use rustlua_ecs::transform::Transform;
use rustlua_render::frame::{
    ATLAS_TEXTURE_PATH, FONT_ATLAS_TEXTURE_PATH, OverlayVertex, SceneDraw, VectorGlyphSnapshot,
    VectorSegmentSnapshot, VectorTextVertex as FrameVectorTextVertex,
};
use rustlua_render::layer::RenderLayer;
use rustlua_render::sprite::Sprite;
use rustlua_render::text::TextMesh;
use rustlua_ui::ui::{
    DynamicUiImage, UiImage, UiRenderLayer, UiText, nine_slice_cells_with_dest, resolve_ui_rect,
    ui_text_effective_scale,
};
use rustlua_ui::ui_events::{UiClickTarget, UiEvents};
use rustlua_ui::ui_interaction::UiRect as ClipRect;
use rustlua_ui::ui_layout::UiRect;
use rustlua_ui::ui_scene_layout::resolve_scene_ui_layout;
use rustlua_ui::ui_states::{ButtonStateSet, ButtonVisualState};

use super::{RuntimeScene, nine_slice_quad, screen_rect_ndc, text, text_to_ndc};
use crate::host::runtime_scene::camera::sprite_screen_rect;

/// 命中所需的一份实体数据（屏幕像素）。
///
/// 点击目标与运行时交互树都从这里派生：矩形只算一次，"画在哪、点在哪、hover
/// 在哪"因此不会分叉。`button_states` 只用于交互树（禁用/状态贴图），旧点击
/// 路径不读它。
pub(super) struct UiHitData {
    pub slot: u64,
    pub name: String,
    /// 屏幕空间（已含滚动位移、已按视口收窄）：旧点击路径与命中读数用。
    pub rect: ([f32; 2], [f32; 2]),
    /// 内容空间（滚动位移已扣回、未按视口收窄）：交互树自己按 `UiScroll` 平移，
    /// 若把屏幕空间矩形再喂给它就会平移两遍。
    pub tree_rect: ([f32; 2], [f32; 2]),
    pub events: Option<UiEvents>,
    pub button_states: Option<ButtonStateSet>,
    /// M80-02: rectangular clip container. Included even without events so the
    /// interaction tree can clip its subtree's hit testing.
    pub mask: Option<rustlua_ui::ui_mask::Mask>,
    /// M80-02: subtree alpha / raycast switches.
    pub canvas_group: Option<rustlua_ui::ui_canvas_group::CanvasGroup>,
    /// M80-04: value control (`Toggle`/`Slider`/`Scrollbar`). Controls join the
    /// interaction tree even without `UiEvents` so they can receive pointer and
    /// keyboard input; `Progress` is read-only and deliberately absent.
    pub control: bool,
}

/// `RenderLayer::ScreenUI` 桶内的一个动态 UI 条目（G06 显式子序）。
///
/// 按 `(layer, kind_rank, order)` 排序；`kind_rank` 保留旧版五层顺序
/// `panel → image → grid → bar → text`，因此全部 `layer=0` 时与历史画面逐字一致。
#[derive(Clone)]
enum DynamicUiItem {
    Panel(rustlua_ui::ui::UiPanel),
    Image(DynamicUiImage),
    Grid(rustlua_ui::ui::UiGrid),
    Bar(rustlua_ui::ui_state::UiBar),
    Text(rustlua_ui::ui_state::UiText),
}

/// 统一发射趟的可变输出集合。
struct DynamicUiEmit<'a> {
    vertices: &'a mut Vec<OverlayVertex>,
    draws: &'a mut Vec<SceneDraw>,
    vector_vertices: &'a mut Vec<FrameVectorTextVertex>,
    vector_glyphs: &'a mut Vec<VectorGlyphSnapshot>,
    vector_segments: &'a mut Vec<VectorSegmentSnapshot>,
    width: u32,
    height: u32,
    input: &'a super::FrameExtractInput,
}

impl RuntimeScene {
    /// 收集当前所有可交互实体（带 `UiEvents` 或 `ButtonStates`）。
    ///
    /// Image/Text 用 UI 解析（viewport=实际渲染尺寸、reference=设计分辨率），
    /// Sprite 用相机投影到屏幕。无名实体没有 Lua 目标名，直接跳过。
    pub(super) fn ui_hit_data(&mut self) -> Vec<UiHitData> {
        let viewport = Viewport {
            width: self.viewport_width.max(1) as f32,
            height: self.viewport_height.max(1) as f32,
        };
        let viewport_arr = [viewport.width, viewport.height];
        self.ensure_scene_ui_layout(viewport_arr);
        type HitComponents = (
            Option<UiImage>,
            Option<UiText>,
            Option<(Sprite, Transform)>,
            Option<UiEvents>,
            Option<ButtonStateSet>,
            Option<rustlua_ui::ui_scroll_view::ScrollView>,
            Option<rustlua_ui::ui_mask::Mask>,
            Option<rustlua_ui::ui_canvas_group::CanvasGroup>,
            bool,
        );
        let mut ids = self.script.with_world(|world| {
            let mut ids = world.entities_with::<UiEvents>();
            for id in world.entities_with::<ButtonStateSet>() {
                if !ids.contains(&id) {
                    ids.push(id);
                }
            }
            // M76-02：滚动容器即使没有事件也要进树——滚轮要先命中它。
            for id in world.entities_with::<rustlua_ui::ui_scroll_view::ScrollView>() {
                if !ids.contains(&id) {
                    ids.push(id);
                }
            }
            // M80-02：纯裁剪/分组节点即使没有事件也要进树——它们不改自己的命中，
            // 但要作用在子孙上（裁剪命中、禁用、射线穿透）。
            for id in world.entities_with::<rustlua_ui::ui_mask::Mask>() {
                if !ids.contains(&id) {
                    ids.push(id);
                }
            }
            for id in world.entities_with::<rustlua_ui::ui_canvas_group::CanvasGroup>() {
                if !ids.contains(&id) {
                    ids.push(id);
                }
            }
            // M80-04：值控件即使没有事件也要进树——指针/键盘要能改它们。
            for id in world.entities_with::<rustlua_ui::ui_toggle::Toggle>() {
                if !ids.contains(&id) {
                    ids.push(id);
                }
            }
            for id in world.entities_with::<rustlua_ui::ui_slider::Slider>() {
                if !ids.contains(&id) {
                    ids.push(id);
                }
            }
            for id in world.entities_with::<rustlua_ui::ui_scrollbar::ScrollBar>() {
                if !ids.contains(&id) {
                    ids.push(id);
                }
            }
            ids
        });
        // 体素槽位序 = 绘制序：排序让交互树的可绘制顺序与 `entities_with` 的存储序无关。
        ids.sort_by_key(|id| id.index());
        let entities: Vec<(EntityId, HitComponents)> = self.script.with_world(|world| {
            ids.into_iter()
                .map(|id| {
                    let image = world.get::<UiImage>(id).ok().flatten().cloned();
                    let text = world.get::<UiText>(id).ok().flatten().cloned();
                    let sprite = world.get::<Sprite>(id).ok().flatten().cloned();
                    let transform = world.get::<Transform>(id).ok().flatten().cloned();
                    let events = world.get::<UiEvents>(id).ok().flatten().cloned();
                    let states = world.get::<ButtonStateSet>(id).ok().flatten().cloned();
                    let scroll = world
                        .get::<rustlua_ui::ui_scroll_view::ScrollView>(id)
                        .ok()
                        .flatten()
                        .copied();
                    let mask = world
                        .get::<rustlua_ui::ui_mask::Mask>(id)
                        .ok()
                        .flatten()
                        .copied();
                    let group = world
                        .get::<rustlua_ui::ui_canvas_group::CanvasGroup>(id)
                        .ok()
                        .flatten()
                        .copied();
                    // M80-04：值控件（Progress 只读，不进树）。
                    let control = world
                        .get::<rustlua_ui::ui_toggle::Toggle>(id)
                        .ok()
                        .flatten()
                        .is_some()
                        || world
                            .get::<rustlua_ui::ui_slider::Slider>(id)
                            .ok()
                            .flatten()
                            .is_some()
                        || world
                            .get::<rustlua_ui::ui_scrollbar::ScrollBar>(id)
                            .ok()
                            .flatten()
                            .is_some();
                    (
                        id,
                        (
                            image,
                            text,
                            sprite.zip(transform),
                            events,
                            states,
                            scroll,
                            mask,
                            group,
                            control,
                        ),
                    )
                })
                .collect()
        });
        let camera = OrthoTerms::new(self.camera, viewport).ok();
        entities
            .into_iter()
            .filter_map(
                |(
                    id,
                    (
                        image,
                        text,
                        sprite,
                        events,
                        button_states,
                        _scroll,
                        mask,
                        canvas_group,
                        control,
                    ),
                )| {
                    let name = self.script.entity_name(id)?;
                    let slot = id.index() as u64;
                    // M76-02：`image.visible=false` 的绑定目标既不可见也不可点（与绘制同源）。
                    if image.is_some() && self.ui_binding_hidden_images.contains(&name) {
                        return None;
                    }
                    let rect: ([f32; 2], [f32; 2]) = if image.is_some() {
                        let layout_rect = self.scene_ui_layout_rect(id, viewport_arr)?;
                        (
                            [layout_rect.x, layout_rect.y],
                            [layout_rect.w, layout_rect.h],
                        )
                    } else if let Some(text) = text {
                        let layout_rect = self.scene_ui_layout_rect(id, viewport_arr)?;
                        self.text_hit_rect(&layout_rect, &text)?
                    } else if let Some((sprite, transform)) = sprite {
                        sprite_screen_rect(&sprite, &transform, camera?)?
                    } else {
                        // 只有 `ButtonStates`/`ScrollView` 的实体仍然按布局矩形参与命中
                        // （禁用态要挡住自己的悬停；滚动容器要接住滚轮）。
                        let layout_rect = self.scene_ui_layout_rect(id, viewport_arr)?;
                        (
                            [layout_rect.x, layout_rect.y],
                            [layout_rect.w, layout_rect.h],
                        )
                    };
                    // 交互树的矩形在内容空间（扣回滚动位移）：树自己会按 `UiScroll` 平移。
                    let shift = self
                        .ui_scroll_shifts
                        .get(&slot)
                        .copied()
                        .unwrap_or([0.0, 0.0]);
                    let tree_rect = ([rect.0[0] - shift[0], rect.0[1] - shift[1]], rect.1);
                    // M76-02：滚动视口外/部分在外的命中框收窄到裁剪矩形；完全在外就不进树。
                    let rect = match self.ui_clip_rects.get(&slot) {
                        Some(clip) => {
                            let hit = ClipRect::new(rect.0[0], rect.0[1], rect.1[0], rect.1[1]);
                            let visible = clip.intersect(hit)?;
                            ([visible.x, visible.y], [visible.w, visible.h])
                        }
                        None => rect,
                    };
                    Some(UiHitData {
                        slot,
                        name,
                        rect,
                        tree_rect,
                        events,
                        button_states,
                        mask,
                        canvas_group,
                        control,
                    })
                },
            )
            .collect()
    }

    /// 从命中数据派生旧点击目标（只保留带 `UiEvents` 的实体）。
    pub(super) fn click_targets_from(data: &[UiHitData]) -> Vec<UiClickTarget> {
        data.iter()
            .filter_map(|item| {
                let events = item.events.as_ref()?;
                Some(UiClickTarget {
                    name: item.name.clone(),
                    origin: item.rect.0,
                    size: item.rect.1,
                    functions: events.click_functions(),
                })
            })
            .collect()
    }

    /// 计算当前所有 `UiEvents` 实体的命中目标（屏幕像素）。
    ///
    /// Image/Text 用 UI 解析（viewport=实际渲染尺寸、reference=设计分辨率），
    /// Sprite 用相机投影到屏幕；供 `process_ui_clicks` 点选分发。
    pub(super) fn compute_click_targets(&mut self) -> Vec<UiClickTarget> {
        let data = self.ui_hit_data();
        Self::click_targets_from(&data)
    }

    /// 文本 hit 矩形：与编辑器 UI 包围框同款——resolve 出网格原点，度量字形
    /// bbox，返回 `(glyph_origin, glyph_size)`（屏幕像素）。
    fn text_hit_rect(
        &mut self,
        layout_rect: &UiRect,
        text: &UiText,
    ) -> Option<([f32; 2], [f32; 2])> {
        let box_size = text.box_size([layout_rect.w, layout_rect.h]);
        // 对齐/截断后的字形会离开左上角，逐字形 bbox 不再覆盖整个可点区域；
        // 这种情况下与 Unity 一样用布局矩形本身做命中框。
        if box_size.is_some() && text.fills_layout_box() {
            return Some((
                [layout_rect.x, layout_rect.y],
                [layout_rect.w, layout_rect.h],
            ));
        }
        let (_, glyph_bounds) = self.measure_scene_ui_text_in(text, box_size);
        let origin = [layout_rect.x, layout_rect.y];
        let glyph_origin = [origin[0] + glyph_bounds[0], origin[1] + glyph_bounds[1]];
        let glyph_size = [
            (glyph_bounds[2] - glyph_bounds[0]).max(0.0),
            (glyph_bounds[3] - glyph_bounds[1]).max(0.0),
        ];
        Some((glyph_origin, glyph_size))
    }

    /// E16：实体带 `UiLayout` 组件时，其四边 Anchor+Offset 布局优先于
    /// Text/Image 的内联位置数据。把解析矩形回写为 Screen/[0,0] 内联值即可
    /// 复用既有渲染路径——视觉属性（纹理/颜色/文本）仍来自原组件。
    /// 交互树当前视觉状态对应的贴图覆盖（未启用交互 / 无覆盖时保留作者贴图）。
    ///
    /// 状态按实体名查：交互树的 key 就是名字，渲染侧没有 tree 下标。
    fn state_texture(&self, id: EntityId, base: &str, states: Option<&ButtonStateSet>) -> String {
        let Some(states) = states else {
            return base.to_owned();
        };
        let Some(name) = self.script.entity_name(id) else {
            return base.to_owned();
        };
        let Some(state) = self.ui_visual_states.get(&name).copied() else {
            return base.to_owned();
        };
        if state == ButtonVisualState::Normal {
            return base.to_owned();
        }
        states.texture(state).unwrap_or(base).to_owned()
    }

    /// 状态底色（M80-07）：过渡进行中读驱动算出的当前显示色，否则立刻取目标状态的色。
    ///
    /// 与 [`Self::state_texture`] 同样按实体名查——贴图覆盖是"换一张图"，底色覆盖是
    /// "改这块四边形的颜色"，两者共用 `ButtonStates` 组件，没有过渡配置时逐字节不变。
    fn state_color(
        &self,
        id: EntityId,
        base: [f32; 4],
        states: Option<&ButtonStateSet>,
    ) -> [f32; 4] {
        let Some(states) = states else {
            return base;
        };
        let Some(name) = self.script.entity_name(id) else {
            return base;
        };
        if let Some(tint) = self.ui_state_transitions.tint_of(&name) {
            return tint.resolve(base);
        }
        let Some(state) = self.ui_visual_states.get(&name).copied() else {
            return base;
        };
        states.tint(state).resolve(base)
    }

    fn scene_ui_layout_rect(&self, id: EntityId, _viewport: [f32; 2]) -> Option<UiRect> {
        self.ui_layout_rects
            .get(&(id.index() as u64))
            .map(|node| node.rect)
    }

    pub(super) fn ensure_scene_ui_layout(&mut self, viewport: [f32; 2]) {
        self.sync_prefab_ui_nodes();
        // M76-07：虚拟列表行池 reconcile 的固定插入点是 sync 之后、解算之前——
        // 行实体要在本帧布局解算**前**进世界与 `ui_scene_nodes`，解算按窗口行出矩形，
        // 绘制/命中/交互树读到的都是"本帧窗口"的行。
        self.reconcile_virtual_lists(viewport);
        let (mut resolved, _) = resolve_scene_ui_layout(&self.ui_scene_nodes, viewport);
        // The resolver also gives non-layout roots a preferred-size rect at the
        // origin. That default is for hierarchy traversal; only authored layouts
        // or container placements may override it. Masks and groups are kept
        // because they carry clipping / raycast semantics for their subtree even
        // when they draw nothing themselves.
        resolved.retain(|id, resolved| {
            resolved.container_controlled
                || self.ui_scene_nodes.get(id).is_some_and(|node| {
                    node.layout.is_some() || node.mask.is_some() || node.canvas_group.is_some()
                })
        });
        // M80-04：控件按当前值改写填充/滑块/勾选子节点矩形。必须在滚动平移之前：
        // 改写结果是**内容空间**的，滚动位移要再叠在它上面。
        self.apply_control_layout(&mut resolved);
        // M76-02：滚动偏移在布局之后应用，命中/绘制/交互树都读同一份结果。
        self.apply_scroll_layout(&mut resolved);
        self.ui_layout_rects = resolved;
    }

    /// 把脚本侧运行期 spawn 的 UI 预设节点并进 `ui_scene_nodes`（键 = 活实体槽位号）。
    ///
    /// 并表发生在**解算之前**：矩形、文本 pivot、点击命中框三条读路径都查这张表，
    /// 分两处维护就等于"画的位置和点中的位置可以不一样"。
    ///
    /// 节点计算住在宿主（`UiSceneNode` 是 UI 域类型，脚本层已对 UI 域零引用）：脚本层只
    /// 维护事实源（实例登记表 + 组件串 + 隐藏子树根）与修订号，**修订号变了**才拉一次
    /// 中立视图用 UI 域的 builder 重建整张表——未变时**一次 clone 都不做**（原写法是每帧
    /// 整表 clone 再 `==`，那份拷贝每帧都付，`docs/60` §10.3 第 2 条）。
    ///
    /// 槽位被复用（场景 UI 实体先被 `entity.destroy`、随后 spawn 落进同一个槽）时 spawn 的节点
    /// 覆盖旧的：**旧节点本来就是死实体的**，despawn 后该槽此后没有活实体，移除不会带走仍在世的东西。
    pub(super) fn sync_prefab_ui_nodes(&mut self) {
        let revision = self.script.prefab_ui_layout_revision();
        if revision == self.applied_prefab_ui_revision {
            return;
        }
        let instances = self.script.prefab_ui_layout_sources();
        let mut spawned: BTreeMap<u64, rustlua_ui::ui_scene_layout::UiSceneNode> = BTreeMap::new();
        for instance in &instances {
            // 隐藏是**子树**语义：根记进 `hidden` 的整棵子树一个节点都不建（宿主拿不到
            // 矩形就既不画也不产点击目标），沿父链展开与"先藏父再显子"的顺序无关。
            let parents: BTreeMap<u64, Option<u64>> = instance
                .sources
                .iter()
                .map(|source| (source.key, source.parent))
                .collect();
            let visible = instance.sources.iter().filter(|source| {
                let mut current = Some(source.key);
                // 深度上限是防御性兜底：parent 边在 `.prefab` 校验时已成树。
                for _ in 0..=instance.sources.len() {
                    let Some(node) = current else {
                        return true;
                    };
                    if instance.hidden.contains(&node) {
                        return false;
                    }
                    current = parents.get(&node).copied().flatten();
                }
                true
            });
            let nodes = rustlua_ui::ui_scene_layout::build_ui_scene_nodes_with_intrinsic(
                visible.map(|source| rustlua_ui::ui_scene_layout::UiSceneNodeSource {
                    key: source.key,
                    parent: source.parent,
                    components: &source.components,
                }),
                &mut |text, scale| {
                    rustlua_render::text::measure_builtin_text(text, scale).map(|(size, _)| size)
                },
            );
            spawned.extend(nodes);
        }
        for key in self.applied_prefab_ui_nodes.keys() {
            // M76-07：行实体与预设 spawn 共用世界槽位空间。预设实体销毁后、槽位被虚拟行
            // 复用时，旧预设键对应的正是**活着的行实体**——摘键会误删行节点。行槽位有专属
            // 登记（`ui_virtual_row_slots`），跳过它们，行的生死由 reconcile 自己管理。
            if self.ui_virtual_row_slots.contains(key) {
                continue;
            }
            self.ui_scene_nodes.remove(key);
        }
        for (key, node) in &spawned {
            self.ui_scene_nodes.insert(*key, node.clone());
        }
        self.ui_layout_rects.clear();
        self.applied_prefab_ui_nodes = spawned;
        self.applied_prefab_ui_revision = revision;
    }

    /// 动态 UI 的显式层级排序趟：不新增 pass，draw 按 `ui.render_layer` 落
    /// `RenderLayer::{WorldUI, ScreenUI}`，桶内子序由 `(layer, kind_rank, order)` 决定。
    #[allow(clippy::too_many_arguments)]
    pub(super) fn push_dynamic_ui(
        &mut self,
        vertices: &mut Vec<OverlayVertex>,
        draws: &mut Vec<SceneDraw>,
        vector_vertices: &mut Vec<FrameVectorTextVertex>,
        vector_glyphs: &mut Vec<VectorGlyphSnapshot>,
        vector_segments: &mut Vec<VectorSegmentSnapshot>,
        width: u32,
        height: u32,
        input: &super::FrameExtractInput,
    ) -> anyhow::Result<()> {
        let mut items = Vec::new();
        self.with_dynamic_ui(|panels, images, grids| {
            items.extend(
                panels
                    .values()
                    .filter(|panel| panel.visible)
                    .cloned()
                    .map(DynamicUiItem::Panel),
            );
            items.extend(images.values().cloned().map(DynamicUiItem::Image));
            items.extend(grids.values().cloned().map(DynamicUiItem::Grid));
        });
        self.with_ui(|texts, bars| {
            items.extend(bars.values().copied().map(DynamicUiItem::Bar));
            items.extend(
                texts
                    .values()
                    .filter(|text| text.visible)
                    .cloned()
                    .map(DynamicUiItem::Text),
            );
        });
        // `sort_by_key` 稳定：同 key 沿用 BTreeMap 的 id 字典序，兼容旧画面。
        items.sort_by_key(|item| {
            let (layer, order) = match item {
                DynamicUiItem::Panel(v) => (v.placement.layer, v.placement.order),
                DynamicUiItem::Image(v) => (v.placement.layer, v.placement.order),
                DynamicUiItem::Grid(v) => (v.placement.layer, v.placement.order),
                DynamicUiItem::Bar(v) => (v.placement.layer, v.placement.order),
                DynamicUiItem::Text(v) => (v.placement.layer, v.placement.order),
            };
            let kind_rank = match item {
                DynamicUiItem::Panel(_) => 0,
                DynamicUiItem::Image(_) => 1,
                DynamicUiItem::Grid(_) => 2,
                DynamicUiItem::Bar(_) => 3,
                DynamicUiItem::Text(_) => 4,
            };
            (layer, kind_rank, order)
        });
        let mut emit = DynamicUiEmit {
            vertices,
            draws,
            vector_vertices,
            vector_glyphs,
            vector_segments,
            width,
            height,
            input,
        };
        for item in items {
            let ui_layer = match &item {
                DynamicUiItem::Panel(v) => v.placement.render_layer,
                DynamicUiItem::Image(v) => v.placement.render_layer,
                DynamicUiItem::Grid(v) => v.placement.render_layer,
                DynamicUiItem::Bar(v) => v.placement.render_layer,
                DynamicUiItem::Text(v) => v.placement.render_layer,
            };
            let layer = match ui_layer {
                UiRenderLayer::WorldUI => RenderLayer::WorldUI,
                UiRenderLayer::ScreenUI => RenderLayer::ScreenUI,
            };
            // G09：一个 item 可能产生多条 draw（九宫格 / 网格图标 / SDF 文本），统一在
            // 发射后回填层，保证同 item 同层，且不必把层参数穿进每个 emit_* 函数。
            // 桶间顺序由渲染器按 `RenderLayer` 分桶保证，桶内仍是上面的排序结果。
            let before = emit.draws.len();
            self.emit_dynamic_ui_item(item, &mut emit)?;
            for draw in &mut emit.draws[before..] {
                draw.render_layer = layer;
            }
        }
        Ok(())
    }

    fn emit_dynamic_ui_item(
        &mut self,
        item: DynamicUiItem,
        emit: &mut DynamicUiEmit<'_>,
    ) -> anyhow::Result<()> {
        match item {
            DynamicUiItem::Panel(panel) => {
                self.emit_ui_panel(
                    &panel,
                    emit.vertices,
                    emit.draws,
                    emit.width,
                    emit.height,
                    emit.input,
                );
            }
            DynamicUiItem::Image(image) => {
                self.emit_ui_image(&image, emit)?;
            }
            DynamicUiItem::Grid(grid) => {
                self.emit_ui_grid(&grid, emit)?;
            }
            DynamicUiItem::Bar(bar) => {
                self.emit_ui_bar(
                    &bar,
                    emit.vertices,
                    emit.draws,
                    emit.width,
                    emit.height,
                    emit.input.ui_reference,
                );
            }
            DynamicUiItem::Text(text) => {
                self.emit_ui_text(&text, emit)?;
            }
        }
        Ok(())
    }

    /// Appends Lua-created `ui.panel` quads using the white texture（单测兼容入口）。
    #[cfg(test)]
    pub(super) fn push_ui_panels(
        &mut self,
        vertices: &mut Vec<OverlayVertex>,
        draws: &mut Vec<SceneDraw>,
        width: u32,
        height: u32,
        input: &super::FrameExtractInput,
    ) -> anyhow::Result<()> {
        let panels = self.with_dynamic_ui(|panels, _, _| panels.clone());
        for panel in panels.values().filter(|panel| panel.visible) {
            self.emit_ui_panel(panel, vertices, draws, width, height, input);
        }
        Ok(())
    }

    fn emit_ui_panel(
        &self,
        panel: &rustlua_ui::ui::UiPanel,
        vertices: &mut Vec<OverlayVertex>,
        draws: &mut Vec<SceneDraw>,
        width: u32,
        height: u32,
        input: &super::FrameExtractInput,
    ) {
        let (origin, size) = resolve_ui_rect(
            panel.position,
            panel.size,
            panel.placement.space,
            panel.placement.anchor,
            [width.max(1) as f32, height.max(1) as f32],
            input.ui_reference,
        );
        let start = vertices.len() as u32;
        if panel.shape == 1 {
            // 圆形（`ui.circle`）：2D 管线拓扑是 triangle list（矩形 6 顶点），圆必须同样
            // 展开成三角列表——每段写 (圆心, 环[i], 环[i+1])。三角扇顶点序（圆心 + 一圈
            // 环）在 triangle list 下会被切成碎三角形：一个楔形 + 沿圆周的一串细片，
            // 画面上就是"轮廓圆 + 跨圆交叉细三角"的伪影（虚拟摇杆/按钮实测踩中）。
            let sw = width.max(1) as f32;
            let sh = height.max(1) as f32;
            let cx = origin[0] + size[0] / 2.0;
            let cy = origin[1] + size[1] / 2.0;
            let r = size[0].min(size[1]) / 2.0;
            let to_ndc = |x: f32, y: f32| -> [f32; 2] { [x / sw * 2.0 - 1.0, 1.0 - y / sh * 2.0] };
            let v = |x: f32, y: f32| OverlayVertex {
                position: to_ndc(x, y),
                uv: [0.0, 0.0],
                color: panel.color,
                sdf: 0,
                depth: 0.0,
            };
            const SEGMENTS: usize = 32;
            let center = v(cx, cy);
            for i in 0..SEGMENTS {
                let a0 = i as f32 / SEGMENTS as f32 * std::f32::consts::PI * 2.0;
                let a1 = (i + 1) as f32 / SEGMENTS as f32 * std::f32::consts::PI * 2.0;
                vertices.push(center);
                vertices.push(v(cx + a0.cos() * r, cy + a0.sin() * r));
                vertices.push(v(cx + a1.cos() * r, cy + a1.sin() * r));
            }
        } else {
            vertices.extend(screen_rect_ndc(
                origin[0],
                origin[1],
                size[0],
                size[1],
                panel.color,
                width,
                height,
            ));
        }
        draws.push(SceneDraw {
            texture: 0, // white
            start,
            count: vertices.len() as u32 - start,
            sdf: false,
            bitmap: false,
            vector: false,
            render_layer: RenderLayer::ScreenUI,
        });
    }

    fn emit_ui_image(
        &mut self,
        image: &DynamicUiImage,
        emit: &mut DynamicUiEmit<'_>,
    ) -> anyhow::Result<()> {
        self.push_image_quad(
            emit.vertices,
            emit.draws,
            emit.width,
            emit.height,
            image,
            None,
            emit.input.ui_reference,
        )
    }

    /// Appends Lua-created `ui.grid` cells and their item icon textures.
    fn emit_ui_grid(
        &mut self,
        grid: &rustlua_ui::ui::UiGrid,
        emit: &mut DynamicUiEmit<'_>,
    ) -> anyhow::Result<()> {
        let (origin, total) = resolve_ui_rect(
            grid.position,
            grid.total_size(),
            grid.placement.space,
            grid.placement.anchor,
            [emit.width.max(1) as f32, emit.height.max(1) as f32],
            emit.input.ui_reference,
        );
        let start = emit.vertices.len() as u32;
        emit.vertices.extend(screen_rect_ndc(
            origin[0],
            origin[1],
            total[0],
            total[1],
            grid.background,
            emit.width,
            emit.height,
        ));
        emit.draws.push(SceneDraw {
            texture: 0,
            start,
            count: emit.vertices.len() as u32 - start,
            sdf: false,
            bitmap: false,
            vector: false,
            render_layer: RenderLayer::ScreenUI,
        });
        for index in 1..=grid.columns * grid.rows {
            let Some((cell_origin, cell_size)) = grid.cell_rect(
                index,
                [emit.width.max(1) as f32, emit.height.max(1) as f32],
                emit.input.ui_reference,
            ) else {
                continue;
            };
            let cell = grid.cells.get(index - 1).cloned().unwrap_or_default();
            let start = emit.vertices.len() as u32;
            emit.vertices.extend(screen_rect_ndc(
                cell_origin[0],
                cell_origin[1],
                cell_size[0],
                cell_size[1],
                cell.color,
                emit.width,
                emit.height,
            ));
            emit.draws.push(SceneDraw {
                texture: 0,
                start,
                count: emit.vertices.len() as u32 - start,
                sdf: false,
                bitmap: false,
                vector: false,
                render_layer: RenderLayer::ScreenUI,
            });
            if let Some(texture) = cell.texture {
                let image = DynamicUiImage {
                    texture,
                    position: cell_origin,
                    size: cell_size,
                    color: [cell.color[0], cell.color[1], cell.color[2]],
                    // 格子贴图这一层**一直**是不透明发射（`cell.color[3]` 只作用于同一格
                    // 先推的那块底色四边形）。这批只给实体层 `Image` 补 alpha，这里保持旧
                    // 画面，免得顺手改动背包格子的观感。
                    alpha: 1.0,
                    placement: rustlua_ui::ui::DynamicUiPlacement::default(),
                    nine_slice: None,
                    nine_slice_dest: None,
                };
                self.push_image_quad(
                    emit.vertices,
                    emit.draws,
                    emit.width,
                    emit.height,
                    &image,
                    None,
                    emit.input.ui_reference,
                )?;
            }
        }
        Ok(())
    }

    fn emit_ui_bar(
        &self,
        bar: &rustlua_ui::ui_state::UiBar,
        vertices: &mut Vec<OverlayVertex>,
        draws: &mut Vec<SceneDraw>,
        width: u32,
        height: u32,
        ui_reference: [f32; 2],
    ) {
        let (origin, size) = resolve_ui_rect(
            bar.position,
            bar.size,
            bar.placement.space,
            bar.placement.anchor,
            [width.max(1) as f32, height.max(1) as f32],
            ui_reference,
        );
        let start = vertices.len() as u32;
        let background = [0.12, 0.12, 0.15, 0.75];
        let fill_width = (size[0] * bar.ratio).max(0.0);
        vertices.extend_from_slice(&screen_rect_ndc(
            origin[0], origin[1], size[0], size[1], background, width, height,
        ));
        vertices.extend_from_slice(&screen_rect_ndc(
            origin[0], origin[1], fill_width, size[1], bar.color, width, height,
        ));
        let count = vertices.len() as u32 - start;
        draws.push(SceneDraw {
            texture: 0, // white
            start,
            count,
            sdf: false,
            bitmap: false,
            vector: false,
            render_layer: RenderLayer::ScreenUI,
        });
    }

    /// Appends screen-space text glyphs (SDF font atlas) as NDC quads. Shares
    /// `layout_text` with the scene-node UI Text component.
    #[allow(clippy::too_many_arguments)]
    fn emit_ui_text(
        &mut self,
        text: &rustlua_ui::ui_state::UiText,
        emit: &mut DynamicUiEmit<'_>,
    ) -> anyhow::Result<()> {
        let config = emit.input.text_config();
        let scale = text.font_size.map_or(text.scale, ui_text_effective_scale);
        let (mut position, _) = resolve_ui_rect(
            text.position,
            [0.0, 0.0],
            text.placement.space,
            text.placement.anchor,
            [emit.width.max(1) as f32, emit.height.max(1) as f32],
            emit.input.ui_reference,
        );
        // G05：用与渲染同一条后端判定顺序的 measure 平移起点；三条文字通道
        // （hinted / vector / SDF-位图）共享这一个 position，落点完全一致。
        let align_factor = match text.align {
            rustlua_ui::ui::TextAlign::Left => 0.0,
            rustlua_ui::ui::TextAlign::Center => 0.5,
            rustlua_ui::ui::TextAlign::Right => 1.0,
        };
        if align_factor > 0.0 {
            let width = self.measure_dynamic_ui_text(config, &text.text, scale);
            position[0] -= width * align_factor;
        }
        let content = text.text.clone();
        let use_hinted = self.should_render_hinted(config, None);
        if use_hinted {
            let style = rustlua_render::text::TextStyle {
                scale,
                color: [1.0, 1.0, 1.0, 1.0],
                ..Default::default()
            };
            match self.push_hinted_text_run_styled(
                config,
                emit.vertices,
                emit.draws,
                &content,
                position,
                style,
                None,
                emit.width,
                emit.height,
                RenderLayer::ScreenUI,
            ) {
                Ok(true) => return Ok(()),
                Ok(false) => {}
                Err(error) => {
                    tracing::warn!(
                        target: "render",
                        text = %content,
                        error = %error,
                        "[runtime] overlay hinted text layout failed, falling back"
                    );
                }
            }
        }
        let use_vector = self.should_render_vector(config, None, scale, content.chars().count());
        // 路径判定为 false 时**不能**调用 push_vector_text_run：顶点只要进了
        // vector_vertices 就会被矢量通道画出来，于是像素字体在同一帧里被点阵档
        // 与轮廓档各画一遍（双层字形互相错位），而日志一个字都没有。
        let vector_ok = use_vector
            && match self.push_vector_text_run(
                emit.vector_vertices,
                emit.vector_glyphs,
                emit.vector_segments,
                &content,
                position,
                scale,
                [1.0, 1.0, 1.0],
                None,
                emit.width,
                emit.height,
                1.0,
            ) {
                Ok(ok) => ok,
                Err(error) => {
                    tracing::warn!(
                        target: "render",
                        text = %content,
                        error = %error,
                        "[runtime] overlay text vector run error, falling back"
                    );
                    false
                }
            };
        if !use_vector || !vector_ok {
            let (mesh, is_sdf) =
                match self.layout_text(&content, position, scale, [1.0, 1.0, 1.0], 1.0) {
                    Ok(result) => result,
                    Err(error) => {
                        tracing::warn!(
                            target: "render",
                            text = %content,
                            error = %error,
                            "[runtime] overlay text layout failed, skipping"
                        );
                        return Ok(());
                    }
                };
            let is_bitmap = mesh.bitmap;
            let text_vertices = text_to_ndc(mesh, is_sdf, emit.width, emit.height);
            let font_key = if is_sdf {
                FONT_ATLAS_TEXTURE_PATH.to_owned()
            } else {
                ATLAS_TEXTURE_PATH.to_owned()
            };
            self.push_text_run(
                emit.vertices,
                emit.draws,
                text_vertices,
                text::TextRunKind {
                    sdf: is_sdf,
                    bitmap: is_bitmap,
                    font_key: &font_key,
                },
                RenderLayer::ScreenUI,
            );
        }
        Ok(())
    }

    /// 本帧真正进入图像装配趟的条目，以及被**可见性遮罩**拦下的条数（`view_filtered` 的口径）。
    ///
    /// 拆成独立方法只为让门数得到这一层：绘制趟会把视口外的条目写成零顶点，但在那之前
    /// 每条目已经付过一次组件克隆 + 贴图重定向/状态贴图查表。1000 项列表滚出视口的 993 项
    /// 过去每帧都走这条账，省掉的正是它（见 `scrolled_away_slots`）。
    pub(crate) fn scene_ui_image_candidates(
        &self,
        overlay_mask: u32,
    ) -> (Vec<(EntityId, UiImage, Option<ButtonStateSet>)>, usize) {
        // docs/54 §4.2：实体身份的 UI 吃 **overlay 视图**的可见遮罩；按名字注册的画布 UI
        // （面板/血条/网格）不是实体，因此不受遮罩影响。遮罩由提取输入传入。
        // M79：滚出视口的条目**在克隆之前**就摘掉。**不记进 `view_filtered`**——那个数的口径是
        // "被可见性遮罩拦下"，混进视口裁剪会让相机/遮罩那几条门读的不再是同一件事。
        let away = self.scrolled_away_slots();
        let mut filtered = 0usize;
        let images = self.script.with_world(|world| {
            let mut images = Vec::new();
            world.for_each::<UiImage>(|id, image| {
                // M76-07：行模板实体不画（只当克隆源）；模板无布局节点，跳过还能免去
                // 每帧的贴图查表与状态查名。
                if self
                    .ui_virtual_template_slots
                    .contains(&(id.index() as u64))
                {
                    return;
                }
                if away.contains(&(id.index() as u64)) {
                    return;
                }
                if rustlua_render::visibility::entity_visible_in(world, id, overlay_mask) {
                    let states = world.get::<ButtonStateSet>(id).ok().flatten().cloned();
                    images.push((id, image.clone(), states));
                } else {
                    filtered += 1;
                }
            });
            images
        });
        (images, filtered)
    }

    /// 预设/场景实体 `Image` 趟（静态骨架）。**必须在动态层 `push_ui_*` 之前提交**：
    /// M66–M71 六屏迁移的前提就是"骨架在下、脚本每帧写的元素在上"，顺序反了卡底
    /// （`ui_skill_card_9s.png` 全不透明）会整块埋掉压在它上面的 24×24 招式图标。
    /// 布局由调用方每帧解算一次（`ensure_scene_ui_layout`），这里不再重复解算。
    pub(super) fn push_scene_ui_images(
        &mut self,
        vertices: &mut Vec<OverlayVertex>,
        draws: &mut Vec<SceneDraw>,
        width: u32,
        height: u32,
        input: &super::FrameExtractInput,
    ) -> anyhow::Result<()> {
        let viewport = [width.max(1) as f32, height.max(1) as f32];
        let (images, masked) = self.scene_ui_image_candidates(input.view_overlay_mask);
        let mut filtered = masked;
        for (id, image, states) in images {
            // M76-02：绑定把 `image.visible` 置 false 时跳过绘制；实体与布局都保留。
            if self
                .script
                .entity_name(id)
                .is_some_and(|name| self.ui_binding_hidden_images.contains(&name))
            {
                filtered += 1;
                continue;
            }
            if let Some(rect) = self.scene_ui_layout_rect(id, viewport) {
                let texture = self.state_texture(id, &image.texture, states.as_ref());
                let tinted = self.state_color(id, image.color, states.as_ref());
                let group_alpha = self
                    .ui_group_alpha
                    .get(&(id.index() as u64))
                    .copied()
                    .unwrap_or(1.0);
                let image = DynamicUiImage {
                    texture,
                    position: [rect.x, rect.y],
                    size: [rect.w, rect.h],
                    color: [tinted[0], tinted[1], tinted[2]],
                    alpha: tinted[3] * group_alpha,
                    placement: rustlua_ui::ui::DynamicUiPlacement::default(),
                    nine_slice: image.nine_slice,
                    nine_slice_dest: None,
                };
                let clip = self.ui_clip_rects.get(&(id.index() as u64)).copied();
                self.push_image_quad(
                    vertices,
                    draws,
                    width,
                    height,
                    &image,
                    clip,
                    input.ui_reference,
                )?;
            }
        }
        self.view_filtered.set(self.view_filtered.get() + filtered);
        Ok(())
    }

    /// 本帧真正进入文字装配趟的条目，以及被拦下的条数（可见遮罩 + 按名字隐藏）。
    ///
    /// 与 [`Self::scene_ui_image_candidates`] 同一个理由，且这一趟省得更多：拿到的每一条文字
    /// 都会进 `prewarm_frame_glyphs` 栅格化进图集（见下面的"关键"注释），滚出视口的条目过去
    /// 图集与 CPU 时间都付了、画面却没有它。门要能数到"预热吃了多少条"。
    pub(crate) fn scene_ui_text_candidates(
        &self,
        overlay_mask: u32,
    ) -> (Vec<(EntityId, UiText)>, usize) {
        // M79：同图像趟，视口外的文字在**克隆与字形预热之前**就摘掉。
        let away = self.scrolled_away_slots();
        let mut filtered = 0usize;
        let texts = self.script.with_world(|world| {
            let mut texts = Vec::new();
            world.for_each::<UiText>(|id, text| {
                // M76-07：行模板文字不预热（只当克隆源）；否则每帧多栅格化一条模板字形。
                if self
                    .ui_virtual_template_slots
                    .contains(&(id.index() as u64))
                {
                    return;
                }
                if away.contains(&(id.index() as u64)) {
                    return;
                }
                // `ui.scene_text_visible(name, false)` 按实体名隐藏场景文字：
                // 实体仍在场景与 UiLayout 布局里，仅跳过绘制（语义与 web 兼容层一致）。
                // P3-②：换成免克隆判定（旧实现每文字每帧 clone 整份隐藏集）。
                let name_hidden = self.is_entity_scene_text_hidden(id);
                if rustlua_render::visibility::entity_visible_in(world, id, overlay_mask)
                    && !name_hidden
                {
                    texts.push((id, text.clone()));
                } else {
                    filtered += 1;
                }
            });
            texts
        });
        (texts, filtered)
    }

    /// 预设/场景实体 `Text` 趟：仍然**最后**提交。`prewarm_frame_glyphs` 必须是本帧最后一个
    /// 会撑大字体图集的人——图集增长只重缩放已缓存字形的 UV、不回改已写进顶点缓冲的 UV，
    /// 所以这一趟不能挪到动态层文字（`push_ui_text`）之前。
    #[allow(clippy::too_many_arguments)]
    pub(super) fn push_scene_ui_text(
        &mut self,
        vertices: &mut Vec<OverlayVertex>,
        draws: &mut Vec<SceneDraw>,
        vector_vertices: &mut Vec<FrameVectorTextVertex>,
        vector_glyphs: &mut Vec<VectorGlyphSnapshot>,
        vector_segments: &mut Vec<VectorSegmentSnapshot>,
        width: u32,
        height: u32,
        input: &super::FrameExtractInput,
    ) -> anyhow::Result<()> {
        let viewport = [width.max(1) as f32, height.max(1) as f32];
        let config = input.text_config();
        let (texts, masked) = self.scene_ui_text_candidates(input.view_overlay_mask);
        self.view_filtered.set(self.view_filtered.get() + masked);
        // 关键：先把本帧全部文本的字形预热进图集，再逐条构建网格。若在排版过程
        // 中才光栅化，图集会增长（1024→2048…）；`FontAtlas::grow` 只重缩放已缓存
        // 字形的归一化 UV，不会修正已经写进顶点缓冲的 UV，于是同一帧内先构建的
        // 网格会用旧尺寸的 UV 在更大的图集里采样到 2 倍坐标处的错误字形，表现为
        // 白块 / 缺笔画。预热后图集尺寸在本帧保持稳定。
        self.prewarm_frame_glyphs(config, &texts);
        for (id, text) in texts {
            let rect = self.scene_ui_layout_rect(id, viewport);
            if let Some(rect) = rect {
                // M76-02：滚动视口裁剪。字形按整块取舍（部分重叠的字形整块丢弃），
                // 矢量文字路径没有逐字形裁剪，裁剪区内退回 SDF/点阵路径。
                let clip = self.ui_clip_rects.get(&(id.index() as u64)).copied();
                // M80-02：`CanvasGroup.alpha` 沿父链乘积在本帧布局趟算好，绘制只读。
                let group_alpha = self
                    .ui_group_alpha
                    .get(&(id.index() as u64))
                    .copied()
                    .unwrap_or(1.0);
                // 点锚点（w=h=0）的 Text：按 pivot 在该点居中文字。
                // 否则文字从 pivot 点开始左对齐向下排，偏出按钮中心。
                let pivot = self
                    .ui_scene_nodes
                    .get(&(id.index() as u64))
                    .and_then(|n| n.layout.as_ref())
                    .map(|l| l.pivot)
                    .unwrap_or([0.5, 0.5]);
                let mut position = [rect.x, rect.y];
                // M80-03：有真实矩形时按矩形排版（对齐/换行/截断）；点尺寸实体传
                // `None`，沿用「按 pivot 居中」的旧路径。
                let box_size = text.box_size([rect.w, rect.h]);
                // 先判断渲染路径，measure 必须与渲染走同一路径，否则字体度量不一致。
                let use_vector = clip.is_none()
                    && self.should_render_vector(
                        config,
                        Some(text.font.as_str()),
                        text.effective_scale(),
                        text.text.chars().count(),
                    );
                if rect.w < 1.0 && rect.h < 1.0 {
                    // 点锚点：按实际渲染路径度量的字形包围盒把文字中心放到 pivot 上。
                    let bounds = self.measure_scene_ui_text_in(&text, None).1;
                    if bounds[2] > bounds[0] || bounds[3] > bounds[1] {
                        position[0] = rect.x - bounds[0] * (1.0 - pivot[0]) - bounds[2] * pivot[0];
                        position[1] = rect.y - bounds[1] * (1.0 - pivot[1]) - bounds[3] * pivot[1];
                    }
                }
                // hinting 覆盖率档（显式 `text_render_mode = "hinted"`）：与矢量档同一
                // 牙齿——不走这条档就不能生成它的顶点，否则同一帧两条通道各画一遍。
                if self.should_render_hinted(config, Some(text.font.as_str())) {
                    match self.layout_hinted_text(
                        config,
                        &text.text,
                        position,
                        super::text::ui_text_style(&text, box_size, group_alpha),
                        Some(text.font.as_str()),
                    ) {
                        Ok(Some((mut mesh, key))) => {
                            if let Some(clip) = clip {
                                clip_text_mesh(&mut mesh, clip);
                            }
                            if !mesh.vertices.is_empty() {
                                self.emit_hinted_text(
                                    vertices,
                                    draws,
                                    mesh,
                                    &key,
                                    width,
                                    height,
                                    RenderLayer::ScreenUI,
                                );
                                continue;
                            }
                        }
                        Ok(None) => {}
                        Err(error) => {
                            tracing::warn!(
                                target: "render",
                                text = %text.text,
                                entity = ?id,
                                error = %error,
                                "[runtime] hinted text layout failed, falling back"
                            );
                        }
                    }
                }
                // `layout_text` already emits absolute screen-space vertices;
                // adding the layout origin again would displace scene text by
                // its full top-left position (the visible "text ran away" bug).
                // P3：单条文字排版失败（缺字形/字体图集未就绪）不得中断整帧场景 UI——
                // 否则面板里第一个缺字的 Text 会让后续所有文字连同按钮一起消失，
                // 症状与「字体没加载」一模一样但日志一个字都没有。
                // 与 `push_ui_text`/世界文字同一牙齿：use_vector=false 时不能生成矢量档
                // 顶点，否则像素字体会被点阵与轮廓两条通道各画一遍。
                let vector_ok = use_vector
                    && match self.push_vector_text_run_ui(
                        vector_vertices,
                        vector_glyphs,
                        vector_segments,
                        &text,
                        position,
                        box_size,
                        width,
                        height,
                        group_alpha,
                    ) {
                        Ok(ok) => ok,
                        Err(error) => {
                            tracing::warn!(
                                target: "render",
                                text = %text.text,
                                error = %error,
                                "[runtime] vector text run error, falling back to SDF"
                            );
                            false
                        }
                    };
                if vector_ok {
                    continue;
                }
                let (mut mesh, is_sdf, font_key) =
                    match self.layout_scene_text(config, &text, position, group_alpha, box_size) {
                        Ok(result) => result,
                        Err(error) => {
                            tracing::warn!(
                                target: "render",
                                text = %text.text,
                                entity = ?id,
                                error = %error,
                                "[runtime] scene UI text layout failed, skipping"
                            );
                            continue;
                        }
                    };
                if let Some(clip) = clip {
                    clip_text_mesh(&mut mesh, clip);
                    if mesh.vertices.is_empty() {
                        continue;
                    }
                }
                let is_bitmap = mesh.bitmap;
                let text_vertices = text_to_ndc(mesh, is_sdf, width, height);
                self.push_text_run(
                    vertices,
                    draws,
                    text_vertices,
                    text::TextRunKind {
                        sdf: is_sdf,
                        bitmap: is_bitmap,
                        font_key: &font_key,
                    },
                    RenderLayer::ScreenUI,
                );
            }
        }
        Ok(())
    }

    /// Pushes a screen-space textured quad for the `Image` component.
    ///
    /// `clip` 是滚动视口的裁剪矩形（屏幕像素）：矩形按它收窄、UV 同步重映射，
    /// 九宫格的每一格各自裁。无裁剪时走原路径，顶点逐字节不变。
    ///
    /// `ui_reference` 由调用方从 [`super::FrameExtractInput`] 传入（与 `push_ui_*` 的
    /// 只读输入同源）；参数多一列是"显式传配置"的代价，本文件其余 `push_*` 同形。
    #[allow(clippy::too_many_arguments)]
    fn push_image_quad(
        &mut self,
        vertices: &mut Vec<OverlayVertex>,
        draws: &mut Vec<SceneDraw>,
        width: u32,
        height: u32,
        image: &DynamicUiImage,
        clip: Option<ClipRect>,
        ui_reference: [f32; 2],
    ) -> anyhow::Result<()> {
        let sw = width.max(1) as f32;
        let sh = height.max(1) as f32;
        let (origin, size) = resolve_ui_rect(
            image.position,
            image.size,
            image.placement.space,
            image.placement.anchor,
            [sw, sh],
            ui_reference,
        );
        let color = [image.color[0], image.color[1], image.color[2], image.alpha];
        // 九宫格路径：把目标矩形拆成 3×3 格。无切片 / 纹理尺寸取不到时回退单四边形。
        if let Some(slice) = image
            .nine_slice
            .filter(|s| s.iter().all(|v| v.is_finite() && *v >= 0.0) && s.iter().any(|v| *v > 0.0))
            && let Some((tw, th)) = self.texture_dimensions(&image.texture)
        {
            // 把作者空间边框映射到解析后的目标空间，使角部在 Canvas 缩放下
            // 保持纹理像素密度（Screen / scale=1 时比值为 1）。
            let scale_x = if image.size[0] > f32::EPSILON {
                size[0] / image.size[0]
            } else {
                1.0
            };
            let scale_y = if image.size[1] > f32::EPSILON {
                size[1] / image.size[1]
            } else {
                1.0
            };
            let scaled = |slice: [f32; 4]| {
                [
                    slice[0] * scale_x,
                    slice[1] * scale_x,
                    slice[2] * scale_y,
                    slice[3] * scale_y,
                ]
            };
            // 显式目标边距（`slice` 第 10 参给 8 个数时）：源边距保持纹理像素，
            // 目标边距按作者给的像素走。皮肤原图 1024×432、显示只有几十像素高时，
            // 只有这样才能既让源边距切在纹理的边框上、又让边框在目标里占合理宽度。
            let (src_slice, dst_slice) = match image.nine_slice_dest {
                Some(dest) => (slice, scaled(dest)),
                None => {
                    let both = scaled(slice);
                    (both, both)
                }
            };
            let cells = nine_slice_cells_with_dest(
                size[0], size[1], tw as f32, th as f32, src_slice, dst_slice,
            );
            let start = vertices.len() as u32;
            for cell in cells {
                let cw = cell.dest[2] - cell.dest[0];
                let ch = cell.dest[3] - cell.dest[1];
                if cw <= 0.0 || ch <= 0.0 {
                    continue;
                }
                let cell_rect =
                    ClipRect::new(origin[0] + cell.dest[0], origin[1] + cell.dest[1], cw, ch);
                let (view, src) = match clip {
                    Some(clip) => {
                        let Some(view) = clip.intersect(cell_rect) else {
                            continue;
                        };
                        if view == cell_rect {
                            (cell_rect, cell.src)
                        } else {
                            let fx0 = (view.x - cell_rect.x) / cw;
                            let fx1 = (view.x + view.w - cell_rect.x) / cw;
                            let fy0 = (view.y - cell_rect.y) / ch;
                            let fy1 = (view.y + view.h - cell_rect.y) / ch;
                            (
                                view,
                                [
                                    cell.src[0] + (cell.src[2] - cell.src[0]) * fx0,
                                    cell.src[1] + (cell.src[3] - cell.src[1]) * fy0,
                                    cell.src[0] + (cell.src[2] - cell.src[0]) * fx1,
                                    cell.src[1] + (cell.src[3] - cell.src[1]) * fy1,
                                ],
                            )
                        }
                    }
                    None => (cell_rect, cell.src),
                };
                let x0 = view.x / sw * 2.0 - 1.0;
                let y0 = 1.0 - view.y / sh * 2.0;
                let x1 = (view.x + view.w) / sw * 2.0 - 1.0;
                let y1 = 1.0 - (view.y + view.h) / sh * 2.0;
                vertices.extend(nine_slice_quad(x0, y0, x1, y1, src, color));
            }
            if vertices.len() as u32 > start {
                draws.push(SceneDraw {
                    texture: self.texture_id(&image.texture) + 1,
                    start,
                    count: vertices.len() as u32 - start,
                    sdf: false,
                    bitmap: false,
                    vector: false,
                    render_layer: RenderLayer::ScreenUI,
                });
            }
            return Ok(());
        }
        let rect = ClipRect::new(origin[0], origin[1], size[0], size[1]);
        let view = match clip {
            Some(clip) => match clip.intersect(rect) {
                Some(view) => view,
                None => return Ok(()),
            },
            None => rect,
        };
        let x0 = view.x / sw * 2.0 - 1.0;
        let y0 = 1.0 - view.y / sh * 2.0;
        let x1 = (view.x + view.w) / sw * 2.0 - 1.0;
        let y1 = 1.0 - (view.y + view.h) / sh * 2.0;
        // 图集重定向（`docs/67` §6.4）：UI `Image` 是**另一条装配路径**（不是场景里的
        // `SpriteAsset`），所以这里也要查一次。命中时贴图换成页、UV 换成区域子矩形。
        //
        // 为什么必须在装配期做：被 cook 的散图已从包里删掉，回退到原路径只会白兜底。
        // 这也是上一轮 `textures_decoded ok=2 fail=13` 的根因——菜单/标题用的是 `Image`。
        let redirected = if image.nine_slice.is_none() {
            self.texture_redirect(&image.texture)
        } else {
            None // 九宫格边框按整张纹理算，换页会取错位置（与 Sprite 同一条例外）
        };
        let (u0, v0, u1, v1) = match &redirected {
            Some((_, region)) => (
                region.uv_min.x,
                region.uv_min.y,
                region.uv_max.x,
                region.uv_max.y,
            ),
            None => (0.0, 0.0, 1.0, 1.0),
        };
        // 滚动裁剪：UV 按可见子矩形重映射（无裁剪时整条路径逐字节不变）。
        let (u0, v0, u1, v1) = if view == rect {
            (u0, v0, u1, v1)
        } else {
            let fx0 = if size[0] > f32::EPSILON {
                (view.x - rect.x) / size[0]
            } else {
                0.0
            };
            let fx1 = if size[0] > f32::EPSILON {
                (view.x + view.w - rect.x) / size[0]
            } else {
                1.0
            };
            let fy0 = if size[1] > f32::EPSILON {
                (view.y - rect.y) / size[1]
            } else {
                0.0
            };
            let fy1 = if size[1] > f32::EPSILON {
                (view.y + view.h - rect.y) / size[1]
            } else {
                1.0
            };
            (
                u0 + (u1 - u0) * fx0,
                v0 + (v1 - v0) * fy0,
                u0 + (u1 - u0) * fx1,
                v0 + (v1 - v0) * fy1,
            )
        };
        let quad = [
            OverlayVertex {
                position: [x0, y0],
                uv: [u0, v0],
                color,
                sdf: 0,
                depth: 0.0,
            },
            OverlayVertex {
                position: [x1, y0],
                uv: [u1, v0],
                color,
                sdf: 0,
                depth: 0.0,
            },
            OverlayVertex {
                position: [x1, y1],
                uv: [u1, v1],
                color,
                sdf: 0,
                depth: 0.0,
            },
            OverlayVertex {
                position: [x0, y0],
                uv: [u0, v0],
                color,
                sdf: 0,
                depth: 0.0,
            },
            OverlayVertex {
                position: [x1, y1],
                uv: [u1, v1],
                color,
                sdf: 0,
                depth: 0.0,
            },
            OverlayVertex {
                position: [x0, y1],
                uv: [u0, v1],
                color,
                sdf: 0,
                depth: 0.0,
            },
        ];
        let start = vertices.len() as u32;
        vertices.extend(quad);
        let texture_path = redirected
            .as_ref()
            .map(|(page, _)| page.as_str())
            .unwrap_or(image.texture.as_str());
        draws.push(SceneDraw {
            texture: self.texture_id(texture_path) + 1,
            start,
            count: vertices.len() as u32 - start,
            sdf: false,
            bitmap: false,
            vector: false,
            render_layer: RenderLayer::ScreenUI,
        });
        Ok(())
    }
}

/// 滚动视口的整块取舍：字形按 6 顶点一块，块与裁剪矩形不相交则整块丢弃。
///
/// SDF 与 hinting 覆盖率两条档共用（两者的网格都是每字形 6 顶点）；矢量档没有
/// 逐字形裁剪，调用方在那里改走本函数能处理的档。
fn clip_text_mesh(mesh: &mut TextMesh, clip: ClipRect) {
    if !mesh.vertices.len().is_multiple_of(6) {
        return;
    }
    mesh.vertices = mesh
        .vertices
        .chunks_exact(6)
        .filter(|glyph| {
            let (min_x, max_x, min_y, max_y) = glyph.iter().fold(
                (f32::MAX, f32::MIN, f32::MAX, f32::MIN),
                |(min_x, max_x, min_y, max_y), vertex| {
                    (
                        min_x.min(vertex.position[0]),
                        max_x.max(vertex.position[0]),
                        min_y.min(vertex.position[1]),
                        max_y.max(vertex.position[1]),
                    )
                },
            );
            clip.intersect(ClipRect::new(min_x, min_y, max_x - min_x, max_y - min_y))
                .is_some()
        })
        .flatten()
        .copied()
        .collect();
}
