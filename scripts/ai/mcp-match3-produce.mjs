#!/usr/bin/env node
/**
 * 主线二「AI 驱动编辑器 0→1 内容生产」可证伪探针：无人值守产出《星糖消消乐》。
 *
 * 全过程不直接写目标工程的游戏文件（场景 / Lua / UI 预设），只经真实编辑器进程的
 * MCP stdio JSON-RPC 工具面完成；引擎侧通过显式工作区授权（白名单 + 审计日志）
 * 放行 T2/T3，默认 STRICT 安全策略不受影响。
 * `--full-access` 用 `allowed_tools: ["*"]` 显式开启最高操作权限档（全部 T1/T2/T3 写工具），
 * 仍要求授权文件、工程根绑定、路径边界与全量审计，不默认放行确认门。
 *
 * 用法：
 *   node scripts/ai/mcp-match3-produce.mjs [--project examples/match3] [--reset] [--report <path>] [--full-access]
 *
 * 前置：engine/ 下 `cargo build -p editor` 已产出 target/debug/editor.exe。
 */
import { spawn, spawnSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const here = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = path.resolve(here, '..', '..');

function parseArgs(argv) {
  const out = { project: 'examples/match3', reset: false };
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === '--reset') out.reset = true;
    else if (arg === '--full-access') out.fullAccess = true;
    else if (arg === '--scripts-only') out.scriptsOnly = true;
    else if (arg === '--project') out.project = argv[++i];
    else if (arg === '--editor') out.editor = argv[++i];
    else if (arg === '--report') out.report = argv[++i];
    else if (arg === '--help' || arg === '-h') out.help = true;
    else throw new Error(`未知参数：${arg}`);
  }
  return out;
}

const args = parseArgs(process.argv.slice(2));
if (args.help) {
  console.log('用法：node scripts/ai/mcp-match3-produce.mjs [--project <dir>] [--editor <exe>] [--reset] [--report <file>] [--full-access] [--scripts-only]');
  process.exit(0);
}

const project = path.resolve(repoRoot, args.project);
const editor = path.resolve(repoRoot, args.editor ?? path.join('engine', 'target', 'debug', 'editor.exe'));
const reportPath = args.report
  ? path.resolve(repoRoot, args.report)
  : path.join(repoRoot, 'artifacts', 'reports', 'mcp-match3-produce.json');
const grantPath = path.join(
  repoRoot, 'artifacts', 'ai',
  args.fullAccess ? 'match3-full-access.grant.json' : 'match3-unattended.grant.json',
);

if (!fs.existsSync(editor)) {
  console.error(`editor.exe 不存在：${editor}（先 cargo build -p editor）`);
  process.exit(2);
}
if (!project.replace(/\\/g, '/').startsWith(repoRoot.replace(/\\/g, '/') + '/examples/')) {
  console.error(`目标工程必须在 examples/ 下：${project}`);
  process.exit(2);
}

// ---------------------------------------------------------------------------
// 授权文件：显式白名单 + 工程根绑定 + 过期时间；默认关闭，不影响交互编辑。
// ---------------------------------------------------------------------------
// 普通档只列 T2/T3：T1 由显式 `RUSTLUA_EDITOR_AI_AUTO_T1=1` 放行，
// 两类写动作都落进同一份审计日志。
// `--full-access` 档用 `["*"]` 放行工具面全部 T1/T2/T3 写工具（最高操作权限），
// 仍要求授权文件显式存在、绑定工程根、走全量审计，且不放宽路径范围。
const ALLOWED_TOOLS = [
  'new_scene', 'open_scene', 'save_scene_as', 'write_lua_script',
];
const ALL_TOOLS = ['*'];

function writeGrant() {
  fs.mkdirSync(path.dirname(grantPath), { recursive: true });
  const grant = {
    version: 1,
    workspace_root: project,
    purpose: args.fullAccess
      ? 'M92-14 match3 full-access unattended 0-to-1 production'
      : 'M92-14 match3 unattended 0-to-1 production',
    allowed_tools: args.fullAccess ? ALL_TOOLS : ALLOWED_TOOLS,
    expires_at: args.fullAccess ? null : Math.floor(Date.now() / 1000) + 3600,
  };
  fs.writeFileSync(grantPath, JSON.stringify(grant, null, 2) + '\n', 'utf8');
  return grant;
}

// ---------------------------------------------------------------------------
// AI 生产的游戏内容（仅经 write_lua_script / ui_create_preset 落盘）
// ---------------------------------------------------------------------------
const CORE_LUA = String.raw`-- 星糖消消乐 · 纯逻辑内核（确定性、无引擎依赖，可被只读 Lua VM 直接自检）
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
`;

const GAME_LUA = String.raw`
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
`;

const MAIN_LUA = String.raw`-- 《星糖消消乐》工程入口：由引擎回调驱动纯逻辑内核与动态 UI 胶水。
local core = require("match3_core")
local game = require("match3_game")

function on_create()
    game.on_create()
end

function update()
    return game.update()
end

function on_destroy()
    game.on_destroy()
end

-- 无头自检入口：读回内核确定性行为。
function __match3_self_test()
    return core.self_test()
end
`;

const HELP_SPEC = {
  spec_version: 1,
  document: {
    kind: 'widget',
    name: 'match3_help',
    canvas: { reference: [1280, 720], scale_mode: 'fit_both', safe_area: true },
  },
  tokens: {
    'color.surface': '#141c2e',
    'color.ink': '#f2ead6',
    'color.accent': '#f0b53c',
  },
  styles: {
    panel: { base: { bg: '@color.surface', radius: 12, padding: [20, 20, 20, 20] } },
    title: { base: { color: '@color.accent', font_size: 28 } },
    body: { base: { color: '@color.ink', font_size: 18 } },
    button: { base: { bg: '@color.accent', radius: 8, padding: [8, 16, 8, 16] } },
  },
  root: {
    key: 'root',
    type: 'panel',
    style: 'panel',
    layout: { anchor: 'center', size: [560, 300] },
    children: [
      { key: 'title', type: 'text', text: 'STAR CANDY MATCH3', style: 'title',
        layout: { anchor: 'top_center', position: [0, 24], size: [420, 40] } },
      { key: 'rules', type: 'text', text: 'Click two adjacent gems to swap. Match 3 or more to score.',
        style: 'body', layout: { anchor: 'top_center', position: [0, 82], size: [500, 56] } },
      { key: 'goal', type: 'text', text: 'Reach 1000 points before time runs out. Press R to restart.',
        style: 'body', layout: { anchor: 'top_center', position: [0, 140], size: [500, 56] } },
      { key: 'ok', type: 'button', text: 'OK', style: 'button',
        layout: { anchor: 'bottom_center', position: [0, -20], size: [160, 44] } },
    ],
  },
  assets: [],
  bindings: [],
};

// ---------------------------------------------------------------------------
// MCP stdio 客户端
// ---------------------------------------------------------------------------
function startMcp(cwd, extraEnv = {}) {
  const child = spawn(editor, ['--project', project, '--mcp-stdio'], {
    cwd,
    env: {
      ...process.env,
      // 最高权限档下 T1 也由授权文件放行，不依赖 AUTO_T1 开关。
      ...(args.fullAccess
        ? { RUSTLUA_EDITOR_AI_AUTO_T1: '0' }
        : { RUSTLUA_EDITOR_AI_AUTO_T1: '1' }),
      ...extraEnv,
    },
    stdio: ['pipe', 'pipe', 'pipe'],
  });
  let buffer = '';
  let nextId = 1;
  const pending = new Map();
  let stderr = '';
  child.stderr.on('data', (chunk) => {
    stderr += chunk.toString();
  });
  child.stdout.on('data', (chunk) => {
    buffer += chunk.toString();
    let index;
    while ((index = buffer.indexOf('\n')) >= 0) {
      const line = buffer.slice(0, index).trim();
      buffer = buffer.slice(index + 1);
      if (!line) continue;
      try {
        const message = JSON.parse(line);
        if (message.id && pending.has(message.id)) {
          pending.get(message.id)(message);
          pending.delete(message.id);
        }
      } catch {
        // stdout 只走协议帧；忽略非协议行。
      }
    }
  });
  function call(method, params, timeoutMs = 60_000) {
    const id = nextId++;
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => {
        pending.delete(id);
        reject(new Error(`MCP 超时：${method}（stderr=${stderr.slice(-400)}）`));
      }, timeoutMs);
      pending.set(id, (message) => {
        clearTimeout(timer);
        resolve(message);
      });
      child.stdin.write(`${JSON.stringify({ jsonrpc: '2.0', id, method, params })}\n`);
    });
  }
  function stop() {
    try { child.stdin.end(); } catch { /* ignore */ }
    child.kill();
  }
  return { child, call, stop, stderr: () => stderr };
}

function toolText(result) {
  return (result?.content ?? []).map((block) => block.text ?? '').join(' ').trim();
}

function assert(condition, message) {
  if (!condition) throw new Error(`断言失败：${message}`);
}

// ---------------------------------------------------------------------------
// 流程编排
// ---------------------------------------------------------------------------
const stats = {
  resources_read: 0,
  tools_call: 0,
  tools_ok: 0,
  expected_rejections: 0,
  phases: {},
  evidence: {},
};
const log = (text) => console.log(`[match3] ${text}`);

async function main() {
  const grant = writeGrant();

  // 只清理本流程自己生成的已知文件，不递归删除目录。
  if (args.reset) {
    for (const rel of [
      'project.toml',
      'scenes/match3.scene',
      'scripts/match3_core.lua',
      'scripts/match3_game.lua',
      'scripts/main.lua',
      'scripts/hallucinated.lua',
      'ui/match3_help.ui.json',
      'assets/fonts/NotoSansSC-VF.ttf',
      'artifacts/ai-unattended-audit.jsonl',
    ]) {
      const target = path.join(project, rel);
      if (fs.existsSync(target)) fs.unlinkSync(target);
    }
  }
  fs.mkdirSync(project, { recursive: true });
  for (const dir of ['scripts', 'scenes', 'ui', 'assets/fonts']) {
    fs.mkdirSync(path.join(project, dir), { recursive: true });
  }
  // 工程脚手架（仅此两类非 MCP 写入，均属工程声明/共享资源，不含游戏内容）：
  // ① project.toml 骨架；② 发布链要求的共享 CJK 子集字体（MCP 工具面暂无字体导入 tool，回流主线一）。
  const fontSource = path.join(repoRoot, 'examples', 'game_api', 'assets', 'fonts', 'NotoSansSC-VF.ttf');
  const fontTarget = path.join(project, 'assets', 'fonts', 'NotoSansSC-VF.ttf');
  if (!fs.existsSync(fontTarget)) fs.copyFileSync(fontSource, fontTarget);
  // 启动场景与主脚本在 MCP 内容落盘后由工程清单收口步骤追加。
  const skeleton = [
    '[project]',
    'name = "match3"',
    'version = "0.1.0"',
    'engine = "RustLua"',
    'window_width = 1280',
    'window_height = 720',
    '',
  ].join('\n');
  // 迭代模式不能覆盖已有工程清单（main_script / startup_scene 由 0→1 收口步骤写入）。
  if (!args.scriptsOnly) {
    fs.writeFileSync(path.join(project, 'project.toml'), skeleton, 'utf8');
    log(`空工程就绪：${project}`);
  } else {
    log(`迭代既有工程：${project}`);
  }

  const mcp = startMcp(path.join(repoRoot, 'engine'), {
    RUSTLUA_EDITOR_AI_UNATTENDED_GRANT: grantPath,
  });

  async function call(method, params, timeoutMs) {
    const response = await mcp.call(method, params, timeoutMs);
    if (response.error) throw new Error(`JSON-RPC ${method} 错误：${JSON.stringify(response.error)}`);
    return response.result;
  }
  async function tool(name, arguments_ = {}, expectedError = false) {
    stats.tools_call += 1;
    const result = await call('tools/call', { name, arguments: arguments_ });
    if (result.isError) {
      if (expectedError) {
        stats.expected_rejections += 1;
        return { error: toolText(result), raw: result };
      }
      throw new Error(`tool ${name} 失败：${toolText(result)}`);
    }
    stats.tools_ok += 1;
    // 'any' 用于档位相关的实调：成功与宿主级错误都算「已到达工具面」，由调用方另行判读。
    assert(!expectedError || expectedError === 'any', `预期被拒绝的 tool ${name} 竟然成功了`);
    return result;
  }
  async function resource(uri) {
    const result = await call('resources/read', { uri });
    stats.resources_read += 1;
    const text = result?.contents?.[0]?.text ?? '';
    assert(text.length > 100, `资源 ${uri} 内容为空`);
    return text;
  }
  const structured = (result) => result.structuredContent ?? {};

  // 迭代模式：不重建工程，只经 MCP 工具面更新既有 Lua 内容并复核。
  // 验证「AI 驱动编辑器不仅能 0→1，还能在同一工程上迭代玩法与表现」。
  if (args.scriptsOnly) {
    try {
      const init = await call('initialize', {
        protocolVersion: '2024-11-05',
        capabilities: {},
        clientInfo: { name: 'rustlua-match3-iterator', version: '1' },
      });
      assert(String(init.instructions ?? '').includes('rustlua://'), 'initialize.instructions 指向资源');
      const toolList = await call('tools/list', {});
      const surface = JSON.parse(fs.readFileSync(
        path.join(repoRoot, 'engine', 'crates', 'rustlua-editor-ai', 'ai_tool_surface.json'), 'utf8'));
      assert(
        JSON.stringify((toolList.tools ?? []).map((t) => t.name).sort())
          === JSON.stringify(surface.tools.map((t) => t.name).sort()),
        'MCP tool 面与 ai_tool_surface.json 不一致',
      );
      for (const [file, code] of [
        ['scripts/match3_core.lua', CORE_LUA],
        ['scripts/match3_game.lua', GAME_LUA],
      ]) {
        const result = structured(await tool('write_lua_script', { path: file, code }));
        assert(result.result === 'written', `迭代写入 ${file}`);
        assert(fs.existsSync(path.join(project, file)), `${file} 落盘`);
      }
      const coreSource = fs.readFileSync(path.join(project, 'scripts', 'match3_core.lua'), 'utf8');
      const coreLoad = await tool('eval_lua_readonly', {
        expression: `(function(src) local f = load(src); assert(f, 'load failed'); return f() end)(${JSON.stringify(coreSource)}).self_test()`,
      });
      const selfTest = coreLoad.structuredContent;
      assert(typeof selfTest === 'string' && selfTest.startsWith('ok '), `内核自检失败：${selfTest}`);
      assert(coreSource.includes('swap_with_steps'), '内核具备步骤回放接口');
      const gameSource = fs.readFileSync(path.join(project, 'scripts', 'match3_game.lua'), 'utf8');
      assert(
        gameSource.includes('mouse_just_released') && gameSource.includes('advance_anim'),
        'UI 具备拖动与动画时间轴',
      );
      // 动画状态机确定性自检：只读 VM 里 stub ui/input/time，模拟一次拖动并回放动画帧，
      // 断言确实经历了 swap -> clear -> fall -> settle，且内核分数增长。
      const gameSourceForProbe = fs.readFileSync(path.join(project, 'scripts', 'match3_game.lua'), 'utf8');
      const animProbeExpression = `(function(coreSrc, gameSrc)
  local core = load(coreSrc)()
  local uiCalls = 0
  local ui = setmetatable({}, { __index = function()
      return function() uiCalls = uiCalls + 1 end
  end})
  local mouse = { down = false, pressed = false, released = false, pos = {0, 0} }
  local input = {
      just_pressed = function() return false end,
      cursor_position = function() return mouse.pos end,
      mouse_just_pressed = function() return mouse.pressed end,
      mouse_is_down = function() return mouse.down end,
      mouse_just_released = function() return mouse.released end,
  }
  local time = { delta = function() return 0.05 end }
  local env = {
      require = function() return core end, ui = ui, input = input, time = time,
      math = math, string = string, table = table, ipairs = ipairs, pairs = pairs,
      type = type, tostring = tostring, tonumber = tonumber, select = select,
      assert = assert, error = error, pcall = pcall, setmetatable = setmetatable,
  }
  local f = load(gameSrc, "game", "t", env)
  assert(f, "load game failed")
  local game = f()
  game.on_create()
  local rows = {}
  for r = 1, 8 do rows[r] = {} for c = 1, 8 do rows[r][c] = ((r * 2 + c * 3) % 6) + 1 end end
  rows[1] = {1, 1, 2, 1, 4, 5, 6, 3}
  rows[2] = {6, 3, 1, 3, 6, 3, 6, 3}
  core._set_for_test(rows)
  local cx = 402 + 2 * 60 + 55 / 2
  local cy = 172 + 55 / 2
  mouse.pos = {cx, cy}; mouse.pressed = true; mouse.down = true
  game.update()
  mouse.pressed = false; mouse.pos = {cx, cy + 60}
  game.update()
  mouse.down = false; mouse.released = true
  local phases = {}
  local function record(ret)
      local p = string.match(ret, "anim=([%a]+)")
      if p and phases[#phases] ~= p then phases[#phases + 1] = p end
  end
  record(game.update())
  mouse.released = false
  for i = 1, 60 do record(game.update()) end
  return table.concat(phases, ">") .. string.format(" | score=%d ui_calls=%d", core.snapshot().score, uiCalls)
end)(${JSON.stringify(coreSource)}, ${JSON.stringify(gameSourceForProbe)})`;
      const animProbe = (await tool('eval_lua_readonly', { expression: animProbeExpression })).structuredContent;
      assert(typeof animProbe === 'string', `动画探针返回异常：${JSON.stringify(animProbe)}`);
      for (const phase of ['swap', 'clear', 'fall', 'settle']) {
        assert(animProbe.includes(phase), `动画阶段缺少 ${phase}：${animProbe}`);
      }
      assert(/score=([1-9]\d*)/.test(animProbe), `拖动交换后分数未增长：${animProbe}`);
      stats.evidence.anim_probe = animProbe;
      stats.evidence.core_self_test = selfTest;
      stats.phases.lua = 'ok';
      log(`迭代写入完成：${selfTest}`);
      log(`动画状态机回放：${animProbe}`);
    } finally {
      mcp.stop();
    }
    const report = {
      project: path.relative(repoRoot, project).replace(/\\/g, '/'),
      grant: path.relative(repoRoot, grantPath).replace(/\\/g, '/'),
      mode: 'iterate_existing_game',
      stats,
      result: 'MCP_MATCH3_ITERATE_OK',
    };
    fs.mkdirSync(path.dirname(reportPath), { recursive: true });
    fs.writeFileSync(reportPath, JSON.stringify(report, null, 2) + '\n', 'utf8');
    console.log(`MCP_MATCH3_ITERATE_OK report=${path.relative(repoRoot, reportPath).replace(/\\/g, '/')} tools=${stats.tools_ok}/${stats.tools_call}`);
    return;
  }

  try {
    // ① 契约读取：一切从 resources 与只读工具开始，不猜签名。
    const init = await call('initialize', {
      protocolVersion: '2024-11-05',
      capabilities: {},
      clientInfo: { name: 'rustlua-match3-producer', version: '1' },
    });
    assert(String(init.instructions ?? '').includes('rustlua://'), 'initialize.instructions 指向资源');
    const toolList = await call('tools/list', {});
    const surface = JSON.parse(fs.readFileSync(
      path.join(repoRoot, 'engine', 'crates', 'rustlua-editor-ai', 'ai_tool_surface.json'), 'utf8'));
    const actual = (toolList.tools ?? []).map((t) => t.name).sort();
    const baseline = surface.tools.map((t) => t.name).sort();
    assert(JSON.stringify(actual) === JSON.stringify(baseline), 'MCP tool 面与 ai_tool_surface.json 不一致');

    for (const uri of [
      'rustlua://scene/schema',
      'rustlua://lua-api/surface',
      'rustlua://components',
      'rustlua://ui/guide',
      'rustlua://project/config',
      'rustlua://lua-api/docs',
    ]) await resource(uri);

    const config = structured(await tool('get_project_config'));
    assert(String(config.project_toml ?? '').includes('name = "match3"'), '工程配置读取正确');
    const catalog = structured(await tool('list_components'));
    for (const required of ['Transform', 'Text', 'Sprite']) {
      assert((catalog.names ?? []).includes(required), `组件目录含 ${required}`);
    }
    const transformSchema = structured(await tool('get_inspector_schema', { component: 'Transform' }));
    assert(transformSchema.components?.[0]?.fields?.[0]?.name === 'position', 'Transform schema 可读');
    const apiSurface = structured(await tool('list_lua_api'));
    assert((apiSurface.tables ?? []).some((t) => t.name === 'ui'), 'Lua API 面含 ui');
    const apiDoc = structured(await tool('get_lua_api', { module: 'ui', function: 'text_at' }));
    assert((apiDoc.docs ?? '').length > 10, 'UI API 文档可读');
    assert((await tool('eval_lua_readonly', { expression: '1 + 2' })).structuredContent === 3, '只读 Lua VM 可用');
    const noScene = await tool('get_scene_tree', {}, true);
    assert(noScene.error.includes('当前没有打开的场景'), '必须从空场景起步');
    stats.phases.contract = 'ok';
    log('① 契约读取完成（6 resources + 8 read tools，空场景状态已核实）');

    // ② 安全网关反例：普通档下白名单外 T3 被拒；越界路径与幻觉 API 两档都必须拒绝且不落盘。
    if (args.fullAccess) {
      // 最高权限档下 T3 不再被确认门拦截；不主动触发 open_project 的异步工程切换，
      // 改由末尾 set_play_state 的实调验证「确认门确实已放行」。
      const emptyFull = await tool('get_scene_tree', {}, true);
      assert(emptyFull.error.includes('当前没有打开的场景'), '最高权限档仍须从空场景起步');
    } else {
      const deniedT3 = await tool('open_project', { path: project }, true);
      assert(
        deniedT3.error.includes('需要编辑器内确认') || deniedT3.error.includes('排队等待人工批准'),
        `白名单外 T3 必须被确认网关挡住：${deniedT3.error}`,
      );
      const stillEmpty = await tool('get_scene_tree', {}, true);
      assert(stillEmpty.error.includes('当前没有打开的场景'), '确认网关拦截后场景不得改动');
    }
    const deniedPath = await tool('write_lua_script', {
      path: '../escape.lua', code: 'return 1\n',
    }, true);
    assert(
      deniedPath.error.includes('路径回溯') || deniedPath.error.includes('工程内相对路径'),
      `越界路径必须拒绝：${deniedPath.error}`,
    );
    const deniedApi = await tool('write_lua_script', {
      path: 'scripts/hallucinated.lua', code: 'entity.fly_to_moon(1)\n',
    }, true);
    assert(deniedApi.error.includes('Lua API 校验失败'), '幻觉 Lua API 必须被拦');
    assert(!fs.existsSync(path.join(project, 'scripts', 'hallucinated.lua')), '幻觉脚本不得落盘');
    stats.phases.gate = 'ok';
    log(args.fullAccess
      ? '② 最高权限档边界通过（越界路径 / 幻觉 API 仍拒绝，确认门不再拦截写工具）'
      : '② 安全网关反例通过（白名单外 T3 / 越界路径 / 幻觉 API 全部拒绝）');

    // ③ 场景与实体装配：仅经 MCP 建场景、实体、组件与字段。
    await tool('new_scene', { name: 'match3' });
    const root = structured(await tool('create_entity', { name: 'BoardRoot' })).new_entities[0];
    const hud = structured(await tool('create_entity', { name: 'HudRoot' })).new_entities[0];
    const title = structured(await tool('create_entity', { name: 'TitleText', parent: hud })).new_entities[0];
    const score = structured(await tool('create_entity', { name: 'ScoreText', parent: hud })).new_entities[0];
    const timer = structured(await tool('create_entity', { name: 'TimerText', parent: hud })).new_entities[0];
    const hint = structured(await tool('create_entity', { name: 'HintText', parent: hud })).new_entities[0];
    const gems = [];
    for (let kind = 1; kind <= 6; kind += 1) {
      const id = structured(await tool('create_entity', { name: `GemLegend_${kind}`, parent: root })).new_entities[0];
      gems.push(id);
    }
    for (const id of [root, hud, title, score, timer, hint, ...gems]) {
      await tool('add_component', { entity: id, component: 'Transform' });
    }
    await tool('set_component_fields', {
      entities: [title], component: 'Transform', fields: { position: '640,34,0' },
    });
    await tool('set_component_fields', {
      entities: [score], component: 'Transform', fields: { position: '60,112,0' },
    });
    await tool('set_component_fields', {
      entities: [timer], component: 'Transform', fields: { position: '1220,112,0' },
    });
    await tool('set_component_fields', {
      entities: [hint], component: 'Transform', fields: { position: '640,686,0' },
    });
    for (let i = 0; i < gems.length; i += 1) {
      await tool('set_component_fields', {
        entities: [gems[i]], component: 'Transform',
        fields: { position: `${420 + i * 70},658,0` },
      });
    }
    for (const [id, text] of [
      [title, 'STAR CANDY MATCH3'],
      [score, 'SCORE 0 / 1000'],
      [timer, 'TIME 120'],
      [hint, 'CLICK ADJACENT GEMS TO SWAP / R TO RESTART'],
    ]) {
      await tool('add_component', { entity: id, component: 'Text' });
      await tool('set_component_fields', { entities: [id], component: 'Text', fields: { text } });
    }
    await tool('select_entity', { id: title });
    await tool('rename_entity', { entity: title, name: 'Match3Title' });
    const builtTree = structured(await tool('get_scene_tree'));
    assert(builtTree.entities.length === 2, '场景根为 BoardRoot + HudRoot');
    assert(builtTree.entities[1].children.length === 4, 'HudRoot 下 4 个文本实体');
    assert(builtTree.entities[0].children.length === 6, 'BoardRoot 下 6 个宝石图例实体');
    // 撤销/重做往返：在首次落盘前验证，避免撞上「不覆盖已有文件」保护。
    await tool('undo');
    await tool('redo');
    await tool('save_scene_as', { path: 'scenes/match3.scene' });
    assert(fs.existsSync(path.join(project, 'scenes', 'match3.scene')), '场景落盘');
    stats.phases.scene = 'ok';
    log(`③ 场景装配完成（12 实体、Transform/Text 组件、scenes/match3.scene 落盘）`);

    // ④ Lua 玩法生产：经 write_lua_script（语法 + API 面校验）写入三个模块。
    for (const [file, code] of [
      ['scripts/match3_core.lua', CORE_LUA],
      ['scripts/match3_game.lua', GAME_LUA],
      ['scripts/main.lua', MAIN_LUA],
    ]) {
      const result = structured(await tool('write_lua_script', { path: file, code }));
      assert(result.result === 'written', `写入 ${file}`);
      assert(fs.existsSync(path.join(project, file)), `${file} 落盘`);
    }
    // 经 MCP 只读 Lua VM 执行**落盘后的**内核源码并跑自检。
    const coreSource = fs.readFileSync(path.join(project, 'scripts', 'match3_core.lua'), 'utf8');
    // eval_lua_readonly 用 eval_json 求值表达式，读回的是落盘后的源码。
    const coreLoad = await tool('eval_lua_readonly', {
      expression: `(function(src) local f = load(src); assert(f, 'load failed'); return f() end)(${JSON.stringify(coreSource)}).self_test()`,
    });
    const selfTest = coreLoad.structuredContent;
    assert(typeof selfTest === 'string' && selfTest.startsWith('ok '), `内核自检失败：${selfTest}`);
    stats.evidence.core_self_test = selfTest;
    stats.phases.lua = 'ok';
    log(`④ Lua 玩法落盘并通过只读 VM 自检：${selfTest}`);

    // ⑤ UI 预设：validate → preview → create → export 往返。
    const validation = structured(await tool('ui_validate_spec', { spec: HELP_SPEC }));
    assert((validation.errors ?? []).length === 0, `UiSpec 校验 0 error：${JSON.stringify(validation.errors)}`);
    const preview = await tool('ui_preview_spec', { spec: HELP_SPEC, width: 320, height: 180 });
    assert((preview.content ?? []).some((b) => b.type === 'image'), 'UI 预览返回 PNG');
    const created = structured(await tool('ui_create_preset', {
      document: 'ui/match3_help.ui.json', spec: HELP_SPEC, preview: false,
    }));
    assert(created.revision > 0, 'UI 预设带 revision');
    const exported = structured(await tool('ui_export_spec', { document: 'ui/match3_help.ui.json' }));
    assert(String(exported.revision) === String(created.revision), 'UI spec 往返 revision 一致');
    stats.evidence.ui_revision = created.revision;
    stats.phases.ui = 'ok';
    log(`⑤ UI 预设完成（revision=${created.revision}）`);

    // ⑥ 保存往返（同一进程内，重开逐字段比对）。
    const treeBefore = structured(await tool('get_scene_tree'));
    await tool('open_scene', { path: 'scenes/match3.scene' });
    const treeAfter = structured(await tool('get_scene_tree'));
    assert(JSON.stringify(treeBefore) === JSON.stringify(treeAfter), '重开场景树逐字段一致');
    stats.phases.roundtrip = 'ok';
    log('⑥ 撤销/重做与重开场景树保真');

    // 最高权限档：T3 set_play_state 必须真正到达宿主（不再排队等人工批准）；
    // 无 GPU/真实窗口时宿主仍会返回 StartFailed，这不冒充「Play 通过」。
    const play = await tool('set_play_state', { action: 'start' }, args.fullAccess ? 'any' : true);
    if (args.fullAccess) {
      assert(
        !/确认|排队等待人工批准|QueuedForConfirmation|NeedsConfirmation/.test(play.error ?? ''),
        `最高权限档下 T3 不得再被确认门拦截：${play.error}`,
      );
      stats.evidence.play_attempt = play.error
        ? `full_access_reached_host: ${play.error}`
        : 'full_access_executed: set_play_state 已执行（无头通道不产出 GPU 像素证据）';
    } else {
      stats.evidence.play_attempt = play.error;
    }
    log(`Play 边界读数：${stats.evidence.play_attempt}`);
  } finally {
    mcp.stop();
  }

  // ⑦ 工程清单收口：声明 MCP 已落盘的主脚本与启动场景（工程声明，非游戏内容）。
  fs.writeFileSync(path.join(project, 'project.toml'), [
    '[project]',
    'name = "match3"',
    'version = "0.1.0"',
    'engine = "RustLua"',
    'main_script = "scripts/main.lua"',
    'startup_scene = "scenes/match3.scene"',
    'window_width = 1280',
    'window_height = 720',
    '',
  ].join('\n'), 'utf8');

  // ⑧ 全新进程重开验证：读回场景与脚本字节，逐项一致。
  const mcp2 = startMcp(path.join(repoRoot, 'engine'), {
    RUSTLUA_EDITOR_AI_UNATTENDED_GRANT: grantPath,
  });
  try {
    async function call2(method, params) {
      const response = await mcp2.call(method, params);
      if (response.error) throw new Error(`JSON-RPC ${method} 错误：${JSON.stringify(response.error)}`);
      return response.result;
    }
    await call2('initialize', {
      protocolVersion: '2024-11-05', capabilities: {},
      clientInfo: { name: 'rustlua-match3-verifier', version: '1' },
    });
    const cfgResult = await call2('tools/call', { name: 'get_project_config', arguments: {} });
    assert(!cfgResult.isError, '新进程读取工程清单');
    const cfg = structured(cfgResult).project_toml;
    assert(cfg.includes('startup_scene = "scenes/match3.scene"'), '新进程读到完整工程清单');
    const reopened = await call2('tools/call', {
      name: 'open_scene', arguments: { path: 'scenes/match3.scene' },
    });
    assert(!reopened.isError, `新进程重开场景成功：${toolText(reopened)}`);
    const tree = structured(await call2('tools/call', {
      name: 'get_scene_tree', arguments: {},
    }));
    assert(tree.scene === 'match3' && tree.entities.length === 2, '新进程场景树保真');
    const check = structured(await call2('tools/call', {
      name: 'eval_lua_readonly',
      arguments: {
        expression: `(function(src) return load(src)().self_test() end)(${JSON.stringify(CORE_LUA)})`,
      },
    }));
    assert(String(check).startsWith('ok '), `新进程内核自检：${check}`);
    stats.evidence.reopen_core_self_test = check;
    stats.phases.reopen = 'ok';
  } finally {
    mcp2.stop();
  }

  // ⑨ 外部质量门（真实二进制）。
  const gates = {};
  for (const [key, cmd, cmdArgs] of [
    ['game_check', path.join(repoRoot, 'engine', 'target', 'debug', 'game.exe'), ['--project', project, '--check']],
    ['editor_check', editor, ['--project', project, '--check']],
  ]) {
    const run = spawnSync(cmd, cmdArgs, { cwd: path.join(repoRoot, 'engine'), encoding: 'utf8', timeout: 120_000 });
    gates[key] = { exit: run.status, stdout: (run.stdout ?? '').trim().split('\n').slice(0, 6), stderr: (run.stderr ?? '').trim().split('\n').slice(0, 4) };
    assert(run.status === 0, `${key} 失败：${gates[key].stdout.join(' | ')} ${gates[key].stderr.join(' | ')}`);
  }
  stats.evidence.gates = gates;
  stats.evidence.bootstrap = {
    non_mcp_files: ['project.toml', 'assets/fonts/NotoSansSC-VF.ttf'],
    font_source: 'examples/game_api/assets/fonts/NotoSansSC-VF.ttf',
    note: '工程清单与共享字体由脚手架准备；场景/实体/组件/Lua/UI 预设全部仅经 MCP 工具面产出',
  };

  // 审计日志事实：每条写动作都在 JSONL 里，且拒绝决策也被记录。
  const auditFile = path.join(project, 'artifacts', 'ai-unattended-audit.jsonl');
  const auditLines = fs.readFileSync(auditFile, 'utf8').trim().split('\n').map((l) => JSON.parse(l));
  stats.evidence.audit = {
    file: path.relative(repoRoot, auditFile).replace(/\\/g, '/'),
    entries: auditLines.length,
    allow: auditLines.filter((e) => e.decision === 'allow').length,
    deny: auditLines.filter((e) => e.decision === 'deny').length,
  };
  assert(
    stats.evidence.audit.allow > 30
      && stats.evidence.audit.deny >= (args.fullAccess ? 1 : 3),
    '审计日志覆盖全部写动作与拒绝',
  );
  if (args.fullAccess) {
    assert(auditLines.every((e) => e.full_access === true), '最高权限档每条裁决都带 full_access 标记');
    stats.evidence.grant_mode = 'full_access';
    stats.evidence.full_access_allowed_writes = stats.evidence.audit.allow;
  } else {
    stats.evidence.grant_mode = 'allowlist';
  }
  stats.phases.audit = 'ok';

  fs.mkdirSync(path.dirname(reportPath), { recursive: true });
  fs.writeFileSync(reportPath, JSON.stringify({
    project: path.relative(repoRoot, project).replace(/\\/g, '/'),
    grant: path.relative(repoRoot, grantPath).replace(/\\/g, '/'),
    grant_mode: args.fullAccess ? 'full_access' : 'allowlist',
    stats,
    result: 'MCP_MATCH3_PRODUCE_OK',
  }, null, 2) + '\n', 'utf8');
  console.log(`MCP_MATCH3_PRODUCE_OK report=${path.relative(repoRoot, reportPath).replace(/\\/g, '/')} tools=${stats.tools_ok}/${stats.tools_call} audit=${stats.evidence.audit.entries}`);
}

main().catch((error) => {
  console.error(`MCP_MATCH3_PRODUCE_FAIL ${error.stack ?? error.message}`);
  process.exit(1);
});
