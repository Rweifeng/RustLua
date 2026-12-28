-- 星糖消消乐 · 纯逻辑内核（确定性、无引擎依赖，可被只读 Lua VM 直接自检）
local M = {}

local COLS, ROWS, KINDS = 8, 8, 6
local TARGET_SCORE, ROUND_SECONDS = 1000, 120.0

local rng = 20261228
local board = {}
local score, combo, moves, time_left, phase = 0, 0, 0, ROUND_SECONDS, "playing"

local function next_rand()
    rng = (rng * 48271) % 2147483647
    return rng
end

local function in_bounds(r, c)
    return r >= 1 and r <= ROWS and c >= 1 and c <= COLS
end

local function make_board()
    board = {}
    for r = 1, ROWS do
        board[r] = {}
        for c = 1, COLS do
            local k
            repeat
                k = (next_rand() % KINDS) + 1
                board[r][c] = k
            until not (
                (c >= 3 and board[r][c - 1] == k and board[r][c - 2] == k) or
                (r >= 3 and board[r - 1][c] == k and board[r - 2][c] == k)
            )
        end
    end
end

local function find_matches()
    local marks = {}
    local function mark(r, c)
        marks[r .. "," .. c] = { r = r, c = c }
    end
    for r = 1, ROWS do
        local c = 1
        while c <= COLS do
            local k = board[r][c]
            local e = c
            while e + 1 <= COLS and board[r][e + 1] == k do e = e + 1 end
            if e - c + 1 >= 3 then
                for x = c, e do mark(r, x) end
            end
            c = e + 1
        end
    end
    for c = 1, COLS do
        local r = 1
        while r <= ROWS do
            local k = board[r][c]
            local e = r
            while e + 1 <= ROWS and board[e + 1][c] == k do e = e + 1 end
            if e - r + 1 >= 3 then
                for x = r, e do mark(x, c) end
            end
            r = e + 1
        end
    end
    local list = {}
    for _, cell in pairs(marks) do list[#list + 1] = cell end
    table.sort(list, function(a, b)
        if a.r == b.r then return a.c < b.c end
        return a.r < b.r
    end)
    return list
end

local function copy_board()
    local copy = {}
    for r = 1, ROWS do
        copy[r] = {}
        for c = 1, COLS do copy[r][c] = board[r][c] end
    end
    return copy
end

local function has_valid_move()
    for r = 1, ROWS do
        for c = 1, COLS do
            for _, d in ipairs({ { 0, 1 }, { 1, 0 } }) do
                local nr, nc = r + d[1], c + d[2]
                if nr <= ROWS and nc <= COLS then
                    board[r][c], board[nr][nc] = board[nr][nc], board[r][c]
                    local hit = #find_matches() > 0
                    board[r][c], board[nr][nc] = board[nr][nc], board[r][c]
                    if hit then return true end
                end
            end
        end
    end
    return false
end

-- fall 非空时收集「哪颗糖从哪一行落到哪一行」，供 UI 层做下落插值。
-- from 可以是 <= 0 的行号，表示从棋盘上方掉入的新糖。
local function gravity_and_refill(fall)
    for c = 1, COLS do
        local write = ROWS
        for r = ROWS, 1, -1 do
            if board[r][c] ~= 0 then
                if fall and write ~= r then
                    fall[#fall + 1] = { c = c, from = r, to = write, k = board[r][c] }
                end
                board[write][c] = board[r][c]
                write = write - 1
            end
        end
        for r = write, 1, -1 do
            local k = (next_rand() % KINDS) + 1
            board[r][c] = k
            if fall then
                fall[#fall + 1] = { c = c, from = r - (write + 1), to = r, k = k }
            end
        end
    end
end

-- steps 非空时把每一轮连锁拆成 clear -> fall 两步快照，供 UI 层按时间轴回放。
-- 传 nil（M.swap 的常规路径）时行为与原来逐字节等价，确定性自检不受影响。
local function resolve(steps)
    local chain, gained = 0, 0
    while true do
        local matches = find_matches()
        if #matches == 0 then break end
        chain = chain + 1
        gained = gained + #matches * 10 * chain
        if steps then
            local cells = {}
            for _, cell in ipairs(matches) do cells[#cells + 1] = { r = cell.r, c = cell.c } end
            steps[#steps + 1] = {
                kind = "clear", cells = cells, board = copy_board(),
                chain = chain, gain = #matches * 10 * chain,
            }
        end
        for _, cell in ipairs(matches) do board[cell.r][cell.c] = 0 end
        local fall = steps and {} or nil
        gravity_and_refill(fall)
        if steps then
            steps[#steps + 1] = { kind = "fall", board = copy_board(), fall = fall, chain = chain }
        end
    end
    score = score + gained
    if chain > combo then combo = chain end
    if not has_valid_move() then
        for _ = 1, 64 do
            make_board()
            if #find_matches() == 0 and has_valid_move() then break end
        end
    end
    return gained, chain
end

function M.reset()
    rng = 20261228
    score, combo, moves, time_left, phase = 0, 0, 0, ROUND_SECONDS, "playing"
    make_board()
    if not has_valid_move() then make_board() end
    return M.snapshot()
end

function M.swap(r1, c1, r2, c2)
    if phase ~= "playing" then return false, "ended" end
    if not (in_bounds(r1, c1) and in_bounds(r2, c2)) then return false, "out_of_bounds" end
    if math.abs(r1 - r2) + math.abs(c1 - c2) ~= 1 then return false, "not_adjacent" end
    board[r1][c1], board[r2][c2] = board[r2][c2], board[r1][c1]
    if #find_matches() == 0 then
        board[r1][c1], board[r2][c2] = board[r2][c2], board[r1][c1]
        return false, "no_match"
    end
    moves = moves + 1
    combo = 0
    local gained, chain = resolve()
    combo = chain
    if score >= TARGET_SCORE then phase = "won" end
    return true, gained, chain
end

-- 动画回放用：与 M.swap 同一套规则，额外返回逐步棋盘快照。
-- 内核状态在调用时即推进到最终态，UI 层只是回放历史帧，不影响确定性。
function M.swap_with_steps(r1, c1, r2, c2)
    if phase ~= "playing" then return nil, "ended" end
    if not (in_bounds(r1, c1) and in_bounds(r2, c2)) then return nil, "out_of_bounds" end
    if math.abs(r1 - r2) + math.abs(c1 - c2) ~= 1 then return nil, "not_adjacent" end
    local before = copy_board()
    board[r1][c1], board[r2][c2] = board[r2][c2], board[r1][c1]
    if #find_matches() == 0 then
        board[r1][c1], board[r2][c2] = board[r2][c2], board[r1][c1]
        -- 非法交换：返回单步回弹动画，滑过去再滑回。
        return { { kind = "reject", a = { r1, c1 }, b = { r2, c2 }, board = before } }, 0, 0
    end
    local steps = { { kind = "swap", a = { r1, c1 }, b = { r2, c2 }, board = copy_board() } }
    moves = moves + 1
    combo = 0
    local gained, chain = resolve(steps)
    combo = chain
    steps[#steps + 1] = { kind = "settle", board = copy_board(), gained = gained, chain = chain }
    if score >= TARGET_SCORE then phase = "won" end
    return steps, gained, chain
end

function M.tick(dt)
    if type(dt) ~= "number" or dt ~= dt or dt <= 0 then return phase end
    if phase == "playing" then
        time_left = time_left - dt
        if time_left <= 0 then
            time_left = 0
            phase = "lost"
        end
    end
    return phase
end

function M.snapshot()
    local copy = {}
    for r = 1, ROWS do
        copy[r] = {}
        for c = 1, COLS do copy[r][c] = board[r][c] end
    end
    return {
        board = copy, cols = COLS, rows = ROWS,
        score = score, target = TARGET_SCORE, combo = combo,
        moves = moves, time_left = time_left, phase = phase,
    }
end

-- 测试钩子：注入确定性棋盘，供只读 Lua VM 的自检使用。
function M._set_for_test(rows)
    board = {}
    for r = 1, ROWS do
        board[r] = {}
        for c = 1, COLS do board[r][c] = rows[r][c] end
    end
end

function M._find_matches_for_test() return find_matches() end
function M._has_valid_move_for_test() return has_valid_move() end
function M._seed_for_test(n) rng = n end

function M.self_test()
    local checks, failed = 0, 0
    local failures = {}
    local function check(cond, name)
        checks = checks + 1
        if not cond then
            failed = failed + 1
            failures[#failures + 1] = name
        end
    end

    local st = M.reset()
    local clean = true
    for r = 1, ROWS do
        for c = 1, COLS do
            local k = st.board[r][c]
            if type(k) ~= "number" or k < 1 or k > KINDS then clean = false end
        end
    end
    check(clean, "board_complete")
    check(#find_matches() == 0, "no_initial_matches")
    check(has_valid_move(), "has_initial_move")

    -- 三连检测：第一行 1,1,1 恰好命中 3 格。
    local rows = {}
    for r = 1, ROWS do
        rows[r] = {}
        for c = 1, COLS do rows[r][c] = ((r * 2 + c * 3) % KINDS) + 1 end
    end
    rows[1] = { 1, 1, 1, 4, 5, 6, 2, 3 }
    M._set_for_test(rows)
    local matches = find_matches()
    local only_first_row = #matches == 3
    for _, cell in ipairs(matches) do
        if cell.r ~= 1 or cell.c < 1 or cell.c > 3 then only_first_row = false end
    end
    check(only_first_row, "horizontal_three_in_a_row")

    -- 相邻交换：交换 (1,3) 与 (2,3) 构造第一行四连。
    rows[1] = { 1, 1, 2, 1, 4, 5, 6, 3 }
    rows[2] = { 6, 3, 1, 3, 6, 3, 6, 3 }
    M._set_for_test(rows)
    check(#find_matches() == 0, "swap_fixture_clean")
    check(select(1, M.swap(1, 3, 2, 3)), "swap_creates_match")
    check(score > 0, "swap_scores")
    local after = M.snapshot()
    local full, settled = true, true
    for r = 1, ROWS do
        for c = 1, COLS do
            local k = after.board[r][c]
            if type(k) ~= "number" or k < 1 or k > KINDS then full = false end
        end
    end
    settled = (#find_matches() == 0) and has_valid_move()
    check(full, "board_refilled")
    check(settled, "board_settled")

    -- 非相邻交换必须拒绝且不改分数。
    local before = score
    local ok, reason = M.swap(1, 1, 3, 2)
    check((not ok) and reason == "not_adjacent" and score == before, "reject_non_adjacent")

    -- 20 次合法交换：分数单调不减，棋盘始终完整且无残留三连。
    M.reset()
    local last_score = score
    for _ = 1, 20 do
        local moved = false
        for r = 1, ROWS do
            for c = 1, COLS do
                if not moved then
                    for _, d in ipairs({ { 0, 1 }, { 1, 0 } }) do
                        local nr, nc = r + d[1], c + d[2]
                        if nr <= ROWS and nc <= COLS then
                            local snapshot = M.snapshot().board
                            local ok_swap, gained = M.swap(r, c, nr, nc)
                            if ok_swap then
                                moved = true
                                check(gained > 0 and score >= last_score, "swap_gain_monotonic")
                                last_score = score
                                check(#find_matches() == 0 and has_valid_move(), "post_swap_settled")
                                break
                            end
                            -- 恢复被试探交换的棋子（swap 无匹配时已自动回滚）。
                            M._set_for_test(snapshot)
                        end
                    end
                end
            end
        end
        check(moved, "found_legal_move")
    end

    -- 计时结束判负，重开回到 playing。
    M.reset()
    M.tick(999)
    check(M.snapshot().phase == "lost", "timeout_loses")
    M.reset()
    check(M.snapshot().phase == "playing", "reset_restores_playing")

    if failed > 0 then
        return string.format("FAIL checks=%d failed=%d names=%s", checks, failed, table.concat(failures, ","))
    end
    return string.format("ok checks=%d failed=0 score=%d", checks, score)
end

return M
