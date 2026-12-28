//! 运行期组件装配/移除注册表（G02 / G10，2026-12-24）。
//!
//! 场景装配期由 `rustlua-scripting` 的 `ComponentAppliers` 按**组件名**把载荷装进世界，
//! 但那张表住在聚合层、由组合根填充；`entity` 绑定住在 `rustlua-ecs`，不能反向依赖
//! `rustlua-scripting`（见 `rustlua-infra/tests/architecture_edges.rs`）。
//!
//! 倒置办法：本层只定义「组件名 → 回调」的**类型**，由组合根在登记场景装配器的同一处
//! 把**同一个 `Rc` 闭包**也注册进 [`EntityState::runtime_components`](crate::entity_state::EntityState::runtime_components)。
//! 于是 `entity.spawn(..., components)` / `entity.set_component` 与 `.scene` 装配走的是
//! 同一份代码、同一份错误口径，本层仍然不认识任何领域组件类型。
//!
//! 移除侧不强求每个组件都能删：只有显式登记过 remover 的组件才允许 `entity.remove_component`，
//! 否则返回明确的 `api_error`，不以"没报错"冒充支持。

use crate::entity::EntityId;
use crate::world::World;
use std::collections::BTreeMap;
use std::path::Path;
use std::rc::Rc;

/// 与场景装配器完全同形的回调：`Option<&Path>` 是工程根，用于解析相对资源路径。
pub type RuntimeComponentApplier =
    dyn Fn(&mut World, EntityId, &str, Option<&Path>) -> Result<(), String>;

/// 运行期移除一个组件（remover 负责清理自己可能挂上的外部状态，例如物理刚体）。
pub type RuntimeComponentRemover = dyn Fn(&mut World, EntityId);

#[derive(Default)]
pub struct RuntimeComponentRegistry {
    appliers: BTreeMap<String, Rc<RuntimeComponentApplier>>,
    removers: BTreeMap<String, Rc<RuntimeComponentRemover>>,
}

impl std::fmt::Debug for RuntimeComponentRegistry {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("RuntimeComponentRegistry")
            .field("appliers", &self.appliers.keys().collect::<Vec<_>>())
            .field("removers", &self.removers.keys().collect::<Vec<_>>())
            .finish()
    }
}

impl RuntimeComponentRegistry {
    /// 登记一个运行期装配器；同名重复登记以最后一次为准（与场景装配器一致）。
    pub fn register_applier(
        &mut self,
        name: impl Into<String>,
        applier: Rc<RuntimeComponentApplier>,
    ) {
        self.appliers.insert(name.into(), applier);
    }

    /// 登记一个运行期移除器。
    pub fn register_remover(
        &mut self,
        name: impl Into<String>,
        remover: Rc<RuntimeComponentRemover>,
    ) {
        self.removers.insert(name.into(), remover);
    }

    #[must_use]
    pub fn has_applier(&self, name: &str) -> bool {
        self.appliers.contains_key(name)
    }

    /// 按组件名装配。未登记的组件名明确报错，不静默跳过。
    pub fn apply(
        &self,
        world: &mut World,
        entity: EntityId,
        name: &str,
        value: &str,
        project_root: Option<&Path>,
    ) -> Result<(), String> {
        let applier = self
            .appliers
            .get(name)
            .ok_or_else(|| format!("unknown component: {name}"))?;
        applier(world, entity, value, project_root)
    }

    /// 按组件名移除。未登记 remover 的组件明确报错。
    pub fn remove(&self, world: &mut World, entity: EntityId, name: &str) -> Result<(), String> {
        let remover = self
            .removers
            .get(name)
            .ok_or_else(|| format!("component has no runtime remover: {name}"))?;
        remover(world, entity);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::active::Active;

    #[test]
    fn unknown_component_and_missing_remover_are_reported() {
        let mut world = World::new();
        let entity = world.spawn();
        let registry = RuntimeComponentRegistry::default();
        assert_eq!(
            registry
                .apply(&mut world, entity, "Camera", "", None)
                .unwrap_err(),
            "unknown component: Camera"
        );
        assert_eq!(
            registry.remove(&mut world, entity, "Camera").unwrap_err(),
            "component has no runtime remover: Camera"
        );
    }

    #[test]
    fn registered_applier_and_remover_roundtrip() {
        let mut world = World::new();
        let entity = world.spawn();
        let mut registry = RuntimeComponentRegistry::default();
        registry.register_applier(
            "Active",
            Rc::new(|world, id, value, _| {
                let enabled = value == "true";
                world
                    .insert(id, Active::new(enabled))
                    .map_err(|error| error.to_string())?;
                Ok(())
            }),
        );
        registry.register_remover(
            "Active",
            Rc::new(|world, id| {
                let _ = world.remove::<Active>(id);
            }),
        );
        registry
            .apply(&mut world, entity, "Active", "false", None)
            .unwrap();
        assert!(!Active::is_active(&world, entity));
        registry.remove(&mut world, entity, "Active").unwrap();
        assert!(Active::is_active(&world, entity));
    }
}
