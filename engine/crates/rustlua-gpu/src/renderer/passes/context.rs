//! [`PassContext`]：`render_passes` 各渲染通道共享的帧级上下文，只装**一帧内**有效、要跨通道边界
//! 传递的值；每个字段都对应 `render_passes` 原来的一个参数或局部变量。本文件不含搬来的代码，
//! 只声明这个结构体（WP12 留下的另开工作包，见 `passes.rs` 文件头；纯搬运，不改语义）。

use rustlua_camera::camera::Viewport;
use rustlua_math::math3d::{Mat4, Vec3};
use rustlua_render::frame::{Scene3d, SceneMesh};
use rustlua_render::post_process::PostProcess;
use rustlua_render::render_plan::{RenderPass, RenderPlan};
use rustlua_render::render_settings::IblMode;
use web_time::Instant;

use super::super::arena::NormalMatrixSlice;
use super::super::pipeline_cache::{ColorTarget, Shading};
use super::super::world_sprite::WorldSpriteView;
use super::super::{FrameDraw, RenderFrameMetrics};

/// 一帧内各渲染通道共享的上下文，由 `prepare_pass_frame` 在准备段末尾装好。
///
/// 两个与借用有关的取舍（都不改行为）：
/// - 视图句柄存**自有**的 `wgpu::TextureView`（Arc 克隆，廉价），不借用 `Renderer` 的字段或
///   `prepare_pass_frame` 的局部变量——否则结构体自引用，`&mut PassContext` 就过不了通道边界。
/// - 时间戳查询集不在这里：`PassTimestamps<'a>` 借用查询集，二者不能同处一个结构体，所以它仍是
///   `render_passes` 的局部变量，按参数逐个传给通道方法。
pub(super) struct PassContext<'a> {
    // —— `render_passes` 原来的参数 ——
    pub(super) encoder: &'a mut wgpu::CommandEncoder,
    pub(super) mesh: &'a SceneMesh,
    pub(super) scene3d: Option<&'a Scene3d>,
    pub(super) final_view: &'a wgpu::TextureView,
    pub(super) target: (u32, u32),
    pub(super) include_ui: bool,
    // —— 准备段算出的帧级事实（声明顺序同 `prepare_pass_frame` 里的 `let`）——
    pub(super) overlays_need_scene: bool,
    /// M91：走了离屏特效路线时从 `self.effect_scene_view` 取出的句柄，收尾时放回。
    pub(super) effect_scene_view: Option<wgpu::TextureView>,
    /// 本帧场景色的去向：离屏特效视图或 `final_view`（自有句柄）。
    pub(super) view: wgpu::TextureView,
    pub(super) prep_started: Instant,
    pub(super) clear: Option<wgpu::Color>,
    pub(super) main_viewport: Option<Viewport>,
    pub(super) overlay_viewport: Option<Viewport>,
    pub(super) main_matrix: Option<Mat4>,
    pub(super) frame_draws: Vec<FrameDraw>,
    pub(super) shading: Shading,
    pub(super) ibl: IblMode,
    pub(super) metrics: RenderFrameMetrics,
    pub(super) shadow_caster_budget: f32,
    pub(super) shadow_caster_budget_sq: f32,
    pub(super) shadow_caster_camera: Vec3,
    pub(super) world_view: Option<WorldSpriteView>,
    pub(super) post_process: Option<PostProcess>,
    pub(super) post_route: bool,
    /// 后处理离屏场景色的句柄；收尾时放回 `self.post_process_scene_view`。
    pub(super) scene_view: Option<wgpu::TextureView>,
    /// Tonemap 之后各通道（2D/UI/矢量文字）写入的目标（自有句柄）。
    pub(super) draw_target: wgpu::TextureView,
    pub(super) hdr_active: bool,
    /// HDR 场景色的句柄；收尾时放回 `self.hdr_scene_view`。
    pub(super) hdr_view: Option<wgpu::TextureView>,
    /// 3D / 世界 Sprite / 粒子写入的目标：HDR 视图或 `draw_target`（自有句柄）。
    pub(super) scene_target: wgpu::TextureView,
    pub(super) color_target: ColorTarget,
    pub(super) cutaway_both_sides: bool,
    pub(super) water_plane: Option<[f32; 4]>,
    pub(super) planar_reflection: bool,
    pub(super) plan: RenderPlan,
    // —— 在通道之间流动的状态 ——
    // 深度附件是否已被本帧某个 pass 清过。共用深度时"谁先画谁清"、后面的 pass 只 Load；
    // 否则精灵与网格的深度就不是同一个空间里的值。
    pub(super) depth_cleared: bool,
    /// 本帧真的执行了的通道（收尾时与 `plan` 核对）。
    pub(super) executed: Vec<RenderPass>,
    /// `prepare_material_binds` 的产物：阴影 / 平面反射 / 不透明网格三条通道共用。
    pub(super) material_binds: Vec<wgpu::BindGroup>,
    pub(super) normal_slices: Vec<Option<NormalMatrixSlice>>,
    pub(super) indirect_args: Vec<Option<wgpu::Buffer>>,
}
