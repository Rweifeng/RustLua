//! 实体激活/显隐状态（G10）。
//!
//! `Active` 是一个普通的 ECS 组件：缺组件 = 激活（既有场景一字不改、像素不变），
//! 显式 `Active { value: false }` = 不参与渲染提取。渲染侧统一在
//! `rustlua_render::visibility::entity_visible_in` 消费它，因此所有视图遮罩
//! （2D / 3D / UI / 覆盖层）口径一致，不需要每个提取点各写一遍。
//!
//! 当前只接渲染可见性；物理与脚本 tick 仍按实体存活判定，避免隐藏实体时破坏确定性步序。

use crate::entity::EntityId;
use crate::world::World;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Active {
    pub value: bool,
}

impl Active {
    #[must_use]
    pub const fn new(value: bool) -> Self {
        Self { value }
    }

    /// 实体是否处于激活状态；没有 `Active` 组件时视为激活。
    #[must_use]
    pub fn is_active(world: &World, entity: EntityId) -> bool {
        match world.get::<Self>(entity) {
            Ok(Some(active)) => active.value,
            _ => true,
        }
    }
}
