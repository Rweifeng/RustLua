use mlua::{Lua, Result as LuaResult, Value};
use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    path::{Path, PathBuf},
    rc::Rc,
};

// WP11 阶段 1：`script.rs` 拆为子目录。这里保留的骨架是**共享状态 + 运行时**，
// 搬出去的是三条自持的下层：错误/诊断、值桥、源码读取与 require 装配。
//
// `ScriptState` 刻意留在本文件（私有域 = `script` 模块）：Rust 的私有项对**定义模块及其所有
// 后代模块**可见，因此 `script::api::*`、`script::values` 都能直接读写它这 40 个私有字段，
// 不需要为拆分而把它们放宽成 `pub(super)`。反过来若把 `ScriptState` 移进 `state.rs`，
// 兄弟子模块就访问不到，得逐字段加属性——所以宁可让这个结构体待在最显眼的地方。
mod api;
/// 运行期未捕获错误的现场快照（栈 + 局部变量 + 实体摘要），与 `debug` 共用栈解析。
mod crash;
/// 无头调试核心：行级断点、单步、暂停快照（与 `progress` 共用一个全局钩子）。
pub mod debug;
/// 领域依赖的唯一登记处（生产代码只经 `domain::` 取领域类型）。
pub mod domain;
mod error;
mod guard;
mod prefab_host;
mod progress;
mod require;
mod runtime;
mod scene_spawn;
mod step;
mod transition;
mod values;
mod vgraph_trace;

// 跨 crate 的公开面（`editor` / `game_web` / `host` 用到）：消费方沿用的 `rustlua_scripting::script::*`
// 由 engine 的 core.rs 门面再导出，路径与拆分前一字不变。
pub use crash::{CrashSnapshot, EntitySummary, ScriptedEntity};
pub use debug::{
    Breakpoint, DebugAction, LocalVariable, PauseReason, PauseSnapshot, SourceLocation, StackFrame,
};
pub use error::{LuaBridgeError, ScriptDebugger, ScriptDiagnostic};
pub use guard::{
    BudgetSlot, CallbackBudget, ContainOutcome, DEFAULT_CALLBACK_ERROR_LIMIT, EntityHook,
    ScriptErrorPolicy, ScriptGuard,
};
pub use progress::{DEFAULT_INSTRUCTION_BUDGET, ScriptProgress, script_progress};
pub use require::{install_web_require, read_project_script};
pub use values::entity_lua_id;
pub use vgraph_trace::VgraphTraceEvent;

// WP11-USE:BEGIN
use domain::ecs::{
    entity::EntityId,
    particle::{Particle, ParticleEmitter, ParticleMode, ParticleSystem},
    particle_wind_grid::WindGrid,
    world::World,
};
use domain::gameplay::gameplay::GameClock;
use domain::gameplay::save_store::SaveStore;
use domain::lua_api::{Handle, ProjectRoot};
use domain::math::math2d::Vec2;
#[allow(unused_imports)] // 经 `script::tests` 的 `use super::*` 链供 `tests/camera.rs` 使用
use domain::math::math3d::Vec3;
use domain::scene::scene::SceneEntityId;
use error::ScriptFingerprint;
use values::{format_lua_value, lua_value_to_json};
// WP11-USE:END

/// 运行期 API 面的**事实源探针**：遍历 `_G`，剔除 Lua 标准库，导出「模块表 → 函数名（排序）」。
///
/// 两条门共用它，因此不会各写一份枚举而漂移：
/// - `host::sample_project` 的 API 覆盖率门（新增函数必须有演示）；
/// - `lua_api_surface_matches_baseline` 的快照门（清单必须与提交进仓库的基线一致）。
///
/// 快照门是 WP11（`tasks/done/WP11-script-rs拆分.md`）拆分 `script.rs` 的行为不变量守卫：
/// `register_api` 有过「同名函数注册两次、后者静默覆盖」的事故，人眼 diff 抓不住。
pub const LUA_API_PROBE: &str = r#"
(function()
    local stdlib = {
        string=true, table=true, math=true, io=true, os=true, coroutine=true,
        debug=true, utf8=true, package=true, _G=true, bit32=true, arg=true,
    }
    local out = {}
    for key, value in pairs(_G) do
        if type(value) == "table" and not stdlib[key] then
            local funcs = {}
            for field, inner in pairs(value) do
                if type(inner) == "function" then
                    funcs[#funcs + 1] = tostring(field)
                end
            end
            table.sort(funcs)
            out[#out + 1] = { name = tostring(key), funcs = funcs }
        end
    end
    table.sort(out, function(a, b) return a.name < b.name end)
    return { tables = out }
end)()
"#;

// 测试专用：反向名索引的重建次数。契约是「改名才重建、稳态反查零重建」，而重建产出的表与
// 重建前逐项相同——从外部观察不到，只能数次数（与 `rustlua-ecs` 的 `ORDER_REBUILDS` 同一手法）。
// 用 thread_local：`cargo test` 并行跑用例，全局计数会互相污染。

#[cfg(test)]
fn entity_name_rebuilds() -> u32 {
    crate::script::domain::ecs::entity_state::entity_name_rebuilds()
}

// 只在测试里用到（经 `script::tests` 的 `use super::*` 链）：用 `cfg(test)` 收口，
// 免得给生产构建留一个 `#[allow(unused_imports)]` 的口子。
#[cfg(test)]
use crate::script::domain::ecs::tilemap::Tilemap;
#[cfg(test)]
use crate::script::domain::ecs::transform::Transform;

/// 组合根注入的 `prefab.set_text` 写入端口（Debug 包装，见 [`ScriptState::prefab_text_writer`]）。
/// 参数：世界句柄、目标实体、新文字；返回 `true` = 该节点确实有 `Text` 组件并被改写。
type PrefabTextWriter =
    dyn Fn(&Handle<crate::script::domain::ecs::world::World>, EntityId, &str) -> bool;

/// 组合根注入的 `prefab.set_rect` 写入端口（Debug 包装，见 [`ScriptState::prefab_rect_writer`]）。
/// 参数：世界句柄、目标实体、authored 的 `UiLayout` 串、新的四条边；返回改写后的串
/// （`None` = 原串无效，调用方按报错处理）。
type PrefabRectWriter = dyn Fn(
    &Handle<crate::script::domain::ecs::world::World>,
    EntityId,
    &str,
    [f32; 4],
) -> Option<String>;

/// 组合根注入的 `prefab.set_text` 写入端口（Debug 包装，见 [`ScriptState::prefab_text_writer`]）。
pub(crate) struct PrefabTextPort(Box<PrefabTextWriter>);

impl std::fmt::Debug for PrefabTextPort {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("PrefabTextPort")
    }
}

/// 组合根注入的 `prefab.set_rect` 写入端口（Debug 包装，见 [`ScriptState::prefab_rect_writer`]）。
pub(crate) struct PrefabRectPort(Box<PrefabRectWriter>);

impl std::fmt::Debug for PrefabRectPort {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("PrefabRectPort")
    }
}

/// gameplay 域的四个能力单元句柄（见 [`LuaRuntime::gameplay_handles`]）。
///
/// 组合根拿它在装配期把"同一份状态"交给宿主与 Lua 绑定；两边各造一份就会出现
/// "脚本扣了钱、存档面板没变"这类同源分裂。
#[derive(Clone, Debug)]
pub struct GameplayHandles {
    pub clock: Handle<crate::script::domain::gameplay::gameplay::GameClock>,
    pub save: Handle<crate::script::domain::gameplay::save_store::SaveStore>,
    pub inventory: Handle<crate::script::domain::gameplay::inventory_state::InventoryState>,
    pub world_data: Handle<crate::script::domain::gameplay::world_data_state::WorldDataState>,
}

/// 运行期 prefab 实例重建布局节点所需的最小中立视图（宿主解算场景 UI 矩形用）。
///
/// 布局节点表（`UiSceneNode`）的计算已外移到宿主（UI 域类型不入本层）：本层只维护
/// **事实源**（实例登记表 + 组件串 + 隐藏子树根）与**修订号**，宿主看到修订号变了就
/// 拉这份视图重建整张节点表。
#[derive(Clone, Debug)]
pub struct PrefabLayoutInstance {
    /// 本实例每个节点的作者数据（槽位号 → 父槽位 + 组件串的当前值）。
    pub sources: Vec<PrefabLayoutSource>,
    /// 被隐藏的子树根（槽位号）：隐藏性沿父链向下继承，由宿主在重建时展开。
    pub hidden: BTreeSet<u64>,
}

/// [`PrefabLayoutInstance::sources`] 的单项：类型全是基础数据，宿主拿去拼 UI 域的节点源。
#[derive(Clone, Debug)]
pub struct PrefabLayoutSource {
    pub key: u64,
    pub parent: Option<u64>,
    pub components: BTreeMap<String, String>,
}

/// 一帧里最多排多少条待派发的 GPU burst（P3-R07-2）。
///
/// 这是"脚本在一帧内能要多少批 GPU 粒子"的硬上限：超出的 burst 当场回 CPU，因此队列不会
/// 变成第二个粒子池，也不会因为宿主没接线而无界涨内存。渲染器侧还有一道更贵的闸
/// （`MAX_GPU_PARTICLE_SYSTEMS` / `MAX_GPU_PARTICLE_SLOTS`），被拒的批照样回 CPU。
pub const MAX_GPU_BURSTS_PER_FRAME: usize = 32;

/// One Lua-declared continuous 3D emitter.
///
/// `key` is script-owned and stable across frames; the host maps it to a
/// renderer stream key. Re-declaring the same key updates in place (and rebuilds
/// if the emitter parameters changed).
#[derive(Clone, Debug, PartialEq)]
pub struct LuaParticleStream {
    pub key: String,
    pub position: [f32; 3],
    pub emitter: ParticleEmitter,
}

/// 组件装配器：组件名 →「把这条载荷装进世界」。
///
/// 为什么需要它：`spawn_entity_components` 是「组件名 → 组件类型」的唯一映射点，而组件类型
/// 住在各自的领域 crate 里。只要本层直接写 `if let Some(value) = components.get("Camera")`，
/// 这条依赖边就删不掉——哪怕绑定早就搬走了。
///
/// 有了这张表，本层只认**名字**：谁把组件装进世界由组合根决定（它本来就依赖全部领域 crate）。
/// 表按名字排序（`BTreeMap`），装配顺序因此是确定的——与原来手写 if 链的固定顺序一致。
/// 第四个参数是工程根（未设置时为 `None`）：资源类组件（`.anim` 片段、glTF 模型、UI 图集）
/// 的装配要按工程根解析相对路径。类型知识在领域 crate，路径解析也该在组合根完成——本层
/// 只把已有的工程根原样递过去，不认识具体资源类型。
pub(crate) type ComponentApplier =
    Box<dyn Fn(&mut World, EntityId, &str, Option<&std::path::Path>) -> Result<(), String>>;
pub(crate) type TypedComponentApplier = Box<
    dyn Fn(
        &mut World,
        EntityId,
        &crate::script::domain::scene::typed_scene::TypedComponent,
        Option<&std::path::Path>,
    ) -> Result<(), String>,
>;

/// 领域登记过的组件装配器（见 [`ComponentApplier`]）。
///
/// `Debug` 手写：闭包没有 `Debug`，但 `ScriptState` 的 `Debug` 被诊断路径用着，不能丢。
#[derive(Default)]
pub(crate) struct ComponentAppliers {
    entries: std::collections::BTreeMap<&'static str, ComponentApplier>,
    typed_entries: std::collections::BTreeMap<&'static str, TypedComponentApplier>,
}

pub(crate) type SceneCompilerFn = dyn Fn(
        &crate::script::domain::scene::scene::Scene,
    ) -> Result<crate::script::domain::scene::typed_scene::TypedScene, String>
    + 'static;

#[derive(Clone)]
pub(crate) struct TypedSceneCompiler(pub(crate) std::rc::Rc<SceneCompilerFn>);

impl std::fmt::Debug for TypedSceneCompiler {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("TypedSceneCompiler(..)")
    }
}

impl ComponentAppliers {
    pub(crate) fn insert(&mut self, component: &'static str, applier: ComponentApplier) {
        self.entries.insert(component, applier);
    }

    pub(crate) fn get(&self, component: &str) -> Option<&ComponentApplier> {
        self.entries.get(component)
    }

    pub(crate) fn insert_typed(&mut self, component: &'static str, applier: TypedComponentApplier) {
        self.typed_entries.insert(component, applier);
    }

    pub(crate) fn get_typed(&self, component: &str) -> Option<&TypedComponentApplier> {
        self.typed_entries.get(component)
    }
}

impl std::fmt::Debug for ComponentAppliers {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ComponentAppliers")
            .field("names", &self.entries.keys().collect::<Vec<_>>())
            .field(
                "typed_names",
                &self.typed_entries.keys().collect::<Vec<_>>(),
            )
            .finish()
    }
}

#[derive(Debug, Default)]
pub(crate) struct ScriptState {
    delta_seconds: f32,
    quit_requested: bool,
    /// 世界的能力单元（P1 ⑤-7：ECS 世界从 `ScriptState` 的内联字段变成可共享的句柄）。
    ///
    /// 这一步**只换借用面**，不搬绑定位置：`state.world()` / `state.world_mut()` 是调用点的
    /// 短写（字段与同名方法在 Rust 里是两个命名空间）。宿主仍走 `with_world`/`with_world_mut`，
    /// 绑定仍在 `script/api/*`——等 `transform`/`entity` 这些模块搬到 owning crate 时，
    /// 它们拿的是同一个 `Handle<World>`，不需要 VM 宿主当中间人。
    world: Handle<World>,
    scene: Option<String>,
    scene_pending_load: Option<String>,
    /// 工程根的能力单元（P1 ⑤-4c）：绑定（`data.*` 等）与宿主读同一份，
    /// 因此运行期 `set_project_root` 对已装好的绑定立即生效（不需要重装 VM）。
    project_root: Handle<ProjectRoot>,
    /// 懒加载的字体度量探针（`ui.measure_text` 用）：只读覆盖与 advance、
    /// 不光栅化字形、不占渲染图集内存。`None` = 从未尝试加载。
    font_probe: Option<Option<crate::script::domain::render::font::FontProbe>>,
    /// hinted 档的设计→物理比例（宿主在 `text_render_mode = "hinted"` 时写入）。
    /// `ui.measure_text` 用它把字号量化到整数物理 ppem——渲染侧 `build_hinted` 就这么
    /// 排的，不量化会让度量比实画窄 3~4%。非 hinted 档为 `None`（设计像素口径）。
    text_hint_scale: Option<f32>,
    /// 玩家设置根目录（P3）：发布包 → 用户数据目录（`%APPDATA%\<app>`），
    /// 开发工程 → 项目根（编辑器与验收样例直接检查工程内的 `settings.toml`）。
    /// 未设置时退回 `project_root`。
    settings_root: Option<PathBuf>,
    /// 上一次 Lua `update()` 的耗时（微秒）。宿主把它累加进 `PerformanceStats::lua_ms`
    /// ——这个指标此前只有单测在写，真实运行恒为 `0.000`（P4 接线，见 `docs/37` 5-6）。
    last_update_micros: u64,
    /// 上一次 Lua `on_frame()` 的耗时（微秒）。与 `last_update_micros` 分开记：
    /// 一个渲染帧里 `update()` 可能跑 N 次而 `on_frame()` 只跑一次，混在一起会把
    /// "每帧表现层成本"算成"每次逻辑步成本"。
    last_frame_micros: u64,
    /// 世界数据域的能力单元（P1 ⑤-4c：状态与绑定都归 `rustlua-gameplay`）。
    world_data: Handle<crate::script::domain::gameplay::world_data_state::WorldDataState>,
    particles: ParticleSystem,
    /// 领域登记的组件装配器（见 [`ComponentAppliers`]）：本层按名字转交，不认识类型。
    component_appliers: ComponentAppliers,
    /// Production scene compiler injected by the host composition root.
    scene_compiler: Option<TypedSceneCompiler>,
    /// Lua 声明的 3D 连续发射器。宿主每帧快照后同步给渲染器的环形流；
    /// 与场景 `ParticleEmitter{rate>0,mode=gpu}` 共用同一条渲染通道。
    /// 脚本显式 `particles.stop_stream3d` 才移除——没有 TTL，避免每帧都要重新声明。
    particle_streams: Vec<LuaParticleStream>,
    /// P3-R07-2：`mode=gpu` 的 burst 先进这条队列，宿主在同一帧里把它们交给渲染器
    /// （`RuntimeScene::dispatch_gpu_particle_bursts`）。
    ///
    /// 为什么不直接进 CPU 池：那样 GPU 永远拿不到它们，`mode=gpu` 就只是句空话。
    /// 为什么不只是进队列：宿主没来接（编辑器停 Play、纯脚本单测、无渲染器的 headless 跑法）
    /// 时粒子会卡在队列里——**既没被模拟也没被画**，那是丢粒子。所以下一次脚本步进开头会把
    /// 还没被取走的残留倒回 CPU 池（[`LuaRuntime::flush_gpu_bursts`]），队列长度因此恒 ≤ 一帧。
    gpu_bursts: Vec<([f32; 3], ParticleEmitter)>,
    /// 累计有多少次 `mode=gpu` 的 burst 因为队列已满而直接落在 CPU 上（诊断用）。
    gpu_burst_overflow: usize,
    /// 渲染域的脚本可见状态（P1 ⑤-10：本帧主光的选择归 `rustlua-render`）。
    renderable: Handle<crate::script::domain::render::renderable_lua::RenderableState>,
    /// M82-B2：程序化贴图注册表（`texture.generate/free` 写、宿主每帧取走上传）。
    /// 维度无关基底，与 `renderable` 同属渲染域能力单元。
    texture_gen: Handle<crate::script::domain::render::texture_lua::TextureGenState>,
    /// 脚本覆盖的渲染参数（fog/cloud/water/exposure/post-fx/clip/stats…）。
    ///
    /// 原本是 21 个散落的 `render_*: Option<..>` 字段，2026-11-17 收成渲染域的能力单元
    /// （`docs/62` P1 阶段 4e）：写入方 `api::render_tuning` 与宿主的渲染接线拿同一个句柄。
    /// `None` = 脚本没碰过，宿主按场景/渲染器默认值走（见 `RenderOverrides` 文档）。
    render_overrides: Handle<crate::script::domain::render::render_overrides::RenderOverrides>,
    /// 游戏时钟的能力单元（P1 ⑤-5：时钟类型与推进规则归 `rustlua-gameplay`，
    /// 绑定见 `rustlua_gameplay::clock_lua`，宿主推进见 [`LuaRuntime::step_clock`]）。
    game_clock: Handle<GameClock>,
    /// 运行期 `prefab.spawn` 的活实例（handle → 活世界落点）。despawn 与按名查节点都走
    /// 这张表；刻意不进场景簿记——切图不该把动态 UI 实例当场景实体重生（见
    /// `scene_spawn::PrefabSpawn` 头注释）。
    prefab_spawns: HashMap<i64, scene_spawn::PrefabSpawn>,
    next_prefab_handle: i64,
    /// 运行期 spawn 的 UI 预设实体的**布局修订号**：spawn / despawn / set_rect /
    /// set_visible / 切图清场都会自增。宿主每帧先比修订号，变了才拉
    /// [`LuaRuntime::prefab_ui_layout_sources`] 重建整张节点表（节点计算已外移宿主，
    /// UI 域类型不入本层）。宁多勿漏：多付一次重建，漏一次会让画面与命中框停在旧版上。
    prefab_ui_revision: u64,
    /// `prefab.set_text` 的世界写入端口（组合根注入，UI 域类型不入本层）：
    /// 按 id 改场景 `Text` 组件的文字，不动字体/字号/颜色。返回 `false` = 该节点没有 Text 组件。
    /// 包装只是为了让 [`ScriptState`] 的 `derive(Debug)` 能容纳函数端口。
    prefab_text_writer: Option<PrefabTextPort>,
    /// `prefab.set_rect` 的世界写入端口（组合根注入）：按 authored 的 `UiLayout` 串改四边
    /// 并写回世界。返回 `None` = 串无效；返回新串供登记表事实源更新。
    prefab_rect_writer: Option<PrefabRectPort>,
    /// docs/54 §8-②：最近一次场景加载里**坏的 `parent` 边**（悬空父/自环）的可读描述。
    /// 运行时会把这类边当成"没有父"（容错），因此必须同时可发现，否则子树会静默少一层位移。
    scene_parent_issues: Vec<String>,
    /// docs/54 §4.3：一个实体挂了多种可绘制组件的点名（渲染只按优先级画一种，但没有诊断的话
    /// "为什么另一个没画出来"无从解释）。
    scene_renderable_conflicts: Vec<String>,
    // ---- docs/60 §4.1：按领域拆分的子状态 ----
    /// 实体账本的能力单元（P1 ⑤-13：名字/持久 id/血量/标签/场景声明表归 `rustlua-ecs`）。
    entity_state: Handle<crate::script::domain::ecs::entity_state::EntityState>,
    /// 物品/背包/商店域的能力单元（P1 ⑤-6：数据与槽位规则归 `rustlua-gameplay`）。
    inventory: Handle<crate::script::domain::gameplay::inventory_state::InventoryState>,
    /// 存档域的能力单元（P1 ⑤：数据/路径/槽位归 `rustlua-gameplay`）。
    save: Handle<SaveStore>,
}

impl ScriptState {
    /// 只读借用世界（P1 ⑤-7）。调用点写 `state.world()?.get::<T>(id)`——比
    /// `state.world.borrow()?` 短，且不会把 `Handle` 的字段名带进每个绑定。
    fn world(&self) -> LuaResult<std::cell::Ref<'_, World>> {
        self.world.borrow()
    }

    /// 可写借用世界（P1 ⑤-7）。
    fn world_mut(&self) -> LuaResult<std::cell::RefMut<'_, World>> {
        self.world.borrow_mut()
    }

    /// 发射的统一入口（P3-R07-2）：`mode=gpu` 进派发队列等宿主交给渲染器，其余直接进 CPU 池。
    ///
    /// 队列满时**当场回 CPU**并计数：宁可在 CPU 上多跑一批，也不丢作者要的爆发，也不让队列
    /// 长成第二个粒子池。参数非法时与 CPU 路径一致——不生成粒子（校验由调用方报错）。
    fn spawn_particles(&mut self, position: Vec2, emitter: &ParticleEmitter) {
        self.spawn_particles_3d([position.x, position.y, 0.0], emitter);
    }

    /// 三维版本：z 随 burst 一起进 GPU 派发队列；回退 CPU 时同样保留 z。
    fn spawn_particles_3d(&mut self, position: [f32; 3], emitter: &ParticleEmitter) {
        if emitter.mode == ParticleMode::Gpu {
            if self.gpu_bursts.len() < MAX_GPU_BURSTS_PER_FRAME {
                self.gpu_bursts.push((position, *emitter));
                return;
            }
            self.gpu_burst_overflow += 1;
        }
        self.particles.burst_with_3d(position, emitter);
    }

    /// Upserts a Lua continuous emitter by key. Re-declaring the same key keeps
    /// one entry; changing any field replaces it and the host rebuilds the
    /// renderer stream.
    fn upsert_particle_stream(
        &mut self,
        key: String,
        position: [f32; 3],
        emitter: ParticleEmitter,
    ) {
        if let Some(existing) = self
            .particle_streams
            .iter_mut()
            .find(|stream| stream.key == key)
        {
            existing.position = position;
            existing.emitter = emitter;
            return;
        }
        self.particle_streams.push(LuaParticleStream {
            key,
            position,
            emitter,
        });
    }

    fn stop_particle_stream(&mut self, key: &str) -> bool {
        let before = self.particle_streams.len();
        self.particle_streams.retain(|stream| stream.key != key);
        self.particle_streams.len() != before
    }

    fn clear_particle_streams(&mut self) {
        self.particle_streams.clear();
    }

    /// 懒加载字体度量探针（`ui.measure_text`）：要工程根才能找到 `project.toml`
    /// 里的字体配置，故第一次调用才读盘；失败结果也会缓存（`Some(None)`），
    /// 避免每帧重复尝试读一个不存在的字体。切工程（`set_project_root`）会清缓存。
    fn font_probe(
        &mut self,
    ) -> Result<Option<crate::script::domain::render::font::FontProbe>, LuaBridgeError> {
        if let Some(cached) = &self.font_probe {
            return Ok(cached.clone());
        }
        let root = self
            .project_root
            .with(|root| root.path().map(Path::to_path_buf))
            .ok_or_else(|| LuaBridgeError::Api("no project root configured".to_owned()))?;
        // 这一步 = 读工程字体 + 建度量探针（Web 上还要先解包），是 `ui.measure_text` 的**首次**
        // 调用成本。第一帧卡顿的归因全靠这个读数：把它记成一条日志（wasm 侧经 `wasm_log` 进
        // 控制台），就不必再靠"首帧总耗时"反推到底是字体、脚本还是渲染。
        let started = web_time::Instant::now();
        let probe = crate::script::domain::render::font::project_font::load_probe(&root).ok();
        tracing::info!(
            target: "render",
            elapsed_ms = started.elapsed().as_secs_f64() * 1000.0,
            ok = probe.is_some(),
            root = %root.display(),
            "[render] font probe loaded"
        );
        self.font_probe = Some(probe.clone());
        Ok(probe)
    }
}

/// Result of checking a loaded script for source changes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReloadStatus {
    Unchanged,
    Reloaded,
}

impl ReloadStatus {
    /// 本次检查是否真的换掉了脚本（宿主用它决定"要不要告诉用户重载发生过"）。
    #[must_use]
    pub fn is_reloaded(self) -> bool {
        matches!(self, Self::Reloaded)
    }
}

/// 每实体脚本的宿主事件。`other` 是交互目标/碰撞对方；`on_spawn`/`on_update`
/// 由运行时自动调用，不在此列。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EntityEvent {
    Interact { other: EntityId },
    Collision { other: EntityId },
}

impl EntityEvent {
    fn parts(self) -> (EntityHook, EntityId) {
        match self {
            Self::Interact { other } => (EntityHook::Interact, other),
            Self::Collision { other } => (EntityHook::Collision, other),
        }
    }
}

/// Main-thread Lua runtime for project scripts.
/// 组合根登记的延迟安装器：拿到 VM、世界与注册表之后把某个领域的 Lua 表装进去。
///
/// 三个参数都是**已存在的东西**，没有任何一个是本 crate 的类型知识——这正是这层存在的原因：
/// `rustlua-scripting` 不知道 `handle` 背后的领域类型，只知道"该装了"。
pub type DeferredInstaller = Box<
    dyn Fn(&Lua, &Handle<World>, &crate::script::domain::lua_api::Registry) -> mlua::Result<()>,
>;

pub struct LuaRuntime {
    lua: Lua,
    state: Rc<RefCell<ScriptState>>,
    current_path: Option<PathBuf>,
    fingerprint: Option<ScriptFingerprint>,
    debugger: RefCell<ScriptDebugger>,
    /// 脚本错误的处置策略与各回调预算（见 [`guard`]）。
    ///
    /// 装在 `RefCell` 里是因为回调入口（`call_update` / `call_entity_scripts` /
    /// `process_ui_clicks`）取的都是 `&self`——约 200 处调用点不值得为记账改成 `&mut self`。
    /// **借用绝不跨越 Lua 调用**：一律"先调用、返回后再记账"。
    guard: RefCell<ScriptGuard>,
    /// docs/54 §4.1：**每实体脚本**。一个脚本**文件**一份 Lua 状态（实体是实例，脚本用收到的
    /// `id` 区分自己），按文件路径缓存——上万实体共享同一个文件时不会变成上万份 Lua 状态。
    entity_scripts: HashMap<String, EntityScriptState>,
    /// 已经调用过 `on_spawn(id)` 的实体：每个实体只生成一次，重载脚本不会重复触发生成。
    entity_scripts_spawned: HashSet<EntityId>,
    /// 已被 `shutdown()` 收尾过：重复调用不得再触发 `on_destroy`/`on_despawn`。
    shutdown_done: bool,
    /// 被 `Script.enabled = false` **挂起**的实体脚本（id → 文件）。
    ///
    /// 与 `entity_scripts_spawned` 分开：挂起不销毁实例，恢复时只调 `on_enable`，
    /// 不重跑 `on_spawn`；场景切换/实体消亡才走 `on_despawn`。
    entity_scripts_disabled: BTreeMap<EntityId, String>,
    /// P0-②：排序后的每实体脚本请求缓存 + 建立时的 `World::revision`。
    /// 组件结构没变化时直接复用，消掉每帧"全实体遍历 + 排序 + 字符串克隆"。
    entity_script_requests: Vec<(EntityId, String)>,
    entity_script_requests_revision: u64,
    /// 领域 crate 提供的 Lua 模块（依赖倒置的落点，见 [`LuaRuntime::with_installers`]）。
    ///
    /// 用 `Rc` 持有：热重载会重建 VM，每个新 VM 都要装同一套安装器；安装器本身捕获的
    /// 是 `rustlua-lua-api` 的 `Handle`（宿主能力单元），所以注册表可以被多个 VM 共享。
    installers: Rc<crate::script::domain::lua_api::Registry>,
    /// 组合根登记的**延迟安装器**（见 [`LuaRuntime::add_deferred_installer`]）。
    ///
    /// 为什么需要这一层：多数领域绑定要两样东西——自己的能力单元，以及**本 crate 拥有的
    /// ECS 世界**。能力单元组合根建得出来，世界建不出来。于是组合根把"拿到世界之后再装"
    /// 登记成闭包，由本 crate 在建 VM 时回调。注册表 + 这份列表都跨热重载存活，新 VM 会被
    /// 同一套安装器重新装一遍——否则重载后那一批 Lua 表会静默消失。
    deferred_installers: Vec<DeferredInstaller>,
    /// 场景切换时要做的领域清理（见 [`LuaRuntime::add_scene_transition_hook`]）。
    ///
    /// `RefCell` 是因为清理发生在 `&self` 路径上（`transition_to_scene` 与 Lua 的 `map.goto`
    /// 都会走到），而登记只发生在装配期。钩子**不允许**借 `ScriptState`：清理点已经在
    /// 持有 `&mut ScriptState` 的临界区里，再借一次就是重入。
    scene_transition_hooks: RefCell<Vec<Box<dyn Fn()>>>,
    /// E03-4b：`.vgraph` 当前执行节点探针；热重载重建 VM 后回调仍写同一份。
    vgraph_trace: vgraph_trace::SharedVgraphTrace,
}

/// 一份每实体脚本的运行时状态：Lua 状态 + 用于热重载比对的指纹。
struct EntityScriptState {
    lua: Lua,
    fingerprint: ScriptFingerprint,
}

/// 临时探针：定位 wasm 启动路径的时间 panic（验证后移除）。
#[doc(hidden)]
pub fn probe_startup_stage(stage: u8) -> Result<(), String> {
    match stage {
        0 => {
            let _ = Lua::new();
        }
        1 => {
            let _ = ScriptState::default();
        }
        2 => {
            let _ = crate::script::domain::lua_api::Registry::new();
        }
        _ => return Err("unknown stage".to_owned()),
    }
    Ok(())
}

impl LuaRuntime {
    /// 读一个字符串全局并清空（宿主用：脚本请求截图等一次性动作）。
    pub fn take_global_string(&mut self, name: &str) -> Option<String> {
        let globals = self.lua.globals();
        let value: Option<String> = globals.get(name).ok().flatten();
        if value.is_some() {
            let _ = globals.set(name, Value::Nil);
        }
        value
    }

    /// 写一个字符串全局（宿主回报：截图成功/失败等一次性结果）。
    pub fn set_global_string(&mut self, name: &str, value: &str) {
        let _ = self.lua.globals().set(name, value);
    }

    pub fn set_delta(&mut self, delta_seconds: f32) {
        let delta_seconds = delta_seconds.max(0.0);
        self.state.borrow_mut().delta_seconds = delta_seconds;
        // 下沉后的 `input` 绑定靠它把逻辑时间按固定步推进（连发节奏与帧率无关）。
        self.installers.set_delta_seconds(delta_seconds);
    }

    /// 声明文字是否按整数物理像素排版（hinted 档）以及设计→物理比例。
    ///
    /// `ui.measure_text` 是唯一需要它的绑定：渲染侧 `build_hinted` 把字号量化成
    /// `round(字号 × 比例)` 的 ppem，度量若仍按原字号累加推进，调用方的居中/裁剪就按
    /// 更窄的宽度算，实画的行向右溢。非 hinted 档传 `None`。
    pub fn set_text_hint_scale(&mut self, scale: Option<f32>) {
        let scale = scale.filter(|scale| scale.is_finite() && *scale > 0.0);
        self.state.borrow_mut().text_hint_scale = scale;
    }

    /// Sets the project root, used to resolve `scenes/<name>.scene` on load.
    ///
    /// 同时把**生效的设置根**写进注册表：`audio.load_settings` 等下沉后的设置持久化绑定读的是
    /// 那里（`docs/62` P1）。这不是重复状态——`settings_root` 是运行时的口径（`input` 绑定还在用），
    /// 注册表里的是"领域绑定能看见的那一份"，两者由这两个 setter 保持同步。
    pub fn set_project_root(&mut self, root: PathBuf) {
        // P1-③：一次借用完成两件事——相邻的两次 `borrow_mut()` 合并为一个借用
        // 作用域，杜绝任何"两次借用之间被重入"的窗口。
        self.publish_settings_root(root.clone());
        let mut state = self.state.borrow_mut();
        state.project_root.with_mut(|project| project.set(root));
        // 换工程 → 字体也可能换：丢缓存，下次 `ui.measure_text` 重新读盘。
        state.font_probe = None;
    }

    /// Sets the file path save data is committed to / loaded from.
    pub fn set_save_path(&mut self, path: PathBuf) {
        self.state
            .borrow()
            .save
            .with_mut(|save| save.set_path(Some(path)));
    }

    /// 设置玩家设置根目录（`settings.toml` 的读写根）。
    /// 发布包由宿主指向用户数据目录（见 `rustlua_infra::user_dir`），开发工程不调用，
    /// 于是退回项目根——编辑器与 `jhyt_m20_*` 检查的就是工程内那份。
    pub fn set_settings_root(&mut self, root: PathBuf) {
        self.publish_settings_root(root.clone());
        self.state.borrow_mut().settings_root = Some(root);
    }

    /// 把"当前生效的设置根"同步给注册表（领域绑定经它读 `settings.toml`）。
    ///
    /// 口径与 [`settings_root`] 一致：显式 `settings_root` 优先，否则退回项目根。显式值还没设时
    /// 先把项目根写进去，后续 `set_settings_root` 会覆盖。
    fn publish_settings_root(&self, root: PathBuf) {
        self.installers.set_root(Some(root));
    }

    /// 运行期 spawn 的 UI 预设布局的**修订号**：spawn / despawn / set_rect / set_visible /
    /// 切图清场都会自增。宿主每帧先比这个数，未变即跳过整表重建（见 `docs/60` §10.3 第 2 条）。
    #[must_use]
    pub fn prefab_ui_layout_revision(&self) -> u64 {
        self.state.borrow().prefab_ui_revision
    }

    /// 运行期 spawn 的全部实例的中立布局视图（键 = 活实体槽位号）。布局节点的计算
    /// 已外移宿主（`UiSceneNode` 是 UI 域类型，不入本层）：宿主在修订号变了之后拉这份
    /// 视图，用 UI 域的 builder 重建整张节点表。
    ///
    /// 返回**克隆**而不是引用：`RefCell<ScriptState>` 借用期间脚本不能再借用，而宿主
    /// 重建时还要 `with_world`（同一个 state 的另一个字段）。
    ///
    /// **调用方应当先看 [`Self::prefab_ui_layout_revision`]**：修订号没变就跳过这一次克隆。
    #[must_use]
    pub fn prefab_ui_layout_sources(&self) -> Vec<PrefabLayoutInstance> {
        let state = self.state.borrow();
        state
            .prefab_spawns
            .values()
            .map(|spawn| PrefabLayoutInstance {
                sources: spawn
                    .sources
                    .values()
                    .map(|source| PrefabLayoutSource {
                        key: source.key,
                        parent: source.parent,
                        components: source.components.clone(),
                    })
                    .collect(),
                hidden: spawn.hidden.clone(),
            })
            .collect()
    }

    /// `prefab.set_text` / `prefab.set_rect` 的世界写入端口（组合根注入）。
    ///
    /// `Text` / `UiLayout` 组件的类型住在 UI 域，本层不能出现它们；两个写入闭包由
    /// 组合根用 `rustlua_ui` 的类型实现后注入（见 `engine::host::script_packs`）。
    pub fn set_prefab_ui_helpers(
        &mut self,
        text_writer: impl Fn(&Handle<crate::script::domain::ecs::world::World>, EntityId, &str) -> bool
        + 'static,
        rect_writer: impl Fn(
            &Handle<crate::script::domain::ecs::world::World>,
            EntityId,
            &str,
            [f32; 4],
        ) -> Option<String>
        + 'static,
    ) {
        let mut state = self.state.borrow_mut();
        state.prefab_text_writer = Some(PrefabTextPort(Box::new(text_writer)));
        state.prefab_rect_writer = Some(PrefabRectPort(Box::new(rect_writer)));
    }

    /// 运行期 spawn 实例的「活实体槽位号 → 实体名」，键空间与预制体 UI 节点表一致。
    /// （原先链到 `Self::prefab_ui_nodes`，该字段已随预制体 UI 重构改名/移除，
    /// 链接随之失效——`cargo doc -D warnings` 会判红，所以这里改用文字描述。）
    /// 宿主把解算出的矩形报回给调用方时用它换名——槽位号还原不出 `EntityId`（缺 generation），
    /// 因此这里直接给名字，而不是让宿主反查。
    #[must_use]
    pub fn prefab_spawn_names(&self) -> BTreeMap<u64, String> {
        let state = self.state.borrow();
        state
            .prefab_spawns
            .values()
            .flat_map(|spawn| {
                spawn
                    .names
                    .iter()
                    .map(|(name, handle)| (handle.index() as u64, name.clone()))
            })
            .collect()
    }

    /// 「名字 → 活实体句柄」；查不到或那个名字指向的实体已经不在世 ⇒ `None`。
    ///
    /// 与 [`Self::entity_handle_lua`] 同一张登记表，只是交回引擎侧的类型（宿主接线用）。
    #[must_use]
    pub fn entity_handle(&self, name: &str) -> Option<EntityId> {
        let state = self.state.borrow();
        let entities = state.entity_state.clone();
        let handle = entities.with(|entities| entities.names.get(name))?;
        state
            .world()
            .ok()
            .is_some_and(|world| world.is_alive(handle))
            .then_some(handle)
    }

    /// 「名字 → **引擎句柄**」，按 Lua 侧编码（`index << 32 | generation`）返回；查不到或那个
    /// 名字指向的实体已经不在世 ⇒ `None`。
    ///
    /// 存在的理由：webgl/微信的 JS 宿主有自己的一套 Lua 世界（`web-runtime.js` 的 `entity` 表覆盖了
    /// 引擎的同名 API），它用 **`.scene` 文件里的作者 id** 当实体 id。于是同一份工程里出现两个 id 空间，
    /// 一旦某个 API 没被 JS 宿主覆盖（`quad` 就是），作者 id 就会以**引擎句柄**的身份被解包：
    /// 第 60 轮实测到 `entity\t13\tScaleBar` 的作者 id `13` 被解码成 `EntityId(0:g13)`
    /// （`index = 13 >> 32 = 0`、`generation = 13`）⇒ `invalid entity id`。
    ///
    /// 有了它，JS 宿主可以在**生成 Lua 绑定表**时先问引擎要真句柄，两个世界就从"各说各话"变成
    /// "以引擎为准"；引擎不认识这个名字时给出 `None`（调用方退回 `nil`），而不是一个用不了的数字。
    #[must_use]
    pub fn entity_handle_lua(&self, name: &str) -> Option<i64> {
        let state = self.state.borrow();
        let entities = state.entity_state.clone();
        let handle = entities.with(|entities| entities.names.get(name))?;
        // 与 `entity.find` 同一条教条：只交活着的句柄。
        // （重入失效时按"不在世"处理：宿主拿 `None` 退回 `nil`，比 panic 好。）
        state
            .world()
            .ok()
            .is_some_and(|world| world.is_alive(handle))
            .then(|| values::entity_to_lua(handle))
    }

    /// 「活实体槽位号 → 名字」的全量登记（`entity.find` 查的就是这张表，所以场景实体与
    /// 运行期 `prefab.spawn` 的实例都在里头）。宿主把解算出的 UI 矩形换名报回时用它——
    /// 同一份黄金表因此能跨"载体是 `.scene` 还是 `.prefab`"对账。
    #[must_use]
    pub fn entity_names_by_slot(&self) -> BTreeMap<u64, String> {
        let entities = self.state.borrow().entity_state.clone();
        entities.with(|entities| {
            entities
                .names
                .iter_by_name()
                .map(|(name, handle)| (handle.index() as u64, name.clone()))
                .collect()
        })
    }

    /// M76-07：宿主为虚拟列表行实体登记名字（`{列表名}.Row{n}`），与 `entity.find` /
    /// `entity_names_by_slot` / `ui_rects_by_name` 同一张黄金表。
    ///
    /// 行实体由宿主直接 spawn（不走 `scene_spawn` 的名字登记），不补这步行就查不到名；
    /// 同名覆盖改指新句柄（行池回收再材料化、世界槽位被复用时的既有契约，与
    /// `EntityNames::insert` 语义一致）。
    pub fn register_entity_name(&self, id: EntityId, name: &str) {
        let entities = self.state.borrow().entity_state.clone();
        entities.with_mut(|entities| entities.names.insert(name.to_owned(), id));
    }

    /// M76-07：行实体回收时摘名。只摘自己那一份（名字仍指向该句柄才删），
    /// 不误伤同槽位复用后的其他实体。
    pub fn unregister_entity_name(&self, name: &str, id: EntityId) {
        let entities = self.state.borrow().entity_state.clone();
        entities.with_mut(|entities| entities.names.remove_name_if(name, id));
    }

    /// [`Self::entity_names_by_slot`] 的**带代际**版本：给出完整句柄而不是槽位号。
    ///
    /// 编辑器 Play 期间要列运行态实体树，那里"槽位复用"是常态（子弹每秒生成/销毁），
    /// 只给槽位号会把复用槽位上的新实体认成旧实体。
    #[must_use]
    pub fn named_entity_handles(&self) -> Vec<(EntityId, String)> {
        let entities = self.state.borrow().entity_state.clone();
        entities.with(|entities| {
            entities
                .names
                .iter_by_name()
                .map(|(name, handle)| (*handle, name.clone()))
                .collect()
        })
    }

    /// 「场景实体 id → 运行时句柄」的完整登记表。
    ///
    /// 宿主据此判断镜像里的哪一行对应世界里的哪个实体（含反向：某个句柄是不是场景
    /// 声明的，而不是脚本运行期 spawn 的）。
    #[must_use]
    pub fn scene_entity_handles(&self) -> Vec<(SceneEntityId, EntityId)> {
        let entities = self.state.borrow().entity_state.clone();
        entities.with(|entities| {
            entities
                .scene_entities
                .iter()
                .map(|(id, handle)| (*id, *handle))
                .collect()
        })
    }

    /// 场景声明的实体数（不含脚本运行期 spawn 的实体）。性能面板的常驻读数用，
    /// 不分配登记表；需要逐条句柄时用 [`Self::scene_entity_handles`]。
    #[must_use]
    pub fn scene_entity_count(&self) -> usize {
        let entities = self.state.borrow().entity_state.clone();
        entities.with(|entities| entities.scene_entities.len())
    }

    /// Gives the host a read view of the active particles.
    pub fn with_particles<R>(&self, f: impl FnOnce(&[Particle]) -> R) -> R {
        f(self.state.borrow().particles.particles())
    }
    /// 当前 CPU 粒子池的全局风（供宿主同步给 GPU 粒子后端）。
    pub fn particle_wind(&self) -> (f32, f32) {
        let wind = self.state.borrow().particles.wind();
        (wind.x, wind.y)
    }
    /// 三维全局风（宿主同步给 GPU 时只用 x/y，z 保留给 CPU 3D 发射器）。
    pub fn particle_wind_3d(&self) -> (f32, f32, f32) {
        let state = self.state.borrow();
        let wind = state.particles.wind();
        (wind.x, wind.y, state.particles.wind_z())
    }
    /// 风场 `(shear, gust, gust_hz)`（宿主同步给 GPU 粒子后端）。
    pub fn particle_wind_profile(&self) -> (f32, f32, f32) {
        self.state.borrow().particles.wind_profile()
    }
    /// 脚本覆盖的雾密度；`None` = 用场景/渲染器默认值。
    pub fn render_fog_density(&self) -> Option<f32> {
        self.state.borrow().render_overrides.with(|o| o.fog_density)
    }
    /// M82-B2：取走本帧待上传的程序化贴图 `(键, 贴图)`。宿主上传到渲染器后即清空，
    /// 队列长度恒 ≤ 一帧的生成量（与 `gpu_bursts` 同一"宿主每帧接走"纪律）。
    pub fn drain_generated_textures(
        &self,
    ) -> Vec<(String, crate::script::domain::render::texture::TextureAsset)> {
        self.state
            .borrow()
            .texture_gen
            .with_mut(|registry| registry.take_pending())
    }
    /// 脚本覆盖的雾颜色（线性 RGB）；`None` = 用渲染器默认。
    pub fn render_fog_color(&self) -> Option<[f32; 3]> {
        self.state.borrow().render_overrides.with(|o| o.fog_color)
    }
    /// 脚本覆盖的云量（0..1）；`None` = 渲染器默认。
    pub fn render_cloud_coverage(&self) -> Option<f32> {
        self.state
            .borrow()
            .render_overrides
            .with(|o| o.cloud_coverage)
    }
    /// 脚本覆盖的云层速度倍率（0..4）；`None` = 渲染器默认。
    pub fn render_cloud_speed(&self) -> Option<f32> {
        self.state.borrow().render_overrides.with(|o| o.cloud_speed)
    }
    /// 脚本覆盖的云底高度（世界 y）；`None` = 渲染器默认。
    pub fn render_cloud_base(&self) -> Option<f32> {
        self.state.borrow().render_overrides.with(|o| o.cloud_base)
    }
    /// 脚本覆盖的云影强度（0..0.6）；`None` = 渲染器默认。
    pub fn render_cloud_shadow_strength(&self) -> Option<f32> {
        self.state
            .borrow()
            .render_overrides
            .with(|o| o.cloud_shadow_strength)
    }
    /// 脚本设置的闪电闪光（0..1）。
    pub fn render_flash(&self) -> Option<f32> {
        self.state.borrow().render_overrides.with(|o| o.flash)
    }
    /// 脚本设置的水体染色 rgb + 浑浊度 w。
    pub fn render_water_tint(&self) -> Option<[f32; 4]> {
        self.state.borrow().render_overrides.with(|o| o.water_tint)
    }
    /// 脚本画质档（1=低，2=中，3=高）。
    pub fn render_quality(&self) -> Option<u8> {
        self.state.borrow().render_overrides.with(|o| o.quality)
    }
    /// 脚本地面覆盖 [积雪, 湿润]。
    pub fn render_surface_cover(&self) -> Option<[f32; 2]> {
        self.state
            .borrow()
            .render_overrides
            .with(|o| o.surface_cover)
    }
    /// 脚本曝光偏移（EV）。
    pub fn render_exposure(&self) -> Option<f32> {
        self.state.borrow().render_overrides.with(|o| o.exposure)
    }
    /// 取走脚本 `render.set_ripple` 的涟漪点（消费一次）。
    pub fn take_render_ripple(&self) -> Option<[f32; 2]> {
        self.state
            .borrow()
            .render_overrides
            .with_mut(|o| o.ripple.take())
    }
    /// 脚本设置的暗角/颗粒（0..1）。
    pub fn render_post_fx(&self) -> Option<[f32; 2]> {
        self.state.borrow().render_overrides.with(|o| o.post_fx)
    }
    /// M94：脚本逐帧写的特效叠加层参数槽（16 个 vec4）。
    pub fn render_effect_params(&self) -> Option<Vec<[f32; 4]>> {
        self.state
            .borrow()
            .render_overrides
            .with(|o| o.effect_params.clone())
    }
    /// M94：脚本指定的叠加层时间（秒）；`None` = 宿主时钟。
    pub fn render_effect_time(&self) -> Option<f32> {
        self.state.borrow().render_overrides.with(|o| o.effect_time)
    }

    /// M95：宿主推送"名字 → 参数槽"映射与默认值（来自 `.sgraph` 的命名参数表）。
    ///
    /// 默认值必须一起播下来：脚本只改一个参数时，其余槽要保持模板默认，而不是被清零。
    pub fn set_effect_param_names(
        &self,
        names: Vec<(String, usize, usize)>,
        defaults: Vec<[f32; 4]>,
    ) {
        let overrides = self.state.borrow().render_overrides.clone();
        overrides.with_mut(|overrides| {
            overrides.effect_param_names = Some(names);
            overrides.effect_params = Some(defaults);
        });
    }

    /// M96：取走脚本最后一次 `effect.play` / `effect.stop` 的意图（取走即清空）。
    ///
    /// 用"取走"而不是"读取"：意图要被执行一次就消失，否则宿主每帧都会重复加载同一个预设
    /// （重建管线，白烧帧时间）。
    pub fn take_effect_command(
        &self,
    ) -> Option<crate::script::domain::render::render_overrides::EffectCommand> {
        self.state
            .borrow()
            .render_overrides
            .with_mut(|overrides| overrides.effect_command.take())
    }

    /// 脚本设置的剖面封口深度（米，0 = 关）；`None` = 渲染器默认。
    pub fn render_clip_cap(&self) -> Option<f32> {
        self.state.borrow().render_overrides.with(|o| o.clip_cap)
    }
    /// 脚本设置的「封口吃到单面网格」档；`None` = 渲染器保持宿主启动值（`--clip-cap-both-sides`）。
    pub fn render_clip_cap_both_sides(&self) -> Option<bool> {
        self.state
            .borrow()
            .render_overrides
            .with(|o| o.clip_cap_both_sides)
    }
    /// 脚本设置的水面折射步进数；`None` = 渲染器保持宿主启动值（`--water-refract-steps`）。
    pub fn render_water_refract_steps(&self) -> Option<u32> {
        self.state
            .borrow()
            .render_overrides
            .with(|o| o.water_refract_steps)
    }
    /// 脚本设置的阴影投射距离预算（米，0 = 关）；`None` = 保持宿主启动值（`--shadow-caster-distance`）。
    pub fn render_shadow_caster_distance(&self) -> Option<u32> {
        self.state
            .borrow()
            .render_overrides
            .with(|o| o.shadow_caster_distance)
    }
    /// 写入上一帧渲染统计。
    pub fn set_render_stats(&self, stats: [u64; 4]) {
        let overrides = self.state.borrow().render_overrides.clone();
        overrides.with_mut(|overrides| overrides.stats = Some(stats));
    }
    /// 上一帧渲染统计（draws/vertices/triangles/set-passes）。
    pub fn render_stats(&self) -> Option<[u64; 4]> {
        self.state.borrow().render_overrides.with(|o| o.stats)
    }
    /// 局部风源 `[[x, y(height), z, radius, radial, lift, swirl]; 4]`（宿主同步给 GPU）。
    pub fn particle_wind_sources(&self) -> [[f32; 7]; 4] {
        self.state.borrow().particles.wind_sources().map(|source| {
            [
                source.x,
                source.y,
                source.z,
                source.radius,
                source.radial,
                source.lift,
                source.swirl,
            ]
        })
    }
    /// 当前存活粒子数（宿主侧读取，避免为了拿长度而借用整个切片）。
    pub fn particle_count(&self) -> usize {
        self.state.borrow().particles.len()
    }
    /// 网格体积风/温度浮力场（宿主同步给 GPU 粒子后端）。
    ///
    /// 用闭包包住 `RefCell` 借用：场的格阵数据大，不能按值拷出借用期，只能在借用期里
    /// 同步。`None` = 脚本层没建场。
    pub fn with_wind_grid<R>(&self, f: impl FnOnce(Option<&WindGrid>) -> R) -> R {
        f(self.state.borrow().particles.wind_grid())
    }
    /// Snapshot of Lua-declared 3D continuous emitters. The host maps each key
    /// to a renderer stream, so the returned value deliberately does not borrow
    /// the script state across the renderer call.
    pub fn particle_streams(&self) -> Vec<LuaParticleStream> {
        self.state.borrow().particle_streams.clone()
    }
    /// Stops one Lua stream; returns whether it existed.
    pub fn stop_particle_stream(&mut self, key: &str) -> bool {
        self.state.borrow_mut().stop_particle_stream(key)
    }
    /// Drops all Lua streams (scene reload / runtime reset).
    pub fn clear_particle_streams(&mut self) {
        self.state.borrow_mut().clear_particle_streams();
    }
    /// 宿主侧直接生成一次粒子爆发，与 Lua `particles.burst` 走同一实现。
    ///
    /// 给宿主/基准用：不必为了发粒子而绕一趟 Lua。参数非法时**不生成粒子**
    /// （调用方应先用 [`ParticleEmitter::validate`] 报错）。
    ///
    /// P3-R07-2：`emitter.mode == gpu` 时进的是**派发队列**而不是 CPU 池；宿主没来接就走
    /// [`LuaRuntime::flush_gpu_bursts`] 回 CPU。要强制在 CPU 上发射（派发被拒时的回退）用
    /// [`LuaRuntime::push_particles_cpu`]。
    pub fn burst_particles(&mut self, position: Vec2, emitter: &ParticleEmitter) {
        self.state.borrow_mut().spawn_particles(position, emitter);
    }

    /// 三维版本；`position[2]` 原样保留到 GPU 状态或 CPU 池。
    pub fn burst_particles_3d(&mut self, position: [f32; 3], emitter: &ParticleEmitter) {
        self.state
            .borrow_mut()
            .spawn_particles_3d(position, emitter);
    }

    /// 取走本帧待派发到 GPU 的爆发（取走即清空）。
    ///
    /// 调用点是宿主的每帧循环（`run_script_steps` 之后、渲染之前）；这些粒子**不在** CPU 池里，
    /// `with_particles` / Lua `particles.count` 读不到它们——GPU 粒子是视觉层（docs/54 §8-⑧）。
    pub fn take_gpu_bursts(&mut self) -> Vec<([f32; 3], ParticleEmitter)> {
        std::mem::take(&mut self.state.borrow_mut().gpu_bursts)
    }

    /// 队列里还有多少没被派发的 GPU burst（诊断用）。
    #[must_use]
    pub fn gpu_burst_count(&self) -> usize {
        self.state.borrow().gpu_bursts.len()
    }

    /// 取走"队列满、当场落 CPU"的累计次数（取走即清零，与 `take_script_micros` 同口径）。
    pub fn take_gpu_burst_overflow(&mut self) -> usize {
        let state = &mut *self.state.borrow_mut();
        std::mem::take(&mut state.gpu_burst_overflow)
    }

    /// 把**还没被取走**的 GPU burst 倒回 CPU 池，返回倒回的数量。
    ///
    /// 这是"回退不丢粒子"的那条保底：宿主没有派发通道（没渲染器、Play 未接线、单测）时，
    /// 上一帧入队的爆发在本帧开头回到 CPU 池——最多晚一帧，但一定会出现。
    pub fn flush_gpu_bursts(&mut self) -> usize {
        let state = &mut *self.state.borrow_mut();
        let count = state.gpu_bursts.len();
        for (position, emitter) in std::mem::take(&mut state.gpu_bursts) {
            state.particles.burst_with_3d(position, &emitter);
        }
        count
    }

    /// 绕过 GPU 路由，直接进 CPU 池（派发被渲染器拒绝时用）。
    pub fn push_particles_cpu(&mut self, position: Vec2, emitter: &ParticleEmitter) {
        self.state
            .borrow_mut()
            .particles
            .burst_with(position, emitter);
    }

    /// 三维版本的回退入口：保留 z，供 3D GPU 派发被拒时落 CPU。
    pub fn push_particles_cpu_3d(&mut self, position: [f32; 3], emitter: &ParticleEmitter) {
        self.state
            .borrow_mut()
            .particles
            .burst_with_3d(position, emitter);
    }
    /// Gives the host a shared read view of the runtime entity world, so the
    /// renderer draws the exact entities the Lua script is mutating.
    pub fn with_world<R>(&self, f: impl FnOnce(&World) -> R) -> R {
        // 先取句柄副本再借世界：`f` 是宿主代码，若它回调进 Lua（`state.borrow_mut()`），
        // 手里还攥着 `Ref<ScriptState>` 就会撞重入错。
        let world = self.state.borrow().world.clone();
        world.with(f)
    }
    /// 实体账本的句柄：宿主同步物理刚体移除登记（`entity.destroy`）时用。
    /// 这是 ECS 能力单元，不引入新的领域依赖边；物理域自己的状态由组合根直接持有。
    pub fn entity_state_handle(
        &self,
    ) -> Handle<crate::script::domain::ecs::entity_state::EntityState> {
        self.state.borrow().entity_state.clone()
    }

    /// 脚本覆盖的渲染参数（P1 阶段 4e）：宿主每帧读一次应用到渲染器。
    ///
    /// 交出去的是**同一份**能力单元——`render.*` 绑定写的与宿主读的必须是同一个槽，
    /// 否则出现"脚本设了雾、画面没雾"。18 个 `render_xxx()` 转发访问器因此收敛成一个句柄。
    pub fn render_overrides_handle(
        &self,
    ) -> Handle<crate::script::domain::render::render_overrides::RenderOverrides> {
        self.state.borrow().render_overrides.clone()
    }

    /// gameplay 域的四个能力单元（时钟 / 存档 / 背包 / 世界数据），组合根接线用。
    ///
    /// 与 ui/camera/physics 同一套模式：句柄仍是脚本层构造的（`ScriptState::default`
    /// 就要能独立成立，子运行时也建得出），但**组合根负责把它们交给宿主与绑定**，
    /// 于是"谁拥有这份状态"只有一处可读。
    #[must_use]
    pub fn gameplay_handles(&self) -> GameplayHandles {
        let state = self.state.borrow();
        GameplayHandles {
            clock: state.game_clock.clone(),
            save: state.save.clone(),
            inventory: state.inventory.clone(),
            world_data: state.world_data.clone(),
        }
    }

    /// `prefab` 表的中立宿主端口（组合根接线用）。
    ///
    /// `prefab.*` 的 Lua 表面在 `rustlua-ui`，但实现要按 `&mut ScriptState` 往世界里装 18 类
    /// 组件，只能留在本层。这里把实现以 [`rustlua_lua_api::PrefabHost`]（叶子契约层 trait）
    /// 的形式交出去，组合根拿它去装 Lua 表——本层因此对 UI 域零引用。
    pub fn prefab_host(&self) -> std::rc::Rc<dyn crate::script::domain::lua_api::PrefabHost> {
        std::rc::Rc::new(prefab_host::PrefabOps::new(Rc::clone(&self.state)))
    }

    /// Gives the host a shared write view of the runtime entity world.
    pub fn with_world_mut<R>(&mut self, f: impl FnOnce(&mut World) -> R) -> R {
        let world = self.state.borrow().world.clone();
        world.with_mut(f)
    }

    /// Returns the live ECS handle created from an authored scene entity.
    #[must_use]
    pub fn scene_entity_handle(&self, id: SceneEntityId) -> Option<EntityId> {
        let entities = self.state.borrow().entity_state.clone();
        entities.with(|entities| entities.scene_entities.get(&id).copied())
    }

    /// docs/54 §8-②：最近一次场景加载里**坏的 `parent` 边**（悬空父/自环）的可读描述。
    ///
    /// 空 = 每条 `parent` 都指向同一文档里的实体且不是自己。非空时调用方应把它当**数据问题**
    /// 报给作者：运行时会把断链当成链根（世界 = 自己的局部），这正是"子树静默少一层位移"的来源。
    #[must_use]
    pub fn scene_parent_issues(&self) -> Vec<String> {
        self.state.borrow().scene_parent_issues.clone()
    }

    /// docs/54 §4.3：加载期点名的"多种可绘制组件"冲突（诊断/验收用）。
    #[must_use]
    pub fn scene_renderable_conflicts(&self) -> Vec<String> {
        self.state.borrow().scene_renderable_conflicts.clone()
    }

    /// Returns the authored name registered for an entity, if any. Entities
    /// spawned from a serialized scene keep their scene name; entities spawned
    /// by Lua via `entity.spawn` are registered with the name given at spawn.
    /// Entities never named (or dropped from `names` after despawn) return `None`.
    ///
    /// **同一实体挂多个名字时取 `by_name` 键序里的第一个**——这与改造前那条
    /// `iter().find(...)` 的结果逐字相同；变的只是复杂度（O(n) 线性扫 → O(1) 反查）。
    #[must_use]
    pub fn entity_name(&self, id: EntityId) -> Option<String> {
        let entities = self.state.borrow().entity_state.clone();
        entities.with(|entities| entities.names.first_name(id).map(|name| name.to_string()))
    }

    /// 与 [`Self::entity_name`] 同源同结果，但以 `Arc<str>` 返回：**读取期零分配**。
    ///
    /// P2：3D 提取每帧每实体都要名字（10k 实体 = 每帧 1 万次），旧路径每次
    /// `first_name` 克隆一个 `String`。名字表本身已按 `Arc<str>` 存，这里只是 +1 引用。
    /// 调用方若只需要 `&str`，用 `&**name` 即可。
    #[must_use]
    pub fn entity_name_arc(&self, id: EntityId) -> Option<std::sync::Arc<str>> {
        let entities = self.state.borrow().entity_state.clone();
        entities.with(|entities| entities.names.first_name(id))
    }

    /// Returns the entity whose `Light` the renderer should use, if Lua
    /// selected one with `light.set_active`.
    #[must_use]
    pub fn active_light(&self) -> Option<EntityId> {
        let renderable = self.state.borrow().renderable.clone();
        renderable.with(|state| state.active_light())
    }

    /// 当前场景名（`scene.reload()` 返回的那个值）。
    ///
    /// 宿主与测试用它断言"切场景真的发生了"：Lua 侧读的是同一份状态，因此不存在
    /// "脚本以为切了、宿主以为没切"的第二份真源。
    #[must_use]
    pub fn scene_name(&self) -> Option<String> {
        self.state.borrow().scene.clone()
    }

    /// Executes a short expression or statement in the currently loaded Lua VM.
    /// Console failures are routed through the same structured debugger as script errors.
    pub fn execute_console(&mut self, source: &str) -> Result<String, LuaBridgeError> {
        let path = PathBuf::from("<console>");
        let result = self
            .lua
            .load(source)
            .set_name("<console>")
            .eval::<Value>()
            .map(format_lua_value)
            .map_err(|error| LuaBridgeError::Runtime {
                path: path.clone(),
                reason: error.to_string(),
            });
        if let Err(error) = &result {
            self.record_bridge_error(error);
        }
        result
    }

    /// 只编译、不执行：用于 AI 生成脚本的落盘前校验（M75-02）。
    ///
    /// 语法错误在这里变成带 `file:line` 的类型化错误，调用方可以把原文回给模型修；
    /// 语义/运行时错误留到 `eval_json` 或真实运行。
    pub fn validate_chunk(&self, name: &str, code: &str) -> Result<(), LuaBridgeError> {
        self.lua
            .load(code)
            .set_name(name)
            .into_function()
            .map(|_| ())
            .map_err(|error| LuaBridgeError::Runtime {
                path: PathBuf::from(name),
                reason: error.to_string(),
            })
    }

    /// Evaluates a Lua expression in the currently loaded VM and converts the
    /// result to JSON (M19-03: the read-only Lua↔JSON bridge used by editor
    /// tooling, e.g. the domain-data panel and the runtime debug panel).
    ///
    /// Contract:
    /// - Never mutates engine state by itself; the expression is responsible
    ///   for its own side effects (callers pass read-only queries).
    /// - The conversion reuses the same value mapping as `save.blob_*`
    ///   (`lua_value_to_json`): nil/bool/int/float/string/table. Unsupported
    ///   Lua types (function/userdata/thread) are reported as an error.
    /// - Any Lua failure (syntax or runtime) becomes [`LuaBridgeError::Runtime`]
    ///   with the original Lua message preserved verbatim, so the editor can
    ///   show the exact `file:line: message` text.
    pub fn eval_json(&self, expression: &str) -> Result<serde_json::Value, LuaBridgeError> {
        let path = PathBuf::from("<eval_json>");
        let value = self
            .lua
            .load(expression)
            .set_name("<eval_json>")
            .eval::<Value>()
            .map_err(|error| LuaBridgeError::Runtime {
                path: path.clone(),
                reason: error.to_string(),
            })?;
        lua_value_to_json(value).map_err(|error| LuaBridgeError::Runtime {
            path,
            reason: error.to_string(),
        })
    }

    fn record_bridge_error(&mut self, error: &LuaBridgeError) {
        let (path, phase, reason) = error::bridge_error_parts(error);
        self.debugger.borrow_mut().record(path, phase, reason);
    }

    #[must_use]
    pub fn diagnostics(&self) -> Vec<ScriptDiagnostic> {
        self.debugger.borrow().visible()
    }

    #[must_use]
    pub fn all_diagnostics(&self) -> Vec<ScriptDiagnostic> {
        self.debugger.borrow().all().to_vec()
    }

    pub fn clear_diagnostics(&mut self) {
        self.debugger.borrow_mut().clear();
    }

    pub fn set_debug_filter(&mut self, filter: Option<String>) {
        self.debugger.borrow_mut().set_filter(filter);
    }

    /// 设置脚本错误处置策略。切换即**重置**预算与计数：编辑器 Play/Stop 与热重载
    /// 都走这里，上一局被停用的回调不该让下一局哑着。
    pub fn set_error_policy(&mut self, policy: ScriptErrorPolicy) {
        *self.guard.borrow_mut() = ScriptGuard::new(policy);
    }

    #[must_use]
    pub fn error_policy(&self) -> ScriptErrorPolicy {
        self.guard.borrow().policy()
    }

    /// 覆盖连续错误上限（验收/测试用）。生产用 [`DEFAULT_CALLBACK_ERROR_LIMIT`]。
    pub fn set_callback_error_limit(&mut self, limit: u32) {
        self.guard.borrow_mut().set_error_limit(limit);
    }

    /// 自上次重置以来被容错的脚本错误总数。
    ///
    /// 宿主用它把"脚本出过错"变成可断言的信号：容错不等于静默（见 [`ScriptErrorPolicy`]）。
    #[must_use]
    pub fn script_error_total(&self) -> u64 {
        self.guard.borrow().total_errors()
    }

    /// 已因连续报错被停用的回调（可读键，按字典序）。
    #[must_use]
    pub fn disabled_callbacks(&self) -> Vec<String> {
        self.guard.borrow().disabled_keys()
    }

    #[must_use]
    pub fn quit_requested(&self) -> bool {
        self.state.borrow().quit_requested
    }
}

impl LuaRuntime {
    /// 调用一个**可选**的全局钩子（`on_create` / `on_destroy`）：没定义就跳过。
    ///
    /// 走崩溃守卫调用，因此这些生命周期钩子里漏出的错误也会留下现场；`fatal` 由调用点
    /// 按语义给——`on_create` 失败会中止这一步（致命），`on_destroy` 失败只记诊断（不致命）。
    fn call_optional(&self, lua: &Lua, name: &str, fatal: bool) -> LuaResult<()> {
        let callback: Value = lua.globals().get(name)?;
        if let Value::Function(function) = callback {
            match crash::call_guarded(lua, function, ())? {
                Ok(_) => {}
                Err(reason) => {
                    self.finalize_crash(Some(name), fatal);
                    return Err(mlua::Error::RuntimeError(reason));
                }
            }
        }
        Ok(())
    }
}

/// 每实体脚本的钩子：`on_spawn(id)` / `on_update(id, dt)`。没有定义就跳过（脚本可以只实现一个）。
///
/// 参数用的是 **Lua 侧的实体句柄**（整数），与 `transform`/`quad`/`physics` 这些表收的 id 同一套；
/// 报错时带上脚本路径，否则"哪个实体的哪个脚本炸了"只能靠猜。
fn call_entity_hook(
    lua: &Lua,
    name: &str,
    id: EntityId,
    delta_seconds: Option<f32>,
    path: &Path,
) -> Result<(), LuaBridgeError> {
    let callback: Value = lua
        .globals()
        .get(name)
        .map_err(|error| LuaBridgeError::Runtime {
            path: path.to_path_buf(),
            reason: error.to_string(),
        })?;
    let Value::Function(function) = callback else {
        return Ok(());
    };
    let result = match delta_seconds {
        Some(delta) => crash::call_guarded(lua, function, (entity_lua_id(id), delta)),
        None => crash::call_guarded(lua, function, (entity_lua_id(id),)),
    };
    crash::bridge_result(result, path.to_path_buf(), Some(name)).map(|_| ())
}

/// `on_interact(owner, target)` / `on_collision(owner, other)`：两个实体参数都是 Lua 句柄，
/// 与 `transform`/`physics` 收的 id 同一套编码。
fn call_entity_event_hook(
    lua: &Lua,
    name: &str,
    id: EntityId,
    other: EntityId,
    path: &Path,
) -> Result<(), LuaBridgeError> {
    let callback: Value = lua
        .globals()
        .get(name)
        .map_err(|error| LuaBridgeError::Runtime {
            path: path.to_path_buf(),
            reason: error.to_string(),
        })?;
    let Value::Function(function) = callback else {
        return Ok(());
    };
    crash::bridge_result(
        crash::call_guarded(lua, function, (entity_lua_id(id), entity_lua_id(other))),
        path.to_path_buf(),
        Some(name),
    )
    .map(|_| ())
}
// 相机快照的取用（`camera_view_from` / `camera3d_view_from`）随绑定搬到了
// `rustlua_camera::camera_lua`（P1 ⑤-8）：那是"没渲染过一帧"这条口径的唯一实现点。
/// 工程里某个场景文件的路径（`<project_root>/scenes/<name>.scene`）。
pub(crate) fn scene_file_path(state: &ScriptState, name: &str) -> Option<PathBuf> {
    // 句柄只在这一次解析里借用：`resolve` 返回自有 `PathBuf`，guard 不跨调用。
    // 借用失败（只可能来自绑定重入）按"没有工程根"处理：场景解析是只读快路径，
    // 调用方（`scene_file_exists` → `map.goto`）本来就以 `false` 表示"切不了"。
    state
        .project_root
        .borrow()
        .ok()?
        .resolve(format!("scenes/{name}.scene"))
}

/// 场景文件是否存在。**必须经 [`rustlua_infra::vfs`]**：wasm 上没有文件系统，
/// 资源 provider 才是唯一真相，`Path::is_file()` 在那里恒假——后果是**每一次**
/// 场景切换被静默忽略（第 45 轮在 jhyt 的 webgl 产物上实测：标题界面确认后
/// `[map] scene file not found; load ignored name=manor`，画面停在 95.9% 单色的
/// 空白页，玩法系统一次都不跑）。桌面无 provider 时回落文件系统，行为不变。
pub(crate) fn scene_file_exists(state: &ScriptState, name: &str) -> bool {
    scene_file_path(state, name)
        .is_some_and(|path| crate::script::domain::infra::vfs::is_file(&path))
}

/// Queues a scene load when the scene file exists; mirrors `scene.load` so
/// `map.goto` can share the same validation without duplicating it.
fn request_scene_load(state: &ScriptState, name: &str) -> bool {
    let exists = scene_file_exists(state, name);
    if exists {
        tracing::info!(target: "scene", name = %name, "[map] scene transition queued");
    } else {
        tracing::warn!(target: "scene", name = %name, "[map] scene file not found; load ignored");
    }
    exists
}

/// P1-③：`ScriptState` 的重入借用失败从 **RefCell panic** 降级为 Lua 可捕获错误。
///
/// Lua API 闭包**应当**用 `try_borrow(_mut)` + 本函数收尾：万一 mlua 经 `__index` 等
/// 元方法重入 Rust，脚本收到一条带原因的 error，宿主进程不再整个崩掉（wasm/微信上 panic 是
/// 硬 abort，表现为裸 `unreachable`——这条降级是发布形态的刚需，不是洁癖）。
///
/// ⚠️ **2026-10-06 复核：这条"应当"只做到了 61%**。当时实测：`lua_borrow*()` 调用点 **173 处**，
/// 而直接的 `s.borrow_mut()` **63 处** + `s.borrow()` **46 处**（合计 109 处）仍是 panic 版借用。
/// 原措辞写的是"统一用"，与代码不符，已改正——**注释不该比代码承诺得多**。
/// 收口方向与验收办法见 `docs/60` §10 的 §4.3 条（要点：外层与内层都要转，只转一层等于没转；
/// 最好再用类型把 panic 版借用藏起来，免得下一个绑定又写回 `s.borrow_mut()`）。
fn reentrant_borrow(error: impl std::fmt::Display) -> mlua::Error {
    // 文案由契约层统一（`rustlua-lua-api`）：绑定下沉之后，"被借住的单元"不止这一个中枢，
    // 两处各写一句会让同一次重入在日志里长得不一样。
    crate::script::domain::lua_api::reentrant_borrow("script state", error)
}

/// P2-③：Lua API 闭包的借用样板收敛（`Rc<RefCell<ScriptState>>` 的扩展方法）。
///
/// 270+ 个绑定多半遵循"借用状态 → 业务逻辑 → 返回"的形状；把借用 + 重入报错收进这两方法后，
/// 每个绑定只剩一行意图（`s.lua_borrow()?`），样板不再逐处复制。**覆盖率见上面的 2026-10-06 复核注**。
trait LuaStateBorrow {
    fn lua_borrow(&self) -> LuaResult<std::cell::Ref<'_, ScriptState>>;
    fn lua_borrow_mut(&self) -> LuaResult<std::cell::RefMut<'_, ScriptState>>;
}

impl LuaStateBorrow for std::rc::Rc<std::cell::RefCell<ScriptState>> {
    fn lua_borrow(&self) -> LuaResult<std::cell::Ref<'_, ScriptState>> {
        self.try_borrow().map_err(reentrant_borrow)
    }
    fn lua_borrow_mut(&self) -> LuaResult<std::cell::RefMut<'_, ScriptState>> {
        self.try_borrow_mut().map_err(reentrant_borrow)
    }
}
#[cfg(test)]
pub(crate) mod tests;
