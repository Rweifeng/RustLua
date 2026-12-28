
-- 星糖消消乐 · 引擎胶水：拖动交换、消除/下落动画与动态 UI。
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

local SWAP_DUR, CLEAR_DUR, FALL_DUR, SETTLE_DUR = 0.18, 0.24, 0.26, 0.06
local DRAG_THRESHOLD = 16

local selected = nil
local drag = nil
local anim = nil
local last_gain = 0
local drawn_gems = {}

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

local function key(r, c) return r .. "_" .. c end
local function smooth(t) return t * t * (3 - 2 * t) end

local function gems(board)
    local list = {}
    for r = 1, ROWS do
        for c = 1, COLS do
            local k = board[r][c]
            if k and k > 0 then
                local x, y = cell_xy(r, c)
                list[#list + 1] = {
                    key = key(r, c), k = k,
                    x = x + CELL / 2, y = y + CELL / 2,
                    radius = 21, alpha = 1.0,
                }
            end
        end
    end
    return list
end

local function step_dur(step)
    if step.kind == "swap" or step.kind == "reject" then return SWAP_DUR end
    if step.kind == "clear" then return CLEAR_DUR end
    if step.kind == "fall" then return FALL_DUR end
    return SETTLE_DUR
end

-- 返回当前帧应绘制的宝石项与 HUD 应显示的分数。
-- 内核状态已推进到最终态，这里只按 steps 回放历史帧。
local function compute_view()
    local st = core.snapshot()
    if not anim then return gems(st.board), st.score end
    local step = anim.steps[anim.idx]
    local t = math.min(1.0, anim.t / step_dur(step))
    local e = smooth(t)
    local list = gems(step.board)
    local function by_key(k)
        for _, g in ipairs(list) do if g.key == k then return g end end
        return nil
    end
    if step.kind == "swap" or step.kind == "reject" then
        local p = t
        if step.kind == "reject" then
            p = (t < 0.5) and (t * 2) or ((1 - t) * 2)
        end
        p = smooth(p)
        local a, b = step.a, step.b
        local xa, ya = cell_xy(a[1], a[2])
        local xb, yb = cell_xy(b[1], b[2])
        local ga, gb = by_key(key(a[1], a[2])), by_key(key(b[1], b[2]))
        if ga then
            ga.x = (xb + CELL / 2) + ((xa + CELL / 2) - (xb + CELL / 2)) * p
            ga.y = (yb + CELL / 2) + ((ya + CELL / 2) - (yb + CELL / 2)) * p
            ga.radius = 23
        end
        if gb then
            gb.x = (xa + CELL / 2) + ((xb + CELL / 2) - (xa + CELL / 2)) * p
            gb.y = (ya + CELL / 2) + ((yb + CELL / 2) - (ya + CELL / 2)) * p
            gb.radius = 23
        end
        return list, anim.base_score
    elseif step.kind == "clear" then
        for _, cell in ipairs(step.cells) do
            local g = by_key(key(cell.r, cell.c))
            if g then
                g.radius = 21 * (1 - e)
                g.alpha = 1 - e
            end
        end
        return list, anim.base_score + (anim.score_shown or 0) + (step.gain or 0) * e
    elseif step.kind == "fall" then
        local moving = {}
        for _, f in ipairs(step.fall or {}) do moving[key(f.to, f.c)] = true end
        local rest = {}
        for _, g in ipairs(list) do
            if not moving[g.key] then rest[#rest + 1] = g end
        end
        for _, f in ipairs(step.fall or {}) do
            local _, y0 = cell_xy(f.from, f.c)
            local x, y1 = cell_xy(f.to, f.c)
            rest[#rest + 1] = {
                key = "fall_" .. f.c .. "_" .. f.to, k = f.k,
                x = x + CELL / 2,
                y = (y0 + CELL / 2) + ((y1 + CELL / 2) - (y0 + CELL / 2)) * e,
                radius = 21, alpha = 1.0,
            }
        end
        return rest, anim.base_score + (anim.score_shown or 0)
    end
    return list, st.score
end

local function advance_anim(dt)
    if not anim then return end
    anim.t = anim.t + dt
    local step = anim.steps[anim.idx]
    while anim.t >= step_dur(step) do
        anim.t = anim.t - step_dur(step)
        if step.kind == "clear" then
            anim.score_shown = (anim.score_shown or 0) + (step.gain or 0)
        end
        anim.idx = anim.idx + 1
        if anim.idx > #anim.steps then
            last_gain = anim.gain or 0
            anim = nil
            return
        end
        step = anim.steps[anim.idx]
    end
end

local function start_swap(r1, c1, r2, c2)
    local steps, gained = core.swap_with_steps(r1, c1, r2, c2)
    if not steps then return end
    local st = core.snapshot()
    anim = {
        steps = steps, idx = 1, t = 0,
        base_score = st.score - (gained or 0),
        score_shown = 0, gain = gained or 0,
    }
    last_gain = 0
    selected = nil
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
        end
    end

    local list, shown_score = compute_view()
    -- 拖拽反馈：起点糖跟随指针（限一格），并高亮目标格。
    if drag and (math.abs(drag.dx) + math.abs(drag.dy) > 2) then
        for _, g in ipairs(list) do
            if g.key == key(drag.r, drag.c) then
                g.x, g.y = g.x + drag.dx, g.y + drag.dy
                g.radius = 23
            end
        end
        local tr, tc
        if math.abs(drag.dx) >= math.abs(drag.dy) then
            tr, tc = drag.r, drag.c + ((drag.dx > 0) and 1 or -1)
        else
            tr, tc = drag.r + ((drag.dy > 0) and 1 or -1), drag.c
        end
        if tr >= 1 and tr <= ROWS and tc >= 1 and tc <= COLS then
            local tx, ty = cell_xy(tr, tc)
            ui.panel("m3_drag_target", tx - 3, ty - 3, CELL + 6, CELL + 6, 1.0, 0.92, 0.35, 1.0)
            ui.layer("m3_drag_target", 3)
        end
    else
        ui.clear("m3_drag_target")
    end

    local next_drawn = {}
    for _, g in ipairs(list) do
        local color = COLORS[g.k] or COLORS[1]
        local gid = "m3_gem_" .. g.key
        local hid = "m3_hi_" .. g.key
        ui.circle(gid, g.x, g.y, g.radius, color[1], color[2], color[3], g.alpha)
        ui.layer(gid, 1)
        ui.circle(hid, g.x - 6, g.y - 6, 5 * (g.radius / 21), 1.0, 1.0, 1.0, 0.55 * g.alpha)
        ui.layer(hid, 2)
        next_drawn[gid], next_drawn[hid] = true, true
    end
    -- 动画帧间消失的糖必须显式移除，否则动态 UI 会留下"幽灵糖"。
    for id in pairs(drawn_gems) do
        if not next_drawn[id] then ui.clear(id) end
    end
    drawn_gems = next_drawn

    if selected then
        local x, y = cell_xy(selected[1], selected[2])
        ui.panel("m3_sel", x - 3, y - 3, CELL + 6, CELL + 6, 1.0, 0.92, 0.35, 1.0)
        ui.layer("m3_sel", 4)
    else
        ui.clear("m3_sel")
    end

    ui.text_at("m3_title", 640, 34, "STAR CANDY MATCH3", 1.4, 34, "center")
    ui.layer("m3_title", 6)
    local status = "DRAG TO SWAP - MATCH 3 TO REACH 1000"
    if st.phase == "won" then status = "YOU WIN! PRESS R TO RESTART"
    elseif st.phase == "lost" then status = "TIME UP! PRESS R TO RESTART" end
    ui.text_at("m3_status", 640, 82, status, 1.0, 20, "center")
    ui.layer("m3_status", 6)

    ui.text_at("m3_score", 60, 112,
        string.format("SCORE %d / %d", math.floor(shown_score), st.target), 1.0, 22, "left")
    ui.layer("m3_score", 6)
    ui.text_at("m3_time", 1220, 112,
        string.format("TIME %d", math.ceil(st.time_left)), 1.0, 22, "right")
    ui.layer("m3_time", 6)
    ui.bar("m3_progress", 60, 144, 1160, 8,
        math.min(1.0, shown_score / st.target), 0.36, 0.86, 0.56)
    ui.layer("m3_progress", 5)
    ui.text_at("m3_combo", 640, 686,
        string.format("COMBO x%d   GAIN +%d   MOVES %d", st.combo, last_gain, st.moves),
        1.0, 18, "center")
    ui.layer("m3_combo", 6)
    ui.anchor("m3_combo", 0.5, 1.0, 0, -18)
end

local function drag_vector(pos)
    local dx, dy = (pos[1] or drag.sx) - drag.sx, (pos[2] or drag.sy) - drag.sy
    local m = math.max(math.abs(dx), math.abs(dy))
    if m > PITCH then dx, dy = dx * PITCH / m, dy * PITCH / m end
    if math.abs(dx) >= math.abs(dy) then dy = 0 else dx = 0 end
    return dx, dy
end

local function handle_input()
    if input.just_pressed("r") then
        core.reset()
        anim, drag, selected = nil, nil, nil
        last_gain = 0
        return
    end
    if anim then return end
    if input.mouse_just_pressed("left") then
        local pos = input.cursor_position()
        local r, c = hit_cell(pos[1] or -1, pos[2] or -1)
        if r then
            drag = { r = r, c = c, sx = pos[1], sy = pos[2], dx = 0, dy = 0 }
        else
            drag, selected = nil, nil
        end
    end
    if drag and input.mouse_is_down("left") then
        drag.dx, drag.dy = drag_vector(input.cursor_position())
    end
    if drag and input.mouse_just_released("left") then
        local dx, dy = drag_vector(input.cursor_position())
        local r2, c2 = nil, nil
        if math.max(math.abs(dx), math.abs(dy)) >= DRAG_THRESHOLD then
            if math.abs(dx) >= math.abs(dy) then
                r2, c2 = drag.r, drag.c + ((dx > 0) and 1 or -1)
            else
                r2, c2 = drag.r + ((dy > 0) and 1 or -1), drag.c
            end
        elseif selected then
            local dr = math.abs(drag.r - selected[1])
            local dc = math.abs(drag.c - selected[2])
            if dr + dc == 1 then
                start_swap(selected[1], selected[2], drag.r, drag.c)
            elseif dr + dc ~= 0 then
                selected = { drag.r, drag.c }
            else
                selected = nil
            end
            drag = nil
            return
        else
            selected = { drag.r, drag.c }
        end
        if r2 and c2 and r2 >= 1 and r2 <= ROWS and c2 >= 1 and c2 <= COLS then
            start_swap(drag.r, drag.c, r2, c2)
        end
        drag = nil
    end
end

function M.on_create()
    core.reset()
    anim, drag, selected = nil, nil, nil
    last_gain = 0
    paint()
end

function M.update()
    handle_input()
    local dt = time.delta() or 0
    advance_anim(dt)
    core.tick(dt)
    paint()
    local st = core.snapshot()
    local phase = anim and anim.steps[anim.idx].kind or "idle"
    return string.format("match3 phase=%s score=%d anim=%s", st.phase, st.score, phase)
end

function M.on_destroy()
    for _, id in ipairs({ "m3_backdrop", "m3_board_frame", "m3_sel", "m3_progress", "m3_drag_target" }) do
        ui.clear(id)
    end
    for r = 1, ROWS do
        for c = 1, COLS do
            local k = key(r, c)
            ui.clear("m3_cell_" .. k)
            ui.clear("m3_gem_" .. k)
            ui.clear("m3_hi_" .. k)
        end
    end
    ui.hide("m3_title")
    ui.hide("m3_status")
    ui.hide("m3_score")
    ui.hide("m3_time")
    ui.hide("m3_combo")
end

return M
