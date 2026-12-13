-- 场景路由：按当前场景名把工程级回调分发给 title / arena 模块。
local M = {}

local ROUTES = {
    title = "title",
    arena = "arena",
}

local current = "title"
local active = nil

local function module_for(scene_name)
    local name = ROUTES[scene_name]
    if not name then
        return nil
    end
    return require(name)
end

function M.on_create()
    -- `scene.reload()` 返回宿主当前的场景名（不是重新加载）。
    current = scene.reload() or "title"
    active = module_for(current)
    if active and active.on_create then
        active.on_create()
    end
    log.info(string.format("game_slice: scene=%s module=%s", current, tostring(ROUTES[current])))
end

function M.update()
    if active and active.update then
        return active.update()
    end
    return "game_slice scene=" .. current
end

function M.on_frame(dt)
    if active and active.on_frame then
        active.on_frame(dt)
    end
end

function M.on_destroy()
    if active and active.on_destroy then
        active.on_destroy()
    end
    active = nil
end

function M.on_click(name)
    if active and active.on_click then
        return active.on_click(name)
    end
    return false
end

function M.on_pause()
    if active and active.on_pause then
        active.on_pause()
    end
end

function M.on_resume()
    if active and active.on_resume then
        active.on_resume()
    end
end

function M.state()
    if active and active.state then
        return active.state()
    end
    return { scene = current, phase = "missing" }
end

return M
