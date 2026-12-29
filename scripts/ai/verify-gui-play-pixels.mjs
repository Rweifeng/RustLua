#!/usr/bin/env node
/**
 * 校验 M92-14/16/17 的**真实窗口 GUI Play 预览 + 截图像素**证据。
 *
 * 输入是 `RUSTLUA_EDITOR_GUI_EVIDENCE` 证据运行器产出的目录（manifest.json /
 * summary.txt / *.png）。本脚本做三层独立断言，任何一层失败都判红：
 *
 *   1. harness 层：manifest 每张图都成功、DPI 实测与请求一致、lit_ratio 达标、
 *      summary.txt 的 `captures/failed/result` 与 manifest 一致，且存在 Play 步；
 *   2. 场景层：Play 截图相对非 Play 截图（edit-game / 2d）的亮度与像素分布有真实增量；
 *   3. 玩法像素层：逐色统计游戏 Lua 绘制的**确定性调色板**（线性色经 sRGB 编码后的
 *      目标 RGB），要求每个色板项在 Play 图中达到最小像素数，而非 Play 图中几乎为 0。
 *
 * 色板来自 `examples/<name>/scripts/*_game.lua` 的 ui.circle / ui.panel / ui.bar 调用；
 * 因而证明的是"编辑器 GUI 里的 Play 预览真的把这局游戏画出来了"，不是一张全亮占位图。
 *
 * 用法：
 *   node scripts/ai/verify-gui-play-pixels.mjs \
 *     --case match3=artifacts/acceptance/m92-14-match3 \
 *     --case runner=artifacts/acceptance/m92-16-runner \
 *     --report artifacts/reports/m92-gui-play-pixels.json
 */
import fs from 'node:fs';
import path from 'node:path';
import zlib from 'node:zlib';
import { fileURLToPath } from 'node:url';

const repoRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..', '..');

/** 每行每个色板项至少要有多少像素，才算该游戏元素真的画出来了（1920x1080 档）。 */
const PROFILES = {
  match3: {
    description: 'M92-14 《星糖消消乐》：8x8 棋盘 6 色糖果',
    // match3_game.lua COLORS 的线性 RGB 经 sRGB 编码后的像素值
    palette: [
      [250, 149, 162], // 红
      [254, 206, 129], // 橙
      [253, 239, 144], // 黄
      [158, 234, 173], // 绿
      [149, 206, 253], // 蓝
      [221, 173, 250], // 紫
    ],
    tolerance: 10,
    min_per_color: 300,
    min_total: 6000,
    max_baseline_total: 100,
    min_luma_delta: 0.015,
  },
  runner: {
    description: 'M92-16/17 《星轨跃迁》：玩家、星星、平台、危险区、巡逻敌人与 G09 分层 HUD',
    // runner_game.lua ui.panel / ui.circle / ui.bar 的线性 RGB 经 sRGB 编码（实测像素）
    palette: [
      [170, 221, 253], // 玩家方块 0.40,0.72,0.98
      [253, 236, 144], // 星星 0.98,0.84,0.28
      [241, 142, 151], // 危险区 / 血条 0.92,0.28,0.32
      [159, 170, 196], // 静态平台 0.36,0.42,0.58
      [146, 211, 241], // 移动平台 0.30,0.68,0.92
      [248, 173, 134], // 巡逻敌人 0.94,0.42,0.24（M92-17 R1 新增）
    ],
    tolerance: 8,
    min_per_color: 60,
    min_total: 3000,
    max_baseline_total: 100,
    min_luma_delta: 0.01,
  },
};

function parseArgs(argv) {
  const out = { cases: [], report: null, requireDebugger: false };
  for (let i = 0; i < argv.length; i += 1) {
    const a = argv[i];
    if (a === '--case') {
      const raw = argv[++i] ?? '';
      const eq = raw.indexOf('=');
      if (eq <= 0) throw new Error(`--case 需要 <name>=<dir>：${raw}`);
      out.cases.push({ name: raw.slice(0, eq), dir: path.resolve(repoRoot, raw.slice(eq + 1)) });
    } else if (a === '--report') out.report = path.resolve(repoRoot, argv[++i]);
    else if (a === '--require-debugger') out.requireDebugger = true;
    else if (a === '--help' || a === '-h') out.help = true;
    else throw new Error(`未知参数：${a}`);
  }
  return out;
}

const args = parseArgs(process.argv.slice(2));
if (args.help || args.cases.length === 0) {
  console.log('用法：node scripts/ai/verify-gui-play-pixels.mjs --case <match3|runner>=<证据目录> [--case ...] [--report <json>]');
  process.exit(args.help ? 0 : 2);
}

/** 最小 PNG 解码器：仅 8-bit RGB/RGBA、非隔行（image::RgbaImage 的标准输出）。 */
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
    offset += 12 + len; // 含 CRC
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
    throw new Error(`仅支持 8-bit RGB/RGBA 非隔行 PNG（depth=${bitDepth} color=${colorType} interlace=${interlace}）`);
  }
  const bpp = colorType === 6 ? 4 : 3;
  const stride = width * bpp;
  const raw = zlib.inflateSync(Buffer.concat(idat));
  if (raw.length < (stride + 1) * height) throw new Error('IDAT 数据不足');
  const out = Buffer.alloc(width * height * 4);
  let prev = Buffer.alloc(stride);
  for (let y = 0; y < height; y += 1) {
    const filter = raw[y * (stride + 1)];
    const line = Buffer.from(raw.subarray(y * (stride + 1) + 1, y * (stride + 1) + 1 + stride));
    for (let x = 0; x < stride; x += 1) {
      const a = x >= bpp ? line[x - bpp] : 0;
      const b = prev[x];
      const c = x >= bpp ? prev[x - bpp] : 0;
      let value = line[x];
      if (filter === 1) value += a;
      else if (filter === 2) value += b;
      else if (filter === 3) value += (a + b) >> 1;
      else if (filter === 4) {
        const p = a + b - c;
        const pa = Math.abs(p - a);
        const pb = Math.abs(p - b);
        const pc = Math.abs(p - c);
        value += pa <= pb && pa <= pc ? a : pb <= pc ? b : c;
      } else if (filter !== 0) throw new Error(`未知 PNG 滤波类型：${filter}`);
      line[x] = value & 0xff;
    }
    for (let x = 0; x < width; x += 1) {
      const src = x * bpp;
      const dst = (y * width + x) * 4;
      out[dst] = line[src];
      out[dst + 1] = line[src + 1];
      out[dst + 2] = line[src + 2];
      out[dst + 3] = bpp === 4 ? line[src + 3] : 255;
    }
    prev = line;
  }
  return { width, height, pixels: out };
}

function countPalette(image, palette, tolerance) {
  const counts = palette.map(() => 0);
  const { pixels } = image;
  for (let i = 0; i < pixels.length; i += 4) {
    const r = pixels[i];
    const g = pixels[i + 1];
    const b = pixels[i + 2];
    for (let s = 0; s < palette.length; s += 1) {
      const [pr, pg, pb] = palette[s];
      if (Math.abs(r - pr) <= tolerance && Math.abs(g - pg) <= tolerance && Math.abs(b - pb) <= tolerance) {
        counts[s] += 1;
        break;
      }
    }
  }
  return counts;
}

const failures = [];
const cases = [];

for (const { name, dir } of args.cases) {
  const profile = PROFILES[name];
  if (!profile) throw new Error(`未登记色板档案：${name}（可选：${Object.keys(PROFILES).join(', ')}）`);
  const manifestPath = path.join(dir, 'manifest.json');
  const summaryPath = path.join(dir, 'summary.txt');
  if (!fs.existsSync(manifestPath) || !fs.existsSync(summaryPath)) {
    failures.push(`${name}: 缺少 manifest.json 或 summary.txt（${dir}）`);
    continue;
  }
  const manifest = JSON.parse(fs.readFileSync(manifestPath, 'utf8'));
  const summary = fs.readFileSync(summaryPath, 'utf8');
  const captures = manifest.captures ?? [];
  const bad = captures.filter((c) => !c.file || c.error || c.lit_ratio < 0.2 || Math.abs(c.measured_pixels_per_point - c.requested_pixels_per_point) > 0.01);
  if (bad.length) failures.push(`${name}: ${bad.length} 张截图失败/黑屏/DPI 未收敛`);
  const play = captures.find((c) => c.label === 'dpi1.5-1280x720-play' && c.play === true);
  if (!play) failures.push(`${name}: 缺少 Play 态真窗口截图 dpi1.5-1280x720-play`);
  const summaryMatch = /captures=(\d+) failed=(\d+) result=(\w+)/.exec(summary);
  if (!summaryMatch || Number(summaryMatch[1]) !== captures.length || Number(summaryMatch[2]) !== 0 || summaryMatch[3] !== 'ok') {
    failures.push(`${name}: summary.txt 与 manifest 不一致或未全绿`);
  }
  // 断点命中位置记的是绝对路径（如 D:/…/examples/match3/scripts/main.lua:10），
  // 且继续之后可能命中下一帧的更深层脚本；因此分别断言「入口命中并继续」与「单帧步进」。
  const debuggerHit = /lua=.*[\\/]scripts[\\/]main\.lua:\d+ resumed=true/.test(summary)
    && /stepped=true/.test(summary);
  if (args.requireDebugger && !debuggerHit) {
    failures.push(`${name}: 调试证据步未命中/继续/步进（需 RUSTLUA_EDITOR_EVIDENCE_BREAKPOINT 指向真实 update 行）`);
  }
  const result = {
    case: name,
    description: profile.description,
    dir: path.relative(repoRoot, dir).replace(/\\/g, '/'),
    captures: captures.length,
    failed: bad.length,
    summary_result: summaryMatch?.[3] ?? 'missing',
    debugger_hit_resumed_stepped: debuggerHit,
    play_label: play?.label ?? null,
    play_image: play?.file ?? null,
    play_lit_ratio: play?.lit_ratio ?? null,
    play_mean_luma: play?.mean_luma ?? null,
    baseline_label: null,
    baseline_mean_luma: null,
    palette: profile.palette,
    tolerance: profile.tolerance,
    play_palette_counts: [],
    baseline_palette_counts: [],
    play_palette_total: 0,
    baseline_palette_total: 0,
    luma_delta: null,
    ok: false,
  };
  if (play && bad.length === 0) {
    const playImg = decodePngRgba8(fs.readFileSync(path.join(dir, play.file)));
    const baseline = captures.find((c) => c.label === 'dpi1.5-1280x720-edit-game' && c.play === false)
      ?? captures.find((c) => c.label === 'dpi1-1280x720-2d' && c.play === false);
    const baseImg = decodePngRgba8(fs.readFileSync(path.join(dir, baseline.file)));
    const playCounts = countPalette(playImg, profile.palette, profile.tolerance);
    const baseCounts = countPalette(baseImg, profile.palette, profile.tolerance);
    const playTotal = playCounts.reduce((a, b) => a + b, 0);
    const baseTotal = baseCounts.reduce((a, b) => a + b, 0);
    const lumaDelta = play.mean_luma - baseline.mean_luma;
    Object.assign(result, {
      baseline_label: baseline.label,
      baseline_image: baseline.file,
      baseline_mean_luma: baseline.mean_luma,
      play_palette_counts: playCounts,
      baseline_palette_counts: baseCounts,
      play_palette_total: playTotal,
      baseline_palette_total: baseTotal,
      luma_delta: Number(lumaDelta.toFixed(4)),
    });
    profile.palette.forEach((color, index) => {
      if (playCounts[index] < profile.min_per_color) {
        failures.push(`${name}: 色板 ${color.join(',')} 仅 ${playCounts[index]} px < ${profile.min_per_color}`);
      }
    });
    if (playTotal < profile.min_total) failures.push(`${name}: Play 色板总像素 ${playTotal} < ${profile.min_total}`);
    if (baseTotal > profile.max_baseline_total) failures.push(`${name}: 非 Play 基线色板像素 ${baseTotal} > ${profile.max_baseline_total}`);
    if (lumaDelta < profile.min_luma_delta) failures.push(`${name}: Play/非Play 平均亮度增量 ${lumaDelta.toFixed(4)} < ${profile.min_luma_delta}`);
    result.ok = true;
  }
  cases.push(result);
  console.log(
    `${name.padEnd(7)} captures=${captures.length} failed=${bad.length} play_px=${result.play_palette_total} ` +
    `baseline_px=${result.baseline_palette_total} luma_delta=${result.luma_delta} debugger=${result.debugger_hit_resumed_stepped}`
  );
}

const report = {
  kind: 'm92-gui-play-pixel-evidence',
  generated_at: new Date().toISOString(),
  verdict: failures.length === 0 ? 'pass' : 'fail',
  failures,
  cases,
};
if (args.report) {
  fs.mkdirSync(path.dirname(args.report), { recursive: true });
  fs.writeFileSync(args.report, `${JSON.stringify(report, null, 2)}\n`);
}
if (failures.length) {
  console.log(`GUI_PLAY_PIXELS_FAILED failures=${failures.length}`);
  failures.forEach((line) => console.log(`  - ${line}`));
  process.exit(1);
}
console.log(`GUI_PLAY_PIXELS_OK cases=${cases.length}`);
