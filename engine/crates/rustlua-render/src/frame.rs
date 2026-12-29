//! Frame-level data structures shared between the scene layer (which produces
//! them each frame) and the renderer (which consumes them).

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

use crate::font::FontAtlas;
use crate::layer::RenderLayer;
use crate::light::{Light, PointLight};
use crate::spine_mesh::SpineMesh;
use crate::sprite_batch::SpriteDrawBatch;
use bytemuck::{Pod, Zeroable};
use rustlua_camera::camera::{Camera3D, RenderView};
use rustlua_math::math3d::{Aabb3, Mat4};

/// Vertex format for the 2D textured overlay pass.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct OverlayVertex {
    pub position: [f32; 2],
    pub uv: [f32; 2],
    pub color: [f32; 4],
    /// `1` = signed-distance-field glyph (text); shader applies smoothstep.
    pub sdf: u32,
    /// NDC 深度（G12 P2 原型，B 候选的布局面）。默认 `0.0`（最近）⇒ 在
    /// `LessEqual` 深度测试下恒通过，既有 2D/UI 画面逐字不变；只有显式启用
    /// 深度附件的探针档才让非 0 值参与逐像素遮挡。见
    /// `rustlua-gpu/src/renderer/tests/g12_b_prototype_perf.rs`。
    pub depth: f32,
}

/// WP6 单趟化：让 2D 批处理直接把顶点写成宿主布局，省掉中间那份 `SpriteVertex`。
/// 核心只提供 NDC 位置/UV/颜色，`sdf` 是宿主自己的字段，因此由这里补 0。
impl crate::sprite_batch::OverlayVertexSink for OverlayVertex {
    fn placeholder() -> Self {
        Self {
            position: [0.0; 2],
            uv: [0.0; 2],
            color: [0.0; 4],
            sdf: 0,
            depth: 0.0,
        }
    }

    fn from_ndc(position: [f32; 2], uv: [f32; 2], color: [f32; 4]) -> Self {
        Self {
            position,
            uv,
            color,
            sdf: 0,
            depth: 0.0,
        }
    }
}

/// WP6 世界 Sprite 顶点：位置是**世界坐标** `(x, y, z)`，投影由顶点着色器用
/// `Camera2D::view_projection` 完成。`z` 来自 `Sprite::z`，深度通道据此做深度测试。
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable, PartialEq)]
pub struct WorldSpriteVertex {
    pub position: [f32; 3],
    pub uv: [f32; 2],
    pub color: [f32; 4],
}

impl crate::sprite_batch::WorldSpriteVertexSink for WorldSpriteVertex {
    fn placeholder() -> Self {
        Self {
            position: [0.0; 3],
            uv: [0.0; 2],
            color: [0.0; 4],
        }
    }

    fn from_world(position: [f32; 3], uv: [f32; 2], color: [f32; 4]) -> Self {
        Self {
            position,
            uv,
            color,
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct VectorTextVertex {
    pub position: [f32; 2],
    pub local: [f32; 2],
    pub glyph_id: u32,
    pub color: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct VectorGlyphSnapshot {
    pub segment_start: u32,
    pub segment_count: u32,
    pub _padding: [u32; 2],
    pub bounds: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct VectorSegmentSnapshot {
    pub start: [f32; 2],
    pub end: [f32; 2],
    pub bounds: [f32; 4],
}

/// One draw range over the scene vertex buffer, bound to a texture.
/// `texture == 0` selects the built-in white texture; `texture == i > 0`
/// selects `paths[i - 1]`. `sdf == true` draws through the Linear SDF pipeline.
pub struct SceneDraw {
    pub texture: u32,
    pub start: u32,
    pub count: u32,
    pub sdf: bool,
    /// 混合渲染：`true` 表示小字号 bitmap 路径（Nearest 采样 + MSDF 阈值化）。
    /// 仅当 `sdf == true` 时有意义。
    pub bitmap: bool,
    pub vector: bool,
    /// WP6：这段几何属于哪个渲染层。世界内容与屏幕内容因此可以被区分开——
    /// 世界 Sprite 深度通道只吃世界层，屏幕 UI 永远留在屏幕空间。
    pub render_layer: RenderLayer,
}

impl SceneDraw {
    /// 世界内容（精灵 / 瓦片 / 世界文字）。
    #[must_use]
    pub const fn world(texture: u32, start: u32, count: u32) -> Self {
        Self {
            texture,
            start,
            count,
            sdf: false,
            bitmap: false,
            vector: false,
            render_layer: RenderLayer::World2D,
        }
    }

    /// 屏幕空间 UI 文本/图片（按设计分辨率布局，不受世界相机影响）。
    #[must_use]
    pub const fn screen_ui(texture: u32, start: u32, count: u32) -> Self {
        Self {
            render_layer: RenderLayer::ScreenUI,
            ..Self::world(texture, start, count)
        }
    }

    /// G09：世界 UI（跟随角色的动态 UI），落 `RenderLayer::WorldUI` 桶。
    ///
    /// 与世界内容、叠加内容、屏幕 UI 共用同一条 2D 管线与顶点缓冲；层只决定绘制先后，
    /// 不引入新通道、不参与深度（见 `layer.rs` 的 `WorldUI` 说明）。
    #[must_use]
    pub const fn world_ui(texture: u32, start: u32, count: u32) -> Self {
        Self {
            render_layer: RenderLayer::WorldUI,
            ..Self::world(texture, start, count)
        }
    }

    /// 世界之上的叠加内容（HUD、调试绘制、性能浮层）。
    #[must_use]
    pub const fn overlay(texture: u32, start: u32, count: u32) -> Self {
        Self {
            render_layer: RenderLayer::Overlay2D,
            ..Self::world(texture, start, count)
        }
    }

    /// 标记 SDF 文本（字体距离场走 Linear 采样管线）。
    #[must_use]
    pub const fn with_sdf(mut self, sdf: bool) -> Self {
        self.sdf = sdf;
        self
    }

    /// 标记 bitmap 文本（小字号 Nearest 采样 + MSDF 阈值化）。
    #[must_use]
    pub const fn with_bitmap(mut self, bitmap: bool) -> Self {
        self.bitmap = bitmap;
        self
    }
}

/// Sentinel paths resolved by the renderer to built-in textures instead of
/// files: the white 1x1 (bars/particles) and the built-in 5x7 glyph atlas.
pub const WHITE_TEXTURE_PATH: &str = "__white__";
pub const ATLAS_TEXTURE_PATH: &str = "__builtin_text_atlas__";
pub const FONT_ATLAS_TEXTURE_PATH: &str = "__font_atlas__";

/// Namespace for per-Text custom font texture ids so they can never collide
/// with ordinary png/jpg texture paths in `SceneMesh.paths`.
pub const FONT_TEXTURE_PREFIX: &str = "font://";

/// The namespaced texture path identifying a custom font atlas in `paths`
/// (e.g. `font://assets/fonts/x.ttf`).
#[must_use]
pub fn font_texture_path(asset: &str) -> String {
    format!("{FONT_TEXTURE_PREFIX}{asset}")
}

/// Is this a namespaced custom-font texture path?
#[must_use]
pub fn is_font_texture_path(path: &str) -> bool {
    path.starts_with(FONT_TEXTURE_PREFIX)
}

/// 整物理 ppem 覆盖率图集的纹理路径（同样落在 `font://` 命名空间里，于是渲染器
/// 按自定义字体上传，复用 `Rgba8Unorm` + Nearest 绑定）。`asset` 为空表示默认字体。
///
/// ppem 必须进路径：不同 ppem 是不同的图集，同一帧里 11px 与 14px 的文字不能共用
/// 一张纹理。
#[must_use]
pub fn hinted_texture_path(asset: &str, ppem: u16) -> String {
    let asset = if asset.trim().is_empty() {
        "__default__"
    } else {
        asset
    };
    format!("{FONT_TEXTURE_PREFIX}hinted/{ppem}/{asset}")
}

/// Strips the namespace, returning the font asset path.
#[must_use]
pub fn font_asset_from_texture_path(path: &str) -> &str {
    path.strip_prefix(FONT_TEXTURE_PREFIX).unwrap_or(path)
}

/// Scene geometry plus the texture paths its draw ranges reference.
pub struct SceneMesh {
    pub vertices: Vec<OverlayVertex>,
    pub draws: Vec<SceneDraw>,
    /// WP6 世界 Sprite（世界坐标 + z）：开关打开时精灵走这条路径，用顶点着色器投影并参与
    /// 深度测试；关闭时为空，精灵仍走上面的 NDC overlay 路径。
    pub world_sprites: Vec<WorldSpriteVertex>,
    /// `world_sprites` 的绘制分段（纹理下标与既有 `SpriteDrawBatch` 同一语义）。
    pub world_sprite_draws: Vec<SpriteDrawBatch>,
    /// M84 P1：Spine 三角网格通道。与 world sprite 共用相机/视口/深度，
    /// 但保留索引 draw order，不参与 sprite 合批。空时渲染器零成本跳过。
    pub spines: SpineMesh,
    pub paths: Vec<String>,
    /// docs/54 §4.4：与 [`Self::paths`] **同序**的运行时资源身份。
    ///
    /// `paths` 每帧按注册顺序重建，因此下标本身不是身份——同一个下标在相邻两帧可以指两个不同的
    /// 资源。句柄由 [`rustlua_assets::asset_handle::AssetStore`] 保证"同路径恒同句柄"，渲染器因此
    /// 可以用它做 O(1) 的贴图缓存查找，并在资源被释放后认出失效引用。
    ///
    /// 空 = 这是宿主**手写**的 `SceneMesh`（没有身份）：渲染器回退到按路径解析，行为与收敛前一致。
    pub path_handles: Vec<rustlua_assets::asset_handle::AssetHandle>,
    /// Current CJK font atlas pixels; `pixels` empty means unchanged since last upload.
    pub font_atlas: Option<FontAtlasPixels>,
    /// Per-Text custom font atlases touched this frame. `pixels` empty means
    /// unchanged since the last upload to this renderer.
    pub custom_font_atlases: Vec<CustomFontAtlasPixels>,
    pub vector_vertices: Vec<VectorTextVertex>,
    pub vector_glyphs: Vec<VectorGlyphSnapshot>,
    pub vector_segments: Vec<VectorSegmentSnapshot>,
}

/// RGBA8 pixels of the CJK glyph atlas, with a monotonic revision for uploads.
pub struct FontAtlasPixels {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
    pub version: u64,
}

/// Pixels of one custom (per-Text) font atlas. `key` is the namespaced id used
/// both in `SceneMesh.paths` for SDF runs and by the renderer to key its upload.
pub struct CustomFontAtlasPixels {
    pub key: String,
    pub pixels: FontAtlasPixels,
}

/// A handle to one font atlas, shared across `RuntimeScene` rebuilds so MSDF
/// glyphs are rasterized once (editor Scene View / Play reuse the same atlas).
pub type FontHandle = Arc<Mutex<FontAtlas>>;

/// Editor-injected shared cache of per-Text custom font atlases, keyed by the
/// namespaced font id (`font://...`). Standalone runtimes use their own fresh map.
pub type FontAtlasMap = Arc<Mutex<HashMap<String, FontHandle>>>;

/// A handle to one vector-outline font atlas, shared across `RuntimeScene`
/// rebuilds so outlines are parsed/extracted once.
pub type VectorFontHandle = Arc<Mutex<crate::font::FontVectorAtlas>>;

/// A handle to one integer-ppem hinted coverage atlas.
pub type HintedFontHandle = Arc<Mutex<crate::hinted::HintedAtlas>>;

/// Shared cache of hinted coverage atlases, keyed by
/// [`hinted_texture_path`]（字体 + ppem）。同一字体在不同 ppem 下各一张。
pub type HintedAtlasMap = Arc<Mutex<HashMap<String, HintedFontHandle>>>;

/// Editor-injected shared cache of per-Text vector outline atlases, keyed by
/// the namespaced font id (`font://...`).
pub type VectorAtlasMap = Arc<Mutex<HashMap<String, VectorFontHandle>>>;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BoundsSource {
    Mesh,
    Fallback,
}

/// One draw entity's local-space bounds used by renderer and editor picking.
pub struct Scene3dBounds {
    pub local_aabb: Aabb3,
    pub source: BoundsSource,
}

/// marks a skinned drawable whose joint matrices are uploaded per frame.
pub struct Scene3dDrawable {
    pub entity: rustlua_ecs::spatial_transform::SceneEntityId,
    /// 实体名。P2 起是 `Arc<str>`：提取期的名字表本身就用 Arc 存，
    /// 这样每帧每实体只是 +1 引用计数，不再复制字符串（10k 实体曾经是每帧 1 万次分配）。
    pub name: std::sync::Arc<str>,
    /// 网格路径。P2 起是 `Arc<str>`：同一网格的 N 个实体共享同一个 Arc，
    /// 提取期不再逐实体克隆 `String`（10k 实体场景里通常只有几十种网格）。
    pub mesh_path: std::sync::Arc<str>,
    /// 可选的 `.material` 覆盖（项目相对路径）。`None` = 用 glTF 内嵌材质；
    /// 解析/加载失败时渲染器告警并回退到内嵌材质，不会静默改观感。
    /// P2 起是 `Arc<str>`，理由同 `mesh_path`（同一材质的多个实体共享）。
    pub material: Option<std::sync::Arc<str>>,
    /// docs/54 §4.4：与 `mesh_path` 对应的运行时资源身份。渲染器用它做 O(1) 的网格缓存查找，
    /// 因此"同一个网格"跨帧可比、也不会因为路径字符串相同而重复解析。
    ///
    /// `None` = 宿主自己拼的 `Scene3d`（编辑器预览、测试夹具）：渲染器回退到按路径解析，行为与
    /// 收敛前一致。
    pub mesh_handle: Option<rustlua_assets::asset_handle::AssetHandle>,
    pub model: Mat4,
    pub palette: Vec<Mat4>,
    /// 实例批次的实例矩阵（**世界坐标**，每份一份模型矩阵）。
    ///
    /// 空 = 普通 drawable，只画 `model` 那一份；非空 = 这一份 drawable 承载 N 个实例
    /// （`InstanceBatch3D` 的路径），渲染器逐实例剔除后合进同一次实例化绘制。
    pub instances: Vec<Mat4>,
    pub bounds: Scene3dBounds,
}

/// Per-frame 3D render state gathered from the runtime world: the active
/// camera, the active directional light, and the drawables (entities with
/// `Transform3D` + `MeshRenderer`).
///
/// 相机拆分批 7：视图**在这里就成帧**（[`Scene3d::view`]）。此前宿主每帧把目标宽高比写回
/// `Camera3D::aspect_ratio`，渲染器在"宿主没声明视图"时再按那个字段现算一次矩阵——于是比例
/// 有两份状态（组件里的 vs 实际用的）。现在提取一台相机的同时按**视口**烘焙视图：宿主声明的
/// `FrameViews` 与渲染器的历史回退吃的是同一份矩阵的**同一个来源**，组件载荷一个字节都没被改写。
pub struct Scene3d {
    /// 本帧生效的相机**载荷**（姿态与投影参数；宽高比不在组件里，见 `Viewport::aspect`）。
    pub camera: Camera3D,
    /// 本帧的视图契约：矩阵按视口烘焙（`baked()` 为 `None` = 这台相机退化）。
    pub view: RenderView,
    /// 方向光（平行光）：投影阴影的那一盏。
    pub light: Light,
    /// 本帧参与着色的点光源（最多 [`crate::light::MAX_POINT_LIGHTS`] 盏）；渲染器可从中按距离选最多 8 盏投影。
    pub point_lights: Vec<PointLight>,
    pub drawables: Vec<Scene3dDrawable>,
}
