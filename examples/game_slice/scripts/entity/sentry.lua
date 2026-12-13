-- 守卫 AI：玩家进入追击半径就追，否则绕出生点巡逻；移动同时推物理体。
--
-- 钩子是全局 `on_spawn` / `on_update` / `on_despawn`。热重载演示：改这里的
-- CHASE_RADIUS / CHASE_SPEED / PATROL_SPEED 后触发一次实体脚本重载，场上守卫的
-- 追击行为立即变化，不需要重开场景。
local CHASE_RADIUS = 8.0
local CHASE_SPEED = 2.4
local PATROL_RADIUS = 2.5
local PATROL_SPEED = 1.1

local home = {}
local phase = {}

local function move_towards(id, tx, tz, speed, dt)
    local t = transform3d.get(id)
    local dx, dz = tx - t.x, tz - t.z
    local length = math.sqrt(dx * dx + dz * dz)
    if length < 1.0e-4 then
        return
    end
    local step = math.min(speed * dt, length)
    local nx = t.x + dx / length * step
    local nz = t.z + dz / length * step
    local half = math.atan2(dx, dz) * 0.5
    transform3d.set(id, nx, t.y, nz, 0.0, math.sin(half), 0.0, math.cos(half), t.sx, t.sy, t.sz)
    -- 守卫是固定刚体：只写 Transform 不会动碰撞体，射线与角色扫掠会打在旧位置上。
    physics3d.set_position(id, nx, t.y, nz)
end

function on_spawn(id)
    local t = transform3d.get(id)
    home[id] = { x = t.x, y = t.y, z = t.z }
    phase[id] = (id % 7) * 0.9
end

function on_update(id, dt)
    if map.state("arena_paused") == "1" or map.state("arena_over") == "1" then
        return
    end
    local base = home[id]
    if not base then
        local t = transform3d.get(id)
        base = { x = t.x, y = t.y, z = t.z }
        home[id] = base
    end
    local player = entity.find("Player")
    if player and entity.is_alive(player) then
        local p = transform3d.get(player)
        local t = transform3d.get(id)
        local dx, dz = p.x - t.x, p.z - t.z
        local distance = math.sqrt(dx * dx + dz * dz)
        if distance < CHASE_RADIUS and distance > 0.9 then
            move_towards(id, p.x, p.z, CHASE_SPEED, dt)
            return
        end
    end
    phase[id] = phase[id] + dt * 0.8
    move_towards(
        id,
        base.x + math.cos(phase[id]) * PATROL_RADIUS,
        base.z + math.sin(phase[id]) * PATROL_RADIUS,
        PATROL_SPEED,
        dt
    )
end

function on_despawn(id)
    home[id] = nil
    phase[id] = nil
end
