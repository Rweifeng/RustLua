#!/usr/bin/env node
/**
 * M92-18《星糖消消乐》E4 真机交互取证（Windows 原生窗口 + 真实 GPU + 物理鼠标拖拽）。
 *
 * 与无头 MCP 闭环、编辑器 GUI Play 预览严格区分：本脚本通过 user32 SendInput 的物理鼠标事件
 * 向真实 `game.exe` 窗口注入拖拽（按下 → 分步移动 → 抬起）与物理键盘（F2 宿主截图 / R 重开），
 * 覆盖 M92-14 探针残留的「真实键鼠交互帧」：
 *   启动渲染棋盘 → 物理拖拽相邻两格交换并消除得分 → 物理 R 重开回到确定性初始棋盘。
 *
 * 判据不靠肉眼看图：游戏日志由探针钩子 `scripts/e4_probe.lua` 输出内核状态机读数
 * （`E4_MATCH3 moves/score/combo/board`，来自 `match3_core.snapshot()`），像素侧另比对
 * 「初始 / 拖拽高亮 / 交换后 / 重开后」四帧的差分与六色糖果调色板命中数。
 *
 * 为不污染 M92-14 已收口产物，探针工程落在 `artifacts/acceptance/e4-match3-project/`：
 * `examples/match3` 的逐字节副本，仅追加 E4 探针钩子 `scripts/e4_probe.lua` 并在 `main.lua`
 * 的 `update()` 尾部挂一行观察调用；`match3_core.lua` / `match3_game.lua` 一字未改。
 *
 * 用法：node scripts/ai/e4-match3-interaction.mjs [--report <json>]
 */
import fs from 'node:fs';
import path from 'node:path';
import zlib from 'node:zlib';
import crypto from 'node:crypto';
import { spawn, spawnSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';

const repoRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..', '..');
const srcProject = path.join(repoRoot, 'examples', 'match3');
const probeProject = path.join(repoRoot, 'artifacts', 'acceptance', 'e4-match3-project');
const evidenceDir = path.join(repoRoot, 'artifacts', 'acceptance', 'e4-match3-evidence');
const logPath = path.join(repoRoot, 'artifacts', 'logs', 'e4-match3-interaction.log');
const reportPath = path.join(repoRoot, 'artifacts', 'reports', 'e4-match3-interaction.json');
const gameExe = path.join(repoRoot, 'engine', 'target', 'debug', 'game.exe');
const injector = path.join(repoRoot, 'scripts', 'ai', 'e4-win32-input.py');
const WINDOW_TITLE = 'match3';

// 布局常量镜像 match3_game.lua：BOARD_X/Y=402/172，CELL=55，PITCH=60。
const BOARD_X = 402;
const BOARD_Y = 172;
const PITCH = 60;
// `match3_core.lua` 的 LCG 种子 20261228 决定的确定性初始棋盘（与 GPU golden 同一份快照）。
const EXPECTED_INITIAL_BOARD =
  '44564655' + '46213545' + '63266161' + '66525313' +
  '31135645' + '31663533' + '15164635' + '65123616';

const E4_PROBE_LUA = `-- E4 physical-interaction probe hook (only in artifacts/acceptance/e4-match3-project).
-- match3_core.lua / match3_game.lua are byte-identical to examples/match3.
local core = require("match3_core")

local M = {}
local last_sig = ""

local function board_str(board)
    local parts = {}
    for r = 1, 8 do
        for c = 1, 8 do parts[#parts + 1] = tostring(board[r][c]) end
    end
    return table.concat(parts)
end

function M.update()
    local st = core.snapshot()
    local board = board_str(st.board)
    local sig = string.format("%d|%d|%d|%s", st.moves, st.score, st.combo, board)
    if sig ~= last_sig then
        last_sig = sig
        log.info(string.format("E4_MATCH3 moves=%d score=%d combo=%d board=%s",
            st.moves, st.score, st.combo, board))
    end
end

return M
`;

function prepareProject() {
  fs.rmSync(probeProject, { recursive: true, force: true });
  fs.rmSync(evidenceDir, { recursive: true, force: true });
  for (const sub of ['scenes', 'scripts', 'ui', 'assets/fonts']) {
    fs.mkdirSync(path.join(probeProject, sub), { recursive: true });
  }
  fs.mkdirSync(evidenceDir, { recursive: true });
  const files = [
    'project.toml',
    'scenes/match3.scene',
    'scripts/main.lua',
    'scripts/match3_core.lua',
    'scripts/match3_game.lua',
    'ui/match3_help.ui.json',
    'assets/fonts/NotoSansSC-VF.ttf',
  ];
  for (const rel of files) {
    fs.copyFileSync(path.join(srcProject, rel), path.join(probeProject, rel));
  }
  fs.writeFileSync(path.join(probeProject, 'scripts/e4_probe.lua'), E4_PROBE_LUA, 'utf8');
  const mainPath = path.join(probeProject, 'scripts/main.lua');
  let main = fs.readFileSync(mainPath, 'utf8');
  const before = main;
  main = main.replace(
    'local game = require("match3_game")',
    'local game = require("match3_game")\nlocal e4_probe = require("e4_probe")',
  );
  main = main.replace('    return game.update()', '    local status = game.update()\n    e4_probe.update()\n    return status');
  if (main === before) throw new Error('main.lua 锚点失配，无法挂接 E4 钩子');
  fs.writeFileSync(mainPath, main, 'utf8');
  return files;
}

function sha256(file) {
  return crypto.createHash('sha256').update(fs.readFileSync(file)).digest('hex');
}

function inject(actions, timeout = 40000) {
  const res = spawnSync('python', [injector, JSON.stringify({ window_title: WINDOW_TITLE, actions })], {
    cwd: repoRoot,
    encoding: 'utf8',
    timeout,
  });
  if (res.status !== 0) {
    throw new Error(`user32 注入失败：${res.stderr || res.stdout}`);
  }
  return JSON.parse(res.stdout);
}

function waitForWindow(timeoutMs = 25000) {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    const out = inject([{ op: 'focus' }], 8000);
    if (out.actions[0].ok) return out;
    const pause = spawnSync('python', ['-c', 'import time; time.sleep(0.25)']);
    if (pause.status !== 0) throw new Error('等待窗口时暂停失败');
  }
  throw new Error(`窗口 ${WINDOW_TITLE} 在 ${timeoutMs}ms 内未进入前台`);
}

function launchGame(logStream) {
  const child = spawn(gameExe, ['--project', probeProject], {
    cwd: repoRoot,
    stdio: ['ignore', 'pipe', 'pipe'],
    env: { ...process.env, RUST_LOG: 'info' },
  });
  child.stdout.on('data', (buf) => logStream.write(buf));
  child.stderr.on('data', (buf) => logStream.write(buf));
  return child;
}

function stopGame(child) {
  if (!child || child.exitCode !== null) return Promise.resolve();
  child.kill('SIGTERM');
  return new Promise((resolve) => {
    const timer = setTimeout(() => {
      try { child.kill('SIGKILL'); } catch { /* already exited */ }
      resolve();
    }, 5000);
    child.once('exit', () => { clearTimeout(timer); resolve(); });
  });
}

/** 最小 8-bit RGB/RGBA 非隔行 PNG 解码器（与 verify-gui-play-pixels.mjs 同口径）。 */
function decodePngRgba8(buffer) {
  const sig = Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]);
  if (!buffer.subarray(0, 8).equals(sig)) throw new Error('PNG 签名错误');
  let offset = 8;
  let width = 0;
  let height = 0;
  let bitDepth = 0;
  let colorType = 0;
  let interlace = 0;
  const idat = [];
  while (offset + 12 <= buffer.length) {
    const len = buffer.readUInt32BE(offset);
    const type = buffer.toString('ascii', offset + 4, offset + 8);
    const data = buffer.subarray(offset + 8, offset + 8 + len);
    offset += 12 + len;
    if (type === 'IHDR') {
      width = data.readUInt32BE(0);
      height = data.readUInt32BE(4);
      bitDepth = data[8];
      colorType = data[9];
      interlace = data[12];
    } else if (type === 'IDAT') idat.push(data);
    else if (type === 'IEND') break;
  }
  if (bitDepth !== 8 || ![2, 6].includes(colorType) || interlace !== 0) {
    throw new Error(`不支持的 PNG 格式 depth=${bitDepth} color=${colorType} interlace=${interlace}`);
  }
  const bpp = colorType === 6 ? 4 : 3;
  const stride = width * bpp;
  const raw = zlib.inflateSync(Buffer.concat(idat));
  const out = Buffer.alloc(width * height * 4);
  let prev = Buffer.alloc(stride);
  for (let y = 0; y < height; y += 1) {
    const filter = raw[y * (stride + 1)];
    const scan = Buffer.from(raw.subarray(y * (stride + 1) + 1, y * (stride + 1) + 1 + stride));
    for (let i = 0; i < stride; i += 1) {
      const a = i >= bpp ? scan[i - bpp] : 0;
      const b = prev[i];
      const c = i >= bpp ? prev[i - bpp] : 0;
      switch (filter) {
        case 0: break;
        case 1: scan[i] = (scan[i] + a) & 255; break;
        case 2: scan[i] = (scan[i] + b) & 255; break;
        case 3: scan[i] = (scan[i] + ((a + b) >> 1)) & 255; break;
        case 4: {
          const p = a + b - c;
          const pa = Math.abs(p - a);
          const pb = Math.abs(p - b);
          const pc = Math.abs(p - c);
          scan[i] = (scan[i] + (pa <= pb && pa <= pc ? a : pb <= pc ? b : c)) & 255;
          break;
        }
        default: throw new Error(`未知 PNG filter=${filter}`);
      }
    }
    for (let x = 0; x < width; x += 1) {
      const si = x * bpp;
      const di = (y * width + x) * 4;
      out[di] = scan[si];
      out[di + 1] = scan[si + 1];
      out[di + 2] = scan[si + 2];
      out[di + 3] = bpp === 4 ? scan[si + 3] : 255;
    }
    prev = scan;
  }
  return { width, height, data: out };
}

function changedPixels(a, b, rect = null) {
  if (a.width !== b.width || a.height !== b.height) throw new Error('截图像素尺寸不一致');
  const x0 = rect ? rect[0] : 0;
  const y0 = rect ? rect[1] : 0;
  const x1 = rect ? rect[2] : a.width;
  const y1 = rect ? rect[3] : a.height;
  let count = 0;
  for (let y = y0; y < y1; y += 1) {
    for (let x = x0; x < x1; x += 1) {
      const i = (y * a.width + x) * 4;
      if (a.data[i] !== b.data[i] || a.data[i + 1] !== b.data[i + 1] || a.data[i + 2] !== b.data[i + 2]) {
        count += 1;
      }
    }
  }
  return count;
}

/** match3_game.lua COLORS 的线性 RGB 经 sRGB 编码后的像素值（与 verify-gui-play-pixels 同色板）。 */
function paletteHits(img) {
  const palette = [
    [250, 149, 162], // 红
    [254, 206, 129], // 橙
    [253, 239, 144], // 黄
    [158, 234, 173], // 绿
    [149, 206, 253], // 蓝
    [221, 173, 250], // 紫
  ];
  const counts = palette.map(() => 0);
  for (let i = 0; i < img.data.length; i += 4) {
    for (let p = 0; p < palette.length; p += 1) {
      const c = palette[p];
      if (
        Math.abs(img.data[i] - c[0]) <= 6 &&
        Math.abs(img.data[i + 1] - c[1]) <= 6 &&
        Math.abs(img.data[i + 2] - c[2]) <= 6
      ) {
        counts[p] += 1;
        break;
      }
    }
  }
  return counts;
}

/**
 * 每次 F2 都由宿主写出唯一命名的 `screenshots/myrmex-<epoch-ms>.png`（并更新 latest.png）。
 * 拖拽按下与抬起必须在**同一次**注入进程里完成（跨进程会丢失按键保持态），所以一次注入会
 * 产两张帧；这里按名字（时间戳）顺序取尚未认领的帧。
 */
const claimedShots = new Set();

function pendingShots() {
  const dir = path.join(probeProject, 'screenshots');
  if (!fs.existsSync(dir)) return [];
  return fs.readdirSync(dir)
    .filter((name) => /^myrmex-\d+\.png$/.test(name) && !claimedShots.has(name))
    .sort();
}

function capture(label, shotName = null) {
  const pending = pendingShots();
  const name = shotName ?? pending[0];
  if (!name || !pending.includes(name)) throw new Error(`F2 未产出预期截图：${label}`);
  claimedShots.add(name);
  const src = path.join(probeProject, 'screenshots', name);
  const dst = path.join(evidenceDir, `${label}.png`);
  fs.copyFileSync(src, dst);
  return { label, shot: name, file: path.relative(repoRoot, dst), sha256: sha256(dst) };
}

/** 从日志解析 E4_MATCH3 状态机读数（按输出顺序）。 */
function parseStates(logText) {
  const states = [];
  const re = /E4_MATCH3 moves=(\d+) score=(\d+) combo=(\d+) board=([1-9]{64})/g;
  let m;
  while ((m = re.exec(logText)) !== null) {
    states.push({ moves: Number(m[1]), score: Number(m[2]), combo: Number(m[3]), board: m[4] });
  }
  return states;
}

/** 探针日志经 createWriteStream 异步落盘，轮询等待到至少 `count` 条状态读数（最多 timeoutMs）。 */
async function waitForStates(count, timeoutMs = 8000) {
  const deadline = Date.now() + timeoutMs;
  let states = [];
  do {
    states = parseStates(fs.existsSync(logPath) ? fs.readFileSync(logPath, 'utf8') : '');
    if (states.length >= count) break;
    await new Promise((resolve) => setTimeout(resolve, 120));
  } while (Date.now() < deadline);
  return states;
}

/** 在此棋盘上找第一个「相邻交换后产生任意三连」的交换（行、列均为 0 基）。 */
function findWinningSwap(cells) {
  const at = (r, c) => cells[r * 8 + c];
  const hasMatch = (arr) => {
    for (let r = 0; r < 8; r += 1) {
      for (let c = 0; c < 6; c += 1) {
        const k = arr[r * 8 + c];
        if (k && arr[r * 8 + c] === k && arr[r * 8 + c + 2] === k && arr[r * 8 + c + 1] === k) return true;
      }
    }
    for (let c = 0; c < 8; c += 1) {
      for (let r = 0; r < 6; r += 1) {
        const k = arr[r * 8 + c];
        if (k && arr[(r + 1) * 8 + c] === k && arr[(r + 2) * 8 + c] === k) return true;
      }
    }
    return false;
  };
  for (let r = 0; r < 8; r += 1) {
    for (let c = 0; c < 8; c += 1) {
      for (const [dr, dc] of [[0, 1], [1, 0]]) {
        const nr = r + dr;
        const nc = c + dc;
        if (nr >= 8 || nc >= 8) continue;
        const arr = cells.split('');
        [arr[r * 8 + c], arr[nr * 8 + nc]] = [arr[nr * 8 + nc], arr[r * 8 + c]];
        if (hasMatch(arr)) return { r, c, nr, nc };
      }
    }
  }
  return null;
}

function cellCenter(r0, c0) {
  return [BOARD_X + c0 * PITCH + 27.5, BOARD_Y + r0 * PITCH + 27.5];
}

function envInfo() {
  const gpu = spawnSync('nvidia-smi', ['--query-gpu=name,driver_version', '--format=csv,noheader'], {
    encoding: 'utf8',
  });
  const os = spawnSync('python', ['-c', 'import platform; print(platform.platform())'], {
    encoding: 'utf8',
  });
  return {
    os: (os.stdout || '').trim() || process.platform,
    gpu: (gpu.stdout || '').trim() || 'unknown',
    backend: 'Vulkan / D3D12 (game.exe native window)',
    input_method: 'Win32 user32 SendInput mouse + KEYEVENTF_SCANCODE keys',
    input_struct_size: 40,
  };
}

async function main() {
  if (!fs.existsSync(gameExe)) throw new Error(`缺少 game.exe：${gameExe}`);
  const copiedFiles = prepareProject();
  fs.writeFileSync(logPath, '', 'utf8');
  const logStream = fs.createWriteStream(logPath, { flags: 'a' });
  const captures = {};
  let child = null;
  let dragBox = [0, 0, 0, 0];
  try {
    child = launchGame(logStream);
    waitForWindow();
    // ① 物理点击聚焦 + F2 初始帧。
    inject([
      { op: 'focus' },
      { op: 'mouse_move', x: 40, y: 700, steps: 1, step_delay: 0.02 },
      { op: 'wait', seconds: 0.12 },
      { op: 'tap', key: 'f2' },
      { op: 'wait', seconds: 0.6, sync_focus: true },
    ]);
    captures.initial = capture('01-initial');

    // 初始棋盘：确定性种子 + 与 match3_core 第一步快照一致。
    const initialStates = await waitForStates(1);
    if (initialStates.length === 0) throw new Error('探针钩子未输出 E4_MATCH3 初始状态');
    const initial = initialStates[0];
    if (initial.board !== EXPECTED_INITIAL_BOARD) {
      throw new Error(`初始棋盘与确定性期望不符：got=${initial.board}`);
    }
    if (initial.moves !== 0 || initial.score !== 0) {
      throw new Error(`初始状态应 moves=0 score=0：${JSON.stringify(initial)}`);
    }

    const swap = findWinningSwap(initial.board);
    if (!swap) throw new Error('确定性棋盘上找不到可消除的相邻交换');
    const [ax, ay] = cellCenter(swap.r, swap.c);
    const [bx, by] = cellCenter(swap.nr, swap.nc);
    dragBox = [ax, ay, bx, by];
    const dx = Math.sign(bx - ax);
    const dy = Math.sign(by - ay);

    // ② + ③ 一次注入内完成整段物理拖拽：按下 → 拖 24px（拖拽反馈帧 F2）→ 继续拖到目标格中心
    // → 抬起触发交换 → 等消除/下落动画结束 → F2 结算帧。按下与抬起必须在同一进程里完成，
    // 跨进程（两次 python 调用）之间按键保持态会丢，Lua 侧就看不到 mouse_just_released。
    inject([
      { op: 'focus' },
      { op: 'mouse_down', x: ax, y: ay, hold: 0.08 },
      { op: 'mouse_move', x: ax + dx * 24, y: ay + dy * 24, steps: 6, step_delay: 0.02 },
      { op: 'wait', seconds: 0.12 },
      { op: 'tap', key: 'f2' },
      { op: 'wait', seconds: 0.55 },
      { op: 'mouse_move', x: bx, y: by, steps: 6, step_delay: 0.02 },
      { op: 'wait', seconds: 0.08 },
      { op: 'mouse_up', x: bx, y: by },
      { op: 'wait', seconds: 2.4 },
      { op: 'tap', key: 'f2' },
      { op: 'wait', seconds: 0.65, sync_focus: true },
    ]);
    const dragged = pendingShots();
    if (dragged.length < 2) throw new Error(`整段拖拽应产出两张 F2 帧，实际 ${dragged.length}`);
    captures.dragHighlight = capture('02-drag-highlight', dragged[0]);
    captures.afterSwap = capture('03-after-swap', dragged[1]);

    // ④ 物理 R 重开 → F2 拍重开帧。
    inject([
      { op: 'focus' },
      { op: 'tap', key: 'r', hold: 0.06 },
      { op: 'wait', seconds: 0.5 },
      { op: 'tap', key: 'f2' },
      { op: 'wait', seconds: 0.6, sync_focus: true },
    ]);
    captures.afterRestart = capture('04-after-restart');
  } finally {
    await stopGame(child);
    logStream.end();
  }

  // Swap 后（moves=1）与物理 R 重开（moves=0 回初始棋盘）各是一条新读数。
  const states = await waitForStates(3);
  const logText = fs.readFileSync(logPath, 'utf8');
  const initial = states[0];
  const afterSwap = states.find((s) => s.moves >= 1);
  const afterRestart = states[states.length - 1];
  const swap0 = findWinningSwap(initial.board);

  const imgs = Object.fromEntries(
    Object.entries(captures).map(([k, v]) => [k, decodePngRgba8(fs.readFileSync(path.join(repoRoot, v.file)))]),
  );
  // 交换涉及的两格（0 基 → 1 基）各自格子矩形；棋盘整体矩形覆盖 8×8。
  const cellRect = (r0, c0) => [
    BOARD_X + c0 * PITCH,
    BOARD_Y + r0 * PITCH,
    BOARD_X + c0 * PITCH + 55,
    BOARD_Y + r0 * PITCH + 55,
  ];
  const [tr, tc] = [swap0.nr, swap0.nc];
  const targetRect = cellRect(Math.min(tr, swap0.r), tc);
  const boardRect = [BOARD_X, BOARD_Y, BOARD_X + 8 * PITCH - 5, BOARD_Y + 8 * PITCH - 5];

  const paletteInitial = paletteHits(imgs.initial);
  const metrics = {
    swap: swap0,
    drag_from_client: [dragBox[0], dragBox[1]].map((v) => Math.round(v * 10) / 10),
    drag_to_client: [dragBox[2], dragBox[3]].map((v) => Math.round(v * 10) / 10),
    initial_state: initial,
    after_swap_state: afterSwap ?? null,
    after_restart_state: afterRestart,
    state_transitions: states.length,
    drag_highlight_changed_px: changedPixels(imgs.initial, imgs.dragHighlight, targetRect),
    after_swap_changed_px: changedPixels(imgs.initial, imgs.afterSwap, boardRect),
    restart_board_changed_px: changedPixels(imgs.initial, imgs.afterRestart, boardRect),
    palette_initial: paletteInitial,
    palette_initial_total: paletteInitial.reduce((a, b) => a + b, 0),
    capture_count: Object.keys(captures).length,
    f2_log_lines: (logText.match(/\[capture\] F2 requested/g) || []).length,
    saved_log_lines: (logText.match(/\[capture\] saved/g) || []).length,
    startup_scene_loaded: /\[scene\] startup scene loaded path=.*match3/.test(logText),
  };

  const checks = {
    four_captures: metrics.capture_count === 4 && metrics.f2_log_lines >= 4 && metrics.saved_log_lines >= 4,
    deterministic_initial_board: initial.board === EXPECTED_INITIAL_BOARD && initial.moves === 0 && initial.score === 0,
    physical_drag_swaps_and_scores:
      !!afterSwap &&
      afterSwap.moves === 1 &&
      afterSwap.score >= 30 &&
      afterSwap.combo >= 1 &&
      afterSwap.board !== initial.board,
    drag_highlight_visible: metrics.drag_highlight_changed_px > 500,
    swap_pixels_changed: metrics.after_swap_changed_px > 2000,
    physical_r_restores_board:
      afterRestart.moves === 0 &&
      afterRestart.score === 0 &&
      afterRestart.board === EXPECTED_INITIAL_BOARD &&
      metrics.restart_board_changed_px === 0,
    game_palette_rendered: metrics.palette_initial_total > 10000,
    startup_scene: metrics.startup_scene_loaded,
  };
  const verdict = Object.values(checks).every(Boolean) ? 'pass' : 'fail';
  const report = {
    verdict,
    probe: 'M92-14/18 match3 E4 physical mouse drag + keyboard restart',
    env: envInfo(),
    window_title: WINDOW_TITLE,
    probe_project: path.relative(repoRoot, probeProject),
    baseline_files: copiedFiles,
    specs: { project: path.relative(repoRoot, srcProject), expected_initial_board: EXPECTED_INITIAL_BOARD },
    captures,
    metrics,
    checks,
    log: path.relative(repoRoot, logPath),
  };
  fs.mkdirSync(path.dirname(reportPath), { recursive: true });
  fs.writeFileSync(reportPath, JSON.stringify(report, null, 2) + '\n', 'utf8');
  console.log(`E4_MATCH3_INTERACTION verdict=${verdict} captures=${metrics.capture_count} drag_px=${metrics.drag_highlight_changed_px} swap_px=${metrics.after_swap_changed_px} restart_px=${metrics.restart_board_changed_px} moves=${afterSwap?.moves ?? -1} score=${afterSwap?.score ?? -1} palette=${metrics.palette_initial_total}`);
  if (verdict !== 'pass') {
    console.error('FAILED CHECKS:', JSON.stringify(checks));
    process.exit(2);
  }
}

main().catch((err) => {
  console.error(err);
  process.exit(2);
});
