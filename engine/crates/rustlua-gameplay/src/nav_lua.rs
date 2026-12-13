//! `nav` 表的 Lua 绑定：网格创建、阻挡标记与平滑路径查询。
//!
//! 绑定只是 [`rustlua_navigation`] 的薄壳，网格状态按名字登记在注册表捕获的能力单元里。
//! 名字而不是裸 id 是刻意的：热重载会重建 VM，脚本重新执行 `nav.create_grid("arena", …)`
//! 时应当**替换**同一张网格，而不是每 reload 一次就漏一张。
//!
//! 坐标口径与引擎一致：格子 `(x, y)` 对应 3D 战场的 XZ 平面，`cell_center` 的 `y` 就是
//! 世界 `z`。`find_world_path` 返回 `{x=, z=}`，可直接喂给 `transform3d.set`。
//!
//! 每张网格自带一个流场缓存（[`FlowFieldCache`]）：`set_flow_goal` 定目标，
//! `update_flow` 每帧按预算推进，`flow_vector` 给格里单位一个朝目标的世界方向。
//! 动态障碍走独立的 `set_dynamic_blocked` 覆盖层，`clear_dynamic` 能整层清掉而不动静态地图。

use mlua::{Lua, Result as LuaResult, Table};
use rustlua_ecs::transform::Vec2;
use rustlua_lua_api::{Handle, api_error};
use rustlua_navigation::{
    FlowFieldCache, FlowStatus, NavAgent, NavBakeConfig, NavError, NavGrid, NavObstacle,
};
use std::collections::BTreeMap;

/// 一张具名网格与它的流场缓存。
struct NavSlot {
    grid: NavGrid,
    flow: FlowFieldCache,
}

/// 注册表捕获的导航网格集合。
#[derive(Default)]
pub struct NavState {
    slots: Vec<Option<NavSlot>>,
    names: BTreeMap<String, usize>,
    agents: Vec<Option<NavAgent>>,
}

impl NavState {
    /// 创建或替换一张具名网格，返回 1 基 id。
    fn upsert(&mut self, name: String, grid: NavGrid) -> i64 {
        let slot = NavSlot {
            grid,
            flow: FlowFieldCache::new(),
        };
        if let Some(index) = self.names.get(&name).copied() {
            self.slots[index] = Some(slot);
            return index as i64 + 1;
        }
        let index = match self.slots.iter().position(Option::is_none) {
            Some(index) => index,
            None => {
                self.slots.push(None);
                self.slots.len() - 1
            }
        };
        self.slots[index] = Some(slot);
        self.names.insert(name, index);
        index as i64 + 1
    }

    fn slot(&self, id: i64) -> Result<&NavSlot, String> {
        self.slots
            .get(id_index(id)?)
            .and_then(Option::as_ref)
            .ok_or_else(|| format!("unknown navigation grid id: {id}"))
    }

    fn slot_mut(&mut self, id: i64) -> Result<&mut NavSlot, String> {
        self.slots
            .get_mut(id_index(id)?)
            .and_then(Option::as_mut)
            .ok_or_else(|| format!("unknown navigation grid id: {id}"))
    }

    fn get(&self, id: i64) -> Result<&NavGrid, String> {
        self.slot(id).map(|slot| &slot.grid)
    }

    fn get_mut(&mut self, id: i64) -> Result<&mut NavGrid, String> {
        self.slot_mut(id).map(|slot| &mut slot.grid)
    }

    fn remove(&mut self, id: i64) -> Result<bool, String> {
        let index = id_index(id)?;
        let Some(slot) = self.slots.get_mut(index) else {
            return Ok(false);
        };
        if slot.take().is_none() {
            return Ok(false);
        }
        self.names.retain(|_, named| *named != index);
        Ok(true)
    }

    fn add_agent(&mut self, agent: NavAgent) -> i64 {
        let index = match self.agents.iter().position(Option::is_none) {
            Some(index) => index,
            None => {
                self.agents.push(None);
                self.agents.len() - 1
            }
        };
        self.agents[index] = Some(agent);
        index as i64 + 1
    }

    fn agent(&self, id: i64) -> Result<&NavAgent, String> {
        self.agents
            .get(id_index(id)?)
            .and_then(Option::as_ref)
            .ok_or_else(|| format!("unknown navigation agent id: {id}"))
    }

    fn agent_mut(&mut self, id: i64) -> Result<&mut NavAgent, String> {
        self.agents
            .get_mut(id_index(id)?)
            .and_then(Option::as_mut)
            .ok_or_else(|| format!("unknown navigation agent id: {id}"))
    }

    fn remove_agent(&mut self, id: i64) -> Result<bool, String> {
        let index = id_index(id)?;
        let Some(slot) = self.agents.get_mut(index) else {
            return Ok(false);
        };
        Ok(slot.take().is_some())
    }
}

fn id_index(id: i64) -> Result<usize, String> {
    if id <= 0 {
        return Err(format!("invalid navigation grid id: {id}"));
    }
    Ok((id - 1) as usize)
}

/// `update_flow` 不传预算时一次推进的格数上限：一张 64×64 的图一帧建完。
const DEFAULT_FLOW_BUDGET: usize = 4096;

fn flow_status_name(status: FlowStatus) -> &'static str {
    match status {
        FlowStatus::Idle => "idle",
        FlowStatus::Building => "building",
        FlowStatus::Ready => "ready",
        FlowStatus::Unreachable => "unreachable",
    }
}

/// 建一个导航网格能力单元（宿主不需要它；注册表捕获同一份）。
#[must_use]
pub fn state() -> Handle<NavState> {
    Handle::new(NavState::default(), "nav")
}

fn nav_error(error: NavError) -> mlua::Error {
    api_error(error.to_string())
}

fn string_error(error: String) -> mlua::Error {
    api_error(error)
}

fn index(value: i64, what: &str) -> LuaResult<usize> {
    usize::try_from(value).map_err(|_| {
        api_error(format!(
            "{what} must be a non-negative integer (got {value})"
        ))
    })
}

/// 把 `NavGrid::find_path` 的格子路径转成 Lua 数组。
fn cells_to_table(lua: &Lua, cells: &[(usize, usize)]) -> LuaResult<Table> {
    let out = lua.create_table_with_capacity(cells.len(), 0)?;
    for (index, (x, y)) in cells.iter().enumerate() {
        let cell = lua.create_table_with_capacity(0, 2)?;
        cell.set("x", *x)?;
        cell.set("y", *y)?;
        out.set(index + 1, cell)?;
    }
    Ok(out)
}

/// 把世界路径转成 `{x=, z=}` 数组（导航平面的 `y` 映射到 3D 的 `z`）。
fn points_to_table(lua: &Lua, points: &[Vec2]) -> LuaResult<Table> {
    let out = lua.create_table_with_capacity(points.len(), 0)?;
    for (index, point) in points.iter().enumerate() {
        let point_table = lua.create_table_with_capacity(0, 2)?;
        point_table.set("x", point.x)?;
        point_table.set("z", point.y)?;
        out.set(index + 1, point_table)?;
    }
    Ok(out)
}

fn obstacles_from_lua(obstacles: Option<Table>) -> LuaResult<Vec<NavObstacle>> {
    let Some(obstacles) = obstacles else {
        return Ok(Vec::new());
    };
    let mut out = Vec::new();
    for (index, entry) in obstacles.sequence_values::<Table>().enumerate() {
        let entry = entry?;
        let min_x: f64 = entry.get("min_x")?;
        let min_z: f64 = entry.get("min_z")?;
        let max_x: f64 = entry.get("max_x")?;
        let max_z: f64 = entry.get("max_z")?;
        let obstacle = NavObstacle::new(
            Vec2::new(min_x as f32, min_z as f32),
            Vec2::new(max_x as f32, max_z as f32),
        )
        .map_err(|error| api_error(format!("navigation obstacle {}: {error}", index + 1)))?;
        out.push(obstacle);
    }
    Ok(out)
}

fn cell_table(lua: &Lua, grid: &NavGrid, (x, y): (usize, usize)) -> LuaResult<Table> {
    let center = grid.cell_center((x, y));
    let out = lua.create_table_with_capacity(0, 4)?;
    out.set("x", x)?;
    out.set("y", y)?;
    out.set("wx", center.x)?;
    out.set("wz", center.y)?;
    Ok(out)
}

fn points_from_lua(points: Table) -> LuaResult<Vec<Vec2>> {
    let mut out = Vec::new();
    for entry in points.sequence_values::<Table>() {
        let entry = entry?;
        let x: f64 = entry.get("x")?;
        let z: f64 = entry.get("z")?;
        if !x.is_finite() || !z.is_finite() {
            return Err(api_error("navigation path points must be finite"));
        }
        out.push(Vec2::new(x as f32, z as f32));
    }
    Ok(out)
}

/// 装 `nav` 全局表。
pub fn install(lua: &Lua, state: &Handle<NavState>) -> LuaResult<()> {
    let nav = lua.create_table()?;

    let s = state.clone();
    nav.set(
        "create_grid",
        lua.create_function(
            move |_,
                  (name, width, height, cell_size, origin_x, origin_z): (
                String,
                i64,
                i64,
                f64,
                f64,
                f64,
            )| {
                if name.trim().is_empty() {
                    return Err(api_error("navigation grid name must not be empty"));
                }
                let grid = NavGrid::with_origin(
                    index(width, "width")?,
                    index(height, "height")?,
                    cell_size as f32,
                    Vec2::new(origin_x as f32, origin_z as f32),
                )
                .map_err(nav_error)?;
                let id = s.borrow_mut()?.upsert(name, grid);
                Ok(id)
            },
        )?,
    )?;

    let s = state.clone();
    nav.set(
        "destroy_grid",
        lua.create_function(move |_, id: i64| s.borrow_mut()?.remove(id).map_err(string_error))?,
    )?;

    // M92-05：轻量导航体积烘焙。`config` 是
    // `{min_x,min_z,max_x,max_z,cell_size,agent_radius}`，`obstacles` 是
    // `{min_x,min_z,max_x,max_z}` 数组。障碍按 agent_radius 膨胀后栅格化；
    // 这是可解释的 NavMesh 替代，不做多边形三角化/动态重烘焙。
    let s = state.clone();
    nav.set(
        "bake_grid",
        lua.create_function(
            move |_, (name, config, obstacles): (String, Table, Option<Table>)| {
                if name.trim().is_empty() {
                    return Err(api_error("navigation grid name must not be empty"));
                }
                let bake = NavBakeConfig {
                    min: Vec2::new(
                        config.get::<f64>("min_x")? as f32,
                        config.get::<f64>("min_z")? as f32,
                    ),
                    max: Vec2::new(
                        config.get::<f64>("max_x")? as f32,
                        config.get::<f64>("max_z")? as f32,
                    ),
                    cell_size: config.get::<f64>("cell_size")? as f32,
                    agent_radius: config.get::<f64>("agent_radius")? as f32,
                };
                let obstacles = obstacles_from_lua(obstacles)?;
                let grid = bake.bake(&obstacles).map_err(nav_error)?;
                let id = s.borrow_mut()?.upsert(name, grid);
                Ok(id)
            },
        )?,
    )?;

    let s = state.clone();
    nav.set(
        "grid_info",
        lua.create_function(move |lua, id: i64| {
            let state = s.borrow()?;
            let grid = state.get(id).map_err(string_error)?;
            let out = lua.create_table_with_capacity(0, 6)?;
            out.set("width", grid.width())?;
            out.set("height", grid.height())?;
            out.set("cell_size", grid.cell_size())?;
            out.set("origin_x", grid.origin().x)?;
            out.set("origin_z", grid.origin().y)?;
            Ok(out)
        })?,
    )?;

    let s = state.clone();
    nav.set(
        "grid_stats",
        lua.create_function(move |lua, id: i64| {
            let state = s.borrow()?;
            let grid = state.get(id).map_err(string_error)?;
            let out = lua.create_table_with_capacity(0, 5)?;
            out.set("width", grid.width())?;
            out.set("height", grid.height())?;
            out.set("total", grid.width() * grid.height())?;
            out.set("walkable", grid.walkable_count())?;
            out.set(
                "blocked",
                grid.width() * grid.height() - grid.walkable_count(),
            )?;
            Ok(out)
        })?,
    )?;

    let s = state.clone();
    nav.set(
        "world_walkable",
        lua.create_function(move |_, (id, x, z): (i64, f64, f64)| {
            let state = s.borrow()?;
            let grid = state.get(id).map_err(string_error)?;
            Ok(grid.is_walkable_world(Vec2::new(x as f32, z as f32)))
        })?,
    )?;

    let s = state.clone();
    nav.set(
        "nearest_walkable",
        lua.create_function(
            move |lua, (id, x, z, max_ring): (i64, f64, f64, Option<i64>)| {
                let state = s.borrow()?;
                let grid = state.get(id).map_err(string_error)?;
                let max_ring = max_ring.unwrap_or(16).max(0) as usize;
                let Some(cell) =
                    grid.nearest_walkable_world(Vec2::new(x as f32, z as f32), max_ring)
                else {
                    return Ok(None);
                };
                Ok(Some(cell_table(lua, grid, cell)?))
            },
        )?,
    )?;

    let s = state.clone();
    nav.set(
        "blocked_cells",
        lua.create_function(move |lua, id: i64| {
            let state = s.borrow()?;
            let grid = state.get(id).map_err(string_error)?;
            let cells = grid.blocked_cells();
            let out = lua.create_table_with_capacity(cells.len(), 0)?;
            for (index, cell) in cells.into_iter().enumerate() {
                out.set(index + 1, cell_table(lua, grid, cell)?)?;
            }
            Ok(out)
        })?,
    )?;

    let s = state.clone();
    nav.set(
        "set_blocked",
        lua.create_function(move |_, (id, x, y, blocked): (i64, i64, i64, bool)| {
            let mut state = s.borrow_mut()?;
            let grid = state.get_mut(id).map_err(string_error)?;
            grid.set_blocked(index(x, "x")?, index(y, "y")?, blocked)
                .map_err(nav_error)
        })?,
    )?;

    let s = state.clone();
    nav.set(
        "find_path",
        lua.create_function(
            move |lua, (id, sx, sy, gx, gy, diagonal): (i64, i64, i64, i64, i64, Option<bool>)| {
                let state = s.borrow()?;
                let grid = state.get(id).map_err(string_error)?;
                let cells = grid
                    .find_path(
                        (index(sx, "start_x")?, index(sy, "start_y")?),
                        (index(gx, "goal_x")?, index(gy, "goal_y")?),
                        diagonal.unwrap_or(false),
                    )
                    .map_err(nav_error)?;
                cells_to_table(lua, &cells)
            },
        )?,
    )?;

    let s = state.clone();
    nav.set(
        "find_world_path",
        lua.create_function(
            move |lua, (id, sx, sz, gx, gz, diagonal): (i64, f64, f64, f64, f64, Option<bool>)| {
                let state = s.borrow()?;
                let grid = state.get(id).map_err(string_error)?;
                let start = Vec2::new(sx as f32, sz as f32);
                let goal = Vec2::new(gx as f32, gz as f32);
                let path = grid
                    .find_world_path(start, goal, diagonal.unwrap_or(false))
                    .map_err(nav_error)?;
                points_to_table(lua, path.points())
            },
        )?,
    )?;

    let s = state.clone();
    nav.set(
        "set_dynamic_blocked",
        lua.create_function(move |_, (id, x, y, blocked): (i64, i64, i64, bool)| {
            let mut state = s.borrow_mut()?;
            let grid = state.get_mut(id).map_err(string_error)?;
            grid.set_dynamic_blocked(index(x, "x")?, index(y, "y")?, blocked)
                .map_err(nav_error)
        })?,
    )?;

    let s = state.clone();
    nav.set(
        "clear_dynamic",
        lua.create_function(move |_, id: i64| {
            let mut state = s.borrow_mut()?;
            let grid = state.get_mut(id).map_err(string_error)?;
            grid.clear_dynamic();
            Ok(())
        })?,
    )?;

    let s = state.clone();
    nav.set(
        "set_flow_goal",
        lua.create_function(move |_, (id, gx, gz): (i64, Option<f64>, Option<f64>)| {
            let mut state = s.borrow_mut()?;
            let slot = state.slot_mut(id).map_err(string_error)?;
            match (gx, gz) {
                (None, None) => {
                    slot.flow.set_goal(None);
                    Ok(())
                }
                (Some(gx), Some(gz)) => {
                    let goal = slot
                        .grid
                        .world_to_cell(Vec2::new(gx as f32, gz as f32))
                        .map_err(nav_error)?;
                    slot.flow.set_goal(Some(goal));
                    Ok(())
                }
                _ => Err(api_error(
                    "flow goal requires both gx and gz (pass neither to clear)",
                )),
            }
        })?,
    )?;

    let s = state.clone();
    nav.set(
        "update_flow",
        lua.create_function(move |_, (id, budget): (i64, Option<i64>)| {
            let budget = match budget {
                Some(value) if value < 0 => {
                    return Err(api_error(format!(
                        "flow budget must be a non-negative integer (got {value})"
                    )));
                }
                Some(value) => usize::try_from(value).unwrap_or(usize::MAX),
                None => DEFAULT_FLOW_BUDGET,
            };
            let mut state = s.borrow_mut()?;
            let slot = state.slot_mut(id).map_err(string_error)?;
            let NavSlot { grid, flow } = slot;
            Ok(flow_status_name(flow.update(grid, budget)))
        })?,
    )?;

    let s = state.clone();
    nav.set(
        "flow_vector",
        lua.create_function(move |lua, (id, x, z): (i64, f64, f64)| {
            let state = s.borrow()?;
            let slot = state.slot(id).map_err(string_error)?;
            let Some(direction) = slot
                .flow
                .direction_at(&slot.grid, Vec2::new(x as f32, z as f32))
            else {
                return Ok(None);
            };
            let out = lua.create_table_with_capacity(0, 2)?;
            out.set("x", direction.x)?;
            out.set("z", direction.y)?;
            Ok(Some(out))
        })?,
    )?;

    // ── M92-05：局部避障代理 ─────────────────────────────────────────────
    let s = state.clone();
    nav.set(
        "agent_create",
        lua.create_function(move |_, (x, z, speed, radius): (f64, f64, f64, f64)| {
            let agent = NavAgent::new(Vec2::new(x as f32, z as f32), speed as f32, radius as f32)
                .map_err(nav_error)?;
            Ok(s.borrow_mut()?.add_agent(agent))
        })?,
    )?;

    let s = state.clone();
    nav.set(
        "agent_destroy",
        lua.create_function(move |_, id: i64| {
            s.borrow_mut()?.remove_agent(id).map_err(string_error)
        })?,
    )?;

    let s = state.clone();
    nav.set(
        "agent_set_path",
        lua.create_function(move |_, (id, points): (i64, Table)| {
            let points = points_from_lua(points)?;
            let mut state = s.borrow_mut()?;
            state.agent_mut(id).map_err(string_error)?.set_path(points);
            Ok(())
        })?,
    )?;

    let s = state.clone();
    nav.set(
        "agent_clear_path",
        lua.create_function(move |_, id: i64| {
            s.borrow_mut()?
                .agent_mut(id)
                .map_err(string_error)?
                .clear_path();
            Ok(())
        })?,
    )?;

    let s = state.clone();
    nav.set(
        "agent_update",
        lua.create_function(move |lua, (id, dt, neighbors): (i64, f64, Option<Table>)| {
            let mut state = s.borrow_mut()?;
            let mut neighbor_positions = Vec::new();
            if let Some(neighbors) = neighbors {
                for neighbor in neighbors.sequence_values::<i64>() {
                    let neighbor = neighbor?;
                    if neighbor == id {
                        continue;
                    }
                    neighbor_positions
                        .push(state.agent(neighbor).map_err(string_error)?.position());
                }
            }
            let step = state
                .agent_mut(id)
                .map_err(string_error)?
                .update_with_neighbors(dt as f32, &[], &neighbor_positions);
            let agent = state.agent(id).map_err(string_error)?;
            let out = lua.create_table_with_capacity(0, 6)?;
            out.set("x", step.position.x)?;
            out.set("z", step.position.y)?;
            out.set("arrived", step.arrived)?;
            out.set("waypoint", step.waypoint)?;
            out.set("vx", agent.velocity().x)?;
            out.set("vz", agent.velocity().y)?;
            Ok(out)
        })?,
    )?;

    let s = state.clone();
    nav.set(
        "agent_state",
        lua.create_function(move |lua, id: i64| {
            let state = s.borrow()?;
            let agent = state.agent(id).map_err(string_error)?;
            let out = lua.create_table_with_capacity(0, 7)?;
            out.set("x", agent.position().x)?;
            out.set("z", agent.position().y)?;
            out.set("speed", agent.speed())?;
            out.set("radius", agent.radius())?;
            out.set("arrived", agent.arrived())?;
            out.set("vx", agent.velocity().x)?;
            out.set("vz", agent.velocity().y)?;
            Ok(out)
        })?,
    )?;

    lua.globals().set("nav", nav)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use mlua::Lua;

    fn lua_with_nav() -> Lua {
        let lua = Lua::new();
        install(&lua, &state()).expect("install nav");
        lua
    }

    #[test]
    fn lua_script_creates_grid_blocks_cells_and_finds_smoothed_path() {
        let lua = lua_with_nav();
        let result: (i64, bool, bool, bool, f64, f64) = lua
            .load(
                r#"
                local id = nav.create_grid("arena", 7, 5, 1.0, 0.0, 0.0)
                for y = 0, 3 do nav.set_blocked(id, 3, y, true) end
                local cells = nav.find_path(id, 0, 0, 6, 0, true)
                local world = nav.find_world_path(id, 0.5, 0.5, 6.5, 0.5, true)
                local info = nav.grid_info(id)
                return id, #cells > 0, #world > 0,
                    info.width == 7 and info.height == 5,
                    world[1].x, world[#world].x
                "#,
            )
            .eval()
            .expect("script");
        assert_eq!(result.0, 1);
        assert!(result.1 && result.2 && result.3);
        assert_eq!(result.4, 0.5);
        assert_eq!(result.5, 6.5);
    }

    #[test]
    fn bake_query_and_nearest_walkable_round_trip() {
        let lua = lua_with_nav();
        let result: (bool, bool, bool, bool, bool, i64, i64, bool) = lua
            .load(
                r#"
                local id = nav.bake_grid("arena", {
                    min_x=-5, min_z=-5, max_x=5, max_z=5,
                    cell_size=1, agent_radius=0.4,
                }, {
                    {min_x=-0.5, min_z=-5, max_x=0.5, max_z=0},
                })
                local stats = nav.grid_stats(id)
                local blocked = nav.blocked_cells(id)
                local near = nav.nearest_walkable(id, 0, -2.5, 4)
                return nav.world_walkable(id, 3, 3),
                    not nav.world_walkable(id, 0, -2.5),
                    stats.walkable > 0 and stats.blocked > 0,
                    #blocked > 0,
                    near ~= nil,
                    stats.width, stats.height,
                    nav.nearest_walkable(id, 100, 100, 1) == nil
                "#,
            )
            .eval()
            .expect("script");
        assert!(result.0 && result.1 && result.2 && result.3 && result.4);
        assert_eq!((result.5, result.6), (10, 10));
        assert!(result.7);
    }

    #[test]
    fn agents_follow_paths_and_avoid_each_other() {
        let lua = lua_with_nav();
        let result: (f64, f64, f64, f64, bool) = lua
            .load(
                r#"
                local left = nav.agent_create(0, 0, 2, 0.5)
                local right = nav.agent_create(0.8, 0, 2, 0.5)
                nav.agent_set_path(left, {{x=3, z=0}})
                nav.agent_set_path(right, {{x=-3, z=0}})
                local min_gap = 100
                local separated = false
                for _ = 1, 30 do
                    local l = nav.agent_update(left, 0.1, {right})
                    local r = nav.agent_update(right, 0.1, {left})
                    separated = separated or math.abs(l.z - r.z) > 0.1
                    local gap = math.sqrt((l.x - r.x)^2 + (l.z - r.z)^2)
                    min_gap = math.min(min_gap, gap)
                end
                local ls = nav.agent_state(left)
                local rs = nav.agent_state(right)
                return ls.x, rs.x, min_gap, ls.z, separated
                "#,
            )
            .eval()
            .expect("script");
        assert!(result.0 > 0.0, "left makes progress: {result:?}");
        assert!(result.1 < 0.0, "right makes progress: {result:?}");
        assert!(result.2 > 0.3, "agents should not overlap: {result:?}");
        assert!(result.4, "agents should separate laterally: {result:?}");
    }

    #[test]
    fn named_grid_is_replaced_on_reload_instead_of_leaking() {
        let lua = lua_with_nav();
        let (first, second, width, destroyed): (i64, i64, usize, bool) = lua
            .load(
                r#"
                local a = nav.create_grid("arena", 3, 3, 1.0, 0.0, 0.0)
                local b = nav.create_grid("arena", 4, 4, 1.0, 0.0, 0.0)
                local width = nav.grid_info(b).width
                return a, b, width, nav.destroy_grid(b)
                "#,
            )
            .eval()
            .expect("script");
        assert_eq!(first, second);
        assert_eq!(width, 4);
        assert!(destroyed);
    }

    #[test]
    fn blocking_the_only_corridor_reports_an_error() {
        let lua = lua_with_nav();
        let message: String = lua
            .load(
                r#"
                local id = nav.create_grid("maze", 3, 3, 1.0, 0.0, 0.0)
                for y = 0, 2 do nav.set_blocked(id, 1, y, true) end
                local ok, err = pcall(nav.find_path, id, 0, 1, 2, 1, false)
                return tostring(err)
                "#,
            )
            .eval()
            .expect("script");
        assert!(message.contains("no route"), "{message}");
    }

    #[test]
    fn invalid_ids_and_coordinates_are_lua_errors_not_panics() {
        let lua = lua_with_nav();
        let (bad_id, bad_cell): (String, String) = lua
            .load(
                r#"
                local _, id_err = pcall(nav.find_path, 99, 0, 0, 1, 1, false)
                local id = nav.create_grid("g", 2, 2, 1.0, 0.0, 0.0)
                local _, cell_err = pcall(nav.set_blocked, id, 9, 9, true)
                return tostring(id_err), tostring(cell_err)
                "#,
            )
            .eval()
            .expect("script");
        assert!(bad_id.contains("unknown navigation grid id"), "{bad_id}");
        assert!(bad_cell.contains("out of bounds"), "{bad_cell}");
    }

    #[test]
    fn dynamic_obstacles_clear_without_losing_static_walls() {
        let lua = lua_with_nav();
        let (detour, sealed, reopened, wall_kept): (bool, String, bool, String) = lua
            .load(
                r#"
                local id = nav.create_grid("yard", 7, 7, 1.0, 0.0, 0.0)
                for y = 0, 4 do nav.set_blocked(id, 3, y, true) end
                nav.set_dynamic_blocked(id, 3, 5, true)
                local detour = #nav.find_path(id, 0, 5, 6, 5, false) > 0
                nav.set_dynamic_blocked(id, 3, 6, true)
                local _, err = pcall(nav.find_path, id, 0, 5, 6, 5, false)
                nav.clear_dynamic(id)
                local reopened = #nav.find_path(id, 0, 5, 6, 5, false) > 0
                local _, wall_err = pcall(nav.find_path, id, 3, 0, 4, 0, false)
                return detour, tostring(err), reopened, tostring(wall_err)
                "#,
            )
            .eval()
            .expect("script");
        assert!(detour);
        assert!(sealed.contains("no route"), "{sealed}");
        assert!(reopened);
        assert!(wall_kept.contains("blocked"), "{wall_kept}");
    }

    #[test]
    fn flow_field_builds_over_budget_and_reports_direction() {
        let lua = lua_with_nav();
        let (early, before, ready, dx, dz, on_goal, cleared): (
            String,
            bool,
            String,
            f64,
            f64,
            bool,
            String,
        ) = lua
            .load(
                r#"
                local id = nav.create_grid("flow", 7, 7, 1.0, 0.0, 0.0)
                nav.set_flow_goal(id, 0.5, 0.5)
                local early = nav.update_flow(id, 0)
                local before = nav.flow_vector(id, 6.5, 6.5) == nil
                local ready = nav.update_flow(id, 4096)
                local direction = nav.flow_vector(id, 6.5, 6.5)
                local on_goal = nav.flow_vector(id, 0.5, 0.5) == nil
                nav.set_flow_goal(id)
                local cleared = nav.update_flow(id)
                return early, before, ready, direction.x, direction.z, on_goal, cleared
                "#,
            )
            .eval()
            .expect("script");
        assert_eq!(early, "building");
        assert!(
            before,
            "no direction may be served before the field is ready"
        );
        assert_eq!(ready, "ready");
        assert!(dx < 0.0 && dz < 0.0, "direction should point at the goal");
        assert!((dx * dx + dz * dz - 1.0).abs() < 1e-5);
        assert!(on_goal, "standing on the goal has no direction");
        assert_eq!(cleared, "idle");
    }

    #[test]
    fn flow_errors_name_the_problem() {
        let lua = lua_with_nav();
        let (half_goal, bad_budget, out_of_bounds, unknown): (String, String, String, String) = lua
            .load(
                r#"
                local id = nav.create_grid("e", 3, 3, 1.0, 0.0, 0.0)
                local _, half = pcall(nav.set_flow_goal, id, 1.0)
                local _, budget = pcall(nav.update_flow, id, -5)
                local _, far = pcall(nav.set_flow_goal, id, 99.0, 99.0)
                local _, missing = pcall(nav.update_flow, 42)
                return tostring(half), tostring(budget), tostring(far), tostring(missing)
                "#,
            )
            .eval()
            .expect("script");
        assert!(half_goal.contains("both gx and gz"), "{half_goal}");
        assert!(bad_budget.contains("non-negative"), "{bad_budget}");
        assert!(out_of_bounds.contains("out of bounds"), "{out_of_bounds}");
        assert!(unknown.contains("unknown navigation grid id"), "{unknown}");
    }

    #[test]
    fn replacing_a_named_grid_resets_its_flow_field() {
        let lua = lua_with_nav();
        let (before, after): (String, String) = lua
            .load(
                r#"
                local id = nav.create_grid("arena", 5, 5, 1.0, 0.0, 0.0)
                nav.set_flow_goal(id, 0.5, 0.5)
                local before = nav.update_flow(id, 4096)
                local replaced = nav.create_grid("arena", 5, 5, 1.0, 0.0, 0.0)
                local after = nav.update_flow(replaced)
                return before, after
                "#,
            )
            .eval()
            .expect("script");
        assert_eq!(before, "ready");
        assert_eq!(
            after, "idle",
            "a replaced grid must not inherit the old goal"
        );
    }
}
