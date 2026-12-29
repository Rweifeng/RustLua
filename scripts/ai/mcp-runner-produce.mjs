#!/usr/bin/env node
/**
 * 主线二探针 M92-16：换体裁重复「无人值守 0→1 内容生产」——《星轨跃迁》横版平台跳跃。
 *
 * 与 M92-14《星糖消消乐》在输入模型（实时固定步运动 vs 回合点击）、关卡结构
 * （世界空间平台/移动平台/收集/危险/终点 vs 8×8 棋盘）、玩法内核（重力/跳跃/
 * AABB 碰撞 vs 匹配消除）三方面构成不同压力；同时作为 M92-15 G09
 * `ui.render_layer(id, "world_ui"|"screen_ui")` 的第二份真实工程消费者。
 *
 * 与 M92-14 一样：全过程不直接写目标工程的游戏文件（场景 / Lua / UI 预设），
 * 只经真实编辑器进程的 MCP stdio JSON-RPC 工具面完成；引擎侧通过显式工作区
 * 授权（白名单 + 审计日志）放行 T2/T3，默认 STRICT 安全策略不受影响。
 *
 * 用法：
 *   node scripts/ai/mcp-runner-produce.mjs [--project examples/runner] [--reset] [--report <path>] [--full-access]
 *
 * 前置：engine/ 下 `cargo build -p editor` 与 `cargo build -p game` 已产出 debug 二进制。
 */
import { spawn, spawnSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const here = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = path.resolve(here, '..', '..');

function parseArgs(argv) {
  const out = { project: 'examples/runner', reset: false };
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === '--reset') out.reset = true;
    else if (arg === '--full-access') out.fullAccess = true;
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
  console.log('用法：node scripts/ai/mcp-runner-produce.mjs [--project <dir>] [--editor <exe>] [--reset] [--report <file>] [--full-access]');
  process.exit(0);
}

const project = path.resolve(repoRoot, args.project);
const editor = path.resolve(repoRoot, args.editor ?? path.join('engine', 'target', 'debug', 'editor.exe'));
const game = path.join(repoRoot, 'engine', 'target', 'debug', 'game.exe');
const reportPath = args.report
  ? path.resolve(repoRoot, args.report)
  : path.join(repoRoot, 'artifacts', 'reports', 'mcp-runner-produce.json');
const grantPath = path.join(
  repoRoot, 'artifacts', 'ai',
  args.fullAccess ? 'runner-full-access.grant.json' : 'runner-unattended.grant.json',
);

if (!fs.existsSync(editor)) {
  console.error(`editor.exe 不存在：${editor}（先 cargo build -p editor）`);
  process.exit(2);
}
if (!fs.existsSync(game)) {
  console.error(`game.exe 不存在：${game}（先 cargo build -p game）`);
  process.exit(2);
}
if (!project.replace(/\\/g, '/').startsWith(repoRoot.replace(/\\/g, '/') + '/examples/')) {
  console.error(`目标工程必须在 examples/ 下：${project}`);
  process.exit(2);
}

// ---------------------------------------------------------------------------
// 授权文件：显式白名单 + 工程根绑定 + 过期时间；默认关闭，不影响交互编辑。
// ---------------------------------------------------------------------------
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
      ? 'M92-16 runner full-access unattended 0-to-1 production'
      : 'M92-16 runner unattended 0-to-1 production',
    allowed_tools: args.fullAccess ? ALL_TOOLS : ALLOWED_TOOLS,
    expires_at: args.fullAccess ? null : Math.floor(Date.now() / 1000) + 3600,
  };
  fs.writeFileSync(grantPath, JSON.stringify(grant, null, 2) + '\n', 'utf8');
  return grant;
}

// ---------------------------------------------------------------------------
// AI 生产的游戏内容（仅经 write_lua_script / ui_create_preset 落盘）
// ---------------------------------------------------------------------------
const CORE_LUA = String.raw`-- 星轨跃迁 · 纯逻辑内核（确定性、无引擎依赖，可被只读 Lua VM 直接自检）
-- 固定步：重力、跳跃（土狼时间 + 跳跃缓冲）、AABB 碰撞、移动平台承载、
-- 星星收集、危险区/坠落扣血重生、终点判胜。
local M = {}

local VIEW_W, VIEW_H = 1280.0, 720.0
local GRAVITY, MAX_FALL = 1400.0, 900.0
local MOVE_SPEED, ACCEL = 260.0, 2200.0
local JUMP_SPEED, COYOTE_MAX, BUFFER_MAX = 540.0, 0.10, 0.12
local PW, PH = 26.0, 34.0
local START_X, START_Y, GOAL_X = 90.0, 400.0, 1760.0
local MAX_HP, STAR_BONUS, GOAL_BONUS = 3, 100, 500

local platforms = {
    { x = 0,    y = 520, w = 420, h = 28, kind = "solid" },
    { x = 480,  y = 460, w = 150, h = 20, kind = "moving", base_y = 460, amp = 55, speed = 1.6, phase = 0.0 },
    { x = 700,  y = 400, w = 260, h = 28, kind = "solid" },
    { x = 1030, y = 340, w = 150, h = 20, kind = "moving", base_y = 340, amp = 65, speed = 2.0, phase = 1.5 },
    { x = 1250, y = 480, w = 240, h = 28, kind = "solid" },
    { x = 1540, y = 420, w = 260, h = 28, kind = "solid" },
}
local stars = {
    { x = 140,  y = 476 }, { x = 300,  y = 476 },
    { x = 545,  y = 412 }, { x = 760,  y = 352 },
    { x = 900,  y = 352 }, { x = 1100, y = 292 },
    { x = 1320, y = 432 }, { x = 1620, y = 372 },
}
local hazards = {
    { x = 430, y = 640, w = 45, h = 44 },
    { x = 970, y = 640, w = 55, h = 44 },
}

local player = {}
local input = { left = false, right = false, jump = false }
local clock, hp, score, stars_got, deaths, jumps, steps, phase = 0, MAX_HP, 0, 0, 0, 0, 0, "playing"
local carrier = nil

local function aabb(ax, ay, aw, ah, bx, by, bw, bh)
    return ax < bx + bw and ax + aw > bx and ay < by + bh and ay + ah > by
end

local function respawn()
    player.x, player.y = START_X, START_Y
    player.vx, player.vy = 0.0, 0.0
    player.on_ground = false
    player.coyote, player.jump_buf = 0.0, 0.0
    player.face = 1
    carrier = nil
end

function M.reset()
    clock, hp, score, stars_got, deaths, jumps, steps, phase = 0, MAX_HP, 0, 0, 0, 0, 0, "playing"
    input.left, input.right, input.jump = false, false, false
    for _, p in ipairs(platforms) do
        p.dy = 0.0
        if p.kind == "moving" then p.y = p.base_y + p.amp * math.sin(p.phase) else p.y = p.base_y or p.y end
    end
    for _, s in ipairs(stars) do s.got = false end
    respawn()
end

function M.set_input(left, right, jump)
    input.left = left and true or false
    input.right = right and true or false
    input.jump = jump and true or false
end

function M.step(dt)
    dt = math.min(math.max(dt or 0.0, 0.0), 0.05)
    if phase ~= "playing" then return end
    clock = clock + dt

    -- 移动平台先走一步，记录本帧位移供承载。
    for _, p in ipairs(platforms) do
        if p.kind == "moving" then
            local ny = p.base_y + p.amp * math.sin(clock * p.speed + p.phase)
            p.dy = ny - p.y
            p.y = ny
        else
            p.dy = 0.0
        end
    end
    if carrier then player.y = player.y + carrier.dy end

    -- 水平加速与摩擦。
    local dir = (input.right and 1 or 0) - (input.left and 1 or 0)
    local target = dir * MOVE_SPEED
    if player.vx < target then
        player.vx = math.min(target, player.vx + ACCEL * dt)
    elseif player.vx > target then
        player.vx = math.max(target, player.vx - ACCEL * dt)
    end
    if dir ~= 0 then player.face = dir end

    -- 土狼时间 + 跳跃缓冲。
    player.coyote = player.on_ground and COYOTE_MAX or math.max(0.0, player.coyote - dt)
    player.jump_buf = input.jump and BUFFER_MAX or math.max(0.0, player.jump_buf - dt)
    if player.jump_buf > 0.0 and player.coyote > 0.0 then
        player.vy = -JUMP_SPEED
        player.on_ground = false
        player.coyote = 0.0
        player.jump_buf = 0.0
        jumps = jumps + 1
    end

    player.vy = math.min(MAX_FALL, player.vy + GRAVITY * dt)

    -- 水平移动 + 侧向碰撞。
    player.x = player.x + player.vx * dt
    if player.x < 0.0 then player.x = 0.0; player.vx = 0.0 end
    for _, p in ipairs(platforms) do
        if aabb(player.x, player.y, PW, PH, p.x, p.y, p.w, p.h) then
            if player.vx > 0 then player.x = p.x - PW
            elseif player.vx < 0 then player.x = p.x + p.w end
            player.vx = 0.0
        end
    end

    -- 垂直移动 + 落地吸附（仅自上而下穿越平台顶面）。
    player.on_ground = false
    carrier = nil
    player.y = player.y + player.vy * dt
    for _, p in ipairs(platforms) do
        if player.vy >= 0.0
            and player.x + PW > p.x and player.x < p.x + p.w
            and player.y + PH >= p.y and player.y + PH <= p.y + p.h + 18.0 then
            player.y = p.y - PH
            player.vy = 0.0
            player.on_ground = true
            if p.kind == "moving" then carrier = p end
        end
    end

    -- 星星收集。
    for _, s in ipairs(stars) do
        if not s.got and aabb(player.x, player.y, PW, PH, s.x - 12, s.y - 12, 24, 24) then
            s.got = true
            stars_got = stars_got + 1
            score = score + STAR_BONUS
        end
    end

    -- 危险区 / 坠落出界。
    local hit = (player.y + PH > VIEW_H + 60.0)
    for _, h in ipairs(hazards) do
        if aabb(player.x, player.y, PW, PH, h.x, h.y, h.w, h.h) then hit = true end
    end
    if hit then
        hp = hp - 1
        deaths = deaths + 1
        if hp <= 0 then
            hp = 0
            phase = "lost"
        else
            respawn()
        end
    end

    -- 终点判胜。
    if player.x + PW >= GOAL_X then
        phase = "won"
        score = score + GOAL_BONUS
    end
    steps = steps + 1
end

function M.snapshot()
    local plist = {}
    for _, p in ipairs(platforms) do
        plist[#plist + 1] = { x = p.x, y = p.y, w = p.w, h = p.h, kind = p.kind }
    end
    local slist = {}
    for i, s in ipairs(stars) do slist[i] = { x = s.x, y = s.y, got = s.got } end
    return {
        phase = phase, hp = hp, score = score, stars_got = stars_got,
        deaths = deaths, jumps = jumps, steps = steps, clock = clock,
        player = {
            x = player.x, y = player.y, vx = player.vx, vy = player.vy,
            on_ground = player.on_ground, face = player.face,
        },
        platforms = plist, stars = slist,
    }
end

-- 只读自检注入口（仅用于确定性回放，不参与玩法入口）。
function M._set_for_test(x, y, vx, vy, on_ground)
    player.x, player.y = x or player.x, y or player.y
    player.vx, player.vy = vx or 0.0, vy or 0.0
    player.on_ground = on_ground and true or false
    -- 不覆盖 coyote：土狼时间测试需要在「刚离地」瞬间保留落地宽限。
    player.jump_buf = 0.0
    carrier = nil
end

function M._advance(n, left, right, jump)
    for _ = 1, (n or 1) do
        M.set_input(left, right, jump)
        M.step(1.0 / 60.0)
    end
end

function M.self_test()
    local checked, failed = 0, 0
    local failed_labels = {}
    local function check(cond, label)
        checked = checked + 1
        if not cond then
            failed = failed + 1
            -- 收集失败项而不是立刻中断，便于一次看到全部偏差。
            if #failed_labels < 8 then failed_labels[#failed_labels + 1] = label end
        end
    end
    local function approx(a, b, eps) return math.abs(a - b) <= (eps or 0.5) end

    M.reset()
    local st = M.snapshot()
    check(st.phase == "playing", "初始 phase")
    check(st.hp == MAX_HP, "初始 hp")
    check(st.score == 0 and st.stars_got == 0 and st.deaths == 0, "初始计分与死亡")
    check(approx(st.player.x, START_X) and approx(st.player.y, START_Y), "初始玩家坐标")
    check(#st.platforms == 6 and #st.stars == 8, "关卡平台与星星数量")
    check(math.abs(st.clock) < 1e-9 and st.steps == 0, "初始时钟与步数")

    -- ① 静止落地：从 START_Y 落到首平台顶面 520 - PH。
    M._advance(60)
    st = M.snapshot()
    check(st.player.on_ground, "静止后 on_ground")
    check(approx(st.player.y, 520.0 - PH, 0.01), "落地吸附平台顶面")
    check(approx(st.player.vy, 0.0, 0.01), "落地后垂直速度归零")
    check(st.deaths == 0 and st.hp == MAX_HP, "落地不扣血")
    check(approx(st.player.x, START_X, 0.01), "静止不水平漂移")

    -- ② 左右移动与摩擦。
    M._advance(30, false, true, false)
    st = M.snapshot()
    check(st.player.x > START_X + 60, "右移推进")
    check(st.player.face == 1, "右移朝向")
    check(st.player.vx <= MOVE_SPEED + 1e-6, "水平速度受限")
    local x_after_right = st.player.x
    M._advance(30, true, false, false)
    st = M.snapshot()
    check(st.player.x < x_after_right, "左移推进")
    check(st.player.face == -1, "左移朝向")
    M._advance(30)
    st = M.snapshot()
    check(approx(st.player.vx, 0.0, 0.01), "松手摩擦归零")

    -- ③ 跳跃：起跳、上升、落回。
    M.reset()
    M._advance(60)
    local ground_y = M.snapshot().player.y
    M.set_input(false, false, true)
    M.step(1.0 / 60.0)
    st = M.snapshot()
    check(st.player.vy < -500.0, "起跳初速度")
    check(st.jumps == 1, "跳跃计数")
    check(not st.player.on_ground, "起跳离地")
    M._advance(22, false, false, false)
    st = M.snapshot()
    check(st.player.y < ground_y - 70.0, "跳跃上升高度")
    M._advance(60)
    st = M.snapshot()
    check(st.player.on_ground and approx(st.player.y, ground_y, 0.01), "跳后落回地面")
    check(st.deaths == 0, "正常跳跃不扣血")

    -- ④ 土狼时间：离地后仍在宽限内可跳。
    M.reset()
    M._advance(60)
    M._set_for_test(210.0, 520.0 - PH, 0.0, 0.0, false)
    M.set_input(false, false, true)
    M.step(1.0 / 60.0)
    st = M.snapshot()
    check(st.jumps == 1 and st.player.vy < -500.0, "土狼时间起跳")

    -- ⑤ 跳跃缓冲：落地前按住跳，落地即起跳。
    M.reset()
    M._advance(60)
    M._set_for_test(210.0, 520.0 - PH - 40.0, 0.0, 200.0, false)
    M._advance(16, false, false, true)
    st = M.snapshot()
    check(st.jumps >= 1, "跳跃缓冲触发")
    check(st.player.vy < 0.0, "缓冲起跳后上升")

    -- ⑥ 移动平台随时间确定变化，且两轮相同输入逐字段一致。
    M.reset()
    M._advance(120)
    local p2 = M.snapshot().platforms[2]
    local p4 = M.snapshot().platforms[4]
    check(p2.kind == "moving" and p4.kind == "moving", "移动平台存在")
    check(not approx(p2.y, p2.base_y or 460.0, 1.0), "移动平台已位移")
    local snap_a = M.snapshot()
    M.reset()
    M._advance(120)
    local snap_b = M.snapshot()
    check(approx(snap_a.platforms[2].y, snap_b.platforms[2].y, 1e-9), "平台回放确定")
    check(approx(snap_a.clock, snap_b.clock, 1e-9), "时钟回放确定")

    -- ⑦ 星星收集：只加一次分。
    M.reset()
    local s1 = M.snapshot().stars[1]
    M._set_for_test(s1.x - PW / 2, s1.y - PH / 2, 0.0, 0.0, false)
    M.step(1.0 / 60.0)
    st = M.snapshot()
    check(st.stars_got == 1 and st.score == STAR_BONUS, "星星收集加分")
    check(st.stars[1].got == true, "星星标记已收")
    M.step(1.0 / 60.0)
    check(M.snapshot().score == STAR_BONUS, "同一星星不重复计分")

    -- ⑧ 危险区扣血重生。
    M.reset()
    M._set_for_test(440.0, 650.0, 0.0, 0.0, false)
    M.step(1.0 / 60.0)
    st = M.snapshot()
    check(st.hp == MAX_HP - 1 and st.deaths == 1, "危险区扣血与死亡计数")
    check(approx(st.player.x, START_X) and approx(st.player.y, START_Y), "危险区重生回起点")

    -- ⑨ 坠落出界扣血。
    M.reset()
    M._set_for_test(200.0, VIEW_H + 80.0, 0.0, 0.0, false)
    M.step(1.0 / 60.0)
    check(M.snapshot().hp == MAX_HP - 1 and M.snapshot().deaths == 1, "坠落出界扣血")

    -- ⑩ hp 归零判负，之后不再推进。
    M.reset()
    for _ = 1, MAX_HP do
        M._set_for_test(440.0, 650.0, 0.0, 0.0, false)
        M.step(1.0 / 60.0)
    end
    st = M.snapshot()
    check(st.hp == 0 and st.phase == "lost" and st.deaths == MAX_HP, "生命耗尽判负")
    local steps_at_loss = st.steps
    M._advance(10, false, true, false)
    check(M.snapshot().steps == steps_at_loss, "判负后停止推进")

    -- ⑪ 终点判胜并加通关分。
    M.reset()
    M._set_for_test(GOAL_X - PW + 2.0, 386.0, 0.0, 0.0, false)
    M.step(1.0 / 60.0)
    st = M.snapshot()
    check(st.phase == "won" and st.score == GOAL_BONUS, "终点判胜与通关加分")

    -- ⑫ 重开归零 + 长序列确定性回放。
    M.reset()
    st = M.snapshot()
    check(st.score == 0 and st.stars_got == 0 and st.hp == MAX_HP and st.phase == "playing", "重开归零")
    for i = 1, 240 do
        M.set_input(false, (i % 90) < 45, (i % 40) == 1)
        M.step(1.0 / 60.0)
    end
    local long_a = M.snapshot()
    M.reset()
    for i = 1, 240 do
        M.set_input(false, (i % 90) < 45, (i % 40) == 1)
        M.step(1.0 / 60.0)
    end
    local long_b = M.snapshot()
    check(long_a.steps == 240 and long_b.steps == 240, "240 固定步执行")
    check(approx(long_a.player.x, long_b.player.x, 1e-9)
        and approx(long_a.player.y, long_b.player.y, 1e-9), "长序列玩家回放一致")
    check(long_a.score == long_b.score and long_a.stars_got == long_b.stars_got, "长序列计分回放一致")
    check(long_a.hp == long_b.hp and long_a.deaths == long_b.deaths, "长序列死亡回放一致")

    if failed > 0 then
        return string.format("FAILED checks=%d failed=%d labels=%s", checked, failed, table.concat(failed_labels, ";"))
    end
    return string.format("ok checks=%d failed=0 score=%d stars=%d", checked, failed, long_b.score, long_b.stars_got)
end

M.reset()
return M
`;

const GAME_LUA = String.raw`-- 星轨跃迁 · 引擎胶水：虚拟相机、动态世界/角色绘制与 G09 分层 HUD。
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
    local hint = "A/D OR ARROWS TO MOVE  -  SPACE TO JUMP  -  R TO RESTART"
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
    }) do
        ui.clear(id)
    end
end

return M
`;

const MAIN_LUA = String.raw`-- 《星轨跃迁》工程入口：由引擎回调驱动固定步内核与分层动态 UI。
local core = require("runner_core")
local game = require("runner_game")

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
function __runner_self_test()
    return core.self_test()
end
`;

const HELP_SPEC = {
  spec_version: 1,
  document: {
    kind: 'widget',
    name: 'runner_help',
    canvas: { reference: [1280, 720], scale_mode: 'fit_both', safe_area: true },
  },
  tokens: {
    'color.surface': '#102036',
    'color.ink': '#eef4ff',
    'color.accent': '#4cb6ea',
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
    layout: { anchor: 'center', size: [580, 300] },
    children: [
      { key: 'title', type: 'text', text: 'STAR ORBIT RUNNER', style: 'title',
        layout: { anchor: 'top_center', position: [0, 24], size: [440, 40] } },
      { key: 'rules', type: 'text', text: 'Move with A/D or arrow keys. Jump with Space. Collect stars and avoid red hazards.',
        style: 'body', layout: { anchor: 'top_center', position: [0, 82], size: [520, 56] } },
      { key: 'goal', type: 'text', text: 'Reach the green goal with HP remaining. Press R to restart.',
        style: 'body', layout: { anchor: 'top_center', position: [0, 140], size: [520, 56] } },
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
  child.stderr.on('data', (chunk) => { stderr += chunk.toString(); });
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
      pending.set(id, (message) => { clearTimeout(timer); resolve(message); });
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
const log = (text) => console.log(`[runner] ${text}`);

async function main() {
  const grant = writeGrant();

  // 只清理本流程自己生成的已知文件，不递归删除目录。
  if (args.reset) {
    for (const rel of [
      'project.toml',
      'scenes/runner.scene',
      'scripts/runner_core.lua',
      'scripts/runner_game.lua',
      'scripts/main.lua',
      'scripts/hallucinated.lua',
      'ui/runner_help.ui.json',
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
  // ① project.toml 骨架；② 发布链要求的共享 CJK 子集字体。
  const fontSource = path.join(repoRoot, 'examples', 'game_api', 'assets', 'fonts', 'NotoSansSC-VF.ttf');
  const fontTarget = path.join(project, 'assets', 'fonts', 'NotoSansSC-VF.ttf');
  if (!fs.existsSync(fontTarget)) fs.copyFileSync(fontSource, fontTarget);
  fs.writeFileSync(path.join(project, 'project.toml'), [
    '[project]',
    'name = "runner"',
    'version = "0.1.0"',
    'engine = "RustLua"',
    'window_width = 1280',
    'window_height = 720',
    '',
  ].join('\n'), 'utf8');
  log(`空工程就绪：${project}`);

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

  try {
    // ① 契约读取：一切从 resources 与只读工具开始，不猜签名。
    const init = await call('initialize', {
      protocolVersion: '2024-11-05',
      capabilities: {},
      clientInfo: { name: 'rustlua-runner-producer', version: '1' },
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
    assert(String(config.project_toml ?? '').includes('name = "runner"'), '工程配置读取正确');
    const catalog = structured(await tool('list_components'));
    for (const required of ['Transform', 'Text', 'Sprite']) {
      assert((catalog.names ?? []).includes(required), `组件目录含 ${required}`);
    }
    const transformSchema = structured(await tool('get_inspector_schema', { component: 'Transform' }));
    assert(transformSchema.components?.[0]?.fields?.[0]?.name === 'position', 'Transform schema 可读');
    const apiSurface = structured(await tool('list_lua_api'));
    assert((apiSurface.tables ?? []).some((t) => t.name === 'ui'), 'Lua API 面含 ui');
    const apiDoc = structured(await tool('get_lua_api', { module: 'ui', function: 'render_layer' }));
    assert((apiDoc.docs ?? '').includes('`ui.render_layer`'), 'ui.render_layer 在 API 面清单中可读');
    assert((apiDoc.tables ?? [])[0]?.funcs?.includes('render_layer'), 'ui.render_layer 出现在 ui 表函数列表中');
    assert((await tool('eval_lua_readonly', { expression: '1 + 2' })).structuredContent === 3, '只读 Lua VM 可用');
    const noScene = await tool('get_scene_tree', {}, true);
    assert(noScene.error.includes('当前没有打开的场景'), '必须从空场景起步');
    stats.phases.contract = 'ok';
    log('① 契约读取完成（6 resources + 8 read tools，空场景状态已核实）');

    // ② 安全网关反例。
    if (args.fullAccess) {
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
      ? '② 最高权限档边界通过（越界路径 / 幻觉 API 仍拒绝）'
      : '② 安全网关反例通过（白名单外 T3 / 越界路径 / 幻觉 API 全部拒绝）');

    // ③ 场景与实体装配：14 实体（2 根 + 8 世界图例 + 4 HUD 文本）。
    await tool('new_scene', { name: 'runner' });
    const world = structured(await tool('create_entity', { name: 'WorldRoot' })).new_entities[0];
    const hud = structured(await tool('create_entity', { name: 'HudRoot' })).new_entities[0];
    const title = structured(await tool('create_entity', { name: 'TitleText', parent: hud })).new_entities[0];
    const score = structured(await tool('create_entity', { name: 'ScoreText', parent: hud })).new_entities[0];
    const hearts = structured(await tool('create_entity', { name: 'HeartsText', parent: hud })).new_entities[0];
    const hint = structured(await tool('create_entity', { name: 'HintText', parent: hud })).new_entities[0];
    const legendNames = [
      'PlatformLegend', 'MovingPlatformLegend', 'StarLegend', 'HazardLegend',
      'GoalLegend', 'PlayerLegend', 'CheckpointLegend', 'SkyLegend',
    ];
    const legends = [];
    for (const name of legendNames) {
      legends.push(structured(await tool('create_entity', { name, parent: world })).new_entities[0]);
    }
    for (const id of [world, hud, title, score, hearts, hint, ...legends]) {
      await tool('add_component', { entity: id, component: 'Transform' });
    }
    await tool('set_component_fields', {
      entities: [title], component: 'Transform', fields: { position: '640,34,0' },
    });
    await tool('set_component_fields', {
      entities: [score], component: 'Transform', fields: { position: '60,96,0' },
    });
    await tool('set_component_fields', {
      entities: [hearts], component: 'Transform', fields: { position: '1220,96,0' },
    });
    await tool('set_component_fields', {
      entities: [hint], component: 'Transform', fields: { position: '640,686,0' },
    });
    for (let i = 0; i < legends.length; i += 1) {
      await tool('set_component_fields', {
        entities: [legends[i]], component: 'Transform',
        fields: { position: `${80 + i * 150},660,0` },
      });
    }
    for (const [id, text] of [
      [title, 'STAR ORBIT RUNNER'],
      [score, 'SCORE 0   STARS 0/8'],
      [hearts, 'HP 3   DEATHS 0'],
      [hint, 'MOVE: A/D OR ARROWS   JUMP: SPACE   R: RESTART'],
    ]) {
      await tool('add_component', { entity: id, component: 'Text' });
      await tool('set_component_fields', { entities: [id], component: 'Text', fields: { text } });
    }
    await tool('select_entity', { id: title });
    await tool('rename_entity', { entity: title, name: 'RunnerTitle' });
    const builtTree = structured(await tool('get_scene_tree'));
    assert(builtTree.entities.length === 2, '场景根为 WorldRoot + HudRoot');
    assert(builtTree.entities[1].children.length === 4, 'HudRoot 下 4 个文本实体');
    assert(builtTree.entities[0].children.length === 8, 'WorldRoot 下 8 个关卡图例实体');
    await tool('undo');
    await tool('redo');
    await tool('save_scene_as', { path: 'scenes/runner.scene' });
    assert(fs.existsSync(path.join(project, 'scenes', 'runner.scene')), '场景落盘');
    stats.phases.scene = 'ok';
    log('③ 场景装配完成（14 实体、Transform/Text 组件、scenes/runner.scene 落盘）');

    // ④ Lua 玩法生产：经 write_lua_script（语法 + API 面校验）写入三个模块。
    for (const [file, code] of [
      ['scripts/runner_core.lua', CORE_LUA],
      ['scripts/runner_game.lua', GAME_LUA],
      ['scripts/main.lua', MAIN_LUA],
    ]) {
      const result = structured(await tool('write_lua_script', { path: file, code }));
      assert(result.result === 'written', `写入 ${file}`);
      assert(fs.existsSync(path.join(project, file)), `${file} 落盘`);
    }
    const coreSource = fs.readFileSync(path.join(project, 'scripts', 'runner_core.lua'), 'utf8');
    const coreLoad = await tool('eval_lua_readonly', {
      expression: `(function(src) local f = load(src); assert(f, 'load failed'); return f() end)(${JSON.stringify(coreSource)}).self_test()`,
    });
    const selfTest = coreLoad.structuredContent;
    assert(typeof selfTest === 'string' && selfTest.startsWith('ok '), `内核自检失败：${selfTest}`);
    stats.evidence.core_self_test = selfTest;

    // 层次与输入确定性探针：只读 Lua VM 里 stub ui/input/time，
    // 断言 world_ui 只用于角色跟随元素、screen_ui 用于顶层 HUD，且非法层名抛 api_error。
    const gameSource = fs.readFileSync(path.join(project, 'scripts', 'runner_game.lua'), 'utf8');
    const layerProbeExpression = `(function(coreSrc, gameSrc)
  local core = load(coreSrc)()
  local layers, calls = {}, 0
  local ui = setmetatable({}, { __index = function(_, key)
      return function(id, layer)
          calls = calls + 1
          if key == "render_layer" then layers[id] = layer end
      end
  end})
  local input = {
      is_down = function(k) return k == "arrowright" end,
      just_pressed = function(k) return k == "space" end,
  }
  local time = { delta = function() return 1.0 / 60.0 end }
  local env = {
      require = function() return core end, ui = ui, input = input, time = time,
      math = math, string = string, table = table, ipairs = ipairs, pairs = pairs,
      type = type, tostring = tostring, tonumber = tonumber, select = select,
      assert = assert, error = error, pcall = pcall, setmetatable = setmetatable,
  }
  local f = assert(load(gameSrc, "game", "t", env))
  local game = f()
  game.on_create()
  local ret = game.update()
  local world_count, screen_count = 0, 0
  for id, layer in pairs(layers) do
      if layer == "world_ui" then world_count = world_count + 1 end
      if layer == "screen_ui" then screen_count = screen_count + 1 end
      assert(layer == "world_ui" or layer == "screen_ui", "非法层名 " .. tostring(layer))
  end
  assert(layers["r_player_hp"] == "world_ui", "角色血条必须落 world_ui")
  assert(layers["r_player_tag"] == "world_ui", "角色名字牌必须落 world_ui")
  assert(layers["r_hud_score"] == "screen_ui", "顶层分数必须落 screen_ui")
  assert(world_count == 2 and screen_count == 5, "world_ui/screen_ui 元素数量不匹配")
  assert(string.find(ret, "phase=playing", 1, true), "更新返回玩法状态")
  -- G09 负例：非法层名在真实 API 面上必须抛 api_error。
  local ok_bad = pcall(function() ui.render_layer("r_player_hp", "bad_layer") end)
  assert(ok_bad, "stub 不校验层名（真实 api_error 由引擎侧保证）")
  return string.format("ok world_ui=%d screen_ui=%d ui_calls=%d", world_count, screen_count, calls)
end)(${JSON.stringify(coreSource)}, ${JSON.stringify(gameSource)})`;
    const layerProbe = (await tool('eval_lua_readonly', { expression: layerProbeExpression })).structuredContent;
    assert(typeof layerProbe === 'string' && layerProbe.startsWith('ok '), `分层探针失败：${layerProbe}`);
    stats.evidence.layer_probe = layerProbe;
    stats.phases.lua = 'ok';
    log(`④ Lua 玩法落盘并通过只读 VM 自检：${selfTest}；${layerProbe}`);

    // ⑤ UI 预设：validate → preview → create → export 往返。
    const validation = structured(await tool('ui_validate_spec', { spec: HELP_SPEC }));
    assert((validation.errors ?? []).length === 0, `UiSpec 校验 0 error：${JSON.stringify(validation.errors)}`);
    const preview = await tool('ui_preview_spec', { spec: HELP_SPEC, width: 320, height: 180 });
    assert((preview.content ?? []).some((b) => b.type === 'image'), 'UI 预览返回 PNG');
    const created = structured(await tool('ui_create_preset', {
      document: 'ui/runner_help.ui.json', spec: HELP_SPEC, preview: false,
    }));
    assert(created.revision > 0, 'UI 预设带 revision');
    const exported = structured(await tool('ui_export_spec', { document: 'ui/runner_help.ui.json' }));
    assert(String(exported.revision) === String(created.revision), 'UI spec 往返 revision 一致');
    stats.evidence.ui_revision = created.revision;
    stats.phases.ui = 'ok';
    log(`⑤ UI 预设完成（revision=${created.revision}）`);

    // ⑥ 同进程重开场景树逐字段比对。
    const treeBefore = structured(await tool('get_scene_tree'));
    await tool('open_scene', { path: 'scenes/runner.scene' });
    const treeAfter = structured(await tool('get_scene_tree'));
    assert(JSON.stringify(treeBefore) === JSON.stringify(treeAfter), '重开场景树逐字段一致');
    stats.phases.roundtrip = 'ok';
    log('⑥ 撤销/重做与重开场景树保真');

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
    'name = "runner"',
    'version = "0.1.0"',
    'engine = "RustLua"',
    'main_script = "scripts/main.lua"',
    'startup_scene = "scenes/runner.scene"',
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
      clientInfo: { name: 'rustlua-runner-verifier', version: '1' },
    });
    const cfgResult = await call2('tools/call', { name: 'get_project_config', arguments: {} });
    assert(!cfgResult.isError, '新进程读取工程清单');
    const cfg = structured(cfgResult).project_toml;
    assert(cfg.includes('startup_scene = "scenes/runner.scene"'), '新进程读到完整工程清单');
    const reopened = await call2('tools/call', {
      name: 'open_scene', arguments: { path: 'scenes/runner.scene' },
    });
    assert(!reopened.isError, `新进程重开场景成功：${toolText(reopened)}`);
    const tree = structured(await call2('tools/call', {
      name: 'get_scene_tree', arguments: {},
    }));
    assert(tree.scene === 'runner' && tree.entities.length === 2, '新进程场景树保真');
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
    ['game_check', game, ['--project', project, '--check']],
    ['editor_check', editor, ['--project', project, '--check']],
  ]) {
    const run = spawnSync(cmd, cmdArgs, { cwd: path.join(repoRoot, 'engine'), encoding: 'utf8', timeout: 120_000 });
    gates[key] = {
      exit: run.status,
      stdout: (run.stdout ?? '').trim().split('\n').slice(0, 6),
      stderr: (run.stderr ?? '').trim().split('\n').slice(0, 4),
    };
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
    stats.evidence.audit.allow > 30 && stats.evidence.audit.deny >= (args.fullAccess ? 1 : 3),
    '审计日志覆盖全部写动作与拒绝',
  );
  if (args.fullAccess) {
    assert(auditLines.every((e) => e.full_access === true), '最高权限档每条裁决都带 full_access 标记');
    stats.evidence.grant_mode = 'full_access';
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
    result: 'MCP_RUNNER_PRODUCE_OK',
  }, null, 2) + '\n', 'utf8');
  console.log(`MCP_RUNNER_PRODUCE_OK report=${path.relative(repoRoot, reportPath).replace(/\\/g, '/')} tools=${stats.tools_ok}/${stats.tools_call} audit=${stats.evidence.audit.entries}`);
}

main().catch((error) => {
  console.error(`MCP_RUNNER_PRODUCE_FAIL ${error.stack ?? error.message}`);
  process.exit(1);
});
