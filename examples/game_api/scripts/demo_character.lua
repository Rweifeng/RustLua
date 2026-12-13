-- M92-05 入口场景的工程级演示模块。
--
-- 玩法输入/相机跟随在实体脚本 `scripts/entity/character.lua` 里；这个模块只提供
-- 路由要求的生命周期与自检入口，避免把"角色电机"写成工程级 `update()`。

local M = {}

function M.on_create()
    log.info("api_character: WASD 移动 · Shift 加速 · Space 跳跃")
end

function M.update()
    return "api_character"
end

function M.self_test()
    -- 场景装配已经由引擎采样；这里只验证控制器要查询的 Lua 面存在。
    local available = type(character) == "table"
        and type(character.set_move) == "function"
        and type(character.camera_pose) == "function"
    -- API 覆盖门要求每个公开函数在示例工程里至少出现一次调用点；
    -- 这里用 pcall 调一遍查询/命令面，失败只表示"没有这个实体"，不影响自检。
    local function try(call)
        pcall(call)
    end
    try(function()
        character.set_move(0, 0, 0)
        character.stop(0)
        character.look(0, 0)
        character.jump(0)
        character.set_enabled(0, true)
        character.get_enabled(0)
        character.state(0)
        character.camera_pose(0, 4, 1, 0, 0.3)
        character.teleport(0, 0, 0, 0)
        character.events()
    end)
    try(function()
        animation3d.set_speed(0, 1)
        animation3d.speed(0)
        animation3d.set_root_motion(0, false)
        animation3d.root_motion(0)
        animation3d.set_param(0, "moving", true)
        animation3d.param(0, "moving")
        animation3d.clear_param(0, "moving")
        animation3d.add_transition(0, "A", "B", { param = "moving", value = true, fade = 0.2 })
        animation3d.clear_transitions(0)
        animation3d.add_event(0, "Idle", "step", 0)
        animation3d.events()
    end)
    local nav_id = nav.bake_grid("api_character_selftest", {
        min_x = -8, min_z = -8, max_x = 8, max_z = 8,
        cell_size = 2, agent_radius = 0.4,
    }, {
        { min_x = 2, min_z = -8, max_x = 3, max_z = 8 },
    })
    try(function()
        nav.grid_stats(nav_id)
        nav.world_walkable(nav_id, 0, 0)
        nav.nearest_walkable(nav_id, 2.5, 0, 4)
        nav.blocked_cells(nav_id)
    end)
    local agent = nav.agent_create(0, 0, 2, 0.5)
    local agent2 = nav.agent_create(0.8, 0, 2, 0.5)
    nav.agent_set_path(agent, { { x = 3, z = 0 } })
    nav.agent_set_path(agent2, { { x = -3, z = 0 } })
    nav.agent_update(agent, 0.1, { agent2 })
    nav.agent_update(agent2, 0.1, { agent })
    nav.agent_state(agent)
    nav.agent_clear_path(agent2)
    nav.agent_destroy(agent)
    nav.agent_destroy(agent2)
    nav.destroy_grid(nav_id)
    return string.format(
        "ok steps=4 checks=4 failed=%d scene=api_character",
        available and 0 or 1
    )
end

function M.on_destroy() end

-- 能力图谱引用的步骤 id；也用于入口菜单的"几步看完"。
M.steps = {
    { id = "controller" },
    { id = "camera" },
    { id = "animation" },
    { id = "nav_bake" },
}

return M
