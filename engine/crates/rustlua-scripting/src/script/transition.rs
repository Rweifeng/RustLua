//! `LuaRuntime` 的场景切换：应用 Lua 侧 `scene.load(name)` 挂起的请求。
//!
//! 切换要保住三样东西：`persistent` 实体的快照（按名字，不按句柄）、日进度钩子的先后顺序、
//! 以及切换失败时的诊断落点。

// WP11-USE:BEGIN
use crate::script::LuaRuntime;
use crate::script::domain::ecs::entity_state::PersistedEntity;
use crate::script::domain::ecs::hierarchy::Parent;
use crate::script::domain::ecs::particle::ParticleSystem;
use crate::script::domain::ecs::world::World;
use crate::script::domain::scene::scene::Scene;
use crate::script::error::LuaBridgeError;
use std::path::PathBuf;
// WP11-USE:END

impl LuaRuntime {
    /// Applies a pending `scene.load(name)` requested by Lua: clears the ECS
    /// world, physics bodies, particles and UI, instantiates the new scene,
    /// and re-runs the project script's `on_create` so the new level is
    /// initialized with fresh entity handles. Saves and audio persist.
    pub fn process_scene_transition(&mut self) -> Result<(), LuaBridgeError> {
        self.process_scene_transition_if_pending().map(|_| ())
    }

    /// Applies a pending transition and reports whether the ECS world was replaced.
    pub fn process_scene_transition_if_pending(&mut self) -> Result<bool, LuaBridgeError> {
        let pending = self.state.borrow().scene_pending_load.clone();
        let Some(name) = pending else {
            return Ok(false);
        };
        let root = {
            let state = self.state.borrow();
            state
                .project_root
                .borrow()
                .ok()
                .and_then(|root| root.path().map(|path| path.to_path_buf()))
        }
        .ok_or_else(|| LuaBridgeError::Api("no project root configured".to_owned()))?;
        let relative = format!("scenes/{name}.scene");
        let path = root.join(&relative);
        // 加载集观测（`docs/67` §5）：场景切换是"上下文"的唯一分界，`vfs` 按它归组。
        crate::script::domain::infra::vfs::note_load_context(&relative);
        // 经 `vfs::read` 取字节（**不是** `Scene::load`）：后者的 `fs::read` 在 wasm 上
        // 读不到任何工程文件——第 45 轮 jhyt webgl 产物上，标题确认触发的切换就死在
        // 这一步（日志只有 `scene file not found` 与一张空白页）。这里与 `Scene::load`
        // 的行为逐字节一致：原始字节 + `from_packed_bytes` 解码，桌面路径仍是文件系统。
        let bytes = crate::script::domain::infra::vfs::read(&path).map_err(|error| {
            LuaBridgeError::Api(format!("scene {name} failed to load: {error}"))
        })?;
        let scene = Scene::from_packed_bytes(&path, &bytes).map_err(|error| {
            LuaBridgeError::Api(format!("scene {name} failed to load: {error}"))
        })?;
        let typed_scene = {
            let compiler = self.state.borrow().scene_compiler.clone();
            compiler
                .map(|compiler| (compiler.0)(&scene))
                .transpose()
                .map_err(|error| {
                    LuaBridgeError::Api(format!("scene {name} typed compile failed: {error}"))
                })?
        };
        self.despawn_all_entity_scripts()?;
        // 旧场景的项目级收尾：`on_destroy` 只在"离开这个场景"时调用一次（热重载路径另有调用）。
        // 失败不阻断切场景——收尾代码坏掉不该让玩家卡在旧场景；错误按崩溃守卫留现场。
        if let Err(error) = self.call_optional(&self.lua, "on_destroy", false) {
            tracing::warn!(
                target: "scene",
                name = %name,
                error = %error,
                "[scene] on_destroy failed before transition (ignored)"
            );
        }
        {
            let mut state = self.state.borrow_mut();
            // P1 ⑤-7：世界是能力单元，换世界 = 覆盖句柄里的那份（宿主与绑定看到同一个新世界）。
            if let Ok(mut world) = state.world.borrow_mut() {
                *world = World::new();
            }
            // docs/60 §4.1：场景生命周期内的清理按领域收敛到各自
            // `clear_for_scene_transition`，新增场景态字段只需登记到所属域。
            state.particles = ParticleSystem::new();
            {
                let entities = state.entity_state.clone();
                if let Ok(mut entities) = entities.borrow_mut() {
                    entities.clear_for_scene_transition();
                }
            }
            // UI 覆盖层与导航栈的清理已外移到组合根的场景切换钩子（`script_packs` ⑩段）。
            if let Ok(mut inventory) = state.inventory.borrow_mut() {
                inventory.clear_for_scene_transition();
            }
            if let Ok(mut world_data) = state.world_data.borrow_mut() {
                world_data.clear_for_scene_transition();
            }
            // M63c：运行期 `prefab.spawn` 的实例登记表是**世界内**状态。上面刚把 `state.world`
            // 换成新世界，登记表里的实体句柄因此全部失效，留着有两处后果：
            // 旧 handle 再 `prefab.despawn` 会拿着死句柄去新世界上删（标题界面点按钮离开时直接
            // 报错，M20-09c 就是这么红的）；布局视图按**槽位号**索引，槽位会被新世界的无关实体
            // 复用（幽灵布局节点：既画不出该画的，又可能顶掉别人的矩形）。
            // 句柄计数器**不**复位：复位会让旧 handle 认到新实例。
            state.prefab_spawns.clear();
            state.prefab_ui_revision = state.prefab_ui_revision.wrapping_add(1);
            state.scene_pending_load = None;
            state.scene = Some(name.clone());
            if let Ok(mut renderable) = state.renderable.borrow_mut() {
                renderable.clear_for_scene_transition();
            }
        }
        // 新 World 会从 index 0 / generation 1 重新发号，旧世界的实体句柄因此可能与新场景
        // 完全重合。若保留 spawned 集合与请求缓存，新实体会被误判为“已经 on_spawn”，
        // 同槽位的旧错误预算也会继续停用新实体。场景切换必须重置这两类逐实体状态。
        self.entity_scripts_spawned.clear();
        self.entity_scripts_disabled.clear();
        self.entity_script_requests.clear();
        self.entity_script_requests_revision = u64::MAX;
        // 切场景 = 新一局：预算整体归零。`prune_entities(empty)` 只清实体槽位，工程级
        // `update()`/`on_frame()`/`ui.click` 的停用会跨场景存活——与 docs/64「换场景会重置预算」
        // 不符（M92-03 阶段 2 修正）。`reset()` 保留 policy 与 error_limit，只清预算/计数/停用表。
        self.guard.borrow_mut().reset();
        // 领域清理钩子（组合根登记）：时机固定在"世界已换、实体尚未实例化"之间，与上面那批
        // 内建单元的清理是同一时刻。钩子不借 `ScriptState`，所以放在借用块**外面**。
        for hook in self.scene_transition_hooks.borrow().iter() {
            hook();
        }
        let instantiated = match typed_scene.as_ref() {
            Some(typed_scene) => self.instantiate_compiled_scene(&scene, typed_scene, false)?,
            None => self.instantiate_scene(&scene)?,
        };
        // 恢复持久实体：新场景未定义的名字用持久快照重生（新场景定义胜出）。
        //
        // 快照的 `parent_name` 存的是**名字**：spawn 时父实体可能还没进世界（BTreeMap
        // 按名字排序，子完全可能先于父），因此先全部 spawn，再统一重连父边。
        {
            let mut state = self.state.borrow_mut();
            let entities = state.entity_state.clone();
            let persisted: Vec<PersistedEntity> =
                entities.with(|entities| entities.persistent.values().cloned().collect());
            let mut links: Vec<(crate::script::domain::ecs::entity::EntityId, Option<String>)> =
                Vec::new();
            for entity in persisted {
                if entities.with(|entities| entities.names.contains_key(&entity.name)) {
                    continue;
                }
                let handle = Self::spawn_entity_components(
                    &mut state,
                    &entity.name,
                    &entity.components,
                    &entity.resources,
                )
                .map_err(|error| {
                    LuaBridgeError::Api(format!(
                        "restore persistent entity {}: {error}",
                        entity.name
                    ))
                })?;
                links.push((handle, entity.parent_name));
            }
            for (child, parent_name) in links {
                let Some(parent) = parent_name
                    .as_ref()
                    .and_then(|name| entities.with(|entities| entities.names.get(name)))
                else {
                    continue;
                };
                if parent == child {
                    continue;
                }
                state
                    .world_mut()
                    .map_err(|error| LuaBridgeError::Api(error.to_string()))?
                    .insert(child, Parent(parent))
                    .map_err(|error| LuaBridgeError::Api(error.to_string()))?;
            }
        }
        self.call_optional(&self.lua, "on_create", true)
            .map_err(|error| LuaBridgeError::Runtime {
                path: self
                    .current_path
                    .clone()
                    .unwrap_or_else(|| PathBuf::from("<project script>")),
                reason: error.to_string(),
            })?;
        tracing::info!(target: "scene", name = %name, entities = instantiated, "[scene] switched");
        Ok(true)
    }
}
