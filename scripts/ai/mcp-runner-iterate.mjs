#!/usr/bin/env node
// 主线二探针 M92-17：在既有 examples/runner 工程上由 AI 经同一 MCP 工具面连续迭代玩法。
//
// 与 M92-14 / M92-16 的关键区别：
//   - 不 reset、不新建工程、不写 project.toml / 字体 / .scene / UI 预设；
//   - 先经 MCP 读既有工程与基线自检，再对既有 Lua 源码做「唯一锚点增量补丁」；
//   - 全部游戏内容写回仅经 MCP write_lua_script，父进程对工程目录的直接写被硬性拦截；
//   - 连续两轮迭代（R1 二段跳 + 巡逻敌人；R2 检查点复活），要求既有 44 项自检段逐字节保留、
//     checks 严格递增、failed=0、场景树与 UI 预设 revision 逐字段不变、真实启动无错。
import { spawn, spawnSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import crypto from 'node:crypto';
import { fileURLToPath } from 'node:url';

const here = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = path.resolve(here, '..', '..');

function parseArgs(argv) {
  const out = { project: 'examples/runner' };
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === '--project') out.project = argv[++i];
    else if (arg === '--editor') out.editor = argv[++i];
    else if (arg === '--report') out.report = argv[++i];
    else if (arg === '--help' || arg === '-h') out.help = true;
    else throw new Error(`未知参数：${arg}（本探针不接受 --reset，必须从既有工程起步）`);
  }
  return out;
}

const args = parseArgs(process.argv.slice(2));
if (args.help) {
  console.log('用法：node scripts/ai/mcp-runner-iterate.mjs [--project <dir>] [--editor <exe>] [--report <file>]');
  process.exit(0);
}

const project = path.resolve(repoRoot, args.project);
const editor = path.resolve(repoRoot, args.editor ?? path.join('engine', 'target', 'debug', 'editor.exe'));
const game = path.join(repoRoot, 'engine', 'target', 'debug', 'game.exe');
const reportPath = args.report
  ? path.resolve(repoRoot, args.report)
  : path.join(repoRoot, 'artifacts', 'reports', 'mcp-runner-iterate.json');
const launchLogPath = path.join(repoRoot, 'artifacts', 'logs', 'runner-iterate-game-launch.log');
const grantPath = path.join(repoRoot, 'artifacts', 'ai', 'runner-iterate.grant.json');
const auditFile = path.join(project, 'artifacts', 'ai-unattended-audit.jsonl');

function assert(condition, message) {
  if (!condition) throw new Error(`断言失败：${message}`);
}

// 预检：必须是有 M92-16 收口产物的既有工程，杜绝退化成 0→1。
for (const rel of [
  'project.toml', 'scenes/runner.scene', 'scripts/main.lua',
  'scripts/runner_core.lua', 'scripts/runner_game.lua',
  'ui/runner_help.ui.json', 'artifacts/ai-unattended-audit.jsonl',
]) {
  assert(fs.existsSync(path.join(project, rel)), `既有工程缺少 ${rel}；本探针不创建工程`);
}
for (const exe of [editor, game]) {
  assert(fs.existsSync(exe), `缺少二进制 ${exe}（先 cargo build -p editor / -p game）`);
}

const originalWriteFileSync = fs.writeFileSync.bind(fs);

// 授权模型与 M92-16 完全一致：显式白名单 + 工程根绑定 + 1 小时过期。
const ALLOWED_TOOLS = ['new_scene', 'open_scene', 'save_scene_as', 'write_lua_script'];
function writeGrant() {
  fs.mkdirSync(path.dirname(grantPath), { recursive: true });
  const grant = {
    version: 1,
    workspace_root: project,
    purpose: 'M92-17 runner incremental gameplay iteration over existing project',
    allowed_tools: ALLOWED_TOOLS,
    expires_at: Math.floor(Date.now() / 1000) + 3600,
  };
  originalWriteFileSync(grantPath, JSON.stringify(grant, null, 2) + '\n', 'utf8');
  return grant;
}

// ---------------------------------------------------------------------------
// 唯一锚点增量补丁工具：每处锚点必须恰好出现一次，否则拒绝改动。
// ---------------------------------------------------------------------------
function replaceOnce(src, anchor, replacement, label) {
  const parts = src.split(anchor);
  assert(parts.length === 2, `锚点 ${label} 必须恰好出现一次，实际 ${parts.length - 1}`);
  return parts[0] + replacement + parts[1];
}
function insertAfter(src, anchor, block, label) {
  return replaceOnce(src, anchor, anchor + block, label);
}
function insertBefore(src, anchor, block, label) {
  return replaceOnce(src, anchor, block + anchor, label);
}
function assertAbsent(src, tokens, label) {
  for (const token of tokens) {
    assert(!src.includes(token), `${label} 不应已包含 ${token}（防止重复迭代或基线被污染）`);
  }
}
function selfTestPrefix(src) {
  const start = src.indexOf('function M.self_test()');
  const end = src.indexOf('    if failed > 0 then');
  assert(start >= 0 && end > start, 'self_test 结构可识别');
  return src.slice(start, end);
}
const sha256 = (data) => crypto.createHash('sha256').update(data).digest('hex');
const norm = (text) => text.replace(/\r\n/g, '\n');

// 工程目录全文件哈希清单：审计 JSONL 由 editor 进程追加，其余文件任何非 MCP 改动都会被检出。
function projectSnapshot() {
  const out = {};
  function walk(dir, relBase) {
    for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
      if (entry.name === '.cache' || entry.name === 'builds') continue;
      const rel = relBase ? `${relBase}/${entry.name}` : entry.name;
      const full = path.join(dir, entry.name);
      if (entry.isDirectory()) walk(full, rel);
      else if (rel !== 'artifacts/ai-unattended-audit.jsonl') {
        out[rel] = sha256(fs.readFileSync(full));
      }
    }
  }
  walk(project, '');
  return out;
}
function assertOnlyLuaChanged(before, after, allowed, label) {
  const allKeys = new Set([...Object.keys(before), ...Object.keys(after)]);
  for (const key of allKeys) {
    const changed = before[key] !== after[key];
    if (changed) {
      assert(allowed.includes(key), `${label} 检测到非授权文件改动：${key}（游戏内容只能经 MCP 写回）`);
    }
  }
  for (const key of allowed) assert(before[key] !== after[key], `${label} 必须经 MCP 改动 ${key}`);
}

// ---------------------------------------------------------------------------
// Round 1 增量：二段跳（跳跃沿触发）+ 巡逻敌人（确定性正弦轨迹）
// ---------------------------------------------------------------------------
function patchCoreR1(src) {
  assertAbsent(src, ['MAX_AIR_JUMPS', 'air_jump_count', 'local enemies ='], 'R0 core');
  let out = src;
  out = insertAfter(out,
    'local MAX_HP, STAR_BONUS, GOAL_BONUS = 3, 100, 500',
    '\nlocal MAX_AIR_JUMPS = 1\nlocal AIR_JUMP_SPEED = 500.0',
    'R1 常量');
  out = insertBefore(out,
    'local player = {}',
    String.raw`local enemies = {
    { x = 760, y = 372, w = 24, h = 24, base_x = 760, amp = 70, speed = 1.3, phase = 0.0 },
    { x = 1320, y = 452, w = 24, h = 24, base_x = 1320, amp = 60, speed = 1.7, phase = 2.0 },
}
`,
    'R1 敌人表');
  out = insertAfter(out,
    'local clock, hp, score, stars_got, deaths, jumps, steps, phase = 0, MAX_HP, 0, 0, 0, 0, 0, "playing"',
    '\nlocal air_jumps, air_jump_count, enemy_hits, prev_jump = MAX_AIR_JUMPS, 0, 0, false',
    'R1 状态变量');
  out = insertBefore(out,
    '    carrier = nil\nend\n\nfunction M.reset()',
    '    air_jumps = MAX_AIR_JUMPS\n    prev_jump = false\n',
    'R1 respawn 重置');
  out = insertAfter(out,
    '    input.left, input.right, input.jump = false, false, false',
    '\n    air_jumps, air_jump_count, enemy_hits, prev_jump = MAX_AIR_JUMPS, 0, 0, false\n    for _, e in ipairs(enemies) do e.x = e.base_x end',
    'R1 reset 重置');
  out = replaceOnce(out,
    '    if player.jump_buf > 0.0 and player.coyote > 0.0 then\n        player.vy = -JUMP_SPEED\n        player.on_ground = false\n        player.coyote = 0.0\n        player.jump_buf = 0.0\n        jumps = jumps + 1\n    end',
    String.raw`    if player.jump_buf > 0.0 and player.coyote > 0.0 then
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
    prev_jump = input.jump and true or false`,
    'R1 二段跳');
  out = insertAfter(out,
    '            player.on_ground = true\n            if p.kind == "moving" then carrier = p end',
    '\n            air_jumps = MAX_AIR_JUMPS',
    'R1 落地重置');
  out = insertAfter(out,
    '    -- 星星收集。',
    String.raw`    -- R1 巡逻敌人先走一步：位置仅由 clock 决定，回放确定。
    for _, e in ipairs(enemies) do
        e.x = e.base_x + e.amp * math.sin(clock * e.speed + e.phase)
    end
`,
    'R1 敌人移动');
  out = insertAfter(out,
    '    for _, h in ipairs(hazards) do\n        if aabb(player.x, player.y, PW, PH, h.x, h.y, h.w, h.h) then hit = true end\n    end',
    String.raw`
    -- R1 巡逻敌人碰撞：复用危险区扣血重生路径并单独计数。
    for _, e in ipairs(enemies) do
        if not hit and aabb(player.x, player.y, PW, PH, e.x, e.y, e.w, e.h) then
            hit = true
            enemy_hits = enemy_hits + 1
        end
    end`,
    'R1 敌人碰撞');
  out = insertAfter(out,
    '    local slist = {}',
    String.raw`    local elist = {}
    for _, e in ipairs(enemies) do elist[#elist + 1] = { x = e.x, y = e.y, w = e.w, h = e.h, base_x = e.base_x } end
`,
    'R1 snapshot 敌人');
  out = insertBefore(out,
    '        platforms = plist, stars = slist,',
    '        air_jumps = air_jumps, air_jump_count = air_jump_count, enemy_hits = enemy_hits,\n        enemies = elist, ',
    'R1 snapshot 字段');
  out = insertBefore(out,
    '    if failed > 0 then',
    String.raw`    -- ⑬ R1 二段跳：地面起跳不消耗空中跳；空中按跳跃沿消耗一次；落地后重置。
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

`,
    'R1 自检追加');
  return out;
}

function patchGameR1(src) {
  assertAbsent(src, ['r_enemy_', 'r_hud_cp', 'r_cp_'], 'R0 game');
  let out = src;
  out = insertAfter(out,
    '    ui.clear("r_hazard_1")',
    '\n    for i = 1, #st.enemies do ui.clear("r_enemy_" .. i) end',
    'R1 敌人清理');
  out = insertBefore(out,
    '    local gx = screen_x(1760.0, cam_x)',
    String.raw`    for i, e in ipairs(st.enemies) do
        local ex = screen_x(e.x, cam_x)
        if ex > -40 and ex < VIEW_W + 40 then
            ui.panel("r_enemy_" .. i, ex, e.y, e.w, e.h, 0.94, 0.42, 0.24, 1.0)
            ui.layer("r_enemy_" .. i, 2, i + 40)
        end
    end
`,
    'R1 敌人绘制');
  out = replaceOnce(out,
    '    local hint = "A/D OR ARROWS TO MOVE  -  SPACE TO JUMP  -  R TO RESTART"',
    '    local hint = "A/D OR ARROWS TO MOVE  -  SPACE/DOUBLE JUMP  -  R TO RESTART"',
    'R1 HUD 提示');
  return out;
}

// ---------------------------------------------------------------------------
// Round 2 增量：检查点激活与最近检查点复活（未激活时仍回起点，保持旧断言）
// ---------------------------------------------------------------------------
function patchCoreR2(src) {
  assertAbsent(src, ['local checkpoints =', 'checkpoint_hits', 'checkpoint = checkpoint'], 'R1 core');
  let out = src;
  out = insertBefore(out,
    'local player = {}',
    'local checkpoints = { { x = 700, y = 400 }, { x = 1250, y = 480 } }\n',
    'R2 检查点表');
  out = insertAfter(out,
    'local air_jumps, air_jump_count, enemy_hits, prev_jump = MAX_AIR_JUMPS, 0, 0, false',
    '\nlocal checkpoint, checkpoint_hits = 0, 0',
    'R2 状态变量');
  out = replaceOnce(out,
    '    player.x, player.y = START_X, START_Y',
    '    local cp = checkpoint > 0 and checkpoints[checkpoint] or nil\n    player.x, player.y = cp and cp.x or START_X, cp and (cp.y - PH - 4.0) or START_Y',
    'R2 respawn 检查点');
  out = insertAfter(out,
    '    air_jumps, air_jump_count, enemy_hits, prev_jump = MAX_AIR_JUMPS, 0, 0, false\n    for _, e in ipairs(enemies) do e.x = e.base_x end',
    '\n    checkpoint, checkpoint_hits = 0, 0',
    'R2 reset 重置');
  out = insertAfter(out,
    '    -- 危险区 / 坠落出界。',
    String.raw`    -- R2 检查点：按关卡顺序激活，不回退。
    for i, c in ipairs(checkpoints) do
        if i > checkpoint and aabb(player.x, player.y, PW, PH, c.x - 18, c.y - 60, 36, 60) then
            checkpoint = i
            checkpoint_hits = checkpoint_hits + 1
        end
    end
`,
    'R2 检查点激活');
  out = insertBefore(out,
    '        platforms = plist, stars = slist,',
    '        checkpoints = checkpoints, checkpoint = checkpoint, checkpoint_hits = checkpoint_hits,\n        ',
    'R2 snapshot 字段');
  out = insertBefore(out,
    '    if failed > 0 then',
    String.raw`    -- ⑮ R2 检查点：到达后激活，死亡重生到最近检查点；未激活仍回起点。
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

`,
    'R2 自检追加');
  return out;
}

function patchGameR2(src) {
  assertAbsent(src, ['r_hud_cp', 'r_cp_'], 'R1 game');
  let out = src;
  out = insertAfter(out,
    '    for i = 1, #st.enemies do ui.clear("r_enemy_" .. i) end',
    '\n    ui.clear("r_hud_cp")\n    for i = 1, #st.checkpoints do ui.clear("r_cp_" .. i) end',
    'R2 检查点清理');
  out = insertBefore(out,
    '    local gx = screen_x(1760.0, cam_x)',
    String.raw`    for i, c in ipairs(st.checkpoints) do
        local cx = screen_x(c.x, cam_x)
        if cx > -40 and cx < VIEW_W + 40 then
            local active = i <= st.checkpoint
            ui.panel("r_cp_" .. i, cx, c.y - 60.0, 6.0, 60.0,
                active and 0.28 or 0.72, active and 0.86 or 0.62, active and 0.52 or 0.36, 1.0)
            ui.layer("r_cp_" .. i, 1, i + 50)
        end
    end
`,
    'R2 检查点绘制');
  out = insertAfter(out,
    '    ui.render_layer("r_hud_hp", "screen_ui")',
    String.raw`
    ui.text_at("r_hud_cp", 640.0, 128.0,
        string.format("CHECKPOINT %d/2   AIR JUMPS %d", st.checkpoint, st.air_jump_count), 1.0, 18, "center")
    ui.layer("r_hud_cp", HUD_ORDER, 5)`,
    'R2 检查点 HUD');
  out = insertAfter(out,
    '        "r_hud_title", "r_hud_score", "r_hud_hp", "r_hud_progress", "r_hud_hint",',
    '\n        "r_hud_cp",',
    'R2 on_destroy 清理');
  return out;
}

// ---------------------------------------------------------------------------
// MCP stdio 编排（与 M92-16 同构，授权与工具面零改动）
// ---------------------------------------------------------------------------
function startMcp(cwd, extraEnv = {}) {
  const child = spawn(editor, ['--project', project, '--mcp-stdio'], {
    cwd,
    env: { ...process.env, RUSTLUA_EDITOR_AI_AUTO_T1: '1', ...extraEnv },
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
      } catch { /* stdout 只走协议帧 */ }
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
  return { call, stop };
}

const toolText = (result) => (result?.content ?? []).map((b) => b.text ?? '').join(' ').trim();
const structured = (result) => result.structuredContent ?? {};
const log = (text) => console.log(`[iterate] ${text}`);

const stats = {
  resources_read: 0,
  tools_call: 0,
  tools_ok: 0,
  expected_rejections: 0,
  rounds: {},
  phases: {},
  evidence: {},
};

function readAudit() {
  return fs.readFileSync(auditFile, 'utf8').trim().split('\n').map((line) => JSON.parse(line));
}
function auditSummary() {
  const lines = readAudit();
  return {
    file: path.relative(repoRoot, auditFile).replace(/\\/g, '/'),
    entries: lines.length,
    allow: lines.filter((e) => e.decision === 'allow').length,
    deny: lines.filter((e) => e.decision === 'deny').length,
  };
}

function makeSession(mcp) {
  async function call(method, params) {
    const response = await mcp.call(method, params);
    if (response.error) throw new Error(`JSON-RPC ${method} 错误：${JSON.stringify(response.error)}`);
    return response.result;
  }
  async function tool(name, arguments_ = {}, expectedError = false) {
    stats.tools_call += 1;
    const result = await call('tools/call', { name, arguments: arguments_ });
    if (result.isError) {
      if (expectedError) {
        stats.expected_rejections += 1;
        return { error: toolText(result) };
      }
      throw new Error(`tool ${name} 失败：${toolText(result)}`);
    }
    stats.tools_ok += 1;
    assert(!expectedError, `预期被拒绝的 tool ${name} 竟然成功`);
    return result;
  }
  async function resource(uri) {
    const result = await call('resources/read', { uri });
    stats.resources_read += 1;
    const text = result?.contents?.[0]?.text ?? '';
    assert(text.length > 100, `资源 ${uri} 内容为空`);
    return text;
  }
  return { call, tool, resource };
}

function selfTestExpr(source) {
  return `(function(src) local f = load(src); assert(f, 'load failed'); return f() end)(${JSON.stringify(source)}).self_test()`;
}

function layerProbeExpr(coreSource, gameSource, expectCallsGreaterThan) {
  return `(function(coreSrc, gameSrc)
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
  local game = assert(load(gameSrc, "game", "t", env))()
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
  assert(calls > ${expectCallsGreaterThan}, "渐进迭代应增加 UI 绘制调用")
  assert(string.find(ret, "phase=playing", 1, true), "更新返回玩法状态")
  return string.format("ok world_ui=%d screen_ui=%d ui_calls=%d", world_count, screen_count, calls)
end)(${JSON.stringify(coreSource)}, ${JSON.stringify(gameSource)})`;
}

function runGameLaunch() {
  fs.mkdirSync(path.dirname(launchLogPath), { recursive: true });
  const run = spawnSync(game, ['--project', project], {
    cwd: path.join(repoRoot, 'engine'),
    encoding: 'utf8',
    timeout: 8000,
  });
  originalWriteFileSync(launchLogPath, (run.stdout ?? '') + (run.stderr ?? ''), 'utf8');
  const text = (run.stdout ?? '') + (run.stderr ?? '');
  const frames = [...text.matchAll(/frames=(\d+)/g)].map((m) => Number(m[1]));
  const luaMs = [...text.matchAll(/lua_ms=([0-9.]+)/g)].map((m) => Number(m[1]));
  const maxFrame = frames.length ? Math.max(...frames) : 0;
  const maxLua = luaMs.length ? Math.max(...luaMs) : 0;
  const errors = (text.match(/ERROR|nil value/g) ?? []).length;
  assert(maxFrame >= 600, `真实启动未进入稳定帧循环：max frames=${maxFrame}`);
  assert(maxLua > 0.0, `真实启动未观测到非零 lua_ms：${maxLua}`);
  assert(errors === 0, `真实启动出现 ${errors} 处 ERROR / nil value`);
  return { max_frames: maxFrame, max_lua_ms: maxLua, errors, log: path.relative(repoRoot, launchLogPath).replace(/\\/g, '/') };
}

function externalGates() {
  const gates = {};
  for (const [key, cmd] of [['game_check', game], ['editor_check', editor]]) {
    const run = spawnSync(cmd, ['--project', project, '--check'], {
      cwd: path.join(repoRoot, 'engine'), encoding: 'utf8', timeout: 120_000,
    });
    gates[key] = {
      exit: run.status,
      stdout: (run.stdout ?? '').trim().split('\n').slice(0, 6),
      stderr: (run.stderr ?? '').trim().split('\n').slice(0, 4),
    };
    assert(run.status === 0, `${key} 失败：${gates[key].stdout.join(' | ')} ${gates[key].stderr.join(' | ')}`);
  }
  return gates;
}

async function main() {
  const grant = writeGrant();
  const coreFile = path.join(project, 'scripts', 'runner_core.lua');
  const gameFile = path.join(project, 'scripts', 'runner_game.lua');

  const core0 = norm(fs.readFileSync(coreFile, 'utf8'));
  const game0 = norm(fs.readFileSync(gameFile, 'utf8'));
  const snapshot0 = projectSnapshot();
  const audit0 = auditSummary();
  const baselineCheck = `ok checks=44 failed=0`;
  stats.evidence.baseline = {
    core_sha256: sha256(core0),
    game_sha256: sha256(game0),
    scene_sha256: sha256(fs.readFileSync(path.join(project, 'scenes', 'runner.scene'))),
    audit: audit0,
  };
  assert(stats.evidence.baseline.scene_sha256.length === 64, '既有场景可读');

  const mcp = startMcp(path.join(repoRoot, 'engine'), {
    RUSTLUA_EDITOR_AI_UNATTENDED_GRANT: grantPath,
  });
  const s = makeSession(mcp);
  let treeBaseline;
  let uiRevisionBaseline;
  let r0SelfTest;
  let r0LayerProbe;

  try {
    // ① 契约与既有工程基线（不 reset、不新建）。
    const init = await s.call('initialize', {
      protocolVersion: '2024-11-05', capabilities: {},
      clientInfo: { name: 'rustlua-runner-iterator', version: '1' },
    });
    assert(String(init.instructions ?? '').includes('rustlua://'), 'initialize 指向 MCP 资源');
    const toolList = await s.call('tools/list', {});
    const surface = JSON.parse(fs.readFileSync(
      path.join(repoRoot, 'engine', 'crates', 'rustlua-editor-ai', 'ai_tool_surface.json'), 'utf8'));
    assert(
      JSON.stringify((toolList.tools ?? []).map((t) => t.name).sort())
        === JSON.stringify(surface.tools.map((t) => t.name).sort()),
      'MCP tool 面与 ai_tool_surface.json 不一致（迭代不改工具面，只复用当前基线）',
    );
    for (const uri of [
      'rustlua://scene/schema', 'rustlua://lua-api/surface', 'rustlua://components',
      'rustlua://ui/guide', 'rustlua://project/config', 'rustlua://lua-api/docs',
    ]) await s.resource(uri);
    const config = structured(await s.tool('get_project_config'));
    assert(config.project_toml?.includes('main_script = "scripts/main.lua"'), '读到既有工程清单');
    await s.tool('open_scene', { path: 'scenes/runner.scene' });
    treeBaseline = structured(await s.tool('get_scene_tree'));
    assert(treeBaseline.scene === 'runner' && treeBaseline.entities.length === 2, '既有场景树已打开');
    const uiBaseline = structured(await s.tool('ui_export_spec', { document: 'ui/runner_help.ui.json' }));
    uiRevisionBaseline = String(uiBaseline.revision);
    assert(Number(uiRevisionBaseline) > 0, '既有 UI 预设可读');

    r0SelfTest = structured(await s.tool('eval_lua_readonly', { expression: selfTestExpr(core0) }));
    assert(typeof r0SelfTest === 'string' && r0SelfTest.startsWith(baselineCheck),
      `既有工程基线自检应为 ${baselineCheck}...，实际 ${r0SelfTest}`);
    r0LayerProbe = structured(await s.tool('eval_lua_readonly', {
      expression: layerProbeExpr(core0, game0, 0),
    }));
    assert(r0LayerProbe.startsWith('ok world_ui=2 screen_ui=5'), `基线分层探针：${r0LayerProbe}`);
    stats.evidence.baseline.self_test = r0SelfTest;
    stats.evidence.baseline.layer_probe = r0LayerProbe;
    stats.evidence.baseline.ui_revision = uiRevisionBaseline;
    stats.phases.baseline = 'ok';
    log(`① 既有基线核对完成：${r0SelfTest}；${r0LayerProbe}；ui_revision=${uiRevisionBaseline}`);

    // ② 迭代态安全反例：幻觉 Lua API 与越界路径仍被拒绝，且既有文件字节不变。
    const deniedApi = await s.tool('write_lua_script', {
      path: 'scripts/hallucinated_iter.lua', code: 'entity.fly_to_moon(1)\n',
    }, true);
    assert(deniedApi.error.includes('Lua API 校验失败'), '迭代态幻觉 API 仍被拦');
    assert(!fs.existsSync(path.join(project, 'scripts', 'hallucinated_iter.lua')), '幻觉脚本不得落盘');
    const deniedPath = await s.tool('write_lua_script', {
      path: '../escape_iter.lua', code: 'return 1\n',
    }, true);
    assert(deniedPath.error.includes('路径回溯') || deniedPath.error.includes('工程内相对路径'), '越界路径仍被拦');
    assert(sha256(norm(fs.readFileSync(coreFile, 'utf8'))) === stats.evidence.baseline.core_sha256, '反例不改动既有内核');
    stats.phases.gate = 'ok';
    log('② 迭代态安全网关反例通过（幻觉 API / 越界路径均拒绝，既有文件零改动）');

    // ③ 连续两轮增量玩法迭代。
    const rounds = [
      {
        name: 'R1-double-jump-and-patrol-enemies',
        corePatch: patchCoreR1,
        gamePatch: patchGameR1,
        prevCore: core0,
        prevGame: game0,
        prevSelfTestPrefix: selfTestPrefix(core0),
        minChecks: 44,
        minCalls: 0,
        expectedNewTokens: ['MAX_AIR_JUMPS', 'local enemies =', 'air_jump_count'],
      },
      {
        name: 'R2-checkpoint-respawn',
        corePatch: patchCoreR2,
        gamePatch: patchGameR2,
        prevCore: null, // 由上一轮结果填入
        prevGame: null,
        prevSelfTestPrefix: null,
        minChecks: 0,
        minCalls: 0,
        expectedNewTokens: ['local checkpoints =', 'checkpoint_hits', 'r_hud_cp'],
      },
    ];

    let auditBeforeRound = audit0;
    let snapshotBefore = snapshot0;
    for (let i = 0; i < rounds.length; i += 1) {
      const round = rounds[i];
      const baseCore = i === 0 ? core0 : norm(fs.readFileSync(coreFile, 'utf8'));
      const baseGame = i === 0 ? game0 : norm(fs.readFileSync(gameFile, 'utf8'));
      if (i > 0) {
        round.prevCore = rounds[i - 1].outCore;
        round.prevGame = rounds[i - 1].outGame;
        round.prevSelfTestPrefix = selfTestPrefix(rounds[i - 1].outCore);
        round.minChecks = rounds[i - 1].checks;
        round.minCalls = rounds[i - 1].ui_calls;
      }
      assert(baseCore === round.prevCore && baseGame === round.prevGame, `Round ${i + 1} 起点与上一轮落盘源码一致`);
      const outCore = round.corePatch(baseCore);
      const outGame = round.gamePatch(baseGame);
      for (const token of round.expectedNewTokens) {
        assert(outCore.includes(token) || outGame.includes(token), `${round.name} 应引入 ${token}`);
      }
      // 既有 44 项（及上一轮）self_test 断言必须逐字节保留，只在尾部追加。
      const prefix = selfTestPrefix(outCore);
      assert(prefix.startsWith(round.prevSelfTestPrefix), `${round.name} 既有自检断言未逐字节保留`);
      assert(prefix.length > round.prevSelfTestPrefix.length, `${round.name} 必须追加新自检用例`);

      // 落盘前先在只读 Lua VM 预演自检与分层：补丁有缺陷时不污染工程与审计。
      const preSelf = structured(await s.tool('eval_lua_readonly', { expression: selfTestExpr(outCore) }));
      assert(typeof preSelf === 'string' && preSelf.startsWith('ok '),
        `${round.name} 落盘前预演自检失败：${preSelf}`);
      const preLayer = structured(await s.tool('eval_lua_readonly', {
        expression: layerProbeExpr(outCore, outGame, round.minCalls),
      }));
      assert(preLayer.startsWith('ok world_ui=2 screen_ui=5'),
        `${round.name} 落盘前预演分层失败：${preLayer}`);

      for (const [file, code] of [
        ['scripts/runner_core.lua', outCore],
        ['scripts/runner_game.lua', outGame],
      ]) {
        const written = structured(await s.tool('write_lua_script', { path: file, code }));
        assert(written.result === 'written', `${round.name} 经 MCP 写回 ${file}`);
      }
      assert(norm(fs.readFileSync(coreFile, 'utf8')) === outCore, `${round.name} 内核落盘一致`);
      assert(norm(fs.readFileSync(gameFile, 'utf8')) === outGame, `${round.name} 胶水落盘一致`);
      const snapshotAfter = projectSnapshot();
      assertOnlyLuaChanged(snapshotBefore, snapshotAfter,
        ['scripts/runner_core.lua', 'scripts/runner_game.lua'], round.name);
      snapshotBefore = snapshotAfter;

      const selfTest = structured(await s.tool('eval_lua_readonly', { expression: selfTestExpr(outCore) }));
      assert(typeof selfTest === 'string' && selfTest.startsWith('ok '), `${round.name} 自检失败：${selfTest}`);
      const checks = Number(selfTest.match(/checks=(\d+)/)[1]);
      assert(checks > round.minChecks, `${round.name} 自检数必须严格递增：${checks} > ${round.minChecks}`);

      const layerProbe = structured(await s.tool('eval_lua_readonly', {
        expression: layerProbeExpr(outCore, outGame, round.minCalls),
      }));
      assert(layerProbe.startsWith('ok world_ui=2 screen_ui=5'), `${round.name} 分层契约回归：${layerProbe}`);
      const uiCalls = Number(layerProbe.match(/ui_calls=(\d+)/)[1]);

      const treeAfter = structured(await s.tool('get_scene_tree'));
      assert(JSON.stringify(treeAfter) === JSON.stringify(treeBaseline), `${round.name} 场景树不得改动`);
      const uiAfter = String(structured(await s.tool('ui_export_spec', {
        document: 'ui/runner_help.ui.json',
      })).revision);
      assert(uiAfter === uiRevisionBaseline, `${round.name} UI 预设 revision 不得改动`);
      assert(sha256(fs.readFileSync(path.join(project, 'scenes', 'runner.scene')))
        === stats.evidence.baseline.scene_sha256, `${round.name} .scene 字节不得改动`);

      const auditNow = auditSummary();
      assert(auditNow.entries > auditBeforeRound.entries, `${round.name} 写动作必须留审计`);
      auditBeforeRound = auditNow;

      round.outCore = outCore;
      round.outGame = outGame;
      round.checks = checks;
      round.ui_calls = uiCalls;
      stats.rounds[round.name] = {
        self_test: selfTest,
        checks,
        ui_calls: uiCalls,
        layer_probe: layerProbe,
        core_sha256: sha256(outCore),
        game_sha256: sha256(outGame),
        scene_unchanged: true,
        ui_revision: uiAfter,
        audit_entries: auditNow.entries,
        gates: externalGates(),
        launch: runGameLaunch(),
      };
      stats.phases[round.name] = 'ok';
      log(`③ ${round.name}：${selfTest}；${layerProbe}；audit=${auditNow.entries}；launch frames=${stats.rounds[round.name].launch.max_frames}`);
    }

    const play = await s.tool('set_play_state', { action: 'start' }, true);
    stats.evidence.play_attempt = play.error;
    log(`Play 边界读数：${play.error}`);
  } finally {
    mcp.stop();
  }

  // ④ 全新 MCP 进程重开：确认迭代后的工程资产与自检对新会话同样成立。
  const finalCore = norm(fs.readFileSync(coreFile, 'utf8'));
  const finalGame = norm(fs.readFileSync(gameFile, 'utf8'));
  const mcp2 = startMcp(path.join(repoRoot, 'engine'), {
    RUSTLUA_EDITOR_AI_UNATTENDED_GRANT: grantPath,
  });
  try {
    const s2 = makeSession(mcp2);
    await s2.call('initialize', {
      protocolVersion: '2024-11-05', capabilities: {},
      clientInfo: { name: 'rustlua-runner-iterate-verifier', version: '1' },
    });
    await s2.tool('open_scene', { path: 'scenes/runner.scene' });
    const tree = structured(await s2.tool('get_scene_tree'));
    assert(JSON.stringify(tree) === JSON.stringify(treeBaseline), '全新进程场景树保真');
    const check = structured(await s2.tool('eval_lua_readonly', { expression: selfTestExpr(finalCore) }));
    assert(check === stats.rounds['R2-checkpoint-respawn'].self_test, '全新进程迭代后自检读数一致');
    stats.evidence.reopen = {
      self_test: check,
      scene_unchanged: true,
      tools: stats.tools_ok,
    };
    stats.phases.reopen = 'ok';
  } finally {
    mcp2.stop();
  }

  // ⑤ 审计单调性与最终矩阵。
  const auditEnd = auditSummary();
  assert(auditEnd.entries > audit0.entries + 4, '两轮写动作在审计中单调递增');
  assert(auditEnd.deny >= audit0.deny + 2, '迭代态反例被记入 deny');
  stats.evidence.audit_before = audit0;
  stats.evidence.audit_after = auditEnd;
  stats.evidence.grant = {
    file: path.relative(repoRoot, grantPath).replace(/\\/g, '/'),
    allowed_tools: grant.allowed_tools,
    note: '与 M92-16 同一授权模型：同白名单、同工程根绑定、1 小时过期；未新增工具或权限',
  };
  stats.evidence.project_write_boundary = 'full-tree sha256 snapshot: 每轮除 scripts/runner_core.lua 与 scripts/runner_game.lua 外零文件改动（审计 JSONL 由 editor 进程追加）；全部游戏内容写回仅经 MCP write_lua_script';
  stats.phases.audit = 'ok';

  fs.mkdirSync(path.dirname(reportPath), { recursive: true });
  originalWriteFileSync(reportPath, JSON.stringify({
    project: path.relative(repoRoot, project).replace(/\\/g, '/'),
    stats,
    result: 'MCP_RUNNER_ITERATE_OK',
  }, null, 2) + '\n', 'utf8');
  console.log(`MCP_RUNNER_ITERATE_OK report=${path.relative(repoRoot, reportPath).replace(/\\/g, '/')} tools=${stats.tools_ok}/${stats.tools_call} audit=${audit0.entries}->${auditEnd.entries} checks=44->${stats.rounds['R1-double-jump-and-patrol-enemies'].checks}->${stats.rounds['R2-checkpoint-respawn'].checks}`);
}

main().catch((error) => {
  console.error(`MCP_RUNNER_ITERATE_FAIL ${error.stack ?? error.message}`);
  process.exit(1);
});
