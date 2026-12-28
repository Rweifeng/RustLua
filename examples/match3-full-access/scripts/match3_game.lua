-- 星糖消消乐 · 引擎胶水：动态 UI 绘制、鼠标交互与主循环。
-- 使用 M92-11 的 ui.anchor / ui.text_at align / ui.layer 三件套做分辨率无关叠放。
local core = require("match3_core")

local M = {}

local COLS, ROWS = 8, 8
local BOARD_X, BOARD_Y = 402, 172
local CELL, GAP, PITCH = 55, 5, 60
local COLORS = {
    { 0.96, 0.30, 0.36 },
    { 0.99, 0.62, 0.22 },
    { 0.98, 0.86, 0.28 },
    { 0.34, 0.82, 0.42 },
    { 0.30, 0.62, 0.98 },
    { 0.72, 0.42, 0.96 },
}

local selected = nil
local last_gain = 0

local function cell_xy(r, c)
    return BOARD_X + (c - 1) * PITCH, BOARD_Y + (r - 1) * PITCH
end

local function hit_cell(x, y)
    local c = math.floor((x - BOARD_X) / PITCH) + 1
    local r = math.floor((y - BOARD_Y) / PITCH) + 1
    if r < 1 or r > ROWS or c < 1 or c > COLS then return nil end
    local cx, cy = cell_xy(r, c)
    if x > cx + CELL or y > cy + CELL then return nil end
    return r, c
end

local function paint()
    ui.panel("m3_backdrop", 0, 0, 1280, 720, 0.055, 0.070, 0.125, 1.0)
    ui.layer("m3_backdrop", -5)
    local board_w = COLS * PITCH - GAP
    ui.panel("m3_board_frame", BOARD_X - 12, BOARD_Y - 12, board_w + 24, board_w + 24,
        0.11, 0.14, 0.24, 1.0)
    ui.layer("m3_board_frame", -4)

    local st = core.snapshot()
    for r = 1, ROWS do
        for c = 1, COLS do
            local x, y = cell_xy(r, c)
            local cid = "m3_cell_" .. r .. "_" .. c
            local shade = ((r + c) % 2 == 0) and 0.16 or 0.12
            ui.panel(cid, x, y, CELL, CELL, shade, 0.18, 0.28, 1.0)
            ui.layer(cid, -3)

            local k = st.board[r][c]
            local color = COLORS[k] or COLORS[1]
            local gid = "m3_gem_" .. r .. "_" .. c
            ui.circle(gid, x + CELL / 2, y + CELL / 2, 21, color[1], color[2], color[3], 1.0)
            ui.layer(gid, 1)
            local hid = "m3_hi_" .. r .. "_" .. c
            ui.circle(hid, x + CELL / 2 - 6, y + CELL / 2 - 6, 5, 1.0, 1.0, 1.0, 0.55)
            ui.layer(hid, 2)
        end
    end

    if selected then
        local x, y = cell_xy(selected[1], selected[2])
        ui.panel("m3_sel", x - 3, y - 3, CELL + 6, CELL + 6, 1.0, 0.92, 0.35, 1.0)
        ui.layer("m3_sel", 4)
    end

    ui.text_at("m3_title", 640, 34, "STAR CANDY MATCH3", 1.4, 34, "center")
    ui.layer("m3_title", 6)
    local status = "MATCH 3 TO REACH 1000"
    if st.phase == "won" then status = "YOU WIN! PRESS R TO RESTART"
    elseif st.phase == "lost" then status = "TIME UP! PRESS R TO RESTART" end
    ui.text_at("m3_status", 640, 82, status, 1.0, 20, "center")
    ui.layer("m3_status", 6)

    ui.text_at("m3_score", 60, 112,
        string.format("SCORE %d / %d", st.score, st.target), 1.0, 22, "left")
    ui.layer("m3_score", 6)
    ui.text_at("m3_time", 1220, 112,
        string.format("TIME %d", math.ceil(st.time_left)), 1.0, 22, "right")
    ui.layer("m3_time", 6)
    ui.bar("m3_progress", 60, 144, 1160, 8,
        math.min(1.0, st.score / st.target), 0.36, 0.86, 0.56)
    ui.layer("m3_progress", 5)
    ui.text_at("m3_combo", 640, 686,
        string.format("COMBO x%d   GAIN +%d   MOVES %d", st.combo, last_gain, st.moves),
        1.0, 18, "center")
    ui.layer("m3_combo", 6)
    ui.anchor("m3_combo", 0.5, 1.0, 0, -18)
end

local function handle_input()
    if input.just_pressed("r") then
        core.reset()
        selected = nil
        last_gain = 0
        return
    end
    if input.mouse_just_pressed("left") then
        local pos = input.cursor_position()
        local r, c = hit_cell(pos[1] or -1, pos[2] or -1)
        if r then
            if selected then
                local dr, dc = math.abs(r - selected[1]), math.abs(c - selected[2])
                if dr + dc == 1 then
                    local ok, gain = core.swap(selected[1], selected[2], r, c)
                    last_gain = ok and gain or 0
                    selected = nil
                elseif dr == 0 and dc == 0 then
                    selected = nil
                else
                    selected = { r, c }
                end
            else
                selected = { r, c }
            end
        else
            selected = nil
        end
    end
end

function M.on_create()
    core.reset()
    selected = nil
    last_gain = 0
    paint()
end

function M.update()
    handle_input()
    core.tick(time.delta() or 0)
    paint()
    return string.format("match3 phase=%s score=%d", core.snapshot().phase, core.snapshot().score)
end

function M.on_destroy()
    for _, id in ipairs({ "m3_backdrop", "m3_board_frame", "m3_sel", "m3_progress" }) do
        ui.clear(id)
    end
    ui.hide("m3_title")
    ui.hide("m3_status")
    ui.hide("m3_score")
    ui.hide("m3_time")
    ui.hide("m3_combo")
end

return M
