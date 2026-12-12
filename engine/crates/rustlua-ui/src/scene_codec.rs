//! UI 组件的**载荷契约**（`docs/62` P1 第 4 条）。
//!
//! 场景文本里 `UiLayout` / `Container` / `Text` / `Image` / `UiEvents` / `ButtonStates`
//! 的文法属于本 crate（字号、颜色、九宫格、事件绑定语法都只有这一份实现）。
//! `rustlua-scene` 通过 `rustlua_component_codec` 注册表拿到这里的校验函数，
//! 不再直接依赖 `rustlua-ui` 的类型；编辑器/渲染器拿原文回来自己解析。
//!
//! **装表**：`engine` / `editor` 启动时把 `scene_codecs()` 与
//! `rustlua_render::scene_codecs()` 一起装进 `rustlua_component_codec::install(...)`。

use rustlua_component_codec::{ComponentCodec, ComponentPayload};

use crate::ui::UiImage;
use crate::ui::UiText;
use crate::ui_binding::UiBindings;
use crate::ui_canvas_group::CanvasGroup;
use crate::ui_events::UiEvents;
use crate::ui_layout::{ContainerStyle, LayoutItem, UiRectLayout};
use crate::ui_mask::Mask;
use crate::ui_progress::Progress;
use crate::ui_scroll_view::ScrollView;
use crate::ui_scrollbar::ScrollBar;
use crate::ui_slider::Slider;
use crate::ui_states::ButtonStateSet;
use crate::ui_toggle::Toggle;
use crate::ui_virtual_list::UiVirtualList;
use crate::world_text::WorldText;

macro_rules! component_payload {
    ($type:ty, $parse:path) => {
        impl ComponentPayload for $type {
            fn parse_component(value: &str) -> Result<Self, String> {
                $parse(value).map_err(|error| error.to_string())
            }
        }
    };
}

component_payload!(UiRectLayout, UiRectLayout::from_component_str);
component_payload!(ContainerStyle, ContainerStyle::from_component_str);
component_payload!(LayoutItem, LayoutItem::from_component_str);
component_payload!(UiEvents, UiEvents::parse);
component_payload!(ButtonStateSet, ButtonStateSet::from_component_str);
component_payload!(Mask, Mask::from_component_str);
component_payload!(CanvasGroup, CanvasGroup::from_component_str);
component_payload!(Toggle, Toggle::from_component_str);
component_payload!(Slider, Slider::from_component_str);
component_payload!(Progress, Progress::from_component_str);
component_payload!(ScrollBar, ScrollBar::from_component_str);
component_payload!(ScrollView, ScrollView::from_component_str);
component_payload!(UiVirtualList, UiVirtualList::from_component_str);
component_payload!(UiBindings, UiBindings::from_component_str);

#[derive(Clone, Debug, PartialEq)]
pub struct UiAnimationPayload(
    pub std::collections::BTreeMap<String, crate::ui_animation::UiAnimationTrack>,
);

impl ComponentPayload for UiAnimationPayload {
    fn parse_component(value: &str) -> Result<Self, String> {
        crate::ui_animation::UiAnimationClip::tracks_from_component_str(value).map(Self)
    }
}

impl ComponentPayload for UiText {
    fn parse_component(value: &str) -> Result<Self, String> {
        Self::from_component_str(value).map_err(|error| error.to_string())
    }

    fn asset_paths(&self) -> Vec<String> {
        if self.font.trim().is_empty() {
            Vec::new()
        } else {
            vec![self.font.clone()]
        }
    }
}

impl ComponentPayload for UiImage {
    fn parse_component(value: &str) -> Result<Self, String> {
        Self::from_component_str(value).map_err(|error| error.to_string())
    }

    fn asset_paths(&self) -> Vec<String> {
        vec![self.texture.clone()]
    }
}

impl ComponentPayload for WorldText {
    fn parse_component(value: &str) -> Result<Self, String> {
        Self::from_component_str(value).map_err(|error| error.to_string())
    }

    fn asset_paths(&self) -> Vec<String> {
        if self.text.font.trim().is_empty() {
            Vec::new()
        } else {
            vec![self.text.font.clone()]
        }
    }
}

/// `UiLayout`：屏幕空间矩形（锚点/偏移/尺寸/层）。
fn validate_layout(value: &str) -> Result<(), String> {
    UiRectLayout::from_component_str(value).map(|_| ())
}

/// `Container`：容器样式（方向/间距/对齐/内边距）。
fn validate_container(value: &str) -> Result<(), String> {
    ContainerStyle::from_component_str(value).map(|_| ())
}

/// `LayoutItem`：容器子项约束（min/max/preferred/percent/grow/shrink/align/aspect/visible）。
fn validate_layout_item(value: &str) -> Result<(), String> {
    LayoutItem::from_component_str(value).map(|_| ())
}

/// `Text`：文字 + 字号 + 颜色 + 可选自定义字体。资源路径 = `font`（非空时）。
fn validate_text(value: &str) -> Result<(), String> {
    UiText::from_component_str(value)
        .map(|_| ())
        .map_err(|error| error.to_string())
}

fn text_assets(value: &str) -> Vec<String> {
    UiText::from_component_str(value)
        .ok()
        .filter(|text| !text.font.trim().is_empty())
        .map(|text| vec![text.font])
        .unwrap_or_default()
}

/// `Image`：贴图 + 着色 + 可选九宫格。资源路径 = `texture`。
fn validate_image(value: &str) -> Result<(), String> {
    UiImage::from_component_str(value)
        .map(|_| ())
        .map_err(|error| error.to_string())
}

fn image_assets(value: &str) -> Vec<String> {
    UiImage::from_component_str(value)
        .ok()
        .map(|image| vec![image.texture])
        .unwrap_or_default()
}

/// `UiEvents`：`event=..;function=..|..` 形式的事件绑定串。
fn validate_events(value: &str) -> Result<(), String> {
    UiEvents::parse(value)
        .map(|_| ())
        .map_err(|error| error.to_string())
}

/// `ButtonStates`：按钮各态的样式覆盖。
fn validate_button_states(value: &str) -> Result<(), String> {
    ButtonStateSet::from_component_str(value).map(|_| ())
}

/// `Mask`：矩形裁剪容器（padding）。
fn validate_mask(value: &str) -> Result<(), String> {
    Mask::from_component_str(value).map(|_| ())
}

/// `CanvasGroup`：alpha 继承 + 交互/射线开关。
fn validate_canvas_group(value: &str) -> Result<(), String> {
    CanvasGroup::from_component_str(value).map(|_| ())
}

/// `Toggle`：开关状态 + 单选组 + 勾选图形目标。
fn validate_toggle(value: &str) -> Result<(), String> {
    Toggle::from_component_str(value).map(|_| ())
}

/// `Slider`：取值范围 + 填充/滑块目标。
fn validate_slider(value: &str) -> Result<(), String> {
    Slider::from_component_str(value).map(|_| ())
}

/// `Progress`：只读进度条。
fn validate_progress(value: &str) -> Result<(), String> {
    Progress::from_component_str(value).map(|_| ())
}

/// `Scrollbar`：滚动位置 + 滑块占比。
fn validate_scrollbar(value: &str) -> Result<(), String> {
    ScrollBar::from_component_str(value).map(|_| ())
}

/// `ScrollView`：滚动容器（轴向）。
///
/// M76-02 就有这个运行期组件，但一直没进 codec 表：UI Studio 导出的 `list` 节点会写出
/// `ScrollView`，typed 场景编译把它当未知名字留在原文层——覆盖门（每个源组件都要有
/// typed 归属）在第一个导出场景入库时就会判红。
fn validate_scroll_view(value: &str) -> Result<(), String> {
    ScrollView::from_component_str(value).map(|_| ())
}

/// `UiVirtualList`：虚拟列表运行时组件（行高/间距/过扫 + 数据行总数）。
///
/// 与 `ScrollView` 同期补齐的原因相同：`list{virtualized=true}` 从 M76-07 起导出会写出
/// 这个组件，漏认 codec 会让 typed 编译把它留在原文层，覆盖门在第一个导出场景入库时判红。
fn validate_ui_virtual_list(value: &str) -> Result<(), String> {
    UiVirtualList::from_component_str(value).map(|_| ())
}

fn validate_ui_animation(value: &str) -> Result<(), String> {
    crate::ui_animation::UiAnimationClip::tracks_from_component_str(value).map(|_| ())
}

/// `WorldText`：世界空间文字（文字字段 + 像素偏移 + 居中）。
///
/// 它从 `rustlua-scene` 搬来（P1 ④）：类型内嵌 [`UiText`]，文法本来就在本 crate。
/// 资源路径 = `font`（非空时），与屏幕 `Text` 同一口径。
fn validate_world_text(value: &str) -> Result<(), String> {
    WorldText::from_component_str(value)
        .map(|_| ())
        .map_err(|error| error.to_string())
}

fn world_text_assets(value: &str) -> Vec<String> {
    WorldText::from_component_str(value)
        .ok()
        .filter(|world_text| !world_text.text.font.trim().is_empty())
        .map(|world_text| vec![world_text.text.font])
        .unwrap_or_default()
}

static LAYOUT: ComponentCodec =
    ComponentCodec::new("UiLayout", validate_layout).with_typed_payload::<UiRectLayout>();
static CONTAINER: ComponentCodec =
    ComponentCodec::new("Container", validate_container).with_typed_payload::<ContainerStyle>();
static LAYOUT_ITEM: ComponentCodec =
    ComponentCodec::new("LayoutItem", validate_layout_item).with_typed_payload::<LayoutItem>();
static TEXT: ComponentCodec = ComponentCodec::new("Text", validate_text)
    .with_assets(text_assets)
    .with_typed_payload::<UiText>();
static IMAGE: ComponentCodec = ComponentCodec::new("Image", validate_image)
    .with_assets(image_assets)
    .with_typed_payload::<UiImage>();
static EVENTS: ComponentCodec =
    ComponentCodec::new("UiEvents", validate_events).with_typed_payload::<UiEvents>();
static BUTTON_STATES: ComponentCodec = ComponentCodec::new("ButtonStates", validate_button_states)
    .with_typed_payload::<ButtonStateSet>();
static MASK: ComponentCodec =
    ComponentCodec::new("Mask", validate_mask).with_typed_payload::<Mask>();
static CANVAS_GROUP: ComponentCodec =
    ComponentCodec::new("CanvasGroup", validate_canvas_group).with_typed_payload::<CanvasGroup>();
static TOGGLE: ComponentCodec =
    ComponentCodec::new("Toggle", validate_toggle).with_typed_payload::<Toggle>();
static SLIDER: ComponentCodec =
    ComponentCodec::new("Slider", validate_slider).with_typed_payload::<Slider>();
static PROGRESS: ComponentCodec =
    ComponentCodec::new("Progress", validate_progress).with_typed_payload::<Progress>();
static SCROLLBAR: ComponentCodec =
    ComponentCodec::new("Scrollbar", validate_scrollbar).with_typed_payload::<ScrollBar>();
static SCROLL_VIEW: ComponentCodec =
    ComponentCodec::new("ScrollView", validate_scroll_view).with_typed_payload::<ScrollView>();
static UI_VIRTUAL_LIST: ComponentCodec =
    ComponentCodec::new("UiVirtualList", validate_ui_virtual_list)
        .with_typed_payload::<UiVirtualList>();
static UI_BINDINGS: ComponentCodec = ComponentCodec::new("UiBindings", |value| {
    UiBindings::from_component_str(value)
        .map(|_| ())
        .map_err(|error| error.to_string())
})
.with_typed_payload::<UiBindings>();
static UI_ANIMATION: ComponentCodec = ComponentCodec::new("UiAnimation", validate_ui_animation)
    .with_typed_payload::<UiAnimationPayload>();
static WORLD_TEXT: ComponentCodec = ComponentCodec::new("WorldText", validate_world_text)
    .with_assets(world_text_assets)
    .with_typed_payload::<WorldText>();

/// 本 crate 负责的十八个组件 codec。组合根把它们与渲染层/Spine codec 一起装表。
#[must_use]
pub fn scene_codecs() -> &'static [&'static ComponentCodec] {
    static CODECS: [&ComponentCodec; 18] = [
        &LAYOUT,
        &CONTAINER,
        &LAYOUT_ITEM,
        &TEXT,
        &IMAGE,
        &EVENTS,
        &BUTTON_STATES,
        &MASK,
        &CANVAS_GROUP,
        &TOGGLE,
        &SLIDER,
        &PROGRESS,
        &SCROLLBAR,
        &SCROLL_VIEW,
        &UI_VIRTUAL_LIST,
        &WORLD_TEXT,
        &UI_BINDINGS,
        &UI_ANIMATION,
    ];
    &CODECS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codecs_cover_every_ui_component_name() {
        let names: Vec<&str> = scene_codecs().iter().map(|codec| codec.name()).collect();
        assert_eq!(
            names,
            vec![
                "UiLayout",
                "Container",
                "LayoutItem",
                "Text",
                "Image",
                "UiEvents",
                "ButtonStates",
                "Mask",
                "CanvasGroup",
                "Toggle",
                "Slider",
                "Progress",
                "Scrollbar",
                "ScrollView",
                "UiVirtualList",
                "WorldText",
                // M92-01：界面属性绑定与界面动画是**场景组件**（编辑器/工具消费），
                // 与前面的运行时控件同一张表；顺序与 `scene_codecs()` 的 `CODECS` 一致。
                "UiBindings",
                "UiAnimation"
            ]
        );
    }

    /// 校验与归属 crate 的解析器同源：真实载荷过、坏载荷拒。
    #[test]
    fn validation_matches_the_owner_crate_parsers() {
        assert!(
            LAYOUT
                .validate("anchors=0,0,1,1;offsets=10,20,100,40")
                .is_ok()
        );
        assert!(TEXT.validate("text=Hello;font_size=24").is_ok());
        assert!(TEXT.validate("font_size=not-a-number").is_err());
        assert!(
            IMAGE
                .validate("texture=assets/ui/panel.png;color=1,1,1,1")
                .is_ok()
        );
        assert!(
            LAYOUT_ITEM
                .validate("grow=1;size_percent=50,0;visible=true")
                .is_ok()
        );
        assert!(LAYOUT_ITEM.validate("aspect_ratio=-1").is_err());
        assert!(EVENTS.validate("event=click;function=on_click").is_ok());
        assert!(EVENTS.validate("event=bogus;function=f").is_err());
        assert!(
            BUTTON_STATES
                .validate("normal=assets/ui/btn.png;hover=assets/ui/btn_hover.png")
                .is_ok()
        );
        assert!(BUTTON_STATES.validate("bogus=a.png").is_err());
        assert!(MASK.validate("padding=4,8,12,16").is_ok());
        assert!(MASK.validate("padding=4,8").is_err());
        assert!(
            CANVAS_GROUP
                .validate("alpha=0.5;interactable=false;blocks_raycasts=true")
                .is_ok()
        );
        assert!(CANVAS_GROUP.validate("alpha=2").is_err());
        assert!(
            TOGGLE
                .validate("on=false;group=Sound;checkmark=Checkmark")
                .is_ok()
        );
        assert!(TOGGLE.validate("on=yes").is_err());
        assert!(
            SLIDER
                .validate("min=0;max=10;value=5;whole_numbers=true;fill=Fill;handle=Knob")
                .is_ok()
        );
        assert!(SLIDER.validate("min=5;max=1;value=2").is_err());
        assert!(
            PROGRESS
                .validate("min=0;max=100;value=50;fill=Fill")
                .is_ok()
        );
        assert!(PROGRESS.validate("max=0").is_err());
        assert!(
            SCROLLBAR
                .validate("value=0.5;size=0.2;direction=bottom_to_top;handle=Handle")
                .is_ok()
        );
        assert!(SCROLLBAR.validate("size=2").is_err());
        assert!(SCROLL_VIEW.validate("horizontal=false").is_ok());
        assert!(SCROLL_VIEW.validate("horizontal=sometimes").is_err());
        assert!(
            UI_VIRTUAL_LIST
                .validate("count=5000;item_height=24;spacing=0;overscan=2")
                .is_ok()
        );
        assert!(UI_VIRTUAL_LIST.validate("count=-1").is_err());
        assert!(
            WORLD_TEXT
                .validate("text=HP;font_size=16;offset=0,-24")
                .is_ok()
        );
        assert!(
            WORLD_TEXT
                .validate("text=HP;font_size=16;offset=bad")
                .is_err()
        );
    }

    /// 字体与贴图要能被场景层收集成资源引用；空字体不算引用（用项目默认字体）。
    #[test]
    fn asset_paths_cover_font_and_texture() {
        assert_eq!(
            TEXT.asset_paths("text=Hi;font_size=24;font=assets/fonts/My.ttf"),
            vec!["assets/fonts/My.ttf".to_owned()]
        );
        assert!(TEXT.asset_paths("text=Hi;font_size=24").is_empty());
        assert_eq!(
            IMAGE.asset_paths("texture=assets/ui/panel.png"),
            vec!["assets/ui/panel.png".to_owned()]
        );
        assert!(CONTAINER.asset_paths("kind=hbox;spacing=8").is_empty());
        assert!(LAYOUT_ITEM.asset_paths("grow=1;visible=true").is_empty());
        assert_eq!(
            WORLD_TEXT.asset_paths("text=HP;font_size=16;font=assets/fonts/My.ttf"),
            vec!["assets/fonts/My.ttf".to_owned()]
        );
        assert!(WORLD_TEXT.asset_paths("text=HP;font_size=16").is_empty());
    }
}
