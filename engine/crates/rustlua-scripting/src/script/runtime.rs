//! `LuaRuntime` 的 VM 生命周期：建状态、读源码、热重载、每实体脚本、逐步调用 `update`。
//!
//! 三段式热重载是这里的核心不变量：先在**新状态**上 `load_candidate` 并跑 `on_create`，
//! 成功后才把 `self.lua` 换掉——状态在 Rust 侧（`ScriptState`），换 VM 不丢世界数据。

// WP11-USE:BEGIN
use crate::script::DeferredInstaller;
use crate::script::EntityEvent;
use crate::script::EntityScriptState;
use crate::script::LuaRuntime;
use crate::script::ReloadStatus;
use crate::script::ScriptState;
use crate::script::api;
use crate::script::call_entity_event_hook;
use crate::script::call_entity_hook;
use crate::script::crash;
use crate::script::domain::ecs::entity::EntityId;
use crate::script::domain::ecs::world::World;
use crate::script::domain::lua_api::Handle;
use crate::script::error::{LuaBridgeError, ScriptDebugger, bridge_error_parts};
use crate::script::guard::{
    BudgetSlot, ContainOutcome, EntityHook, ScriptErrorPolicy, ScriptGuard,
};
use crate::script::progress;
use crate::script::require::{
    file_fingerprint, install_encoded_require_searcher, read_project_script,
};
use mlua::{FromLua, Function, Lua, LuaOptions, StdLib, Table, Value};
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
// WP11-USE:END

/// 建一个可供调试的 VM：带 `debug` 库，但**立刻把 `debug` 从 `_G` 摘掉**。
///
/// 为什么不用 `Lua::new()`：它以 `StdLib::ALL_SAFE` 建状态，`debug` 库不在其中，
/// 调试器就读不到局部变量与调用栈。`debug` 被 mlua 标成 unsafe（它能改 upvalue、
/// 关钩子等），所以只能用 `unsafe_new_with` 装载；装载后：
/// - 表本身存进本状态的 registry（[`super::debug::DEBUG_REGISTRY_KEY`]），供钩子读取；
/// - `_G.debug` 立即置 nil —— **脚本能看到的 API 面与改造前完全一致**，也堵掉
///   `debug.sethook` 绕过指令预算这条路。
///
/// # Safety
///
/// `unsafe_new_with` 的安全前提是"宿主信任装入的模块"：这里装入的 `debug` 不对脚本开放，
/// 只由本 crate 的钩子在暂停点读取，属于宿主自身的诊断代码。
fn new_vm() -> Lua {
    let lua = unsafe { Lua::unsafe_new_with(StdLib::ALL, LuaOptions::default()) };
    if let Ok(debug) = lua.globals().get::<Table>("debug") {
        let _ = lua.set_named_registry_value(super::debug::DEBUG_REGISTRY_KEY, debug);
        let _ = lua.globals().set("debug", Value::Nil);
    }
    // 栈还在时才能抓现场：守卫（xpcall + Rust message handler）必须在脚本执行前装好，
    // 否则加载期错误与第一次 `update` 错误都没有快照。
    if let Err(error) = super::crash::install(&lua) {
        tracing::error!(
            target: "script",
            %error,
            "[crash] 崩溃守卫安装失败：运行期错误将没有现场快照"
        );
    }
    lua
}

fn is_vgraph(path: &Path) -> bool {
    path.extension()
        .and_then(|value| value.to_str())
        .is_some_and(|value| value.eq_ignore_ascii_case("vgraph"))
}

/// 把 `compile` 产出的模块（`local M = {} ... return M`）包成实体脚本可调用的钩子。
/// 生成器仍是唯一的图语义实现；这里只做事件名到现有实体脚本 ABI 的映射。
fn graph_runtime_source(generated: &str) -> String {
    format!(
        "local __graph = (function()\n{generated}\nend)()\n\
         local function __invoke(name, ...)\n\
         \tlocal callback = __graph[name]\n\
         \tif callback then return callback(...) end\n\
         end\n\
         function on_spawn(owner) return __invoke('on_start', owner) end\n\
         function on_update(owner, dt) return __invoke('on_update', owner, dt) end\n\
         function on_interact(owner, target) return __invoke('on_interact', owner, target) end\n\
         function on_collision(owner, other) return __invoke('on_collision', owner, other) end\n\
         return __graph\n"
    )
}

impl LuaRuntime {
    /// 裸 VM：内建模块 + 心跳/预算钩子，**不含任何领域绑定**。
    ///
    /// ⚠️ 宿主（game / engine / editor / 示例）应当用 [`LuaRuntime::with_installers`]，否则
    /// `audio` 之类的模块会**静默缺失**——脚本调用时报的是 `attempt to index a nil value`，
    /// 而不是"这个宿主忘了装配"。仓库内 222 处调用点已全部改走注册表；这个构造器只剩
    /// "测基础运行时"与"确实不要领域模块的嵌入方"两个用途（见 `tests/installers.rs`）。
    pub fn new() -> Result<Self, LuaBridgeError> {
        Self::with_installers(Rc::new(crate::script::domain::lua_api::Registry::new()))
    }

    /// 建一个**带外部绑定**的运行时：`installers` 里是领域 crate 提供的 Lua 模块。
    ///
    /// 这是依赖倒置的落点（`docs/62` P1）：`rustlua-scripting` 不再 `use` 领域 crate 去
    /// 逐个注册，而是由组合根（`engine`）把安装器塞进来。`Registry` 用 `Rc` 持有是因为
    /// 热重载会重建 VM（见 `LuaRuntime::load_candidate`），每个新 VM 都要装同一套。
    pub fn with_installers(
        installers: Rc<crate::script::domain::lua_api::Registry>,
    ) -> Result<Self, LuaBridgeError> {
        let lua = new_vm();
        let state = Rc::new(RefCell::new(ScriptState {
            // 存档域的能力单元在这里起名（`docs/62` P1 ⑤）：`Handle` 的名字只用于重入报错，
            // 而 `ScriptState::default()` 给的是无名的 `<unnamed>`——装配点补上真名。
            save: crate::script::domain::gameplay::save_store::SaveStore::handle(),
            world_data: crate::script::domain::gameplay::world_data_state::WorldDataState::handle(),
            // 游戏时钟同样是能力单元（P1 ⑤-5）：`clock.*` 绑定与宿主的 `step_clock`
            // 读写同一台时钟，脚本层不再保管它的类型与推进规则。
            game_clock: crate::script::domain::gameplay::clock_lua::handle(),
            // 背包域的能力单元（P1 ⑤-6）：`item`/`inv`/`container`/`shop` 四张表与
            // 存档面板读写同一份定义、格子与商店目录。
            inventory: crate::script::domain::gameplay::inventory_state::InventoryState::handle(),
            // 世界的能力单元（P1 ⑤-7）：ECS 世界本身在这里起名。宿主仍经
            // `with_world`/`with_world_mut` 访问，绑定侧经 `ScriptState::world()` 借用。
            world: Handle::new(World::new(), "world"),
            // 渲染域的脚本可见状态（P1 ⑤-10）：本帧主光的选择。
            renderable: crate::script::domain::render::renderable_lua::RenderableState::handle(),
            // M82-B2：程序化贴图注册表（维度无关基底）。
            texture_gen: crate::script::domain::render::texture_lua::TextureGenState::handle(),
            // P1 阶段 4e：脚本覆盖的渲染参数（21 个字段收成一个能力单元）。
            render_overrides:
                crate::script::domain::render::render_overrides::RenderOverrides::handle(),
            // 实体账本能力单元（P1 ⑤-13）：名字/持久 id/血量/标签/场景声明表。
            entity_state: crate::script::domain::ecs::entity_state::EntityState::handle(),
            // 工程根同样是能力单元：`data.*` 绑定读它，`set_project_root` 换工程时
            // 所有已装好的 VM 立即看见新根（P1 ⑤-4c）。
            project_root: crate::script::domain::lua_api::ProjectRoot::handle(),
            ..ScriptState::default()
        }));
        api::register_all(&lua, Rc::clone(&state), &installers)
            .map_err(|error| LuaBridgeError::Init(error.to_string()))?;
        // 心跳 + 指令预算：**每个 Lua 状态都装**（工程脚本、每实体脚本各自一份状态）。
        // 默认给足余量（见 `DEFAULT_INSTRUCTION_BUDGET`）：正常脚本撞不到它，
        // 而 `while true do end` 会被换成一条带 `源:行` 的报错——同步宿主上这是"页面别死"的唯一护栏。
        progress::install(&lua, progress::DEFAULT_INSTRUCTION_BUDGET)
            .map_err(|error| LuaBridgeError::Init(error.to_string()))?;
        let mut runtime = Self {
            lua,
            state,
            current_path: None,
            fingerprint: None,
            debugger: RefCell::new(ScriptDebugger::new()),
            guard: RefCell::new(ScriptGuard::default()),
            entity_scripts: HashMap::new(),
            entity_scripts_spawned: HashSet::new(),
            shutdown_done: false,
            entity_scripts_disabled: BTreeMap::new(),
            entity_script_requests: Vec::new(),
            entity_script_requests_revision: u64::MAX,
            installers,
            deferred_installers: Vec::new(),
            scene_transition_hooks: RefCell::new(Vec::new()),
            vgraph_trace: std::rc::Rc::new(RefCell::new(
                super::vgraph_trace::VgraphTrace::default(),
            )),
        };
        // `Visibility` 是纯数据、无工程根依赖的组件：内置于默认 applier 表，使独立
        // `LuaRuntime`（单测、工具、脚本沙箱）的 `.scene` 装配与运行期
        // `entity.set_component` 走同一条路径；组合根可按需覆盖同名 applier。
        runtime.add_component_applier("Visibility", |world, id, value, _| {
            let visibility =
                crate::script::domain::render::visibility::Visibility::from_component_str(value)
                    .map_err(|error| error.to_string())?;
            world
                .insert(id, visibility)
                .map_err(|error| error.to_string())?;
            Ok(())
        });
        runtime.add_typed_component_applier("Visibility", |world, id, typed, _| {
            let crate::script::domain::scene::typed_scene::TypedComponent::Opaque {
                compiled: Some(compiled),
                ..
            } = typed
            else {
                return Err("typed Visibility payload is missing".to_owned());
            };
            let visibility = compiled
                .downcast_ref::<crate::script::domain::render::visibility::Visibility>()
                .cloned()
                .ok_or_else(|| "typed Visibility payload has an unexpected type".to_owned())?;
            world
                .insert(id, visibility)
                .map_err(|error| error.to_string())?;
            Ok(())
        });
        runtime.add_component_remover("Visibility", |world, id| {
            let _ = world.remove::<crate::script::domain::render::visibility::Visibility>(id);
        });
        Ok(runtime)
    }

    /// 登记一个**延迟安装器**：在 VM 建好、内建模块就位之后，拿着世界与注册表装入某个领域的
    /// Lua 表（见 [`DeferredInstaller`]）。
    ///
    /// 立即装进当前 VM，并登记进列表——热重载重建 VM 时会重放同一套，否则重载之后那批表会
    /// 静默消失（脚本报的是 `attempt to index a nil value`，看不出是"重载漏装"）。
    /// 登记顺序即安装顺序。
    pub fn add_deferred_installer(
        &mut self,
        installer: DeferredInstaller,
    ) -> Result<(), LuaBridgeError> {
        self.run_deferred_installer(&installer, &self.lua)?;
        self.deferred_installers.push(installer);
        Ok(())
    }

    fn run_deferred_installer(
        &self,
        installer: &DeferredInstaller,
        lua: &Lua,
    ) -> Result<(), LuaBridgeError> {
        // 句柄只在这一次安装里借用：世界是 `Rc<RefCell<World>>` 的克隆，安装器拿走的是
        // 句柄而不是借用，装完即可释放。
        let world = self.state.borrow().world.clone();
        installer(lua, &world, &self.installers)
            .map_err(|error| LuaBridgeError::Init(format!("延迟安装器失败：{error}")))
    }

    /// 登记一次场景切换后的领域清理（能力单元里的实体 id 要跟着旧世界作废）。
    ///
    /// 清理点在本 crate 的 `transition_to_scene` 里（Lua 的 `map.goto` 也走同一条路径），
    /// 但**清理什么**是领域知识，因此由组合根登记，本 crate 只负责在正确的时机回调。
    /// 钩子里**不许**借 `ScriptState`：回调点已经持有 `&mut ScriptState`。
    pub fn add_scene_transition_hook(&self, hook: impl Fn() + 'static) {
        self.scene_transition_hooks
            .borrow_mut()
            .push(Box::new(hook));
    }

    /// 登记一个**组件装配器**：场景里出现该组件名时，由 `install` 把它装进世界。
    ///
    /// 与 [`LuaRuntime::add_deferred_installer`] 同因：组件类型住在领域 crate 里，本层的
    /// `spawn_entity_components` 只该认识组件**名字**。登记后本层不再为这个组件名写死任何
    /// 类型（原来那条 `components.get("Camera")` 分支已删除）。
    ///
    /// 必须在实例化场景**之前**登记；同名重复登记以最后一次为准（热重载/编辑器重建时
    /// 组合根可能重新登记一遍）。
    pub fn add_component_applier<F>(&mut self, component: &'static str, install: F)
    where
        F: Fn(&mut World, EntityId, &str, Option<&std::path::Path>) -> Result<(), String> + 'static,
    {
        // G02：场景装配与 Lua 运行期（`entity.spawn` / `entity.set_component`）共用**同一个**
        // `Rc` 闭包，错误口径与装配顺序不会分叉。运行期没有显式工程根时从当前 `ProjectRoot`
        // 句柄补上，使 `.spine` 等资源类组件在脚本里也能解析相对路径。
        let root = self.state.borrow().project_root.clone();
        let shared: Rc<crate::script::domain::ecs::runtime_components::RuntimeComponentApplier> =
            Rc::new(move |world, id, value, project_root| {
                let root_guard = root.borrow().ok();
                let resolved = project_root.or_else(|| root_guard.as_ref().and_then(|p| p.path()));
                install(world, id, value, resolved)
            });
        let scene_applier = {
            let shared = shared.clone();
            move |world: &mut World, id: EntityId, value: &str, root: Option<&Path>| {
                shared(world, id, value, root)
            }
        };
        let mut state = self.state.borrow_mut();
        state
            .component_appliers
            .insert(component, Box::new(scene_applier));
        state.entity_state.with_mut(|entities| {
            entities
                .runtime_components
                .register_applier(component, shared)
        });
    }

    /// 登记一个运行期可移除的组件（G02 `entity.remove_component`）。
    /// 未登记的组件名会返回明确 `api_error`，不以"没报错"冒充支持。
    pub fn add_component_remover<F>(&mut self, component: &'static str, remove: F)
    where
        F: Fn(&mut World, EntityId) + 'static,
    {
        self.state.borrow().entity_state.with_mut(|entities| {
            entities
                .runtime_components
                .register_remover(component, Rc::new(remove))
        });
    }

    /// Register the typed counterpart used by precompiled Scene/Prefab payloads.
    /// Raw appliers remain the compatibility path for runtime-created entities.
    pub fn add_typed_component_applier<F>(&mut self, component: &'static str, install: F)
    where
        F: Fn(
                &mut World,
                EntityId,
                &crate::script::domain::scene::typed_scene::TypedComponent,
                Option<&Path>,
            ) -> Result<(), String>
            + 'static,
    {
        self.state
            .borrow_mut()
            .component_appliers
            .insert_typed(component, Box::new(install));
    }

    /// Install the host-owned compiler used by subsequent runtime scene transitions.
    pub fn set_scene_compiler<F>(&mut self, compile: F)
    where
        F: Fn(
                &crate::script::domain::scene::scene::Scene,
            ) -> Result<crate::script::domain::scene::typed_scene::TypedScene, String>
            + 'static,
    {
        self.state.borrow_mut().scene_compiler =
            Some(crate::script::TypedSceneCompiler(std::rc::Rc::new(compile)));
    }

    pub fn execute_project_script(&mut self, path: &Path) -> Result<(), LuaBridgeError> {
        let source = read_project_script(path)?;
        let candidate = match self.load_candidate(path, &source) {
            Ok(candidate) => candidate,
            Err(error) => {
                self.record_bridge_error(&error);
                return Err(error);
            }
        };
        if let Err(error) = self.call_optional(&candidate, "on_create", true) {
            let error = LuaBridgeError::Runtime {
                path: path.to_path_buf(),
                reason: error.to_string(),
            };
            self.record_bridge_error(&error);
            return Err(error);
        }
        self.lua = candidate;
        self.current_path = Some(path.to_path_buf());
        self.fingerprint = Some(file_fingerprint(path, &source)?);
        // 新 VM = 新一局：上一份脚本攒下的错误预算与"已停用"结论必须作废，否则
        // "改好脚本再重载"仍会被旧结论拦在门外（停用是一次性判定，不会自己解除）。
        self.guard.borrow_mut().reset();
        Ok(())
    }

    /// 是否已执行过工程级入口脚本（`scripts/main.lua`）。
    ///
    /// 宿主用它决定要不要调 `reload_if_changed`：纯实体脚本工程与引擎诊断模式从来没
    /// 装载过入口，问它"变了吗"只会得到 "no project script is loaded" —— 那是问错了，
    /// 不是脚本坏了。
    #[must_use]
    pub fn has_project_script(&self) -> bool {
        self.current_path.is_some()
    }

    pub fn reload_if_changed(&mut self) -> Result<ReloadStatus, LuaBridgeError> {
        let path = self
            .current_path
            .clone()
            .ok_or_else(|| LuaBridgeError::Api("no project script is loaded".to_string()))?;
        let source = read_project_script(&path)?;
        let fingerprint = file_fingerprint(&path, &source)?;
        if self.fingerprint.as_ref() == Some(&fingerprint) {
            return Ok(ReloadStatus::Unchanged);
        }
        let candidate = self.load_candidate(&path, &source)?;
        // P1-②：原子热重载——先在**新状态**上跑 `on_create`；失败则旧 VM 原封不动
        // （顶层状态与模块缓存都还在），只有新状态建立成功才销毁旧状态并交换。
        if let Err(error) = self.call_optional(&candidate, "on_create", true) {
            let error = LuaBridgeError::Runtime {
                path: path.clone(),
                reason: error.to_string(),
            };
            self.record_bridge_error(&error);
            return Err(error);
        }
        if let Err(error) = self.call_optional(&self.lua, "on_destroy", false) {
            // 新状态已建立：旧状态的清理失败只记诊断，交换照常完成——绝不能把
            // "旧已毁、新未立"的半撕裂状态留给下一帧。
            self.record_bridge_error(&LuaBridgeError::Runtime {
                path: path.clone(),
                reason: format!("reload: old on_destroy failed: {error}"),
            });
        }
        self.lua = candidate;
        self.fingerprint = Some(fingerprint);
        // 热重载的语义就是"这是修好的新版本"：预算清零，被停用的 `update()` 重新有机会。
        self.guard.borrow_mut().reset();
        Ok(ReloadStatus::Reloaded)
    }

    pub fn reload(&mut self) -> Result<(), LuaBridgeError> {
        let path = self
            .current_path
            .clone()
            .ok_or_else(|| LuaBridgeError::Api("no project script is loaded".to_string()))?;
        let source = read_project_script(&path)?;
        let candidate = self.load_candidate(&path, &source)?;
        // P1-②：与 `reload_if_changed` 同样的原子顺序（先立新、后破旧）。
        if let Err(error) = self.call_optional(&candidate, "on_create", true) {
            let error = LuaBridgeError::Runtime {
                path: path.clone(),
                reason: error.to_string(),
            };
            self.record_bridge_error(&error);
            return Err(error);
        }
        if let Err(error) = self.call_optional(&self.lua, "on_destroy", false) {
            self.record_bridge_error(&LuaBridgeError::Runtime {
                path: path.clone(),
                reason: format!("reload: old on_destroy failed: {error}"),
            });
        }
        self.lua = candidate;
        self.fingerprint = Some(file_fingerprint(&path, &source)?);
        // 与 `reload_if_changed` 同因：新 VM 就是新版本，旧的停用结论不再适用。
        self.guard.borrow_mut().reset();
        Ok(())
    }

    /// docs/54 §4.1：把世界里的 `Script` 组件同步成"已加载的每实体脚本"。
    ///
    /// 三件事，顺序固定：
    /// ① 收集**启用**的 `Script` 组件（按实体 id 排序，因此加载顺序确定）；
    /// ② 尚未加载的文件读进来、编译成各自独立的 Lua 状态（同文件只加载一次）；
    /// ③ 对每个**还没生成过**的实体调用一次 `on_spawn(id)`。
    ///
    /// 返回本次新生成（调用过 `on_spawn`）的实体数。**没有脚本实体时直接返回 0**，不碰项目根，
    /// 因此既有工程与无工程根的诊断模式一字未改。有脚本却没有工程根时报错——那说明场景声明了
    /// 一个无法解析的路径，静默跳过只会让"脚本没跑"变成谜题。
    pub fn sync_entity_scripts(&mut self) -> Result<usize, LuaBridgeError> {
        self.refresh_entity_script_requests()?;
        if self.entity_script_requests.is_empty() {
            return Ok(0);
        }
        // P0-②：稳态快速路径——所有请求的文件都已加载、实体都已 on_spawn，
        // 直接返回 0，不 clone 请求表、也不碰工程根。
        let settled = self.entity_script_requests.iter().all(|(id, file)| {
            self.entity_scripts.contains_key(file) && self.entity_scripts_spawned.contains(id)
        });
        if settled {
            return Ok(0);
        }
        let requests = self.entity_script_requests.clone();
        let root = {
            let state = self.state.borrow();
            state
                .project_root
                .borrow()
                .ok()
                .and_then(|root| root.path().map(Path::to_path_buf))
        }
        .ok_or_else(|| {
            LuaBridgeError::Api(
                "entity scripts require a project root (set_project_root)".to_owned(),
            )
        })?;
        for (_, file) in &requests {
            if self.entity_scripts.contains_key(file) {
                continue;
            }
            let path = root.join(file);
            let (lua, fingerprint) = self.load_entity_script(&path, file)?;
            self.entity_scripts
                .insert(file.clone(), EntityScriptState { lua, fingerprint });
        }
        let mut spawned = 0;
        for (id, file) in requests {
            if !self.entity_scripts_spawned.insert(id) {
                continue;
            }
            let state = self
                .entity_scripts
                .get(&file)
                .expect("脚本刚刚已加载（同文件只加载一次）");
            // 生成钩子失败也**照记 spawned**：不记就会每帧重试同一个必炸的钩子，
            // 而实体本身已经进世界了（重试并不会让它更完整）。
            match call_entity_hook(&state.lua, "on_spawn", id, None, Path::new(&file)) {
                Ok(()) => {
                    self.guard
                        .borrow_mut()
                        .record_success(BudgetSlot::Entity(id, EntityHook::Spawn));
                }
                Err(error) => self.contain_entity_hook(id, EntityHook::Spawn, error)?,
            }
            spawned += 1;
        }
        Ok(spawned)
    }

    /// 每步调用所有启用脚本的 `on_update(id, dt)`，返回实际调用的实体数。
    ///
    /// 先做一次 [`Self::sync_entity_scripts`]，因此**运行时新生成的实体**（Lua `entity.spawn`、
    /// 预制体实例化）下一帧就会拿到自己的 `on_spawn`/`on_update`，不需要宿主额外接线。
    ///
    /// 容错档下某个实体的 `on_update` 报错只跳过**它自己**（不是整个循环，更不是整个固定步）；
    /// 连续报错达上限的实体会被停用，此后不再进 Lua。
    pub fn call_entity_scripts(&mut self, delta_seconds: f32) -> Result<usize, LuaBridgeError> {
        self.sync_entity_scripts()?;
        // `sync_entity_scripts` 内部已刷新过缓存；这里再确认一次（修订号没变则零成本）。
        self.refresh_entity_script_requests()?;
        let mut called = 0;
        for (id, file) in &self.entity_script_requests {
            let Some(state) = self.entity_scripts.get(file) else {
                continue;
            };
            let slot = BudgetSlot::Entity(*id, EntityHook::Update);
            if self.guard.borrow().is_disabled(slot) {
                continue;
            }
            match call_entity_hook(
                &state.lua,
                "on_update",
                *id,
                Some(delta_seconds),
                Path::new(file),
            ) {
                Ok(()) => self.guard.borrow_mut().record_success(slot),
                Err(error) => self.contain_entity_hook(*id, EntityHook::Update, error)?,
            }
            called += 1;
        }
        Ok(called)
    }

    /// 运行收尾：每个存活实体一次 `on_despawn`，再给工程脚本一次 `on_destroy`。
    ///
    /// 幂等：第二次调用直接返回。编辑器 Stop、宿主退出都走这里，保证"退出时`on_destroy`"
    /// 不被漏掉也不被重复触发。错误按各自口径记现场（实体钩子走容错预算，工程级失败只记
    /// 诊断，不阻断退出）。
    pub fn shutdown(&mut self) -> Result<(), LuaBridgeError> {
        if self.shutdown_done {
            return Ok(());
        }
        self.shutdown_done = true;
        self.despawn_all_entity_scripts()?;
        if let Err(error) = self.call_optional(&self.lua, "on_destroy", false) {
            tracing::warn!(target: "script", error = %error, "[lua] on_destroy failed during shutdown");
        }
        Ok(())
    }

    /// 通知工程脚本"运行已暂停 / 已恢复"（可选回调 `on_pause` / `on_resume`）。
    ///
    /// 编辑器暂停本来就不跑固定步，这两个钩子不是用来冻结 VM 的，而是给脚本停输入采集、
    /// 停音效、写检查点用的。回调失败按崩溃守卫记录现场并返回错误，**不改变** Play 状态；
    /// 脚本没定义对应回调时是 no-op。
    pub fn notify_pause(&mut self, paused: bool) -> Result<(), LuaBridgeError> {
        let hook = if paused { "on_pause" } else { "on_resume" };
        self.call_optional(&self.lua, hook, false)
            .map_err(|error| LuaBridgeError::Runtime {
                path: self
                    .current_path
                    .clone()
                    .unwrap_or_else(|| PathBuf::from("<project script>")),
                reason: error.to_string(),
            })
    }
    /// 预检所有指纹变化的每实体脚本：只编译、不提交（返回会变的重载文件数）。
    ///
    /// 给"工程级 + 实体级"组合重载用：先预检实体脚本，若有语法/加载错误就**整批不换**，
    /// 工程级虚拟机也保持旧版；否则会出现"工程脚本已换新、实体脚本重载失败"的半新半旧
    /// （M92-03 阶段 3 的组合事务）。代价是变更文件会被编译两次（预检一次、提交一次），
    /// 热重载是低频路径，接受。
    pub fn preflight_entity_scripts(&self) -> Result<usize, LuaBridgeError> {
        let root = {
            let state = self.state.borrow();
            state
                .project_root
                .borrow()
                .ok()
                .and_then(|root| root.path().map(Path::to_path_buf))
        };
        let Some(root) = root else {
            return Ok(0);
        };
        let mut changed = 0;
        for file in self.entity_scripts.keys() {
            let path = root.join(file);
            let source = read_project_script(&path)?;
            let fingerprint = file_fingerprint(&path, &source)?;
            if self
                .entity_scripts
                .get(file)
                .is_some_and(|state| state.fingerprint == fingerprint)
            {
                continue;
            }
            let _ = self.load_entity_script(&path, file)?;
            changed += 1;
        }
        Ok(changed)
    }

    /// 热重载：文件指纹变了的脚本重新读入并替换 Lua 状态（返回重载的文件数）。
    ///
    /// 重载会**清掉该文件 Lua 状态里的一切**（顶层局部变量、模块缓存），因此文档写明：每实体
    /// 状态要么放在实体组件里，要么放在脚本内以 `id` 为键的表里，并接受重载时重建。
    pub fn reload_entity_scripts(&mut self) -> Result<usize, LuaBridgeError> {
        let root = {
            let state = self.state.borrow();
            state
                .project_root
                .borrow()
                .ok()
                .and_then(|root| root.path().map(Path::to_path_buf))
        };
        let Some(root) = root else {
            return Ok(0);
        };
        let files: Vec<String> = self.entity_scripts.keys().cloned().collect();
        // 两阶段提交：**先把所有变更文件都编译成候选**，全部成功后再统一替换。
        // 旧实现边编译边替换，第二个文件语法错时第一个已经换新——那正是"部分替换导致实体
        // 半初始化"（M92-03 阶段 3 明确禁止）。失败时所有文件都保持旧 VM。
        let mut candidates: Vec<(String, mlua::Lua, crate::script::ScriptFingerprint)> = Vec::new();
        for file in files {
            let path = root.join(&file);
            let source = read_project_script(&path)?;
            let fingerprint = file_fingerprint(&path, &source)?;
            let unchanged = self
                .entity_scripts
                .get(&file)
                .is_some_and(|state| state.fingerprint == fingerprint);
            if unchanged {
                continue;
            }
            let (lua, fingerprint) = self.load_entity_script(&path, &file)?;
            candidates.push((file, lua, fingerprint));
        }
        if candidates.is_empty() {
            return Ok(0);
        }
        let changed: std::collections::BTreeSet<String> =
            candidates.iter().map(|(file, _, _)| file.clone()).collect();
        let reloaded = candidates.len();
        for (file, lua, fingerprint) in candidates {
            self.entity_scripts
                .insert(file, EntityScriptState { lua, fingerprint });
        }
        // 新代码从零开始计数：该文件实体的连续错误/停用不该把刚修好的脚本继续堵住
        // （docs/64 的恢复口径：热重载也是解除停用的一条路径）。
        self.reset_entity_budgets_for_files(&changed);
        Ok(reloaded)
    }

    /// 热重载换掉某个文件后，把这些实体（`Script.file` 命中变更集合）的钩子预算清零。
    ///
    /// 不重置的话：旧脚本连续报错把 `on_update` 停用后，作者改好文件、重载成功，运行时代码
    /// 仍是新的，但该回调依旧被旧预算堵着——"改完还是不动"。只清命中文件的实体，其他实体的
    /// 预算不受影响。
    fn reset_entity_budgets_for_files(&self, changed: &std::collections::BTreeSet<String>) {
        if changed.is_empty() {
            return;
        }
        let handle = self.state.borrow().world.clone();
        let Ok(world) = handle.borrow() else {
            return;
        };
        let mut affected: Vec<EntityId> = Vec::new();
        world.for_each::<crate::script::domain::ecs::entity_script::EntityScript>(|id, script| {
            if changed.contains(&script.file) {
                affected.push(id);
            }
        });
        self.guard.borrow_mut().reset_entities(affected.iter());
    }
    /// 当前已加载的每实体脚本文件（诊断/验收用，按路径排序）。
    #[must_use]
    pub fn entity_script_files(&self) -> Vec<String> {
        let mut files: Vec<String> = self.entity_scripts.keys().cloned().collect();
        files.sort();
        files
    }

    /// P0-②：刷新"启用的每实体脚本请求（按实体 id 排序）"缓存。
    ///
    /// 失效判据是 `World::revision`：只有组件结构（insert/remove/despawn）变化才会重建。
    /// 稳态（脚本实体不增不减）下本函数是 O(1)，此前是每帧 O(n log n) 的全量遍历 + 排序。
    fn refresh_entity_script_requests(&mut self) -> Result<(), LuaBridgeError> {
        // P1 ⑤-7：世界是能力单元，先取句柄副本再借用（借不到只可能是重入，直接跳过本帧）。
        let handle = self.state.borrow().world.clone();
        let Ok(world) = handle.borrow() else {
            return Ok(());
        };
        let revision = world.revision();
        if revision == self.entity_script_requests_revision {
            return Ok(());
        }
        let mut requests: Vec<(EntityId, String)> = Vec::new();
        let mut disabled_now: Vec<(EntityId, String)> = Vec::new();
        world.for_each::<crate::script::domain::ecs::entity_script::EntityScript>(|id, script| {
            if script.enabled {
                requests.push((id, script.file.clone()));
            } else {
                disabled_now.push((id, script.file.clone()));
            }
        });
        drop(world);
        requests.sort_by_key(|(id, _)| *id);
        let disabled_now: std::collections::BTreeSet<(EntityId, String)> =
            disabled_now.into_iter().collect();

        let removed = self
            .entity_script_requests
            .iter()
            .filter(|(id, file)| {
                !requests
                    .iter()
                    .any(|(next_id, next_file)| next_id == id && next_file == file)
            })
            .cloned()
            .collect::<Vec<_>>();
        for (id, file) in removed {
            // `enabled=false` 是**挂起**而不是销毁：实例与 Lua 状态都保留，只停 update。
            if disabled_now.contains(&(id, file.clone())) {
                if self.entity_scripts_spawned.remove(&id)
                    && let Some(script) = self.entity_scripts.get(&file)
                {
                    match call_entity_hook(&script.lua, "on_disable", id, None, Path::new(&file)) {
                        Ok(()) => self
                            .guard
                            .borrow_mut()
                            .record_success(BudgetSlot::Entity(id, EntityHook::Disable)),
                        Err(error) => {
                            self.contain_entity_hook(id, EntityHook::Disable, error)?;
                        }
                    }
                }
                self.entity_scripts_disabled.insert(id, file);
                continue;
            }
            self.entity_scripts_disabled.remove(&id);
            if !self.entity_scripts_spawned.remove(&id) {
                continue;
            }
            let Some(script) = self.entity_scripts.get(&file) else {
                continue;
            };
            match call_entity_hook(&script.lua, "on_despawn", id, None, Path::new(&file)) {
                Ok(()) => {
                    self.guard
                        .borrow_mut()
                        .record_success(BudgetSlot::Entity(id, EntityHook::Despawn));
                }
                Err(error) => self.contain_entity_hook(id, EntityHook::Despawn, error)?,
            }
        }

        // 恢复：挂起表里有、现在又启用 → `on_enable`；`entity_scripts_spawned` 里补回，
        // 让 `sync_entity_scripts` 的生成循环不再重跑 `on_spawn`。
        let resumed: Vec<(EntityId, String)> = requests
            .iter()
            .filter(|(id, file)| {
                self.entity_scripts_disabled
                    .get(id)
                    .is_some_and(|paused| paused == file)
            })
            .cloned()
            .collect();
        for (id, file) in resumed {
            self.entity_scripts_disabled.remove(&id);
            self.entity_scripts_spawned.insert(id);
            let Some(script) = self.entity_scripts.get(&file) else {
                continue;
            };
            match call_entity_hook(&script.lua, "on_enable", id, None, Path::new(&file)) {
                Ok(()) => self
                    .guard
                    .borrow_mut()
                    .record_success(BudgetSlot::Entity(id, EntityHook::Enable)),
                Err(error) => self.contain_entity_hook(id, EntityHook::Enable, error)?,
            }
        }

        // 消亡实体的容错预算在这里剪掉：`EntityId` 的槽位会被复用、generation 每次都不同，
        // 不剪就是"每生成一次实体泄漏一条预算"。
        // 挂起中的实体也还活着：预算不能因为"不在启用集合里"被剪掉。
        let live: Vec<EntityId> = requests
            .iter()
            .map(|(id, _)| *id)
            .chain(self.entity_scripts_disabled.keys().copied())
            .collect();
        self.guard.borrow_mut().prune_entities(live.iter());
        self.entity_script_requests = requests;
        self.entity_script_requests_revision = revision;
        Ok(())
    }

    /// 场景切换或明确销毁世界前，给仍存活实体调用一次 `on_despawn(id)`。
    /// 调用结果遵循与其它每实体钩子相同的容错策略；成功只清空该实体的状态。
    pub(crate) fn despawn_all_entity_scripts(&mut self) -> Result<(), LuaBridgeError> {
        let requests = std::mem::take(&mut self.entity_script_requests);
        for (id, file) in requests {
            if !self.entity_scripts_spawned.remove(&id) {
                continue;
            }
            let Some(script) = self.entity_scripts.get(&file) else {
                continue;
            };
            match call_entity_hook(&script.lua, "on_despawn", id, None, Path::new(&file)) {
                Ok(()) => {
                    self.guard
                        .borrow_mut()
                        .record_success(BudgetSlot::Entity(id, EntityHook::Despawn));
                }
                Err(error) => self.contain_entity_hook(id, EntityHook::Despawn, error)?,
            }
        }
        // 挂起中的脚本也随场景结束：它们没被 despawn 过，补一次 `on_despawn`。
        let disabled = std::mem::take(&mut self.entity_scripts_disabled);
        for (id, file) in disabled {
            let Some(script) = self.entity_scripts.get(&file) else {
                continue;
            };
            match call_entity_hook(&script.lua, "on_despawn", id, None, Path::new(&file)) {
                Ok(()) => {
                    self.guard
                        .borrow_mut()
                        .record_success(BudgetSlot::Entity(id, EntityHook::Despawn));
                }
                Err(error) => self.contain_entity_hook(id, EntityHook::Despawn, error)?,
            }
        }
        self.entity_script_requests_revision = u64::MAX;
        Ok(())
    }

    /// 分发一个运行时实体事件（E03-3）。事件只投给**该实体自己的**脚本；没有脚本、
    /// 脚本没定义该全局函数或该回调已被停用时返回 `Ok(false)`。
    ///
    /// `on_spawn/on_update` 由本运行时自动调用；`on_interact` 由 UI 点击自动转发，
    /// `on_collision` 由宿主拿到物理接触后调用本入口（`PhysicsContact` 的两个实体各投一次）。
    pub fn dispatch_entity_event(
        &self,
        id: EntityId,
        event: EntityEvent,
    ) -> Result<bool, LuaBridgeError> {
        let (hook, other) = event.parts();
        let Some(file) = self
            .entity_script_requests
            .iter()
            .find(|(entity, _)| *entity == id)
            .map(|(_, file)| file.clone())
        else {
            return Ok(false);
        };
        let Some(state) = self.entity_scripts.get(&file) else {
            return Ok(false);
        };
        let slot = BudgetSlot::Entity(id, hook);
        if self.guard.borrow().is_disabled(slot) {
            return Ok(false);
        }
        match call_entity_event_hook(&state.lua, hook.name(), id, other, Path::new(&file)) {
            Ok(()) => {
                self.guard.borrow_mut().record_success(slot);
                Ok(true)
            }
            Err(error) => {
                self.contain_entity_hook(id, hook, error)?;
                Ok(true)
            }
        }
    }

    /// 实体脚本可以有两种源：普通 `.lua`，或直接挂 `.vgraph`。
    /// 后者在加载时编译成同一个 Lua 模块，再由一层薄适配把 4 个事件暴露成
    /// `on_spawn/on_update/on_interact/on_collision`——运行时不解释图，也没有第二套 VM。
    fn load_entity_script(
        &self,
        path: &Path,
        script_name: &str,
    ) -> Result<(Lua, crate::script::error::ScriptFingerprint), LuaBridgeError> {
        let source = read_project_script(path)?;
        let lua_source = if is_vgraph(path) {
            let graph = crate::script::domain::visual_script::Graph::from_json(&source).map_err(
                |error| LuaBridgeError::Load {
                    path: path.to_path_buf(),
                    reason: format!("vgraph: {error}"),
                },
            )?;
            let generated = crate::script::domain::visual_script::compile_traced(
                &graph,
                &path.display().to_string(),
            )
            .map_err(|errors| LuaBridgeError::Load {
                path: path.to_path_buf(),
                reason: format!(
                    "vgraph: {}",
                    errors
                        .iter()
                        .map(ToString::to_string)
                        .collect::<Vec<_>>()
                        .join("; ")
                ),
            })?;
            graph_runtime_source(&generated)
        } else {
            source.clone()
        };
        let lua = self.load_candidate(path, &lua_source)?;
        if is_vgraph(path) {
            self.install_vgraph_trace(&lua, script_name)?;
        }
        let fingerprint = file_fingerprint(path, &source)?;
        Ok((lua, fingerprint))
    }

    /// 给一份 vgraph Lua 状态装探针回调。生成物里的调用点带 `if __vgraph_trace then` 守卫，
    /// 所以只有走这条加载路径的状态才埋点，普通 `.lua` 源码不受影响。
    fn install_vgraph_trace(&self, lua: &Lua, script_name: &str) -> Result<(), LuaBridgeError> {
        let trace = Rc::clone(&self.vgraph_trace);
        let script = script_name.to_owned();
        let callback = lua
            .create_function(move |_, node: String| {
                trace.borrow_mut().record(&script, &node);
                Ok(())
            })
            .map_err(|error| LuaBridgeError::Api(error.to_string()))?;
        lua.globals()
            .set("__vgraph_trace", callback)
            .map_err(|error| LuaBridgeError::Api(error.to_string()))?;
        Ok(())
    }

    fn load_candidate(&self, path: &Path, source: &str) -> Result<Lua, LuaBridgeError> {
        let candidate = new_vm();
        api::register_all(&candidate, Rc::clone(&self.state), &self.installers)
            .map_err(|error| LuaBridgeError::Init(error.to_string()))?;
        // 组合根登记的领域绑定（相机等）必须在新 VM 上重放：它们不在注册表里，注册表只负责
        // "谁装、装什么名"，世界是每次建 VM 时才拿得到的。
        for installer in &self.deferred_installers {
            self.run_deferred_installer(installer, &candidate)?;
        }
        // 候选状态是**新造的 Lua 状态**，不带 `LuaRuntime::with_installers(rustlua_gameplay::input_lua::registry())` 装过的那套钩子——而
        // `execute_project_script` 恰恰是在它上面跑工程脚本的（wasm 上卡死的那一段就是这里）。
        // 所以钩子必须在**这里**装：预算沿用当前值，周期从这一刻清零。
        progress::install(&candidate, progress::budget())
            .map_err(|error| LuaBridgeError::Init(error.to_string()))?;
        progress::arm();
        // Let Lua `require` resolve sibling modules relative to the project
        // script directory (e.g. `require("player")` -> `scripts/player.lua`).
        if let Ok(package) = candidate.globals().get::<Table>("package")
            && let Ok(existing) = package.get::<String>("path")
            && let Some(script_dir) = path.parent()
        {
            let module_path = format!("{};{}", script_dir.join("?.lua").display(), existing);
            let _ = package.set("path", module_path);
        }
        // 拦截 require：支持压缩/加密的模块文件（明文模块同样可用）。
        if let Some(script_dir) = path.parent() {
            let _ = install_encoded_require_searcher(&candidate, script_dir.to_path_buf());
        }
        candidate
            .load(source)
            // P2-⑤：chunk 名用**实际源路径**（实体脚本 / 重载文件的报错才会指对地方）。
            .set_name(path.display().to_string())
            .exec()
            .map_err(|error| LuaBridgeError::Load {
                path: path.to_path_buf(),
                reason: error.to_string(),
            })?;
        Ok(candidate)
    }

    /// 清零指令预算的周期计数。
    ///
    /// 正常游戏帧循环由 [`LuaRuntime::call_update`] 等入口自己清零，不需要宿主调用。
    /// 长批量宿主（基准、离线工具、编辑器批量重放）在**一次入口**里跑超过默认 10 亿条
    /// 指令时，应在批次开始前显式重置；否则会被判成死循环。它只清计数、不关预算。
    pub fn reset_instruction_budget(&self) {
        progress::arm();
    }

    /// 调用工程级 `update()`。
    ///
    /// **错误处置**：`Strict`（默认）把 Lua 错误原样上报给宿主；`Contain` 把错误记进
    /// 结构化诊断与预算后返回 `Ok("")`，让宿主继续跑（见 [`ScriptErrorPolicy`]）。
    /// 连续报错达到上限的回调会被**停用**——此后不再进 Lua，日志也不会被同一个错误淹没。
    pub fn call_update(&self) -> Result<String, LuaBridgeError> {
        // 每个 `update` 回调一个周期：预算是"这一段不许无限跑"，不是"这一局不许跑够 N 条"。
        self.reset_instruction_budget();
        let path = self
            .current_path
            .clone()
            .unwrap_or_else(|| PathBuf::from("<project script>"));
        // 已停用的回调直接短路：既省下每帧的报错开销，也避免"停用"变成一句空话。
        if self.guard.borrow().is_disabled(BudgetSlot::Update) {
            self.state.borrow_mut().last_update_micros = 0;
            return Ok(String::new());
        }
        let update: Option<Function> = self
            .lua
            .globals()
            .get("update")
            .map_err(|error| LuaBridgeError::Api(error.to_string()))?;
        // No script loaded (engine-only diagnostic mode) or the script has no
        // `update` function: the game simply idles instead of erroring out.
        let Some(update) = update else {
            self.state.borrow_mut().last_update_micros = 0;
            return Ok(String::new());
        };
        // 计时用 `web_time`：wasm32-unknown-unknown 的 std 不实现 `Instant`（unsupported.rs
        // 直接 panic），`web_time` 在原生上就是它的再导出，所以两边**同一段代码**即可。
        //
        // 以前这里是 `#[cfg(not(target_arch = "wasm32"))]` + wasm 侧记 0，那是"std 时钟会炸"
        // 时代的权宜：后果是 Web 上性能读数里 Lua `update` 的成本**永远是 0**，
        // 于是"每帧逻辑贵在哪"没法回答（本轮的前提就是修掉它）。
        let started = web_time::Instant::now();
        // 走崩溃守卫：错误在栈展开**之前**由 message handler 抓成现场（[`crash`]）。
        let result = crash::bridge_result(
            crash::call_guarded(&self.lua, update, ()),
            path.clone(),
            None,
        )
        .and_then(|value| {
            String::from_lua(value, &self.lua).map_err(|error| LuaBridgeError::Runtime {
                path: path.clone(),
                reason: error.to_string(),
            })
        });
        // 失败也要记账：否则"Lua 抛错的那一帧"在性能面板上看起来是零成本。
        self.state.borrow_mut().last_update_micros =
            u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX);
        match result {
            Ok(value) => {
                self.guard.borrow_mut().record_success(BudgetSlot::Update);
                Ok(value)
            }
            Err(error) => self.contain_or_propagate(BudgetSlot::Update, error),
        }
    }

    /// 调用工程级 `on_frame(dt)`：**每个渲染帧一次**，固定步循环之后、提取之前。
    ///
    /// 与 [`Self::call_update`] 的分工是"逻辑帧"与"渲染帧"：`update()` 按固定步跑
    /// （60 Hz；追帧时一渲染帧内会跑多次），适合推进模拟；`on_frame()` 一次
    /// `run_script_steps` 只调一次，适合**从模拟状态派生画面**的表现层同步（网格位置、
    /// HUD 绘制）。表现层若留在 `update()` 里，一渲染帧内会被重复算 N 遍，帧率越低
    /// 浪费越多——这正是把两者拆开的原因。
    ///
    /// `dt` 是本帧累计推进的模拟秒数（`固定步长 × 步数`），与帧级 Rust 系统拿到的
    /// 同一口径；0 步帧（帧率高于逻辑频率）为 0。
    ///
    /// 脚本没有 `on_frame` 全局函数时直接返回（旧工程零改动）；错误策略与 `update()`
    /// 同源：`Strict` 上报、`Contain` 容错并按独立槽位停用。返回值不参与语义，供
    /// 宿主日志/探针使用。
    pub fn call_frame(&self, delta_seconds: f32) -> Result<String, LuaBridgeError> {
        self.reset_instruction_budget();
        let path = self
            .current_path
            .clone()
            .unwrap_or_else(|| PathBuf::from("<project script>"));
        if self.guard.borrow().is_disabled(BudgetSlot::Frame) {
            self.state.borrow_mut().last_frame_micros = 0;
            return Ok(String::new());
        }
        let callback: Option<Function> = self
            .lua
            .globals()
            .get("on_frame")
            .map_err(|error| LuaBridgeError::Api(error.to_string()))?;
        let Some(callback) = callback else {
            self.state.borrow_mut().last_frame_micros = 0;
            return Ok(String::new());
        };
        let started = web_time::Instant::now();
        // 与 `call_update` 同一条崩溃守卫路径：错误在栈展开之前抓现场。
        let result = crash::bridge_result(
            crash::call_guarded(&self.lua, callback, (delta_seconds,)),
            path.clone(),
            None,
        )
        .map(|_| String::new());
        // 失败也记账：否则"Lua 表现层抛错的那一帧"在性能面板上是零成本。
        self.state.borrow_mut().last_frame_micros =
            u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX);
        match result {
            Ok(value) => {
                self.guard.borrow_mut().record_success(BudgetSlot::Frame);
                Ok(value)
            }
            Err(error) => self.contain_or_propagate(BudgetSlot::Frame, error),
        }
    }

    /// 按策略处置一次**工程级回调**错误。
    ///
    /// 严格档**不**记诊断：与容器化之前的语义逐字一致（由 `call_update_debug` 负责记录），
    /// 否则 `debugger_extracts_location_deduplicates_and_filters` 里的 `occurrences`
    /// 计数会被记成两倍。
    fn contain_or_propagate(
        &self,
        slot: BudgetSlot,
        error: LuaBridgeError,
    ) -> Result<String, LuaBridgeError> {
        if self.guard.borrow().policy() == ScriptErrorPolicy::Strict {
            // 严格档把错误交给宿主 = 这一步中止，现场按致命落盘（编辑器据此弹窗）。
            self.finalize_crash(Some(&slot.key()), true);
            return Err(error);
        }
        self.contain_script_error(slot, &error);
        Ok(String::new())
    }

    /// 记一次被容错的回调错误：计数 + 结构化诊断 + 去重日志。
    ///
    /// `pub(super)`：UI 点击分发的容错入口在 `scene_spawn` 里，与这里同属 `script` 模块。
    /// 借用刻意**不跨越 Lua 调用**（这里的 Lua 调用已经返回了）：`RefCell` 的两次
    /// `borrow_mut` 各占一条语句的生存期。
    pub(super) fn contain_script_error(&self, slot: BudgetSlot, error: &LuaBridgeError) {
        let outcome = self.guard.borrow_mut().record_error(slot);
        let (path, phase, reason) = bridge_error_parts(error);
        let is_new = self
            .debugger
            .borrow_mut()
            .record(path.clone(), phase, reason.clone());
        match outcome {
            // 停用要单独吼一次：此前每帧一条的报错到这里结束，玩家/开发者必须知道
            // "这个回调已经不跑了"，否则表现为"某个系统莫名其妙不再更新"。
            ContainOutcome::Disabled => tracing::error!(
                target: "script",
                callback = %slot.key(),
                path = %path.display(),
                "[lua-guard] 回调连续报错已停用（不再调用）：{reason}"
            ),
            // 每个**不同**的错误只打一条：脚本每帧炸同一行时，日志里应留得下别的信息。
            ContainOutcome::Continue if is_new => tracing::error!(
                target: "script",
                callback = %slot.key(),
                path = %path.display(),
                "[lua-guard] 脚本错误已容错（本帧继续）：{reason}"
            ),
            ContainOutcome::Continue => {}
        }
        // 容错不等于静默：每条未捕获错误都留一份现场；只有"停用"那一次标成致命
        // （编辑器 Play 只在致命时弹窗，平时只落盘）。
        self.finalize_crash(Some(&slot.key()), outcome == ContainOutcome::Disabled);
    }

    /// 每实体钩子的容错入口：`Ok(())` = 已容错（调用方继续下一个实体），
    /// `Err` = 严格档要求上报。
    fn contain_entity_hook(
        &self,
        id: EntityId,
        hook: EntityHook,
        error: LuaBridgeError,
    ) -> Result<(), LuaBridgeError> {
        if self.guard.borrow().policy() == ScriptErrorPolicy::Strict {
            self.finalize_crash(Some(&BudgetSlot::Entity(id, hook).key()), true);
            return Err(error);
        }
        self.contain_script_error(BudgetSlot::Entity(id, hook), &error);
        Ok(())
    }

    /// 上一次 `call_update` 内部 Lua 调用的耗时（微秒）。宿主用它填 `lua_ms`：
    /// 只算 Lua 体，不含 ECS/物理/渲染，指标名与含义因此一致。
    #[must_use]
    pub fn last_update_micros(&self) -> u64 {
        self.state.borrow().last_update_micros
    }

    /// 上一次 `call_frame` 内部 Lua 调用的耗时（微秒）。取值口径同
    /// [`Self::last_update_micros`]：只算 Lua 体。
    #[must_use]
    pub fn last_frame_micros(&self) -> u64 {
        self.state.borrow().last_frame_micros
    }

    /// 开关 `.vgraph` 节点探针（E03-4b）。默认关闭：关闭时生成物里的调用点直接返回，
    /// 不记录也不分配事件。开关跨热重载保持（共享同一份探针）。
    pub fn set_vgraph_trace_enabled(&mut self, enabled: bool) {
        self.vgraph_trace.borrow_mut().set_enabled(enabled);
    }

    /// 最近一次进入的图节点（脚本路径 + 节点 id + 单调序号）；未执行或探针关闭时为 `None`。
    #[must_use]
    pub fn vgraph_trace_last(&self) -> Option<super::VgraphTraceEvent> {
        self.vgraph_trace.borrow().last()
    }

    /// 探针累计记录的事件数；宿主用它判断"这一帧有没有新事件"，避免重复高亮。
    #[must_use]
    pub fn vgraph_trace_sequence(&self) -> u64 {
        self.vgraph_trace.borrow().sequence()
    }

    pub fn clear_vgraph_trace(&mut self) {
        self.vgraph_trace.borrow_mut().clear();
    }

    pub fn call_update_debug(&mut self) -> Result<String, LuaBridgeError> {
        match self.call_update() {
            Ok(value) => Ok(value),
            Err(error) => {
                self.record_bridge_error(&error);
                Err(error)
            }
        }
    }

    /// 访问底层 mlua 状态（wasm Lua 桥用：注入宿主回调 / 调用自定义全局 /
    /// 执行补丁代码串）。只读借用；mlua 状态是单线程语义（wasm 单线程、
    /// 桌面线程内），调用方不得跨线程持有。
    #[must_use]
    pub fn lua(&self) -> &Lua {
        &self.lua
    }
}
