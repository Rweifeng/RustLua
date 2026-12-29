-- 星轨跃迁 · 纯逻辑内核（确定性、无引擎依赖，可被只读 Lua VM 直接自检）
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
local MAX_AIR_JUMPS = 1
local AIR_JUMP_SPEED = 500.0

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

local enemies = {
    { x = 760, y = 372, w = 24, h = 24, base_x = 760, amp = 70, speed = 1.3, phase = 0.0 },
    { x = 1320, y = 452, w = 24, h = 24, base_x = 1320, amp = 60, speed = 1.7, phase = 2.0 },
}
local checkpoints = { { x = 700, y = 400 }, { x = 1250, y = 480 } }
local player = {}
local input = { left = false, right = false, jump = false }
local clock, hp, score, stars_got, deaths, jumps, steps, phase = 0, MAX_HP, 0, 0, 0, 0, 0, "playing"
local air_jumps, air_jump_count, enemy_hits, prev_jump = MAX_AIR_JUMPS, 0, 0, false
local checkpoint, checkpoint_hits = 0, 0
local carrier = nil

local function aabb(ax, ay, aw, ah, bx, by, bw, bh)
    return ax < bx + bw and ax + aw > bx and ay < by + bh and ay + ah > by
end

local function respawn()
    local cp = checkpoint > 0 and checkpoints[checkpoint] or nil
    player.x, player.y = cp and cp.x or START_X, cp and (cp.y - PH - 4.0) or START_Y
    player.vx, player.vy = 0.0, 0.0
    player.on_ground = false
    player.coyote, player.jump_buf = 0.0, 0.0
    player.face = 1
    air_jumps = MAX_AIR_JUMPS
    prev_jump = false
    carrier = nil
end

function M.reset()
    clock, hp, score, stars_got, deaths, jumps, steps, phase = 0, MAX_HP, 0, 0, 0, 0, 0, "playing"
    input.left, input.right, input.jump = false, false, false
    air_jumps, air_jump_count, enemy_hits, prev_jump = MAX_AIR_JUMPS, 0, 0, false
    for _, e in ipairs(enemies) do e.x = e.base_x end
    checkpoint, checkpoint_hits = 0, 0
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
    -- R1 二段跳：仅在未发生地面/土狼跳时由跳跃沿触发，按住跳不连续消耗空中跳。
    elseif input.jump and not prev_jump and player.coyote <= 0.0 and air_jumps > 0.0 then
        player.vy = -AIR_JUMP_SPEED
        air_jumps = air_jumps - 1
        air_jump_count = air_jump_count + 1
        jumps = jumps + 1
        player.jump_buf = 0.0
    end
    prev_jump = input.jump and true or false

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
            air_jumps = MAX_AIR_JUMPS
        end
    end

    -- 星星收集。    -- R1 巡逻敌人先走一步：位置仅由 clock 决定，回放确定。
    for _, e in ipairs(enemies) do
        e.x = e.base_x + e.amp * math.sin(clock * e.speed + e.phase)
    end

    for _, s in ipairs(stars) do
        if not s.got and aabb(player.x, player.y, PW, PH, s.x - 12, s.y - 12, 24, 24) then
            s.got = true
            stars_got = stars_got + 1
            score = score + STAR_BONUS
        end
    end

    -- 危险区 / 坠落出界。    -- R2 检查点：按关卡顺序激活，不回退。
    for i, c in ipairs(checkpoints) do
        if i > checkpoint and aabb(player.x, player.y, PW, PH, c.x - 18, c.y - 60, 36, 60) then
            checkpoint = i
            checkpoint_hits = checkpoint_hits + 1
        end
    end

    local hit = (player.y + PH > VIEW_H + 60.0)
    for _, h in ipairs(hazards) do
        if aabb(player.x, player.y, PW, PH, h.x, h.y, h.w, h.h) then hit = true end
    end
    -- R1 巡逻敌人碰撞：复用危险区扣血重生路径并单独计数。
    for _, e in ipairs(enemies) do
        if not hit and aabb(player.x, player.y, PW, PH, e.x, e.y, e.w, e.h) then
            hit = true
            enemy_hits = enemy_hits + 1
        end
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
    local slist = {}    local elist = {}
    for _, e in ipairs(enemies) do elist[#elist + 1] = { x = e.x, y = e.y, w = e.w, h = e.h, base_x = e.base_x } end

    for i, s in ipairs(stars) do slist[i] = { x = s.x, y = s.y, got = s.got } end
    return {
        phase = phase, hp = hp, score = score, stars_got = stars_got,
        deaths = deaths, jumps = jumps, steps = steps, clock = clock,
        player = {
            x = player.x, y = player.y, vx = player.vx, vy = player.vy,
            on_ground = player.on_ground, face = player.face,
        },
        air_jumps = air_jumps, air_jump_count = air_jump_count, enemy_hits = enemy_hits,
        enemies = elist,         checkpoints = checkpoints, checkpoint = checkpoint, checkpoint_hits = checkpoint_hits,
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

    -- ⑬ R1 二段跳：地面起跳不消耗空中跳；空中按跳跃沿消耗一次；落地后重置。
    M.reset()
    M._advance(60)
    local ground_y = M.snapshot().player.y
    M.set_input(false, false, true)
    M.step(1.0 / 60.0)
    st = M.snapshot()
    check(st.jumps == 1 and st.air_jump_count == 0 and st.air_jumps == MAX_AIR_JUMPS, "R1 地面跳不消耗空中跳")
    M._advance(18, false, false, false)
    st = M.snapshot()
    check(not st.player.on_ground and st.player.y < ground_y - 60.0, "R1 已离地且土狼时间耗尽")
    M.set_input(false, false, true)
    M.step(1.0 / 60.0)
    st = M.snapshot()
    check(st.jumps == 2 and st.air_jump_count == 1 and st.air_jumps == 0, "R1 二段跳消耗空中跳")
    check(st.player.vy < -450.0, "R1 二段跳向上初速度")
    M._advance(2, false, false, false)
    M.set_input(false, false, true)
    M.step(1.0 / 60.0)
    check(M.snapshot().air_jump_count == 1, "R1 空中跳上限为 1")
    M._advance(90)
    st = M.snapshot()
    check(st.player.on_ground and st.air_jumps == MAX_AIR_JUMPS, "R1 落地重置空中跳")

    -- ⑭ R1 巡逻敌人：轨迹确定、碰撞扣血重生并计数。
    M.reset()
    M._advance(60)
    st = M.snapshot()
    check(#st.enemies == 2, "R1 敌人数量")
    check(not approx(st.enemies[1].x, st.enemies[1].base_x, 1.0), "R1 敌人已巡逻位移")
    local e_snap_a = st
    M.reset()
    M._advance(60)
    local e_snap_b = M.snapshot()
    check(approx(e_snap_a.enemies[1].x, e_snap_b.enemies[1].x, 1e-9), "R1 敌人回放确定")
    local h = e_snap_b.enemies[1]
    M._set_for_test(h.x + 4.0, h.y + 4.0, 0.0, 0.0, false)
    M.step(1.0 / 60.0)
    st = M.snapshot()
    check(st.hp == MAX_HP - 1 and st.deaths == 1 and st.enemy_hits == 1, "R1 敌人碰撞扣血与计数")
    check(approx(st.player.x, START_X) and approx(st.player.y, START_Y), "R1 敌人碰撞重生回起点")

    -- ⑮ R2 检查点：到达后激活，死亡重生到最近检查点；未激活仍回起点。
    M.reset()
    M._advance(60)
    check(M.snapshot().checkpoint == 0, "R2 初始无检查点")
    local cp1 = M.snapshot().checkpoints[1]
    M._set_for_test(cp1.x - PW / 2, cp1.y - PH - 10.0, 0.0, 0.0, false)
    M.step(1.0 / 60.0)
    st = M.snapshot()
    check(st.checkpoint == 1 and st.checkpoint_hits == 1, "R2 检查点激活")
    M._set_for_test(440.0, 650.0, 0.0, 0.0, false)
    M.step(1.0 / 60.0)
    st = M.snapshot()
    check(st.hp == MAX_HP - 1 and st.deaths == 1, "R2 检查点后死亡扣血")
    check(approx(st.player.x, cp1.x) and not approx(st.player.x, START_X, 10.0), "R2 重生到最近检查点")
    M.reset()
    st = M.snapshot()
    check(st.checkpoint == 0 and st.checkpoint_hits == 0, "R2 重开清空检查点")
    for i = 1, 240 do
        M.set_input(false, (i % 90) < 45, (i % 40) == 1)
        M.step(1.0 / 60.0)
    end
    local cp_a = M.snapshot()
    M.reset()
    for i = 1, 240 do
        M.set_input(false, (i % 90) < 45, (i % 40) == 1)
        M.step(1.0 / 60.0)
    end
    local cp_b = M.snapshot()
    check(cp_a.checkpoint == cp_b.checkpoint and cp_a.checkpoint_hits == cp_b.checkpoint_hits,
        "R2 检查点回放确定")

    if failed > 0 then
        return string.format("FAILED checks=%d failed=%d labels=%s", checked, failed, table.concat(failed_labels, ";"))
    end
    return string.format("ok checks=%d failed=0 score=%d stars=%d", checked, failed, long_b.score, long_b.stars_got)
end

M.reset()
return M
