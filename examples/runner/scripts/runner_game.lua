-- 星轨跃迁 · 引擎胶水：虚拟相机、动态世界/角色绘制与 G09 分层 HUD。
-- 头顶血条 / 名字牌落 world_ui，顶层计分 HUD 落 screen_ui，
-- 与 M92-11 的 ui.anchor / ui.text_at align / ui.layer 组合使用。
local core = require("runner_core")

local M = {}

local VIEW_W, VIEW_H = 1280.0, 720.0
local CAMERA_LEAD = 300.0
local HUD_ORDER = 6
local WORLD_ORDER = 2
local accumulated = 0.0
local STEP = 1.0 / 60.0

local function any_down(keys)
    for _, k in ipairs(keys) do
        if input.is_down(k) then return true end
    end
    return false
end

local function any_pressed(keys)
    for _, k in ipairs(keys) do
        if input.just_pressed(k) then return true end
    end
    return false
end

local function screen_x(wx, cam_x)
    return wx - cam_x
end

local function clear_world(st)
    for i = 1, #st.platforms do ui.clear("r_plat_" .. i) end
    for i = 1, #st.stars do ui.clear("r_star_" .. i) end
    ui.clear("r_goal")
    ui.clear("r_goal_label")
    ui.clear("r_player")
    ui.clear("r_player_eye")
    ui.clear("r_player_hp")
    ui.clear("r_player_tag")
    ui.clear("r_hazard_0")
    ui.clear("r_hazard_1")
    for i = 1, #st.enemies do ui.clear("r_enemy_" .. i) end
    ui.clear("r_hud_cp")
    for i = 1, #st.checkpoints do ui.clear("r_cp_" .. i) end
end

local function paint()
    local st = core.snapshot()
    local cam_x = math.max(0.0, st.player.x - CAMERA_LEAD)
    clear_world(st)

    -- 世界空间：平台、星星、危险区、终点。
    for i, p in ipairs(st.platforms) do
        local sx = screen_x(p.x, cam_x)
        if sx + p.w > -40 and sx < VIEW_W + 40 then
            local r, g, b = 0.36, 0.42, 0.58
            if p.kind == "moving" then r, g, b = 0.30, 0.68, 0.92 end
            ui.panel("r_plat_" .. i, sx, p.y, p.w, p.h, r, g, b, 0.95)
            ui.layer("r_plat_" .. i, 1, i)
        end
    end
    for i, s in ipairs(st.stars) do
        if not s.got then
            local sx = screen_x(s.x, cam_x)
            if sx > -20 and sx < VIEW_W + 20 then
                ui.circle("r_star_" .. i, sx, s.y, 9.0, 0.98, 0.84, 0.28, 1.0)
                ui.layer("r_star_" .. i, 2, i)
            end
        end
    end
    local hx = screen_x(430.0, cam_x)
    if hx < VIEW_W + 60 then
        ui.panel("r_hazard_0", hx, 640.0, 45.0, 44.0, 0.92, 0.28, 0.32, 0.95)
        ui.layer("r_hazard_0", 1, 20)
    end
    local hx2 = screen_x(970.0, cam_x)
    if hx2 > -60 and hx2 < VIEW_W + 60 then
        ui.panel("r_hazard_1", hx2, 640.0, 55.0, 44.0, 0.92, 0.28, 0.32, 0.95)
        ui.layer("r_hazard_1", 1, 20)
    end
    for i, e in ipairs(st.enemies) do
        local ex = screen_x(e.x, cam_x)
        if ex > -40 and ex < VIEW_W + 40 then
            ui.panel("r_enemy_" .. i, ex, e.y, e.w, e.h, 0.94, 0.42, 0.24, 1.0)
            ui.layer("r_enemy_" .. i, 2, i + 40)
        end
    end
    for i, c in ipairs(st.checkpoints) do
        local cx = screen_x(c.x, cam_x)
        if cx > -40 and cx < VIEW_W + 40 then
            local active = i <= st.checkpoint
            ui.panel("r_cp_" .. i, cx, c.y - 60.0, 6.0, 60.0,
                active and 0.28 or 0.72, active and 0.86 or 0.62, active and 0.52 or 0.36, 1.0)
            ui.layer("r_cp_" .. i, 1, i + 50)
        end
    end
    local gx = screen_x(1760.0, cam_x)
    if gx > -60 and gx < VIEW_W + 60 then
        ui.panel("r_goal", gx, 360.0, 44.0, 60.0, 0.28, 0.86, 0.52, 1.0)
        ui.layer("r_goal", 1, 30)
        ui.text_at("r_goal_label", gx + 22.0, 344.0, "GOAL", 1.0, 16, "center")
        ui.layer("r_goal_label", 3, 1)
    end

    -- 玩家：角色方块 + 朝向眼睛 + 头顶血条 / 名字牌（G09 world_ui 桶）。
    local px = screen_x(st.player.x, cam_x)
    ui.panel("r_player", px, st.player.y, 26.0, 34.0, 0.40, 0.72, 0.98, 1.0)
    ui.layer("r_player", WORLD_ORDER, 1)
    ui.circle("r_player_eye", px + ((st.player.face > 0) and 19.0 or 7.0),
        st.player.y + 11.0, 3.0, 0.98, 0.98, 0.94, 1.0)
    ui.layer("r_player_eye", WORLD_ORDER, 2)
    ui.bar("r_player_hp", px - 4.0, st.player.y - 16.0, 34.0, 5.0,
        st.hp / 3.0, 0.92, 0.34, 0.38)
    ui.layer("r_player_hp", WORLD_ORDER, 3, 1)
    ui.render_layer("r_player_hp", "world_ui")
    ui.text_at("r_player_tag", px + 13.0, st.player.y - 30.0, "RUNNER", 1.0, 11, "center")
    ui.layer("r_player_tag", WORLD_ORDER, 4, 1)
    ui.render_layer("r_player_tag", "world_ui")

    -- 顶层 HUD：screen_ui + 显式层序 + 锚点与右对齐文本（G04/G05/G06/G09）。
    ui.text_at("r_hud_title", 640.0, 34.0, "STAR ORBIT RUNNER", 1.3, 32, "center")
    ui.layer("r_hud_title", HUD_ORDER, 1)
    ui.render_layer("r_hud_title", "screen_ui")
    ui.text_at("r_hud_score", 60.0, 96.0,
        string.format("SCORE %d   STARS %d/8", st.score, st.stars_got), 1.0, 22, "left")
    ui.layer("r_hud_score", HUD_ORDER, 2)
    ui.render_layer("r_hud_score", "screen_ui")
    ui.bar("r_hud_progress", 60.0, 128.0, 1160.0, 8.0,
        st.stars_got / 8.0, 0.98, 0.84, 0.28)
    ui.layer("r_hud_progress", HUD_ORDER - 1, 1)
    ui.render_layer("r_hud_progress", "screen_ui")
    ui.text_at("r_hud_hp", 1220.0, 96.0,
        string.format("HP %d   DEATHS %d", st.hp, st.deaths), 1.0, 22, "right")
    ui.layer("r_hud_hp", HUD_ORDER, 3)
    ui.render_layer("r_hud_hp", "screen_ui")
    ui.text_at("r_hud_cp", 640.0, 128.0,
        string.format("CHECKPOINT %d/2   AIR JUMPS %d", st.checkpoint, st.air_jump_count), 1.0, 18, "center")
    ui.layer("r_hud_cp", HUD_ORDER, 5)
    local hint = "A/D OR ARROWS TO MOVE  -  SPACE/DOUBLE JUMP  -  R TO RESTART"
    if st.phase == "won" then hint = "GOAL REACHED! PRESS R TO RESTART"
    elseif st.phase == "lost" then hint = "OUT OF HP! PRESS R TO RESTART" end
    ui.text_at("r_hud_hint", 640.0, 686.0, hint, 1.0, 18, "center")
    ui.layer("r_hud_hint", HUD_ORDER, 4)
    ui.render_layer("r_hud_hint", "screen_ui")
    ui.anchor("r_hud_hint", 0.5, 1.0, 0.0, -18.0)
end

function M.on_create()
    core.reset()
    accumulated = 0.0
    paint()
end

function M.update()
    if input.just_pressed("r") then
        core.reset()
        accumulated = 0.0
        return "runner phase=restart"
    end
    local dt = time.delta() or 0.0
    accumulated = accumulated + math.min(dt, 0.1)
    local left = any_down({ "arrowleft", "a", "keya" })
    local right = any_down({ "arrowright", "d", "keyd" })
    local jump = any_pressed({ "space", "arrowup", "w", "keyw" })
    -- 固定步推进：一帧至多 6 步保底，避免极端 dt 卡死。
    local guard = 0
    while accumulated >= STEP and guard < 6 do
        core.set_input(left, right, jump)
        core.step(STEP)
        jump = false -- 跳跃沿只在首个固定步生效
        accumulated = accumulated - STEP
        guard = guard + 1
    end
    paint()
    local st = core.snapshot()
    return string.format("runner phase=%s hp=%d stars=%d score=%d steps=%d",
        st.phase, st.hp, st.stars_got, st.score, st.steps)
end

function M.on_destroy()
    clear_world(core.snapshot())
    for _, id in ipairs({
        "r_hud_title", "r_hud_score", "r_hud_hp", "r_hud_progress", "r_hud_hint",
        "r_hud_cp",
    }) do
        ui.clear(id)
    end
end

return M
