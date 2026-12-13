#!/usr/bin/env node
// 平台证据矩阵门（M92-06）。
//
// 为什么需要它：`metrics/web-evidence.json` 与 `metrics/mobile-evidence.json` 各自只回答
// "这个平台登记了什么"，没有一个地方回答"这个平台**最高能算到哪一档**、这个结论什么时候到期"。
// 于是三种假绿都可能出现：
//   1. 只有产物就写成"平台通过"；
//   2. 模拟器/软件适配器被读成真机；
//   3. 一次取证永远绿色，没有到期日。
//
// 本门读 `metrics/platform-evidence.json`（分档矩阵），把每个平台的 `tier`（E0–E4）、
// `scope`（取证环境）、`status`、`review_by` 与它引用的 source 登记交叉裁定：
//   * `status=ok` 必须给齐声明的 tier 及其以下各档要求的证据键；
//   * `tier` 不得高于 `scope` 允许的上限（模拟器最高 E2，物理真机/原生窗口才到 E4）；
//   * `status=ok` 至少 E1；E4 必须另有交互与存档证据；
//   * `review_by` 到期后**无论 ok 还是 blocked** 都判红，必须先复核再续期；
//   * 矩阵与 source 的 status 必须一致，`*_sha256` 必须是 64 位十六进制。
//
// 默认 `--check` 只做策略裁定（CI checkout 没有 `artifacts/`）；本地持有原始证据时再跑
// `--audit-paths` 或 `scripts/verify/check-hardware-evidence-paths.mjs` 核对文件与哈希。
//
// 用法：
//   node scripts/verify/check-platform-evidence.mjs --check
//   node scripts/verify/check-platform-evidence.mjs --list
//   node scripts/verify/check-platform-evidence.mjs --audit-paths
//   node scripts/verify/check-platform-evidence.mjs --self-test
//
// 退出码：0 = 通过；2 = 判红（缺证据/分档越界/到期/格式坏/路径或哈希不符/自测失败）。
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import process from 'node:process';
import crypto from 'node:crypto';
import { fileURLToPath } from 'node:url';

const HERE = path.dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = path.resolve(HERE, '..', '..');
const MATRIX_REL = 'metrics/platform-evidence.json';

export const REQUIRED_PLATFORMS = ['windows', 'webgl2', 'wechat', 'android'];
export const TIERS = ['e0', 'e1', 'e2', 'e3', 'e4'];

function isNonEmptyString(value) {
  return typeof value === 'string' && value.trim().length > 0;
}

function isIsoDate(value) {
  return typeof value === 'string' && /^\d{4}-\d{2}-\d{2}$/.test(value);
}

function isSha256(value) {
  return typeof value === 'string' && /^[0-9a-fA-F]{64}$/.test(value);
}

function tierIndex(tier) {
  return TIERS.indexOf(tier);
}

function readJson(repoRoot, relative) {
  const file = path.join(repoRoot, relative);
  if (!fs.existsSync(file)) throw new Error(`登记文件缺失：${relative}`);
  return JSON.parse(fs.readFileSync(file, 'utf8'));
}

/** 读矩阵并做结构校验；返回矩阵对象。 */
export function readMatrix(repoRoot) {
  const data = readJson(repoRoot, MATRIX_REL);
  if (data?.schema !== 1) throw new Error(`${MATRIX_REL} 的 schema 必须是 1`);
  if (!isIsoDate(data?.updated)) throw new Error(`${MATRIX_REL} 的 updated 必须是 YYYY-MM-DD`);
  if (!isNonEmptyString(data?.owner)) throw new Error(`${MATRIX_REL} 的 owner 缺失`);

  if (!Array.isArray(data?.tiers) || data.tiers.length !== TIERS.length) {
    throw new Error(`${MATRIX_REL} 的 tiers 必须恰有 ${TIERS.length} 档`);
  }
  for (const [index, tier] of data.tiers.entries()) {
    if (tier?.id !== TIERS[index]) {
      throw new Error(`${MATRIX_REL} 的 tiers[${index}] 必须是 ${TIERS[index]}（实际 ${tier?.id}）`);
    }
    if (!isNonEmptyString(tier?.name)) throw new Error(`tiers.${tier.id}.name 缺失`);
    if (!Array.isArray(tier?.requires) || tier.requires.length === 0 || tier.requires.some((key) => !isNonEmptyString(key))) {
      throw new Error(`tiers.${tier.id}.requires 必须是非空键名数组`);
    }
  }

  if (!data?.scopes || typeof data.scopes !== 'object' || Array.isArray(data.scopes) || Object.keys(data.scopes).length === 0) {
    throw new Error(`${MATRIX_REL} 必须有非空 scopes 对象`);
  }
  for (const [scope, descriptor] of Object.entries(data.scopes)) {
    if (!descriptor || typeof descriptor !== 'object' || Array.isArray(descriptor)) {
      throw new Error(`scopes.${scope} 必须是对象`);
    }
    if (!TIERS.includes(descriptor.max_tier)) {
      throw new Error(`scopes.${scope}.max_tier 只能是 ${TIERS.join('/')}`);
    }
    if (!isNonEmptyString(descriptor.name)) throw new Error(`scopes.${scope}.name 缺失`);
  }

  if (!data?.platforms || typeof data.platforms !== 'object' || Array.isArray(data.platforms)) {
    throw new Error(`${MATRIX_REL} 必须有 platforms 对象`);
  }
  const actual = Object.keys(data.platforms).sort();
  const expected = [...REQUIRED_PLATFORMS].sort();
  if (actual.join('|') !== expected.join('|')) {
    throw new Error(`${MATRIX_REL} 的 platforms 必须恰为 ${expected.join(', ')}（实际 ${actual.join(', ')}）`);
  }

  for (const platform of REQUIRED_PLATFORMS) {
    const entry = data.platforms[platform];
    if (!entry || typeof entry !== 'object' || Array.isArray(entry)) {
      throw new Error(`platforms.${platform} 必须是对象`);
    }
    if (entry.status !== 'ok' && entry.status !== 'blocked') {
      throw new Error(`${platform}.status 只能是 ok 或 blocked（实际 ${JSON.stringify(entry.status)}）`);
    }
    if (!TIERS.includes(entry.tier)) {
      throw new Error(`${platform}.tier 只能是 ${TIERS.join('/')}（实际 ${JSON.stringify(entry.tier)}）`);
    }
    if (!data.scopes[entry.scope]) {
      throw new Error(`${platform}.scope 未登记：${JSON.stringify(entry.scope)}（已知 ${Object.keys(data.scopes).join(', ')}）`);
    }
    for (const key of ['since', 'review_by']) {
      if (!isIsoDate(entry[key])) throw new Error(`${platform}.${key} 必须是 YYYY-MM-DD`);
    }
    for (const key of ['owner', 'result', 'known_limits']) {
      if (!isNonEmptyString(entry[key])) throw new Error(`${platform}.${key} 缺失或不是字符串`);
    }
    if (entry.status === 'blocked' && !isNonEmptyString(entry.reason)) {
      throw new Error(`${platform}.status=blocked 时必须写明 reason`);
    }
    if (!isNonEmptyString(entry.source)) throw new Error(`${platform}.source 缺失`);
    if (entry.source_platform !== undefined && !isNonEmptyString(entry.source_platform)) {
      throw new Error(`${platform}.source_platform 必须是非空字符串`);
    }
    if (!entry.evidence || typeof entry.evidence !== 'object' || Array.isArray(entry.evidence) || Object.keys(entry.evidence).length === 0) {
      throw new Error(`${platform}.evidence 必须是非空对象`);
    }
    for (const [key, value] of Object.entries(entry.evidence)) {
      if (!isNonEmptyString(value)) throw new Error(`${platform}.evidence.${key} 必须是非空字符串`);
    }
    if (entry.evidence.registry !== entry.source) {
      throw new Error(`${platform}.evidence.registry 必须等于 source（${entry.source}）`);
    }
    if (!entry.tier_evidence || typeof entry.tier_evidence !== 'object' || Array.isArray(entry.tier_evidence)) {
      throw new Error(`${platform}.tier_evidence 必须是对象`);
    }
    for (const tier of TIERS) {
      const keys = entry.tier_evidence[tier];
      if (!Array.isArray(keys) || keys.length === 0 || keys.some((key) => !isNonEmptyString(key))) {
        throw new Error(`${platform}.tier_evidence.${tier} 必须是非空键名数组`);
      }
    }
  }
  return data;
}

/** 读平台引用的 source 登记；mobile 登记支持 source_platform 定位。 */
export function readSource(repoRoot, platform, entry) {
  const data = readJson(repoRoot, entry.source);
  if (entry.source_platform) {
    const found = data?.platforms?.[entry.source_platform];
    if (!found || typeof found !== 'object') {
      throw new Error(`${platform}.source_platform=${entry.source_platform} 在 ${entry.source} 里不存在`);
    }
    return found;
  }
  if (data?.status !== 'ok' && data?.status !== 'blocked') {
    throw new Error(`${entry.source} 缺 status=ok|blocked（矩阵需要单一平台登记）`);
  }
  return data;
}

/** 策略裁定；返回 errors 数组。 */
export function auditMatrix(repoRoot, matrix, today) {
  const errors = [];
  for (const platform of REQUIRED_PLATFORMS) {
    const entry = matrix.platforms[platform];
    const scope = matrix.scopes[entry.scope];
    let source;
    try {
      source = readSource(repoRoot, platform, entry);
    } catch (error) {
      errors.push(`${platform}: ${error.message}`);
      continue;
    }

    if (source.status !== entry.status) {
      errors.push(
        `${platform}: 矩阵 status=${entry.status}，但 ${entry.source} 是 ${JSON.stringify(source.status)}；` +
          '两边必须一致，不允许用矩阵把 blocked 洗成 ok（或反之）',
      );
    }

    if (tierIndex(entry.tier) > tierIndex(scope.max_tier)) {
      errors.push(
        `${platform}: tier=${entry.tier} 高于 scope=${entry.scope} 的上限 ${scope.max_tier}；` +
          '模拟器/软件适配器不得冒充硬件呈现或真机交互',
      );
    }

    const reviewBy = new Date(`${entry.review_by}T23:59:59Z`);
    if (entry.since > entry.review_by) {
      errors.push(`${platform}: since=${entry.since} 晚于 review_by=${entry.review_by}`);
    }
    if (Number.isNaN(reviewBy.getTime())) {
      errors.push(`${platform}.review_by 不是合法日期：${entry.review_by}`);
    } else if (today.getTime() > reviewBy.getTime()) {
      errors.push(
        `${platform}: 证据已过评审日 review_by=${entry.review_by}（status=${entry.status} tier=${entry.tier}）。` +
          '到期后必须重新取证或明确降档/blocked，不允许静默续绿。',
      );
    }

    if (entry.status === 'ok') {
      if (entry.tier === 'e0') {
        errors.push(`${platform}: status=ok 不能停在 E0（至少要有可执行的静态闭包 E1）`);
      }
      const evidence = source.evidence;
      if (!evidence || typeof evidence !== 'object' || Array.isArray(evidence)) {
        errors.push(`${platform}: ${entry.source} 的 status=ok 但缺 evidence 对象`);
      } else {
        const limit = tierIndex(entry.tier);
        for (let index = 0; index <= limit; index += 1) {
          const tier = TIERS[index];
          for (const key of entry.tier_evidence[tier]) {
            if (!isNonEmptyString(evidence[key])) {
              errors.push(
                `${platform}: tier=${entry.tier} 需要 ${tier} 证据 ${key}，但 ${entry.source} 没给`,
              );
            }
          }
        }
        for (const [key, value] of Object.entries(evidence)) {
          if (key.endsWith('_sha256') && isNonEmptyString(value) && !isSha256(value)) {
            errors.push(`${platform}: evidence.${key} 不是 64 位十六进制 SHA256：${value}`);
          }
        }
      }
    } else {
      const evidence = source.evidence;
      if (!evidence || typeof evidence !== 'object' || Object.keys(evidence).length === 0) {
        errors.push(`${platform}: status=blocked 时 source 必须有非空 evidence（至少一条环境/静态证据路径）`);
      }
    }

    if (entry.scope === 'devtools-simulator' && !/真机|physical/i.test(entry.known_limits)) {
      errors.push(`${platform}: scope=devtools-simulator 的 known_limits 必须明确写出"真机/physical"未验证`);
    }
    if (entry.scope === 'software-adapter' && !/软件|software|WARP|SwiftShader/i.test(entry.known_limits)) {
      errors.push(`${platform}: scope=software-adapter 的 known_limits 必须明确写出软件适配器边界`);
    }
  }
  return errors;
}

function looksLikeRepoPath(value) {
  return typeof value === 'string' && /^(artifacts|metrics|examples|baselines)[\\/]/.test(value);
}

function sha256File(repoRoot, relative) {
  return crypto.createHash('sha256').update(fs.readFileSync(path.join(repoRoot, relative))).digest('hex');
}

/** 本地路径/哈希审计；返回 { errors, files, hashes }。 */
export function auditPaths(repoRoot, matrix) {
  const errors = [];
  let files = 0;
  let hashes = 0;

  const checkFile = (label, value) => {
    if (!looksLikeRepoPath(value)) return false;
    const target = path.join(repoRoot, value.replace(/[\\/]+/g, path.sep));
    if (!fs.existsSync(target) || !fs.statSync(target).isFile()) {
      errors.push(`${label} 文件不存在：${value}`);
      return false;
    }
    files += 1;
    return true;
  };

  for (const platform of REQUIRED_PLATFORMS) {
    const entry = matrix.platforms[platform];
    for (const [key, value] of Object.entries(entry.evidence)) {
      checkFile(`${platform}.evidence.${key}`, value);
    }
    let source;
    try {
      source = readSource(repoRoot, platform, entry);
    } catch (error) {
      errors.push(`${platform}: ${error.message}`);
      continue;
    }
    const evidence = source.evidence ?? {};
    for (const [key, value] of Object.entries(evidence)) {
      checkFile(`${platform}.${key}`, value);
    }
    for (const [key, value] of Object.entries(evidence)) {
      if (!key.endsWith('_sha256') || !isNonEmptyString(value)) continue;
      const pathKey = key.slice(0, -'_sha256'.length);
      const relative = evidence[pathKey];
      if (!looksLikeRepoPath(relative)) continue;
      if (!checkFile(`${platform}.${pathKey}`, relative)) continue;
      if (!isSha256(value)) {
        errors.push(`${platform}.${key} 不是合法 SHA256：${value}`);
        continue;
      }
      const actual = sha256File(repoRoot, relative);
      hashes += 1;
      if (actual.toLowerCase() !== value.toLowerCase()) {
        errors.push(`${platform}.${key} SHA256 不符：${relative} actual=${actual} expected=${value}`);
      }
    }
  }
  return { errors, files, hashes };
}

function printStatus(matrix) {
  for (const platform of REQUIRED_PLATFORMS) {
    const entry = matrix.platforms[platform];
    console.log(
      `platform_evidence ${platform}=${entry.status} tier=${entry.tier} scope=${entry.scope} ` +
        `review_by=${entry.review_by}${entry.reason ? ` reason=${entry.reason}` : ''}`,
    );
  }
}

function selfTest() {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'platform-evidence-'));
  const cases = [];
  const hash = 'a'.repeat(64);
  const future = '2099-12-31';
  const past = '2000-01-01';

  const sources = () => ({
    'metrics/web-evidence.json': {
      schema: 1,
      status: 'ok',
      evidence: {
        bundle: 'artifacts/web/bundle.wasm',
        bundle_sha256: hash,
        runtime_report: 'artifacts/web/report.json',
        log: 'artifacts/web/run.log',
        screenshot: 'artifacts/web/shot.png',
        screenshot_sha256: hash,
        capability_probe: 'artifacts/web/probe.html',
        webgl2_renderer: 'ANGLE (NVIDIA, test)',
      },
    },
    'metrics/desktop-evidence.json': {
      schema: 1,
      status: 'ok',
      evidence: {
        executable: 'examples/game_api/builds/pc/game.exe',
        executable_sha256: hash,
        static_report: 'examples/game_api/builds/pc/release-manifest.json',
        gpu_report: 'artifacts/windows/gpu.log',
        runtime_report: 'artifacts/windows/run.log',
        screenshot: 'artifacts/windows/2d.png',
        screenshot_sha256: hash,
        screenshot_3d: 'artifacts/windows/3d.png',
        screenshot_3d_sha256: hash,
      },
    },
    'metrics/mobile-evidence.json': {
      schema: 1,
      platforms: {
        wechat: {
          status: 'ok',
          evidence: {
            device: 'test-device',
            bundle: 'artifacts/wechat/game.wasm',
            bundle_sha256: hash,
            static_report: 'artifacts/wechat/static.log',
            environment_probe: 'artifacts/wechat/env.md',
            runtime_report: 'artifacts/wechat/runtime.json',
          },
        },
        android: {
          status: 'blocked',
          reason: 'self-test',
          evidence: { environment_probe: 'artifacts/android/env.md' },
        },
      },
    },
  });

  const matrix = () => ({
    schema: 1,
    updated: '2026-12-13',
    owner: 'self-test',
    tiers: [
      { id: 'e0', name: '产物存在', requires: ['artifact'] },
      { id: 'e1', name: '静态闭包', requires: ['static_report'] },
      { id: 'e2', name: '软件启动', requires: ['runtime_report'] },
      { id: 'e3', name: '硬件呈现', requires: ['gpu_report', 'screenshot'] },
      { id: 'e4', name: '真机交互', requires: ['interaction_report', 'save_report'] },
    ],
    scopes: {
      'native-window': { max_tier: 'e4', name: '原生窗口' },
      'hardware-browser': { max_tier: 'e4', name: '硬件浏览器' },
      'devtools-simulator': { max_tier: 'e2', name: '模拟器' },
      'software-adapter': { max_tier: 'e2', name: '软件适配器' },
      none: { max_tier: 'e0', name: '无运行时' },
    },
    platforms: {
      windows: {
        status: 'ok',
        tier: 'e3',
        scope: 'native-window',
        since: '2026-12-13',
        review_by: future,
        owner: 'self-test',
        source: 'metrics/desktop-evidence.json',
        result: 'hardware presented',
        known_limits: 'one GPU',
        evidence: { registry: 'metrics/desktop-evidence.json', screenshot: 'artifacts/windows/2d.png' },
        tier_evidence: {
          e0: ['executable', 'executable_sha256'],
          e1: ['static_report'],
          e2: ['runtime_report'],
          e3: ['gpu_report', 'screenshot', 'screenshot_sha256', 'screenshot_3d', 'screenshot_3d_sha256'],
          e4: ['interaction_report', 'save_report'],
        },
      },
      webgl2: {
        status: 'ok',
        tier: 'e3',
        scope: 'hardware-browser',
        since: '2026-12-13',
        review_by: future,
        owner: 'self-test',
        source: 'metrics/web-evidence.json',
        result: 'gpu presented',
        known_limits: 'one browser',
        evidence: { registry: 'metrics/web-evidence.json', screenshot: 'artifacts/web/shot.png' },
        tier_evidence: {
          e0: ['bundle', 'bundle_sha256'],
          e1: ['log', 'capability_probe'],
          e2: ['runtime_report'],
          e3: ['webgl2_renderer', 'screenshot', 'screenshot_sha256'],
          e4: ['interaction_report', 'save_report'],
        },
      },
      wechat: {
        status: 'ok',
        tier: 'e2',
        scope: 'devtools-simulator',
        since: '2026-12-13',
        review_by: future,
        owner: 'self-test',
        source: 'metrics/mobile-evidence.json',
        source_platform: 'wechat',
        result: 'simulator booted',
        known_limits: '物理真机尚未验证',
        evidence: { registry: 'metrics/mobile-evidence.json', runtime_report: 'artifacts/wechat/runtime.json' },
        tier_evidence: {
          e0: ['device', 'bundle', 'bundle_sha256'],
          e1: ['static_report', 'environment_probe'],
          e2: ['runtime_report'],
          e3: ['gpu_report', 'screenshot', 'screenshot_sha256'],
          e4: ['interaction_report', 'save_report'],
        },
      },
      android: {
        status: 'blocked',
        tier: 'e0',
        scope: 'none',
        since: '2026-12-13',
        review_by: future,
        owner: 'self-test',
        reason: 'no toolchain/device',
        source: 'metrics/mobile-evidence.json',
        source_platform: 'android',
        result: 'not installed',
        known_limits: 'no SDK/NDK',
        evidence: { registry: 'metrics/mobile-evidence.json', environment_probe: 'artifacts/android/env.md' },
        tier_evidence: {
          e0: ['environment_probe'],
          e1: ['static_report'],
          e2: ['runtime_report'],
          e3: ['gpu_report', 'screenshot', 'screenshot_sha256'],
          e4: ['interaction_report', 'save_report'],
        },
      },
    },
  });

  const write = (name, payload, sourceFiles) => {
    const dir = path.join(root, name);
    fs.mkdirSync(path.join(dir, 'metrics'), { recursive: true });
    fs.writeFileSync(path.join(dir, MATRIX_REL), JSON.stringify(payload), 'utf8');
    for (const [relative, data] of Object.entries(sourceFiles)) {
      fs.writeFileSync(path.join(dir, relative), JSON.stringify(data), 'utf8');
    }
    return dir;
  };
  const clone = (value) => JSON.parse(JSON.stringify(value));

  // 1 绿：四个平台都满足声明分档；blocked 未到期。
  {
    const dir = write('green', matrix(), sources());
    const errors = auditMatrix(dir, readMatrix(dir), new Date());
    cases.push({ name: 'all_platforms_within_declared_tier_is_green', ok: errors.length === 0, errors });
  }
  // 2 红：E3 声明但缺截图哈希。
  {
    const s = sources();
    delete s['metrics/desktop-evidence.json'].evidence.screenshot_sha256;
    const dir = write('red-missing-tier-evidence', matrix(), s);
    const errors = auditMatrix(dir, readMatrix(dir), new Date());
    cases.push({ name: 'tier_evidence_missing_is_red', ok: errors.length > 0, errors });
  }
  // 3 红：模拟器分档越界（scope 上限 E2）。
  {
    const m = matrix();
    m.platforms.wechat.tier = 'e3';
    const dir = write('red-scope-cap', m, sources());
    const errors = auditMatrix(dir, readMatrix(dir), new Date());
    cases.push({ name: 'simulator_above_scope_cap_is_red', ok: errors.length > 0, errors });
  }
  // 4 红：ok 但已过评审日。
  {
    const m = matrix();
    m.platforms.webgl2.review_by = past;
    const dir = write('red-ok-expired', m, sources());
    const errors = auditMatrix(dir, readMatrix(dir), new Date());
    cases.push({ name: 'ok_evidence_expired_is_red', ok: errors.length > 0, errors });
  }
  // 5 红：blocked 且已过评审日。
  {
    const m = matrix();
    m.platforms.android.review_by = past;
    const dir = write('red-blocked-expired', m, sources());
    const errors = auditMatrix(dir, readMatrix(dir), new Date());
    cases.push({ name: 'blocked_evidence_expired_is_red', ok: errors.length > 0, errors });
  }
  // 6 红：矩阵 ok 但 source 仍 blocked。
  {
    const s = sources();
    s['metrics/desktop-evidence.json'].status = 'blocked';
    s['metrics/desktop-evidence.json'].reason = 'self-test';
    s['metrics/desktop-evidence.json'].since = '2026-01-01';
    s['metrics/desktop-evidence.json'].review_by = future;
    const dir = write('red-status-mismatch', matrix(), s);
    const errors = auditMatrix(dir, readMatrix(dir), new Date());
    cases.push({ name: 'matrix_status_must_match_source_is_red', ok: errors.length > 0, errors });
  }
  // 7 红：哈希不是 64 位十六进制。
  {
    const s = sources();
    s['metrics/desktop-evidence.json'].evidence.executable_sha256 = 'abc';
    const dir = write('red-bad-hash', matrix(), s);
    const errors = auditMatrix(dir, readMatrix(dir), new Date());
    cases.push({ name: 'bad_sha256_format_is_red', ok: errors.length > 0, errors });
  }
  // 8 红：未知 scope。
  {
    const m = matrix();
    m.platforms.windows.scope = 'magic';
    let threw = false;
    try {
      const dir = write('red-unknown-scope', m, sources());
      readMatrix(dir);
    } catch {
      threw = true;
    }
    cases.push({ name: 'unknown_scope_is_red', ok: threw, errors: [] });
  }
  // 9 红：source 文件缺失。
  {
    const s = sources();
    delete s['metrics/desktop-evidence.json'];
    const dir = write('red-missing-source', matrix(), s);
    const errors = auditMatrix(dir, readMatrix(dir), new Date());
    cases.push({ name: 'missing_source_registry_is_red', ok: errors.length > 0, errors });
  }

  fs.rmSync(root, { recursive: true, force: true });
  const failed = cases.filter((item) => !item.ok);
  for (const item of cases) {
    console.log(`  ${item.ok ? 'ok  ' : 'FAIL'} ${item.name}`);
    for (const error of item.errors.slice(0, 4)) console.log(`       ${error}`);
  }
  if (failed.length > 0) {
    console.error(`platform_evidence_selftest_failed cases=${cases.length} failed=${failed.length}`);
    return 2;
  }
  console.log(`platform_evidence_selftest_ok cases=${cases.length}`);
  return 0;
}

function main(argv) {
  const args = new Set(argv.slice(2));
  if (args.has('--self-test')) return selfTest();

  let matrix;
  try {
    matrix = readMatrix(REPO_ROOT);
  } catch (error) {
    console.error(`[RED] ${error.message}`);
    return 2;
  }
  printStatus(matrix);
  if (args.has('--list')) return 0;

  const errors = auditMatrix(REPO_ROOT, matrix, new Date());
  if (args.has('--audit-paths')) {
    const paths = auditPaths(REPO_ROOT, matrix);
    errors.push(...paths.errors);
    console.log(`platform_evidence_paths files=${paths.files} hashes=${paths.hashes}`);
  }
  for (const error of errors) console.error(`[RED] ${error}`);
  if (errors.length > 0) return 2;
  console.log('platform_evidence_ok');
  return 0;
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  process.exitCode = main(process.argv);
}
