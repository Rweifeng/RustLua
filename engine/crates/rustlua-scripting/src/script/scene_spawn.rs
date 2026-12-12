//! `LuaRuntime` 的场景装配：把 `.scene` 里的实体声明变成 ECS 实体与组件。
//!
//! `instantiate_scene*` 负责清场 + 逐个 spawn + 父子关系，`spawn_entity_components` 是
//! 「组件名 → 组件类型」的唯一映射点，`process_ui_clicks` 把宿主结构化点击派发给 Lua 绑定。

// WP11-USE:BEGIN
use crate::script::LuaRuntime;
use crate::script::ScriptState;
use crate::script::crash;
use crate::script::domain::ecs::entity::EntityId;
use crate::script::domain::ecs::entity_state::PersistedEntity;
use crate::script::domain::ecs::particle::ParticleEmitter;
use crate::script::domain::ecs::particle::SceneParticleEmitter;
use crate::script::domain::ecs::tilemap::Tilemap;
use crate::script::domain::ecs::transform::Transform3D;
use crate::script::domain::infra::ids::AssetId;
use crate::script::domain::lua_api::ui_events::{UiClickTarget, UiEventType};
use crate::script::domain::render::atlas::resolve_atlas_reference;
use crate::script::domain::render::light::Light;
use crate::script::domain::render::mesh3d::MeshRenderer;
use crate::script::domain::render::sprite::SpriteAsset;
use crate::script::domain::render::sprite::SpriteComponent;
use crate::script::domain::scene::scene::Scene;
use crate::script::domain::scene::typed_scene::{
    ComponentId, TypedComponent, TypedEntity, TypedScene,
};
use crate::script::error::LuaBridgeError;
use crate::script::guard::{BudgetSlot, ScriptErrorPolicy};
use mlua::Value;
use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::path::PathBuf;
// WP11-USE:END

/// P1 ⑤-7：世界句柄借用失败（只可能是重入）报成场景装配错误，而不是 panic。
/// 实体账本借用失败（Lua 重入时持有）→ 桥接错误（与 `world_borrow` 同款）。
fn entity_borrow(error: mlua::Error) -> LuaBridgeError {
    LuaBridgeError::Api(error.to_string())
}
fn world_borrow(error: mlua::Error) -> LuaBridgeError {
    LuaBridgeError::Api(format!("world borrow failed: {error}"))
}

fn typed_component<'a>(entity: Option<&'a TypedEntity>, name: &str) -> Option<&'a TypedComponent> {
    let id = ComponentId::ALL
        .iter()
        .copied()
        .find(|id| id.as_str() == name)?;
    entity?.components.get(&id)
}

fn typed_opaque<T: Clone + std::any::Any>(entity: Option<&TypedEntity>, name: &str) -> Option<T> {
    let TypedComponent::Opaque {
        compiled: Some(compiled),
        ..
    } = typed_component(entity, name)?
    else {
        return None;
    };
    compiled.downcast_ref::<T>().cloned()
}

impl LuaRuntime {
    /// Spawns every scene entity into the runtime world, parsing the editor's
    /// `Transform` and `Sprite` component strings and registering names so Lua
    /// can look entities up with `entity.find`. The host renderer reads the very
    /// same world through [`LuaRuntime::with_world`], so script-driven movement
    /// is immediately visible.
    pub fn instantiate_scene(&mut self, scene: &Scene) -> Result<usize, LuaBridgeError> {
        self.instantiate_scene_with_editor_visibility(scene, false)
    }

    pub fn instantiate_scene_with_editor_visibility(
        &mut self,
        scene: &Scene,
        honor_editor_hidden: bool,
    ) -> Result<usize, LuaBridgeError> {
        self.instantiate_scene_inner(scene, None, honor_editor_hidden)
    }

    /// Instantiate a scene from its already-compiled typed snapshot.
    pub fn instantiate_compiled_scene(
        &mut self,
        scene: &Scene,
        typed_scene: &TypedScene,
        honor_editor_hidden: bool,
    ) -> Result<usize, LuaBridgeError> {
        self.instantiate_scene_inner(scene, Some(typed_scene), honor_editor_hidden)
    }

    fn instantiate_scene_inner(
        &mut self,
        scene: &Scene,
        typed_scene: Option<&TypedScene>,
        honor_editor_hidden: bool,
    ) -> Result<usize, LuaBridgeError> {
        // 实例化也是一段"卡住就致命"的同步工作（组件装配会触发每实体脚本），周期从这一刻清零。
        crate::script::progress::arm();
        let mut state = self.state.borrow_mut();
        let entities = state.entity_state.clone();
        state.scene = Some(scene.name.clone());
        entities
            .borrow_mut()
            .map_err(entity_borrow)?
            .scene_entities
            .clear();
        // 坏 parent 边（悬空/自环）同样在这里点名：运行时会把它们当成"没有父"，静默下去就成了
        // "子树莫名其妙少了一层位移"。
        state.scene_parent_issues =
            crate::script::domain::scene::scene_space::parent_link_issues(scene)
                .into_iter()
                .map(|issue| match issue {
                    crate::script::domain::scene::scene_space::ParentLinkIssue::Dangling {
                        entity,
                        parent,
                    } => {
                        let name = scene
                            .entities
                            .get(&entity)
                            .filter(|node| !node.name.is_empty())
                            .map_or_else(
                                || format!("entity {}", entity.0),
                                |node| node.name.clone(),
                            );
                        format!("{name} → 不存在的父 {}", parent.0)
                    }
                    crate::script::domain::scene::scene_space::ParentLinkIssue::SelfParent(
                        entity,
                    ) => {
                        let name = scene
                            .entities
                            .get(&entity)
                            .filter(|node| !node.name.is_empty())
                            .map_or_else(
                                || format!("entity {}", entity.0),
                                |node| node.name.clone(),
                            );
                        format!("{name} 的父指向自己")
                    }
                })
                .collect();
        // docs/54 §4.3：一个实体只能有一种可绘制表达。冲突在这里点名（与"两份局部真源"同一套
        // 做法：数据问题要在载入时可见，而不是等到画面上出现两遍或只出现一遍）。
        state.scene_renderable_conflicts = scene
            .entities
            .values()
            .filter_map(|entity| {
                let renderable = crate::script::domain::render::renderable::Renderable::classify(
                    entity.components.keys().map(String::as_str),
                );
                renderable.describe().map(|message| {
                    let name = if entity.name.is_empty() {
                        format!("entity {}", entity.id.0)
                    } else {
                        entity.name.clone()
                    };
                    format!("{name}: {message}")
                })
            })
            .collect();
        for issue in &state.scene_renderable_conflicts {
            tracing::warn!(
                target: "render",
                issue = %issue,
                "[render] 实体的可绘制表达不唯一（docs/54 §4.3）"
            );
        }
        for issue in &state.scene_parent_issues {
            tracing::warn!(
                target: "scene",
                issue = %issue,
                "[scene] 场景里的 parent 边坏了（docs/54 §8-②）"
            );
        }
        let mut count = 0;
        for entity in scene.entities.values() {
            if honor_editor_hidden && scene.is_entity_hidden_with_ancestors(entity.id) {
                continue;
            }
            let typed_entity = typed_scene.and_then(|typed| {
                typed
                    .entities
                    .iter()
                    .find(|typed_entity| typed_entity.id == entity.id)
            });
            let handle = Self::spawn_entity_components_with_typed(
                &mut state,
                &entity.name,
                &entity.components,
                &entity.resources,
                typed_entity,
            )?;
            entities
                .borrow_mut()
                .map_err(entity_borrow)?
                .scene_entities
                .insert(entity.id, handle);

            // 持久实体快照（权威、静态组件），供切场景后重生。
            //
            // 判定以 [`rustlua_scene::scene::PERSISTENT_COMPONENT`] 为准：实体自身或
            // **任一祖先**带该组件都算持久实体（父节点的标记级联到整棵子树）。
            // `metadata["persistent"]` 是旧场景的写法，继续兼容读取，但编辑器不再写它。
            let persistent = scene.is_entity_persistent_with_ancestors(entity.id)
                || entity
                    .metadata
                    .get("persistent")
                    .is_some_and(|value| value == "true");
            if !entity.name.is_empty() {
                if persistent {
                    // 父实体也必须是持久实体才会被快照；这里记下名字而不是句柄，
                    // 恢复时再按名字重连（新场景里同名实体胜出）。
                    let parent_name = entity.parent.and_then(|parent| {
                        let parent = scene.entities.get(&parent)?;
                        (!parent.name.is_empty()).then(|| parent.name.clone())
                    });
                    entities
                        .borrow_mut()
                        .map_err(entity_borrow)?
                        .persistent
                        .insert(
                            entity.name.clone(),
                            PersistedEntity {
                                name: entity.name.clone(),
                                components: entity.components.clone(),
                                resources: entity.resources.clone(),
                                metadata: entity.metadata.clone(),
                                parent_name,
                            },
                        );
                } else {
                    // 新场景明确用同名实体覆盖了旧快照，但没带持久标记 ⇒ 新定义胜出。
                    // 不丢掉旧快照的话，再从别的场景切回来会把早已销毁的实体复活。
                    entities
                        .borrow_mut()
                        .map_err(entity_borrow)?
                        .persistent
                        .remove(&entity.name);
                }
            }
            count += 1;
        }
        // WP2：把场景的 `parent` 落成运行时的 `Parent` 组件。**第二趟**做：子实体可能先于
        // 父实体出现，第一趟里父的运行时句柄还不存在。父被跳过（编辑器隐藏）时不建立关系——
        // 宁可不继承，也不要指到一个不存在或错误的实体上。
        for entity in scene.entities.values() {
            let Some(&child) = entities
                .borrow_mut()
                .map_err(entity_borrow)?
                .scene_entities
                .get(&entity.id)
            else {
                continue;
            };
            let Some(parent) = entity.parent.and_then(|parent| {
                entities.with(|entities| entities.scene_entities.get(&parent).copied())
            }) else {
                continue;
            };
            if parent == child {
                continue;
            }
            state
                .world_mut()
                .map_err(world_borrow)?
                .insert(child, crate::script::domain::ecs::hierarchy::Parent(parent))
                .map_err(|error| LuaBridgeError::Api(error.to_string()))?;
        }
        drop(state);
        // docs/54 §4.1：每实体脚本在这里落地——场景加载时就把声明了 `Script` 的脚本读进来并调用
        // `on_spawn(id)`。放在实例化末尾（而不是第一次 update）是为了让"脚本文件不存在/编译失败"
        // 在**加载期**就报出来；没有脚本实体的场景一次哈希都不用碰。
        self.sync_entity_scripts()?;
        Ok(count)
    }

    /// Dispatches click bindings from structured `UiEvents`. Hit targets are
    /// precomputed by `RuntimeScene::compute_click_targets`; each target may
    /// declare one or more Lua callbacks.
    ///
    /// `click` 是宿主算好的"这一次左键落在哪里"：`None` 表示本步没有点击边沿，
    /// `Some((x, y))` 表示左键刚按下且光标在 (x, y)。输入快照本身住在
    /// `rustlua-input`（`docs/62` P1 阶段 3），本 crate 不再认识它——只收这两个事实。
    ///
    /// 容错档（[`ScriptErrorPolicy::Contain`]）下某个绑定的回调报错只跳过**它自己**：
    /// 一个按钮的函数写错，不该连带后面排队的按钮一起失效。检测到已停用的分发槽
    /// 时整体跳过——那时所有点击回调都已被停用。
    pub fn process_ui_clicks(
        &self,
        click: Option<(f64, f64)>,
        targets: &[UiClickTarget],
    ) -> Result<(), LuaBridgeError> {
        let Some((mx, my)) = click else {
            return Ok(());
        };
        if self.guard.borrow().is_disabled(BudgetSlot::UiClicks) {
            return Ok(());
        }
        let clicked: Vec<&UiClickTarget> = targets
            .iter()
            .filter(|target| {
                target.origin[0] <= mx as f32
                    && (mx as f32) < target.origin[0] + target.size[0]
                    && target.origin[1] <= my as f32
                    && (my as f32) < target.origin[1] + target.size[1]
            })
            .collect();
        for target in clicked {
            for function_name in &target.functions {
                if let Err(error) = self.call_ui_callback(function_name, target.name.as_str()) {
                    if self.guard.borrow().policy() == ScriptErrorPolicy::Strict {
                        self.finalize_crash(Some(&BudgetSlot::UiClicks.key()), true);
                        return Err(error);
                    }
                    self.contain_script_error(BudgetSlot::UiClicks, &error);
                }
            }
            // E03-3：点击目标本身挂了实体脚本时，额外投一次 `on_interact`。目标实体即
            // `target` 参数（v1 没有独立的交互者概念）；没有脚本时 dispatch 返回 `Ok(false)`。
            let clicked_entity = {
                let state = self.state.borrow();
                let entities = state.entity_state.clone();
                entities.with(|entities| entities.names.get(&target.name))
            };
            if let Some(id) = clicked_entity {
                self.dispatch_entity_event(id, crate::script::EntityEvent::Interact { other: id })?;
            }
        }
        Ok(())
    }

    /// M76-02：派发**任意**结构化 UI 事件到 Lua。
    ///
    /// 与 [`Self::process_ui_clicks`] 的分工：命中与阶段（捕获/目标/冒泡、hover/press/focus）
    /// 由宿主的交互树决定，这里只按"哪个实体、哪个事件、绑了哪些函数"执行。`Click`
    /// 额外投一次实体 `on_interact`（与旧点击路径保持一致），其余事件不投。
    pub fn process_ui_event(
        &self,
        target_name: &str,
        event: UiEventType,
        functions: &[String],
    ) -> Result<(), LuaBridgeError> {
        if self.guard.borrow().is_disabled(BudgetSlot::UiClicks) {
            return Ok(());
        }
        for function_name in functions {
            if let Err(error) = self.call_ui_callback(function_name, target_name) {
                if self.guard.borrow().policy() == ScriptErrorPolicy::Strict {
                    self.finalize_crash(Some(&BudgetSlot::UiClicks.key()), true);
                    return Err(error);
                }
                self.contain_script_error(BudgetSlot::UiClicks, &error);
            }
        }
        if event == UiEventType::Click {
            let clicked_entity = {
                let state = self.state.borrow();
                let entities = state.entity_state.clone();
                entities.with(|entities| entities.names.get(target_name))
            };
            if let Some(id) = clicked_entity {
                self.dispatch_entity_event(id, crate::script::EntityEvent::Interact { other: id })?;
            }
        }
        Ok(())
    }

    /// 取全局回调并调用，把两次可能失败的动作（取函数、调用）包成一条错误链。
    fn call_ui_callback(
        &self,
        function_name: &str,
        target_name: &str,
    ) -> Result<(), LuaBridgeError> {
        let path = self
            .current_path
            .clone()
            .unwrap_or_else(|| PathBuf::from("<project script>"));
        let callback: Value =
            self.lua
                .globals()
                .get(function_name)
                .map_err(|error| LuaBridgeError::Runtime {
                    path: path.clone(),
                    reason: error.to_string(),
                })?;
        if let Value::Function(function) = callback {
            crash::bridge_result(
                crash::call_guarded(&self.lua, function, (target_name,)),
                path,
                Some(&format!("ui click {function_name}")),
            )?;
        }
        Ok(())
    }

    /// Spawns a single entity from its component map into the runtime world
    /// (components, physics bodies, name registration). Single source of truth
    /// used by `instantiate_scene` and by the persistent-entity restore.
    pub(super) fn spawn_entity_components(
        state: &mut ScriptState,
        name: &str,
        components: &BTreeMap<String, String>,
        resources: &BTreeMap<String, AssetId>,
    ) -> Result<EntityId, LuaBridgeError> {
        Self::spawn_entity_components_with_typed(state, name, components, resources, None)
    }

    fn spawn_entity_components_with_typed(
        state: &mut ScriptState,
        name: &str,
        components: &BTreeMap<String, String>,
        _resources: &BTreeMap<String, AssetId>,
        typed_entity: Option<&TypedEntity>,
    ) -> Result<EntityId, LuaBridgeError> {
        let id = state.world_mut().map_err(world_borrow)?.spawn();
        // **唯一的 `Transform` 组件**：载荷只有一个形态（`position/rotation/scale`），
        // 2D 还是 3D 由实体携带的**其它组件**推断（`spatial_transform::entity_space`），
        // 推断结果决定插进运行时世界的哪一份表示：2D 快路径（平面 f32 弧度，10k 精灵档实测过）
        // 还是统一 3D 表示。2D 消费方（SpriteBatch / 2D 物理 / Lua `transform.get`）读前者，
        // 3D 消费方读后者——两边都拿得到同一个组件里的同一份数据。
        let raw_transform = components.get("Transform").cloned();
        if let Some(value) = raw_transform.as_deref() {
            let local = match typed_component(typed_entity, "Transform") {
                Some(TypedComponent::Transform(transform)) => {
                    crate::script::domain::ecs::spatial_transform::LocalTransform::from_3d(
                        *transform,
                    )
                }
                _ => crate::script::domain::ecs::spatial_transform::LocalTransform::from_unified_component_str(value)
                    .map_err(|reason| {
                        LuaBridgeError::Api(format!(
                            "entity {name:?} has an invalid Transform: {reason}"
                        ))
                    })?,
            };
            let space = crate::script::domain::ecs::spatial_transform::entity_space(components);
            match space {
                crate::script::domain::ecs::spatial_transform::SpatialKind::TwoD => {
                    let flat = local.to_2d();
                    state
                        .world_mut()
                        .map_err(world_borrow)?
                        .insert(id, flat)
                        .map_err(|error| LuaBridgeError::Api(error.to_string()))?;
                }
                crate::script::domain::ecs::spatial_transform::SpatialKind::ThreeD => {
                    state
                        .world_mut()
                        .map_err(world_borrow)?
                        .insert(
                            id,
                            Transform3D {
                                position: local.translation,
                                rotation: local.rotation,
                                scale: local.scale,
                            },
                        )
                        .map_err(|error| LuaBridgeError::Api(error.to_string()))?;
                }
            }
        }
        if let Some(raw) = components.get("Sprite") {
            let component = match typed_opaque::<SpriteComponent>(typed_entity, "Sprite") {
                Some(component) => component,
                None => SpriteComponent::from_component_str(raw).map_err(|error| {
                    LuaBridgeError::Api(format!("entity {name:?} has an invalid Sprite: {error}"))
                })?,
            };
            let sprite = component.sprite().map_err(|error| {
                LuaBridgeError::Api(format!(
                    "failed to build sprite for entity {name:?}: {error}"
                ))
            })?;
            // 图集引用语法 `图集路径#区域名`：装配前解析成纹理路径 + 区域 UV，
            // 运行时仍然只认识 SpriteAsset + Sprite.uv，抽取/合批路径零改动。
            // 路径与渲染器同源：按项目根解析，返回的纹理路径保持工程根相对写法。
            let project_root = state
                .project_root
                .borrow()
                .ok()
                .and_then(|root| root.path().map(PathBuf::from));
            let (texture_path, sprite) =
                match resolve_atlas_reference(project_root.as_deref(), &component.texture) {
                    Ok(Some((texture_path, region))) => (
                        texture_path,
                        region.apply(sprite).map_err(|error| {
                            LuaBridgeError::Api(format!(
                                "failed to apply atlas region for entity {name:?}: {error}"
                            ))
                        })?,
                    ),
                    Ok(None) => (component.texture.clone(), sprite),
                    Err(error) => {
                        return Err(LuaBridgeError::Api(format!(
                            "entity {name:?} has an invalid atlas texture reference: {error}"
                        )));
                    }
                };
            state
                .world_mut()
                .map_err(world_borrow)?
                .insert(id, sprite)
                .map_err(|error| LuaBridgeError::Api(error.to_string()))?;
            // 路径是装配产物（图集引用已解析成页或散图）；运行时身份由 `RuntimeScene`
            // 在装载边界统一登记后写回，装配期不查资源库（这里也没有身份表）。
            state
                .world_mut()
                .map_err(world_borrow)?
                .insert(id, SpriteAsset::new(texture_path))
                .map_err(|error| LuaBridgeError::Api(error.to_string()))?;
            state
                .world_mut()
                .map_err(world_borrow)?
                .insert(id, component.sorting)
                .map_err(|error| LuaBridgeError::Api(error.to_string()))?;
        }
        // docs/54 §4.3：一等 Quad（几何 + 材质，**贴图可选**）。它插入自己的组件而不是被降级成
        // `Sprite`，因为"这个实体是一个矩形"要在运行时可查、可改（`quad.get/set`），而且
        // Quad 不参与帧动画——那是 `Sprite` 的纹理区域才有的语义。
        if let Some(value) = components.get("Quad") {
            let quad = match typed_opaque::<crate::script::domain::render::quad::Quad>(
                typed_entity,
                "Quad",
            ) {
                Some(quad) => quad,
                None => crate::script::domain::render::quad::Quad::from_component_str(value)
                    .map_err(|error| {
                        LuaBridgeError::Api(format!("entity {name:?} has an invalid Quad: {error}"))
                    })?,
            };
            state
                .world_mut()
                .map_err(world_borrow)?
                .insert(id, quad)
                .map_err(|error| LuaBridgeError::Api(error.to_string()))?;
        }
        if let Some(value) = components.get("Tilemap") {
            let tilemap = match typed_component(typed_entity, "Tilemap") {
                Some(TypedComponent::Tilemap(tilemap)) => tilemap.clone(),
                _ => Tilemap::from_component_str(value).map_err(|error| {
                    LuaBridgeError::Api(format!("entity {name:?} has an invalid Tilemap: {error}"))
                })?,
            };
            state
                .world_mut()
                .map_err(world_borrow)?
                .insert(id, tilemap)
                .map_err(|error| LuaBridgeError::Api(error.to_string()))?;
        }
        // 领域登记的组件（组合根装配，见 [`ComponentAppliers`]）：本层只认名字，不认类型。
        //
        // 这一段接手的正是原来写死在这里的分支：`components.get("Camera")` 曾直接构造
        // `rustlua_camera::camera::Camera`——于是"相机绑定早就下沉了"之后，这条依赖边仍然
        // 由场景装配钉着。现在类型知识归组合根，本层对相机零引用。
        //
        // 位置固定在 `Transform` 之后：装配器可能要按实体的空间形态（2D/3D）决定怎么落脚。
        // 遍历顺序是 `components()` 的键序（`BTreeMap`），同一组件名只会命中一次。
        // 工程根只借一次：装配器可能要按它解析组件里的资源相对路径（`.anim` 片段、glTF）。
        // `root_guard` 活到循环之后，递出去的 `&Path` 在整个装配期都有效。
        let root_guard = state.project_root.borrow().ok();
        let project_root = root_guard.as_deref().and_then(|project| project.path());
        for (component, raw) in components {
            let typed = typed_component(typed_entity, component);
            let typed_applier = typed.and_then(|_| state.component_appliers.get_typed(component));
            let raw_applier = state.component_appliers.get(component);
            if typed_applier.is_none() && raw_applier.is_none() {
                continue;
            }
            let mut world = state.world_mut().map_err(world_borrow)?;
            let result = if let (Some(applier), Some(typed)) = (typed_applier, typed) {
                applier(&mut world, id, typed, project_root)
            } else {
                raw_applier.expect("上面刚判过 Some")(&mut world, id, raw, project_root)
            };
            result.map_err(|reason| {
                LuaBridgeError::Api(format!(
                    "entity {name:?} has an invalid {component}: {reason}"
                ))
            })?;
        }
        // docs/54 §8-①：场景可以**声明**粒子发射器（连续发射由 `rate` 表达）。这里插入的是
        // 带累计器的运行时形态；发射本身由 `scene_emitters_step` 每步按速率推进。
        if let Some(value) = components.get("ParticleEmitter") {
            let emitter = match typed_component(typed_entity, "ParticleEmitter") {
                Some(TypedComponent::ParticleEmitter(emitter)) => *emitter,
                _ => ParticleEmitter::from_component_str(value).map_err(|error| {
                    LuaBridgeError::Api(format!(
                        "entity {name:?} has an invalid ParticleEmitter: {error}"
                    ))
                })?,
            };
            state
                .world_mut()
                .map_err(world_borrow)?
                .insert(id, SceneParticleEmitter::new(emitter))
                .map_err(|error| LuaBridgeError::Api(error.to_string()))?;
        }
        if let Some(value) = components.get("MeshRenderer") {
            let renderer = match typed_opaque::<MeshRenderer>(typed_entity, "MeshRenderer") {
                Some(renderer) => renderer,
                None => MeshRenderer::from_component_str(value).map_err(|error| {
                    LuaBridgeError::Api(format!(
                        "entity {name:?} has an invalid MeshRenderer: {error}"
                    ))
                })?,
            };
            state
                .world_mut()
                .map_err(world_borrow)?
                .insert(id, renderer)
                .map_err(|error| LuaBridgeError::Api(error.to_string()))?;
        }
        if let Some(value) = components.get("Light") {
            let light = match typed_opaque::<Light>(typed_entity, "Light") {
                Some(light) => light,
                None => Light::from_component_str(value).map_err(|error| {
                    LuaBridgeError::Api(format!("entity {name:?} has an invalid Light: {error}"))
                })?,
            };
            state
                .world_mut()
                .map_err(world_borrow)?
                .insert(id, light)
                .map_err(|error| LuaBridgeError::Api(error.to_string()))?;
        }
        // docs/54 §4.2：可见层遮罩（`RenderView::visibility` 的实体侧）。缺组件 = 全可见，
        // 因此既有场景一字不改。
        if let Some(value) = components.get("Visibility") {
            let visibility = match typed_opaque::<
                crate::script::domain::render::visibility::Visibility,
            >(typed_entity, "Visibility")
            {
                Some(visibility) => visibility,
                None => {
                    crate::script::domain::render::visibility::Visibility::from_component_str(value)
                        .map_err(|error| {
                            LuaBridgeError::Api(format!(
                                "entity {name:?} has an invalid Visibility: {error}"
                            ))
                        })?
                }
            };
            state
                .world_mut()
                .map_err(world_borrow)?
                .insert(id, visibility)
                .map_err(|error| LuaBridgeError::Api(error.to_string()))?;
        }
        // docs/54 §4.1：每实体脚本。这里只把组件写进世界；真正的加载与 `on_spawn(id)`
        // 在场景实例化的末尾统一做一次（见 `sync_entity_scripts`），因为脚本需要工程根。
        if let Some(value) =
            components.get(crate::script::domain::ecs::entity_script::SCRIPT_COMPONENT)
        {
            let script = match typed_component(typed_entity, "Script") {
                Some(TypedComponent::Script(script)) => script.clone(),
                _ => crate::script::domain::ecs::entity_script::EntityScript::from_component_str(
                    value,
                )
                .map_err(|error| {
                    LuaBridgeError::Api(format!("entity {name:?} has an invalid Script: {error}"))
                })?,
            };
            state
                .world_mut()
                .map_err(world_borrow)?
                .insert(id, script)
                .map_err(|error| LuaBridgeError::Api(error.to_string()))?;
        }
        // docs/54 §4.3：显式 2D 显示模式（world/overlay/screen）。运行时不插入 = 跟随全局开关，
        // 因此既有场景一字不改；声明了的实体在提取时被路由到对应通道。
        if let Some(value) = components.get("RenderMode") {
            let mode = match typed_opaque::<crate::script::domain::render::render_mode::RenderMode>(
                typed_entity,
                "RenderMode",
            ) {
                Some(mode) => mode,
                None => crate::script::domain::render::render_mode::RenderMode::from_component_str(
                    value,
                )
                .map_err(|error| {
                    LuaBridgeError::Api(format!(
                        "entity {name:?} has an invalid RenderMode: {error}"
                    ))
                })?,
            };
            state
                .world_mut()
                .map_err(world_borrow)?
                .insert(id, mode)
                .map_err(|error| LuaBridgeError::Api(error.to_string()))?;
        }
        // UI 场景组件（Text/Image/WorldText/UiEvents/UiBindings/ScrollView/ButtonStates/
        // Mask/CanvasGroup/Toggle/Slider/Progress/Scrollbar/UiVirtualList/UiLayout）现已由
        // 组合根经 `add_component_applier` 按名字装配（见 `engine::host::script_packs`）；
        // 本层只认组件名，不再写死任何 `rustlua_ui` 类型。applier 循环在上面（Transform 之后），
        // 与这些互异组件的 insert 顺序无关。
        if !name.is_empty() {
            state
                .entity_state
                .borrow_mut()
                .map_err(entity_borrow)?
                .names
                .insert(name.to_owned(), id);
        }
        Ok(id)
    }
}

/// 一次 `prefab.spawn` 在活世界里的落点：根实体句柄 + 全部实例句柄 + 名字→句柄。
///
/// 刻意**不**进 `entity_state.scene_entities`：那张表是"当前场景声明的实体"，随场景加载
/// 清空并参与切图重生；prefab 实例是运行期动态生成的，混进去会让切图把 UI 实例当场景
/// 实体重生一遍。名字照旧进 `entity_state.names`（`entity.find` 同源），despawn 时按
/// 句柄精确摘除——同名实体被实例覆盖时不误删场景那份。
#[derive(Clone, Debug)]
pub struct PrefabSpawn {
    pub root: EntityId,
    pub handles: Vec<EntityId>,
    pub(crate) names: BTreeMap<String, EntityId>,
    /// 本实例每个节点的作者数据（槽位号 → 父槽位 + 组件串的当前值）。
    ///
    /// 为什么把组件串再存一份而不是只读世界：布局节点表（宿主用来解算矩形的那张）必须能
    /// 由**一份可改的数据**整体重建。`prefab.set_rect` 改完一处矩形就得重算这个实例的全部
    /// 节点（父链位移会传下去），而世界那边既没有"本实例都有哪些槽位"也没有稳定的父子边视图
    /// （`Parent` 是组件、名字簿记只覆盖有名字的实体）。少了这份数据就会出现第二套增量逻辑，
    /// 于是"画的位置"与"点中的位置"可以分叉。
    pub(crate) sources: BTreeMap<u64, PrefabNodeSource>,
    /// `prefab.set_visible(handle, name, false)` 记下的是**子树根**，不是展开后的整棵子树。
    /// 隐藏性在重建节点时沿父链向下继承，因此"先藏父节点、再单独显示某个子节点"这类顺序
    /// 不会互相抹掉，与 Unity `GameObject.SetActive` 同语义（子的显隐是相对父的）。
    pub(crate) hidden: BTreeSet<u64>,
}

/// 一个实例节点重建布局时需要的最小信息。见 [`PrefabSpawn::sources`]。
///
/// 字段对同 crate 的组合根（`prefab_ui_layout_sources` 的视图组装）可见。
#[derive(Clone, Debug)]
pub(crate) struct PrefabNodeSource {
    pub(crate) key: u64,
    pub(crate) parent: Option<u64>,
    pub(crate) components: BTreeMap<String, String>,
}

impl LuaRuntime {
    /// 把一份 `.prefab` 的实体树插进**活世界**（不清场、不动场景簿记）。
    ///
    /// 与 `instantiate_scene` 共用 `spawn_entity_components` 这唯一映射点，组件字符串的
    /// 解析口径不会分叉；parent 边同样第二趟落 `Parent` 组件（子可能先于父 spawn）。
    pub fn instantiate_prefab(
        &mut self,
        prefab: &crate::script::domain::scene::prefab::Prefab,
    ) -> Result<PrefabSpawn, LuaBridgeError> {
        let mut state = self.state.borrow_mut();
        Self::instantiate_prefab_state(&mut state, prefab)
    }

    pub(crate) fn instantiate_prefab_state(
        state: &mut ScriptState,
        prefab: &crate::script::domain::scene::prefab::Prefab,
    ) -> Result<PrefabSpawn, LuaBridgeError> {
        let typed_scene = if let Some(compiler) = &state.scene_compiler {
            let mut source = Scene::new(prefab.name.clone());
            source.entities = prefab.entities.clone();
            source.metadata = prefab.metadata.clone();
            Some((compiler.0)(&source).map_err(|error| {
                LuaBridgeError::Api(format!(
                    "prefab {} typed compile failed: {error}",
                    prefab.name
                ))
            })?)
        } else {
            None
        };
        let mut map = BTreeMap::new();
        let mut handles = Vec::with_capacity(prefab.entities.len());
        let mut names = BTreeMap::new();
        for (source_id, entity) in &prefab.entities {
            let typed_entity = typed_scene.as_ref().and_then(|typed| {
                typed
                    .entities
                    .iter()
                    .find(|typed_entity| typed_entity.id == *source_id)
            });
            let handle = Self::spawn_entity_components_with_typed(
                state,
                &entity.name,
                &entity.components,
                &entity.resources,
                typed_entity,
            )?;
            map.insert(*source_id, handle);
            handles.push(handle);
            if !entity.name.is_empty() {
                names.insert(entity.name.clone(), handle);
            }
        }
        for (source_id, entity) in &prefab.entities {
            let Some(&child) = map.get(source_id) else {
                continue;
            };
            let Some(parent) = entity.parent.and_then(|parent| map.get(&parent).copied()) else {
                continue;
            };
            if parent == child {
                continue;
            }
            state
                .world_mut()
                .map_err(world_borrow)?
                .insert(child, crate::script::domain::ecs::hierarchy::Parent(parent))
                .map_err(|error| LuaBridgeError::Api(error.to_string()))?;
        }
        let root = map[&prefab.root];
        let sources = prefab
            .entities
            .values()
            .map(|entity| {
                let key = map[&entity.id].index() as u64;
                (
                    key,
                    PrefabNodeSource {
                        key,
                        parent: entity
                            .parent
                            .and_then(|parent| map.get(&parent))
                            .map(|handle| handle.index() as u64),
                        components: entity.components.clone(),
                    },
                )
            })
            .collect::<BTreeMap<_, _>>();
        let spawn = PrefabSpawn {
            root,
            handles,
            names,
            sources,
            hidden: BTreeSet::new(),
        };
        // 布局事实源登记：宿主画场景 UI 要按"活实体槽位 → 布局节点"解析矩形，而那张表
        // 由宿主从本登记表重建（修订号驱动）；运行期 spawn 的实体因此在重建之列。
        Self::bump_prefab_ui_revision(state);
        Ok(spawn)
    }

    /// 布局事实源变了：修订号自增，宿主下次拉 [`Self::prefab_ui_layout_sources`] 重建。
    ///
    /// 布局节点的计算已外移宿主（`UiSceneNode` 是 UI 域类型），本层不再持有节点表。
    fn bump_prefab_ui_revision(state: &mut ScriptState) {
        state.prefab_ui_revision = state.prefab_ui_revision.wrapping_add(1);
    }

    /// `prefab.set_rect` 的落点：写一个实例节点的 `UiLayout` 四边，然后重建本实例的布局节点。
    ///
    /// 只改 `offsets`，`anchors` 保持预设里写好的值——布局口径是"四边 = 父矩形 × anchor +
    /// offset"，stretch 锚点下这里写的就是"相对锚点的边距"。改完同时写两处：`sources` 里那份
    /// 组件串（重建节点表的事实源）与世界的 `UiRectLayout`（`entity` 侧读到的值），两者不一致
    /// 就成了"画面按 A 摆、脚本查到 B"。
    ///
    /// 父链会传下去：改一个容器节点，它的全部子节点跟着位移（宿主的解算本来就按父链，
    /// 列表行只要改行根，不必逐个子节点通知）。
    pub(crate) fn set_prefab_node_rect_state(
        state: &mut ScriptState,
        handle: i64,
        name: &str,
        edges: [f32; 4],
    ) -> Result<(), LuaBridgeError> {
        let key = Self::prefab_node_key(state, "prefab.set_rect", handle, name)?;
        let id = state
            .prefab_spawns
            .get(&handle)
            .and_then(|spawn| spawn.names.get(name))
            .copied();
        let raw = state
            .prefab_spawns
            .get(&handle)
            .and_then(|spawn| spawn.sources.get(&key))
            .and_then(|source| source.components.get("UiLayout"))
            .cloned();
        let Some(raw) = raw else {
            return Err(LuaBridgeError::Api(format!(
                "prefab.set_rect: 节点 {name:?} 没有 UiLayout 组件（预设里它不会被画，也没有矩形可写）"
            )));
        };
        let Some(id) = id else {
            // 没有活实体可写（实践不可达：键与名字同源）：只失效布局缓存。
            Self::bump_prefab_ui_revision(state);
            return Ok(());
        };
        // `UiLayout` 串的解析/改写/落世界由组合根注入的端口完成（UI 域类型不入本层）；
        // 返回的新串写进 `sources`——那是宿主重建布局节点的事实源，与世界不一致就会
        // "画面按 A 摆、脚本查到 B"。
        let writer = state.prefab_rect_writer.as_ref().ok_or_else(|| {
            LuaBridgeError::Api("prefab.set_rect: 组合根未注入 UiLayout 写入端口".to_owned())
        })?;
        let updated = (writer.0)(&state.world, id, &raw, edges).ok_or_else(|| {
            LuaBridgeError::Api(format!("prefab.set_rect: 节点 {name:?} 的 UiLayout 无效"))
        })?;
        {
            let Some(spawn) = state.prefab_spawns.get_mut(&handle) else {
                return Err(LuaBridgeError::Api(format!(
                    "prefab.set_rect: 没有 handle {handle}"
                )));
            };
            if let Some(source) = spawn.sources.get_mut(&key) {
                source.components.insert("UiLayout".to_owned(), updated);
            }
        }
        Self::bump_prefab_ui_revision(state);
        Ok(())
    }

    /// `prefab.set_visible` 的落点：把节点记进/移出隐藏子树根，然后重建本实例的布局节点。
    ///
    /// 隐藏是**子树**语义（祖先任一被藏则该节点不可见），且走的是"不建节点"这条路，
    /// 于是绘制与命中同一次失效。世界的实体与组件一概不动：文字取值、贴图引用都还在，
    /// 显示回来不需要重设。
    pub(crate) fn set_prefab_node_visible_state(
        state: &mut ScriptState,
        handle: i64,
        name: &str,
        visible: bool,
    ) -> Result<(), LuaBridgeError> {
        let key = Self::prefab_node_key(state, "prefab.set_visible", handle, name)?;
        {
            let Some(spawn) = state.prefab_spawns.get_mut(&handle) else {
                return Err(LuaBridgeError::Api(format!(
                    "prefab.set_visible: 没有 handle {handle}"
                )));
            };
            if visible {
                spawn.hidden.remove(&key);
            } else {
                spawn.hidden.insert(key);
            }
        }
        Self::bump_prefab_ui_revision(state);
        Ok(())
    }

    /// 名字 → 本实例的布局节点键（活实体槽位号）。误用在这里就报错，而不是静默改到
    /// 别的实例或别的节点上。
    fn prefab_node_key(
        state: &ScriptState,
        api: &str,
        handle: i64,
        name: &str,
    ) -> Result<u64, LuaBridgeError> {
        let Some(spawn) = state.prefab_spawns.get(&handle) else {
            return Err(LuaBridgeError::Api(format!("{api}: 没有 handle {handle}")));
        };
        let Some(id) = spawn.names.get(name).copied() else {
            return Err(LuaBridgeError::Api(format!(
                "{api}: 实例 {handle} 里没有节点 {name:?}"
            )));
        };
        Ok(id.index() as u64)
    }

    /// 拆除一次 prefab 实例：名字按句柄精确摘除，实体逐个 despawn，布局修订号自增。
    pub(crate) fn despawn_prefab_state(
        state: &mut ScriptState,
        spawn: &PrefabSpawn,
    ) -> Result<(), LuaBridgeError> {
        for (name, handle) in &spawn.names {
            state
                .entity_state
                .borrow_mut()
                .map_err(entity_borrow)?
                .names
                .remove_name_if(name, *handle);
        }
        for handle in &spawn.handles {
            state
                .world_mut()
                .map_err(world_borrow)?
                .despawn(*handle)
                .map_err(|error| LuaBridgeError::Api(error.to_string()))?;
        }
        Self::bump_prefab_ui_revision(state);
        Ok(())
    }
}
