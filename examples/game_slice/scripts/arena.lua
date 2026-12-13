-- 竞技场玩法：碎片、守卫、接触伤害、射线攻击、暂停/胜负、存档与场景切换。
--
-- 分工：本模块只跑规则；角色输入/相机在 `entity/player.lua`，守卫巡逻/追击在
-- `entity/sentry.lua`（每实体一份 Lua 状态，可单独热重载）。
local M = {}

local PLAYER = "Player"
local GATE = "ExitGate"
local SHARD_NAMES = { "ShardA", "ShardB", "ShardC" }
local SENTRY_NAMES = { "SentryA", "SentryB" }

local MAX_HP = 100
local ATTACK_RANGE = 3.4
local ATTACK_DAMAGE = 34
local CONTACT_RANGE = 1.35
local CONTACT_DAMAGE = 12
local CONTACT_INTERVAL = 1.1
local GATE_RANGE = 2.2
local PICKUP_RANGE = 1.4
local SAVE_KEY = "run"

local run = nil
local player_id = nil
local gate_id = nil
local shards = {}
local sentries = {}
local shard_home = {}
local bob = 0.0
local hint_text = ""
local hint_timer = 0.0

local function hint(text)
    hint_text = text
    hint_timer = 2.6
end

local function new_run()
    return {
        phase = "playing",
        paused = false,
        hp = MAX_HP,
        shards = 0,
        kills = 0,
        elapsed = 0,
        collected = {},
        cooldown = {},
    }
end

local function refresh_shards()
    local out = {}
    for _, name in ipairs(SHARD_NAMES) do
        local id = entity.find(name)
        if id and not run.collected[name] then
            out[#out + 1] = { name = name, id = id }
            if not shard_home[name] then
                local t = transform3d.get(id)
                shard_home[name] = { x = t.x, y = t.y, z = t.z }
            end
        end
    end
    return out
end

local function find_sentries()
    local out = {}
    for _, name in ipairs(SENTRY_NAMES) do
        local id = entity.find(name)
        if id and entity.is_alive(id) and health.get(id) > 0 then
            out[#out + 1] = { name = name, id = id }
        end
    end
    return out
end

local function save_run()
    if not player_id then
        return false
    end
    local p = transform3d.get(player_id)
    save.blob_write(SAVE_KEY, {
        hp = run.hp,
        shards = run.shards,
        kills = run.kills,
        elapsed = run.elapsed,
        collected = run.collected,
        phase = run.phase,
        player = { x = p.x, y = p.y, z = p.z },
    })
    return save.commit()
end

local function kill_sentry(target)
    local t = transform3d.get(target.id)
    entity.destroy(target.id)
    run.kills = run.kills + 1
    particles.burst3d(t.x, t.y + 1.0, t.z, 24, {
        speed = 4.0,
        life = 0.8,
        size = 0.22,
        size_end = 0.02,
        color = { r = 1.0, g = 0.55, b = 0.25, a = 1.0 },
        color_end = { r = 0.7, g = 0.10, b = 0.05, a = 0.0 },
    })
    hint("Sentry disabled")
    sentries = find_sentries()
end

--- 射线攻击：从角色胸口沿朝向打一条 3.4 m 的射线，命中守卫才掉血。
local function attack()
    if not player_id then
        return
    end
    local st = character.state(player_id)
    local fx, fz = math.sin(st.yaw), math.cos(st.yaw)
    -- 起点前移 0.7 m：角色自己的胶囊半径 0.35 m，从体内起射会先打到自己。
    local ox, oy, oz = st.x + fx * 0.7, st.y + 1.0, st.z + fz * 0.7
    -- 掩码 0xFB 排除第 2 位：碎片是 layer=4 的 sensor（拾取触发器），
    -- 不该像实体墙一样挡刀——否则站在碎片后面就打不到守卫。
    local hit = physics3d.raycast(ox, oy, oz, fx, 0.0, fz, ATTACK_RANGE, { mask = 0xFB })
    local target = nil
    for _, s in ipairs(sentries) do
        if hit == s.id then
            target = s
        end
    end
    if not target then
        audio.play("attack")
        return
    end
    local left = health.damage(target.id, ATTACK_DAMAGE)
    local t = transform3d.get(target.id)
    particles.burst3d(t.x, t.y + 1.0, t.z, 14, {
        speed = 3.0,
        life = 0.5,
        size = 0.18,
        size_end = 0.02,
        color = { r = 1.0, g = 0.85, b = 0.45, a = 1.0 },
        color_end = { r = 0.9, g = 0.30, b = 0.10, a = 0.0 },
    })
    audio.play("hit")
    if left <= 0 then
        kill_sentry(target)
    end
end

function M.on_create()
    run = new_run()
    player_id = entity.find(PLAYER)
    gate_id = entity.find(GATE)
    shard_home = {}
    bob = 0.0
    hint_text = ""
    hint_timer = 0.0
    if player_id then
        health.set(player_id, MAX_HP)
    end
    for _, name in ipairs(SENTRY_NAMES) do
        local id = entity.find(name)
        if id then
            health.set(id, 100)
        end
    end
    sentries = find_sentries()
    shards = refresh_shards()
    map.state("arena_paused", "0")
    map.state("arena_over", "0")

    -- 「继续」流程：title 在切场景前写了 resume 标记，这里把上一次存档灌回世界。
    if map.state("resume") == "1" then
        map.state_clear("resume")
        local loaded = save.load()
        local snap = loaded and save.blob_read(SAVE_KEY) or nil
        if snap then
            run.hp = math.max(1, snap.hp or MAX_HP)
            run.shards = snap.shards or 0
            run.kills = snap.kills or 0
            run.elapsed = snap.elapsed or 0
            run.collected = snap.collected or {}
            if player_id then
                health.set(player_id, run.hp)
            end
            if player_id and snap.player then
                character.teleport(player_id, snap.player.x, snap.player.y, snap.player.z)
            end
            for _, name in ipairs(SHARD_NAMES) do
                if run.collected[name] then
                    local id = entity.find(name)
                    if id then
                        entity.destroy(id)
                    end
                end
            end
            shards = refresh_shards()
            hint(string.format("Run restored: %d/3 shards", run.shards))
        else
            hint("Save was missing; started a fresh run")
        end
    end
    audio.music("bgm")
    log.info(string.format(
        "game_slice arena: player=%s shards=%d sentries=%d hp=%s",
        tostring(player_id),
        #shards,
        #sentries,
        tostring(run.hp)
    ))
end

function M.update()
    if not run then
        return "arena:no-run"
    end
    local dt = time.delta()
    if hint_timer > 0 then
        hint_timer = math.max(0.0, hint_timer - dt)
    end

    if (input.action_pressed("pause") or input.just_pressed("p")) and run.phase == "playing" then
        run.paused = not run.paused
        map.state("arena_paused", run.paused and "1" or "0")
        if player_id then
            character.set_enabled(player_id, not run.paused)
            if run.paused then
                character.stop(player_id)
            end
        end
        return run.paused and "arena:paused" or "arena:resumed"
    end
    if run.paused then
        return "arena:paused"
    end
    if input.action_pressed("restart") or input.just_pressed("r") then
        if run.phase ~= "playing" then
            scene.load("arena")
            return "arena:restart"
        end
    end
    if input.just_pressed("escape") then
        scene.load("title")
        return "arena:title"
    end
    if run.phase ~= "playing" then
        return "arena:" .. run.phase
    end

    run.elapsed = run.elapsed + dt
    sentries = find_sentries()

    if player_id then
        local p = transform3d.get(player_id)
        -- 接触伤害：守卫贴近时按冷却扣血。
        for _, s in ipairs(sentries) do
            local cd = (run.cooldown[s.name] or 0) - dt
            run.cooldown[s.name] = cd
            local t = transform3d.get(s.id)
            local dx, dz = p.x - t.x, p.z - t.z
            if math.sqrt(dx * dx + dz * dz) < CONTACT_RANGE and cd <= 0 then
                run.cooldown[s.name] = CONTACT_INTERVAL
                run.hp = health.damage(player_id, CONTACT_DAMAGE)
                audio.play("hit")
                particles.burst3d(p.x, p.y + 1.0, p.z, 10, {
                    speed = 2.5,
                    life = 0.5,
                    size = 0.16,
                    size_end = 0.02,
                    color = { r = 1.0, g = 0.30, b = 0.20, a = 1.0 },
                    color_end = { r = 0.6, g = 0.05, b = 0.05, a = 0.0 },
                })
            end
        end

        if input.action_pressed("attack") or input.just_pressed("j") then
            attack()
        end

        -- 碎片拾取（碰触半径；碎片本身还带 sensor 碰撞体，射线不会打到它）。
        for index = #shards, 1, -1 do
            local shard = shards[index]
            local t = transform3d.get(shard.id)
            local dx, dz = p.x - t.x, p.z - t.z
            if math.sqrt(dx * dx + dz * dz) < PICKUP_RANGE then
                run.collected[shard.name] = true
                run.shards = run.shards + 1
                entity.destroy(shard.id)
                audio.play("pickup")
                particles.burst3d(t.x, t.y, t.z, 18, {
                    speed = 3.0,
                    life = 0.7,
                    size = 0.16,
                    size_end = 0.02,
                    color = { r = 0.40, g = 0.95, b = 1.0, a = 1.0 },
                    color_end = { r = 0.10, g = 0.35, b = 0.80, a = 0.0 },
                })
                hint(string.format("Shard %d/3 recovered", run.shards))
                table.remove(shards, index)
                save_run()
            end
        end

        -- 出口：集齐三枚碎片后回到光柱。
        if gate_id and run.shards >= #SHARD_NAMES then
            local g = transform3d.get(gate_id)
            local dx, dz = p.x - g.x, p.z - g.z
            if math.sqrt(dx * dx + dz * dz) < GATE_RANGE then
                run.phase = "won"
                map.state("arena_over", "1")
                character.set_enabled(player_id, false)
                audio.play("pickup")
                save_run()
                log.info("game_slice arena: VICTORY")
            end
        end

        if run.hp <= 0 then
            run.hp = 0
            run.phase = "lost"
            map.state("arena_over", "1")
            character.set_enabled(player_id, false)
            save_run()
            log.info("game_slice arena: DEFEAT")
        end
    end
    return "arena:" .. run.phase
end

function M.on_frame(dt)
    if not run then
        return
    end
    bob = bob + dt
    for _, shard in ipairs(shards) do
        local base = shard_home[shard.name]
        if base and entity.is_alive(shard.id) then
            local y = base.y + math.sin(bob * 2.0 + (shard.id % 5)) * 0.18
            local half = math.sin(bob * 1.5) * 0.30
            transform3d.set(shard.id, base.x, y, base.z, 0.0, math.sin(half), 0.0, math.cos(half), 1.0, 1.0, 1.0)
        end
    end
    M.draw_hud()
end

function M.draw_hud()
    ui.panel("hud_panel", 16, 14, 372, 100, 0.04, 0.06, 0.09, 0.72)
    ui.text_at("hud_hp", 30, 24, string.format("VITALITY  %d / %d", math.floor(run.hp + 0.5), MAX_HP), 1.0, 16)
    ui.bar("hud_hp_bar", 30, 48, 340, 10, math.max(0.0, run.hp) / MAX_HP, 0.86, 0.28, 0.24)
    ui.text_at("hud_shards", 30, 64, string.format("SHARDS  %d / %d     SENTRIES  %d / %d", run.shards, #SHARD_NAMES, run.kills, #SENTRY_NAMES), 1.0, 14)
    local gate = (run.shards >= #SHARD_NAMES) and "EXIT OPEN - return to the light pillar" or "collect all shards to open the exit"
    ui.text_at("hud_gate", 30, 88, gate, 1.0, 13)
    ui.text_at("hud_help", 16, 688, "WASD move - Shift sprint - Space jump - J attack - P pause - ESC title", 1.0, 13)
    if hint_timer > 0 and hint_text ~= "" then
        ui.text_at("hud_hint", 16, 662, hint_text, 1.0, 14)
    else
        ui.text_at("hud_hint", 16, 662, "", 1.0, 14)
    end
    if run.paused then
        ui.panel("overlay_bg", 320, 250, 640, 210, 0.02, 0.03, 0.05, 0.90)
        ui.text_at("overlay_title", 470, 286, "PAUSED", 2.0, 30)
        ui.text_at("overlay_hint", 404, 372, "P resume - ESC title - R restart after the run ends", 1.0, 15)
    elseif run.phase == "won" then
        ui.panel("overlay_bg", 320, 250, 640, 210, 0.02, 0.05, 0.03, 0.90)
        ui.text_at("overlay_title", 404, 286, "VAULT CLEARED", 2.0, 32)
        ui.text_at("overlay_hint", 380, 372, string.format("three shards returned in %.1fs - Enter title / R replay", run.elapsed), 1.0, 15)
        if input.just_pressed("enter") then
            scene.load("title")
        end
    elseif run.phase == "lost" then
        ui.panel("overlay_bg", 320, 250, 640, 210, 0.05, 0.02, 0.02, 0.90)
        ui.text_at("overlay_title", 486, 286, "DEFEAT", 2.0, 32)
        ui.text_at("overlay_hint", 400, 372, "R restart - Enter title (progress is kept in the save)", 1.0, 15)
        if input.just_pressed("enter") then
            scene.load("title")
        end
    else
        ui.hide("overlay_bg")
        ui.hide("overlay_title")
        ui.hide("overlay_hint")
    end
end

function M.on_pause()
    map.state("arena_paused", "1")
    if player_id then
        character.set_enabled(player_id, false)
    end
end

function M.on_resume()
    map.state("arena_paused", (run and run.paused) and "1" or "0")
    if player_id and run and not run.paused and run.phase == "playing" then
        character.set_enabled(player_id, true)
    end
end

function M.on_destroy()
    map.state("arena_paused", "0")
    map.state("arena_over", "0")
end

function M.state()
    if not run then
        return { scene = "arena", phase = "none" }
    end
    local p = player_id and transform3d.get(player_id) or nil
    return {
        scene = "arena",
        phase = run.phase,
        paused = run.paused,
        hp = run.hp,
        shards = run.shards,
        kills = run.kills,
        elapsed = math.floor(run.elapsed * 100.0 + 0.5) / 100.0,
        shards_left = #shards,
        sentries_left = #sentries,
        gate_open = run.shards >= #SHARD_NAMES,
        player = p and { x = p.x, y = p.y, z = p.z } or nil,
    }
end

return M
