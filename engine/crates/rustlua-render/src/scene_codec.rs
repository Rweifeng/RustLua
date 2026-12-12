//! 表现层组件的**载荷契约**（`docs/62` P1 第 4 条）。
//!
//! 场景文本里这些组件的文法属于本 crate：字段语义、跨字段校验、转义规则都只有这一份
//! 实现（各类型的 `from_component_str`）。`rustlua-scene` 不再 `use` 本 crate 的类型，
//! 而是通过 `rustlua_component_codec` 注册表拿到这里的**校验函数**，把原文原样带进
//! `TypedScene`；类型化消费方（渲染器、编辑器）拿原文回来自己解析。
//!
//! **装表**：`engine` / `editor` 启动时把 `scene_codecs()` 与
//! `rustlua_ui::scene_codecs()` 一起装进 `rustlua_component_codec::install(...)`。
//! 未装表时 scene 对 `Sprite` 这类组件报**硬错误**（不是静默跳过）。
//!
//! **不许**在本 crate 里反向依赖 `rustlua-scene`：那会把渲染层拖进场景层，环就换了个方向。

use rustlua_component_codec::{ComponentCodec, ComponentPayload};

use crate::environment::EnvironmentComponent;
use crate::light::Light;
use crate::mesh3d::MeshRenderer;
use crate::quad::Quad;
use crate::render_mode::RenderMode;
use crate::sprite::SpriteComponent;
use crate::visibility::Visibility;

macro_rules! component_payload {
    ($type:ty, $parse:path) => {
        impl ComponentPayload for $type {
            fn parse_component(value: &str) -> Result<Self, String> {
                $parse(value).map_err(|error| error.to_string())
            }
        }
    };
}

component_payload!(Light, Light::from_component_str);
component_payload!(RenderMode, RenderMode::from_component_str);
component_payload!(Visibility, Visibility::from_component_str);

impl ComponentPayload for EnvironmentComponent {
    fn parse_component(value: &str) -> Result<Self, String> {
        Self::from_component_str(value).map_err(|error| error.to_string())
    }

    fn asset_paths(&self) -> Vec<String> {
        vec![self.map.clone()]
    }
}

impl ComponentPayload for MeshRenderer {
    fn parse_component(value: &str) -> Result<Self, String> {
        Self::from_component_str(value).map_err(|error| error.to_string())
    }

    fn asset_paths(&self) -> Vec<String> {
        if crate::mesh3d::is_builtin_mesh_path(&self.mesh) {
            Vec::new()
        } else {
            vec![self.mesh.clone()]
        }
    }
}

impl ComponentPayload for Quad {
    fn parse_component(value: &str) -> Result<Self, String> {
        Self::from_component_str(value).map_err(|error| error.to_string())
    }

    fn asset_paths(&self) -> Vec<String> {
        self.texture.iter().cloned().collect()
    }
}

impl ComponentPayload for SpriteComponent {
    fn parse_component(value: &str) -> Result<Self, String> {
        Self::from_component_str(value).map_err(|error| error.to_string())
    }

    fn asset_paths(&self) -> Vec<String> {
        vec![self.texture.clone()]
    }
}

/// `Light`：颜色/强度/类型/范围。不引用资源。
fn validate_light(value: &str) -> Result<(), String> {
    Light::from_component_str(value)
        .map(|_| ())
        .map_err(|error| error.to_string())
}

/// `MeshRenderer`：网格路径 + 材质。资源路径 = `mesh`。
fn validate_mesh(value: &str) -> Result<(), String> {
    MeshRenderer::from_component_str(value)
        .map(|_| ())
        .map_err(|error| error.to_string())
}

fn mesh_assets(value: &str) -> Vec<String> {
    // 解析失败时返回空：资源缺失的可见性归资源库依赖图，场景编译不重复报同一件事。
    MeshRenderer::from_component_str(value)
        .map(|renderer| {
            // P3-R219：名单只列 terrain/water ⇒ `__ground_plane__`（示例工程 5 份场景真在用）
            // 和 `__cells__` 被当成资源路径上报给依赖图，断链审计于是给每张内置地面列一行
            // 永远修不好的假断链。改问唯一的哨兵判定。
            if crate::mesh3d::is_builtin_mesh_path(&renderer.mesh) {
                Vec::new()
            } else {
                vec![renderer.mesh]
            }
        })
        .unwrap_or_default()
}

/// `Quad`：矩形几何 + 可选贴图。资源路径 = `texture`（可选）。
fn validate_quad(value: &str) -> Result<(), String> {
    Quad::from_component_str(value)
        .map(|_| ())
        .map_err(|error| error.to_string())
}

fn quad_assets(value: &str) -> Vec<String> {
    Quad::from_component_str(value)
        .ok()
        .and_then(|quad| quad.texture)
        .into_iter()
        .collect()
}

/// `Sprite`：贴图 + 尺寸/锚点/着色/排序/翻转/九宫格。资源路径 = `texture`。
fn validate_sprite(value: &str) -> Result<(), String> {
    SpriteComponent::from_component_str(value)
        .map(|_| ())
        .map_err(|error| error.to_string())
}

fn sprite_assets(value: &str) -> Vec<String> {
    SpriteComponent::from_component_str(value)
        .map(|sprite| vec![sprite.texture])
        .unwrap_or_default()
}

/// `RenderMode`：显式 2D 显示模式（world / overlay / screen）。不引用资源。
fn validate_render_mode(value: &str) -> Result<(), String> {
    RenderMode::from_component_str(value)
        .map(|_| ())
        .map_err(|error| error.to_string())
}

/// `Environment`：环境贴图 + intensity/rotation。资源路径 = `map`。
fn validate_environment(value: &str) -> Result<(), String> {
    EnvironmentComponent::from_component_str(value)
        .map(|_| ())
        .map_err(|error| error.to_string())
}

fn environment_assets(value: &str) -> Vec<String> {
    EnvironmentComponent::from_component_str(value)
        .map(|environment| vec![environment.map])
        .unwrap_or_default()
}

static LIGHT: ComponentCodec =
    ComponentCodec::new("Light", validate_light).with_typed_payload::<Light>();
static ENVIRONMENT: ComponentCodec = ComponentCodec::new("Environment", validate_environment)
    .with_assets(environment_assets)
    .with_typed_payload::<EnvironmentComponent>();
static MESH: ComponentCodec = ComponentCodec::new("MeshRenderer", validate_mesh)
    .with_assets(mesh_assets)
    .with_typed_payload::<MeshRenderer>();
static QUAD: ComponentCodec = ComponentCodec::new("Quad", validate_quad)
    .with_assets(quad_assets)
    .with_typed_payload::<Quad>();
static SPRITE: ComponentCodec = ComponentCodec::new("Sprite", validate_sprite)
    .with_assets(sprite_assets)
    .with_typed_payload::<SpriteComponent>();
static RENDER_MODE: ComponentCodec =
    ComponentCodec::new("RenderMode", validate_render_mode).with_typed_payload::<RenderMode>();
static VISIBILITY: ComponentCodec = ComponentCodec::new("Visibility", |value| {
    Visibility::from_component_str(value)
        .map(|_| ())
        .map_err(|error| error.to_string())
})
.with_typed_payload::<Visibility>();

/// 本 crate 负责的七个组件 codec。组合根把它们与 UI/Spine codec 一起装表。
#[must_use]
pub fn scene_codecs() -> &'static [&'static ComponentCodec] {
    static CODECS: [&ComponentCodec; 7] = [
        &LIGHT,
        &ENVIRONMENT,
        &MESH,
        &QUAD,
        &SPRITE,
        &RENDER_MODE,
        &VISIBILITY,
    ];
    &CODECS
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 七个名字：渲染组件、Environment 和实体 Visibility。
    #[test]
    fn codecs_cover_every_render_component_name() {
        let names: Vec<&str> = scene_codecs().iter().map(|codec| codec.name()).collect();
        assert_eq!(
            names,
            vec![
                "Light",
                "Environment",
                "MeshRenderer",
                "Quad",
                "Sprite",
                "RenderMode",
                "Visibility"
            ]
        );
    }

    /// 校验必须**与归属 crate 的解析器同源**：这里用几组真实载荷，合法就过、坏的就拒。
    #[test]
    fn validation_matches_the_owner_crate_parsers() {
        assert!(SPRITE.validate("texture=a.png;size=16x16").is_ok());
        assert!(SPRITE.validate("texture=a.png;size=abc").is_err());

        assert!(MESH.validate("mesh=assets/models/hero.glb").is_ok());
        assert!(MESH.validate("mesh").is_err());
        assert!(
            MESH.validate("mesh=__terrain__?size=240&res=96&amp=2.4&seed=7")
                .is_ok()
        );
        assert!(MESH.validate("mesh=__terrain__?size=0").is_err());
        assert!(
            MESH.validate("mesh=__water__?size=10&res=8&y=0.06&amp=0.02&seed=3")
                .is_ok()
        );
        assert!(MESH.validate("mesh=__water__?size=0").is_err());
        assert!(
            ENVIRONMENT
                .validate("map=assets/env/studio.rlenv;intensity=1.5")
                .is_ok()
        );
        assert!(ENVIRONMENT.validate("map=assets/env/studio.png").is_err());

        assert!(RENDER_MODE.validate("mode=world").is_ok());
        assert!(RENDER_MODE.validate("mode=nonsense").is_err());

        assert!(QUAD.validate("size=8,8;color=1,1,1,1").is_ok());
    }

    /// 资源路径要能被场景层拿去问资源库；解析不了时返回空而不是报错。
    #[test]
    fn asset_paths_are_reported_or_empty_never_error() {
        assert_eq!(
            SPRITE.asset_paths("texture=assets/a.png;size=8x8"),
            vec!["assets/a.png".to_owned()]
        );
        assert_eq!(
            MESH.asset_paths("mesh=assets/hero.glb"),
            vec!["assets/hero.glb".to_owned()]
        );
        assert!(
            MESH.asset_paths("mesh=__terrain__?size=240&res=96&amp=2.4&seed=7")
                .is_empty()
        );
        assert!(
            MESH.asset_paths("mesh=__water__?size=10&res=8&y=0.06&amp=0.02&seed=3")
                .is_empty()
        );
        // P3-R219：这两张以前漏在名单外 ⇒ 哨兵串被当成资源路径上报进依赖图。
        // 反面对照：把 `mesh_assets` 改回 terrain/water 两项，下面两条一起红。
        assert!(MESH.asset_paths("mesh=__ground_plane__").is_empty());
        let cells = crate::cellmesh::CellMeshSpec::new(0.5, [0.0, 0.0, 0.0], [4, 4, 4]).mesh_path();
        assert!(
            MESH.asset_paths(&format!("mesh={cells}")).is_empty(),
            "逐格巢体的规格串不是资源路径：约 700 字节的 bits 段进依赖图就是假断链"
        );
        // 形状像哨兵但参数非法：仍然不是资源路径（不写进依赖图），拒绝由 validate 那一侧负责。
        assert!(MESH.asset_paths("mesh=__terrain__?size=0").is_empty());
        assert_eq!(
            ENVIRONMENT.asset_paths("map=assets/env/studio.hdr"),
            vec!["assets/env/studio.hdr".to_owned()]
        );
        assert!(QUAD.asset_paths("size=8,8;color=1,1,1,1").is_empty());
        assert!(MESH.asset_paths("not a payload").is_empty());
        assert!(LIGHT.asset_paths("type=directional").is_empty());
    }
}
