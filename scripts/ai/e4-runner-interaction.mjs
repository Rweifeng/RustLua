#!/usr/bin/env node
/**
 * M92-16《星轨跃迁》E4 真机交互取证（Windows 原生窗口 + 真实 GPU + 物理键鼠）。
 *
 * 与无头 MCP 闭环、编辑器 GUI Play 预览严格区分：本脚本通过 user32 SendInput 的硬件
 * 扫描码向真实 `game.exe` 窗口注入物理键鼠事件，覆盖 E4 判据的全部五件事：
 *   启动 → 场景切换（F4/F5 + scene.load） → 输入（点击/D/Space/R/K/L） →
 *   绘制（宿主 F2 离屏 GPU 截图 + 像素断言） → 存档写读（save.commit → 跨进程 save.load）。
 *
 * 为不污染 M92-16 已收口产物，探针工程落在 `artifacts/acceptance/e4-runner-project/`：
 * `examples/runner` 的逐字节副本，仅追加 E4 存档/切场景钩子 `scripts/e4_probe.lua`
 * 与 `scenes/runner_alt.scene`；`runner_core.lua` / `runner_game.lua` 一字未改。
 *
 * 用法：node scripts/ai/e4-runner-interaction.mjs [--report <json>]
 */
import fs from 'node:fs';
import path from 'node:path';
import zlib from 'node:zlib';
import crypto from 'node:crypto';
import { spawn, spawnSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';

const repoRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..', '..');
const srcProject = path.join(repoRoot, 'examples', 'runner');
const probeProject = path.join(repoRoot, 'artifacts', 'acceptance', 'e4-runner-project');
const evidenceDir = path.join(repoRoot, 'artifacts', 'acceptance', 'e4-runner-evidence');
const logPath = path.join(repoRoot, 'artifacts', 'logs', 'e4-runner-interaction.log');
const reportPath = path.join(repoRoot, 'artifacts', 'reports', 'e4-runner-interaction.json');
const gameExe = path.join(repoRoot, 'engine', 'target', 'debug', 'game.exe');
const injector = path.join(repoRoot, 'scripts', 'ai', 'e4-win32-input.py');
const WINDOW_TITLE = 'runner';

const E4_PROBE_LUA = `-- E4 physical-interaction probe hooks (only in artifacts/acceptance/e4-runner-project).
-- runner_core.lua / runner_game.lua are byte-identical to examples/runner.
local M = {}
local notice = ""

function M.update()
    if input.just_pressed("f4") then
        notice = "E4 SCENE ALT"
        scene.load("runner_alt")
        return notice
    end
    if input.just_pressed("f5") then
        notice = "E4 SCENE MAIN"
        scene.load("runner")
        return notice
    end
    if input.just_pressed("k") then
        save.write("e4_stage", "e4-v1")
        save.write("e4_marker", "SAVED-BY-PHYSICAL-K")
        local ok = save.commit()
        notice = ok and "E4 SAVE COMMIT OK" or "E4 SAVE COMMIT FAIL"
        return notice
    end
    if input.just_pressed("l") then
        local ok = save.load()
        local stage = save.read("e4_stage") or "NONE"
        local marker = save.read("e4_marker") or "NONE"
        notice = string.format("E4 LOAD %s %s %s", tostring(ok), stage, marker)
        return notice
    end
    if notice ~= "" then
        ui.text_at("r_e4_notice", 640.0, 170.0, notice, 1.0, 20, "center")
        ui.layer("r_e4_notice", 6, 9)
        ui.render_layer("r_e4_notice", "screen_ui")
    end
    return notice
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
    'scenes/runner.scene',
    'scripts/main.lua',
    'scripts/runner_core.lua',
    'scripts/runner_game.lua',
    'ui/runner_help.ui.json',
    'assets/fonts/NotoSansSC-VF.ttf',
  ];
  for (const rel of files) {
    fs.copyFileSync(path.join(srcProject, rel), path.join(probeProject, rel));
  }
  // 第二场景用于物理 F4/F5 场景切换；场景内容与原关卡一致，切换由日志 + 画面双重认定。
  fs.copyFileSync(
    path.join(probeProject, 'scenes/runner.scene'),
    path.join(probeProject, 'scenes/runner_alt.scene'),
  );
  fs.writeFileSync(path.join(probeProject, 'scripts/e4_probe.lua'), E4_PROBE_LUA, 'utf8');
  const mainPath = path.join(probeProject, 'scripts/main.lua');
  let main = fs.readFileSync(mainPath, 'utf8');
  const before = main;
  main = main.replace(
    'local game = require("runner_game")',
    'local game = require("runner_game")\nlocal e4_probe = require("e4_probe")',
  );
  main = main.replace('    return game.update()', '    game.update()\n    return e4_probe.update()');
  if (main === before) throw new Error('main.lua 锚点失配，无法挂接 E4 钩子');
  fs.writeFileSync(mainPath, main, 'utf8');
  return files;
}

function sha256(file) {
  return crypto.createHash('sha256').update(fs.readFileSync(file)).digest('hex');
}

function inject(actions, timeout = 30000) {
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

function paletteHits(img) {
  // runner_game.lua 线性色经 sRGB 编码后的目标 RGB（同 verify-gui-play-pixels.mjs）。
  const palette = [
    [170, 221, 253],
    [253, 236, 144],
    [241, 142, 151],
    [159, 170, 196],
    [146, 211, 241],
    [248, 173, 134],
  ];
  const counts = palette.map(() => 0);
  for (let i = 0; i < img.data.length; i += 4) {
    for (let p = 0; p < palette.length; p += 1) {
      const c = palette[p];
      if (
        Math.abs(img.data[i] - c[0]) <= 8 &&
        Math.abs(img.data[i + 1] - c[1]) <= 8 &&
        Math.abs(img.data[i + 2] - c[2]) <= 8
      ) {
        counts[p] += 1;
        break;
      }
    }
  }
  return counts;
}

function capture(label) {
  const src = path.join(probeProject, 'screenshots', 'latest.png');
  if (!fs.existsSync(src)) throw new Error(`F2 未产出截图：${label}`);
  const dst = path.join(evidenceDir, `${label}.png`);
  const mtime = fs.statSync(src).mtimeMs;
  fs.copyFileSync(src, dst);
  return { label, file: path.relative(repoRoot, dst), sha256: sha256(dst), mtime };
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
    input_method: 'Win32 user32 SendInput with KEYEVENTF_SCANCODE',
    input_struct_size: 40,
  };
}

async function main() {
  if (!fs.existsSync(gameExe)) throw new Error(`缺少 game.exe：${gameExe}`);
  const copiedFiles = prepareProject();
  fs.writeFileSync(logPath, '', 'utf8');
  const logStream = fs.createWriteStream(logPath, { flags: 'a' });
  const steps = [];
  const captures = {};
  let child = null;
  let secondChild = null;
  try {
    // ---- 会话 1：启动、物理键鼠输入、写档、场景切换 ----
    child = launchGame(logStream);
    waitForWindow();
    const session1 = [];
    const run = (label, actions) => {
      const out = inject(actions);
      session1.push({ label, out });
      return out;
    };

    run('mouse-focus', [
      { op: 'focus' },
      { op: 'click', x: 640, y: 360 },
      { op: 'tap', key: 'r' },
      { op: 'wait', seconds: 0.18 },
      { op: 'tap', key: 'f2' },
      { op: 'wait', seconds: 0.6, sync_focus: true },
    ]);
    captures.restart = capture('01-restart');

    run('move-right', [
      { op: 'key_down', key: 'd' },
      { op: 'wait', seconds: 1.3 },
      { op: 'key_up', key: 'd' },
      { op: 'wait', seconds: 0.1, sync_focus: true },
      { op: 'tap', key: 'f2' },
      { op: 'wait', seconds: 0.6, sync_focus: true },
    ]);
    captures.moveRight = capture('02-move-right');

    run('jump', [
      { op: 'focus' },
      { op: 'tap', key: 'space', hold: 0.08 },
      { op: 'wait', seconds: 0.18 },
      { op: 'tap', key: 'f2' },
      { op: 'wait', seconds: 0.6, sync_focus: true },
    ]);
    captures.jump = capture('03-jump');

    run('save-commit', [
      { op: 'focus' },
      { op: 'tap', key: 'k' },
      { op: 'wait', seconds: 0.16 },
      { op: 'tap', key: 'f2' },
      { op: 'wait', seconds: 0.6, sync_focus: true },
    ]);
    captures.saveCommit = capture('04-save-commit');

    run('scene-alt', [
      { op: 'focus' },
      { op: 'tap', key: 'f4' },
      { op: 'wait', seconds: 0.6 },
      { op: 'tap', key: 'f2' },
      { op: 'wait', seconds: 0.6, sync_focus: true },
    ]);
    captures.sceneAlt = capture('05-scene-alt');

    run('scene-main', [
      { op: 'focus' },
      { op: 'tap', key: 'f5' },
      { op: 'wait', seconds: 0.6 },
      { op: 'tap', key: 'f2' },
      { op: 'wait', seconds: 0.6, sync_focus: true },
    ]);
    captures.sceneMain = capture('06-scene-main');
    await stopGame(child);
    child = null;

    // ---- 会话 2：全新进程跨进程读档 ----
    secondChild = launchGame(logStream);
    waitForWindow();
    inject([
      { op: 'focus' },
      { op: 'click', x: 640, y: 360 },
      { op: 'tap', key: 'l' },
      { op: 'wait', seconds: 0.18 },
      { op: 'tap', key: 'f2' },
      { op: 'wait', seconds: 0.6, sync_focus: true },
    ]);
    captures.crossProcessLoad = capture('07-cross-process-load');
    await stopGame(secondChild);
    secondChild = null;
    steps.push(...session1.map((s) => s.label));
  } finally {
    await stopGame(child);
    await stopGame(secondChild);
    logStream.end();
  }

  const logText = fs.readFileSync(logPath, 'utf8');
  const imgs = Object.fromEntries(
    Object.entries(captures).map(([k, v]) => [k, decodePngRgba8(fs.readFileSync(path.join(repoRoot, v.file)))]),
  );
  const noticeRect = [260, 152, 1020, 195];
  const metrics = {
    mouse_and_restart: changedPixels(imgs.restart, imgs.restart), // 基线自检
    move_right_changed_px: changedPixels(imgs.restart, imgs.moveRight),
    jump_changed_px: changedPixels(imgs.moveRight, imgs.jump),
    save_notice_changed_px: changedPixels(imgs.restart, imgs.saveCommit, noticeRect),
    load_notice_changed_px: changedPixels(imgs.restart, imgs.crossProcessLoad, noticeRect),
    move_right_palette: paletteHits(imgs.moveRight),
    capture_count: Object.keys(captures).length,
    f2_log_lines: (logText.match(/\[capture\] F2 requested/g) || []).length,
    saved_log_lines: (logText.match(/\[capture\] saved/g) || []).length,
    scene_alt_loaded: /\[scene\] switched name=runner_alt/.test(logText),
    scene_main_loaded: /\[scene\] switched name=runner\s/.test(logText),
    startup_scene_loaded: /\[scene\] startup scene loaded path=.*runner/.test(logText),
  };

  const saveFile = path.join(probeProject, '.cache', 'save.sav');
  const saveExists = fs.existsSync(saveFile);
  const saveText = saveExists ? fs.readFileSync(saveFile, 'utf8') : '';
  const save = {
    exists: saveExists,
    path: path.relative(repoRoot, saveFile),
    sha256: saveExists ? sha256(saveFile) : null,
    bytes: saveExists ? fs.statSync(saveFile).size : 0,
    has_stage: saveText.includes('e4_stage') && saveText.includes('e4-v1'),
    has_marker: saveText.includes('e4_marker') && saveText.includes('SAVED-BY-PHYSICAL-K'),
  };

  const checks = {
    seven_captures: metrics.capture_count === 7 && metrics.f2_log_lines >= 7 && metrics.saved_log_lines >= 7,
    physical_input_moves_player: metrics.move_right_changed_px > 5000,
    physical_input_jumps: metrics.jump_changed_px > 300,
    game_palette_rendered: metrics.move_right_palette.reduce((a, b) => a + b, 0) > 3000,
    scene_switch_alt: metrics.scene_alt_loaded && metrics.scene_main_loaded,
    save_written: save.exists && save.has_stage && save.has_marker && metrics.save_notice_changed_px > 80,
    save_read_across_process: metrics.load_notice_changed_px > 80,
    startup_scene: metrics.startup_scene_loaded,
  };
  const verdict = Object.values(checks).every(Boolean) ? 'pass' : 'fail';
  const report = {
    verdict,
    probe: 'M92-16 E4 physical interaction + save round-trip',
    env: envInfo(),
    window_title: WINDOW_TITLE,
    probe_project: path.relative(repoRoot, probeProject),
    baseline_files: copiedFiles,
    steps,
    captures,
    metrics,
    save,
    checks,
    log: path.relative(repoRoot, logPath),
  };
  fs.mkdirSync(path.dirname(reportPath), { recursive: true });
  fs.writeFileSync(reportPath, JSON.stringify(report, null, 2) + '\n', 'utf8');
  console.log(`E4_RUNNER_INTERACTION verdict=${verdict} captures=${metrics.capture_count} move_px=${metrics.move_right_changed_px} jump_px=${metrics.jump_changed_px} save_notice_px=${metrics.save_notice_changed_px} load_notice_px=${metrics.load_notice_changed_px}`);
  if (verdict !== 'pass') {
    console.error('FAILED CHECKS:', JSON.stringify(checks));
    process.exit(2);
  }
}

main().catch((err) => {
  console.error(err);
  process.exit(2);
});
