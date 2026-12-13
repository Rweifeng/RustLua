#!/usr/bin/env node
// 本地硬件证据路径/哈希审计（M90-02，M92-06 扩展到桌面与平台矩阵）。
//
// 为什么单独一扇门：CI checkout 不保留 artifacts/ 下的本地证据，不能把“文件存在”塞进
// 默认质量门；但本地登记一旦写错路径或哈希，策略门只会校验字段非空，发现不了。
// 本脚本只在持有原始证据的机器上运行：
//   node scripts/verify/check-hardware-evidence-paths.mjs
//   node scripts/verify/check-hardware-evidence-paths.mjs --self-test
//
// 覆盖范围：metrics/web-evidence.json、metrics/mobile-evidence.json、
// metrics/desktop-evidence.json，以及 metrics/platform-evidence.json 里每条 evidence 路径。
// 约定：任何以 artifacts/、metrics/、examples/、baselines/ 开头的 evidence 值都是仓库相对文件；
// 任何 `<name>_sha256` 都必须有对应的 `<name>` 路径键，并逐字节核对。
//
// 退出码：0 = 路径与哈希全部一致；2 = 缺文件/哈希不符/登记格式坏/自测失败。

import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import process from 'node:process';
import crypto from 'node:crypto';
import { fileURLToPath } from 'node:url';

const HERE = path.dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = path.resolve(HERE, '..', '..');

function readJson(repoRoot, relative) {
  const file = path.join(repoRoot, relative);
  if (!fs.existsSync(file)) throw new Error(`登记缺失：${relative}`);
  return JSON.parse(fs.readFileSync(file, 'utf8'));
}

function sha256(repoRoot, relative) {
  const file = path.join(repoRoot, relative);
  return crypto.createHash('sha256').update(fs.readFileSync(file)).digest('hex');
}

function isRepoPath(value) {
  return typeof value === 'string' && /^(artifacts|metrics|examples|baselines)[\\/]/.test(value);
}

function isNonEmptyString(value) {
  return typeof value === 'string' && value.trim().length > 0;
}

function isSha256(value) {
  return typeof value === 'string' && /^[0-9a-fA-F]{64}$/.test(value);
}

function requireFile(repoRoot, relative, label, errors, seen) {
  const key = path.normalize(relative);
  if (seen.has(key)) return fs.existsSync(path.join(repoRoot, relative));
  seen.add(key);
  const file = path.join(repoRoot, relative);
  if (!fs.existsSync(file) || !fs.statSync(file).isFile()) {
    errors.push(`${label} 文件不存在：${relative}`);
    return false;
  }
  return true;
}

function requireHash(repoRoot, relative, expected, label, errors, seen, counter) {
  if (!requireFile(repoRoot, relative, label, errors, seen)) return;
  const actual = sha256(repoRoot, relative);
  counter.hashes += 1;
  if (actual.toLowerCase() !== String(expected).toLowerCase()) {
    errors.push(`${label} SHA256 不符：${relative} actual=${actual} expected=${expected}`);
  }
}

function auditEvidence(repoRoot, label, evidence, errors, seen, counter) {
  if (!evidence || typeof evidence !== 'object' || Array.isArray(evidence)) {
    errors.push(`${label} 缺 evidence 对象`);
    return;
  }
  for (const [key, value] of Object.entries(evidence)) {
    if (isRepoPath(value)) requireFile(repoRoot, value, `${label}.${key}`, errors, seen);
  }
  for (const [key, value] of Object.entries(evidence)) {
    if (!key.endsWith('_sha256')) continue;
    if (!isNonEmptyString(value)) {
      errors.push(`${label}.${key} 必须是非空字符串`);
      continue;
    }
    if (!isSha256(value)) {
      errors.push(`${label}.${key} 不是 64 位十六进制 SHA256：${value}`);
      continue;
    }
    const pathKey = key.slice(0, -'_sha256'.length);
    const relative = evidence[pathKey];
    if (!isRepoPath(relative)) {
      errors.push(`${label}.${key} 找不到对应的路径键 ${pathKey}（哈希无法复核）`);
      continue;
    }
    requireHash(repoRoot, relative, value, `${label}.${pathKey}`, errors, seen, counter);
  }
}

function audit(repoRoot) {
  const errors = [];
  const seen = new Set();
  const counter = { hashes: 0 };

  const web = readJson(repoRoot, 'metrics/web-evidence.json');
  if (web.status === 'ok') {
    for (const key of ['bundle', 'runtime_report', 'log', 'screenshot', 'capability_probe']) {
      if (!isRepoPath(web?.evidence?.[key])) {
        errors.push(`web evidence.${key} 缺失或不是仓库相对路径`);
      }
    }
    auditEvidence(repoRoot, 'web', web.evidence, errors, seen, counter);
  } else if (web.status === 'blocked') {
    auditEvidence(repoRoot, 'web', web.evidence, errors, seen, counter);
  } else {
    errors.push(`metrics/web-evidence.json 的 status 非法：${JSON.stringify(web.status)}`);
  }

  const desktop = readJson(repoRoot, 'metrics/desktop-evidence.json');
  if (desktop.status === 'ok') {
    for (const key of ['executable', 'static_report', 'gpu_report', 'runtime_report', 'screenshot', 'screenshot_3d']) {
      if (!isRepoPath(desktop?.evidence?.[key])) {
        errors.push(`desktop evidence.${key} 缺失或不是仓库相对路径`);
      }
    }
    auditEvidence(repoRoot, 'desktop', desktop.evidence, errors, seen, counter);
  } else if (desktop.status === 'blocked') {
    auditEvidence(repoRoot, 'desktop', desktop.evidence, errors, seen, counter);
  } else {
    errors.push(`metrics/desktop-evidence.json 的 status 非法：${JSON.stringify(desktop.status)}`);
  }

  const mobile = readJson(repoRoot, 'metrics/mobile-evidence.json');
  for (const [platform, entry] of Object.entries(mobile.platforms ?? {})) {
    if (entry?.status === 'ok' || entry?.status === 'blocked') {
      auditEvidence(repoRoot, platform, entry.evidence, errors, seen, counter);
    } else {
      errors.push(`metrics/mobile-evidence.json 的 ${platform}.status 非法：${JSON.stringify(entry?.status)}`);
    }
  }

  const matrix = readJson(repoRoot, 'metrics/platform-evidence.json');
  for (const [platform, entry] of Object.entries(matrix.platforms ?? {})) {
    if (!entry?.evidence || typeof entry.evidence !== 'object') {
      errors.push(`platform-evidence.${platform} 缺 evidence 对象`);
      continue;
    }
    if (entry.evidence.registry !== entry.source) {
      errors.push(`platform-evidence.${platform}.evidence.registry 不等于 source`);
    }
    for (const [key, value] of Object.entries(entry.evidence)) {
      if (isRepoPath(value)) requireFile(repoRoot, value, `platform-evidence.${platform}.${key}`, errors, seen);
    }
  }

  return { errors, checkedFiles: seen.size, checkedHashes: counter.hashes };
}

function selfTest() {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'hardware-evidence-paths-'));
  try {
    const files = [
      'artifacts/web/bundle.wasm',
      'artifacts/web/shot.png',
      'artifacts/web/report.json',
      'artifacts/web/log.txt',
      'artifacts/web/probe.html',
      'artifacts/desktop/game.exe',
      'artifacts/desktop/manifest.json',
      'artifacts/desktop/gpu.log',
      'artifacts/desktop/run.log',
      'artifacts/desktop/2d.png',
      'artifacts/desktop/3d.png',
      'artifacts/wechat/game.wasm',
      'artifacts/wechat/runtime.json',
      'artifacts/wechat/env.md',
      'artifacts/mobile/probe.md',
    ];
    for (const relative of files) {
      const file = path.join(root, relative);
      fs.mkdirSync(path.dirname(file), { recursive: true });
      fs.writeFileSync(file, relative);
    }
    const hash = (relative) => sha256(root, relative);
    const web = {
      schema: 1,
      status: 'ok',
      evidence: {
        bundle: 'artifacts/web/bundle.wasm',
        bundle_sha256: hash('artifacts/web/bundle.wasm'),
        runtime_report: 'artifacts/web/report.json',
        log: 'artifacts/web/log.txt',
        screenshot: 'artifacts/web/shot.png',
        screenshot_sha256: hash('artifacts/web/shot.png'),
        capability_probe: 'artifacts/web/probe.html',
      },
    };
    const desktop = {
      schema: 1,
      status: 'ok',
      evidence: {
        executable: 'artifacts/desktop/game.exe',
        executable_sha256: hash('artifacts/desktop/game.exe'),
        static_report: 'artifacts/desktop/manifest.json',
        gpu_report: 'artifacts/desktop/gpu.log',
        runtime_report: 'artifacts/desktop/run.log',
        screenshot: 'artifacts/desktop/2d.png',
        screenshot_sha256: hash('artifacts/desktop/2d.png'),
        screenshot_3d: 'artifacts/desktop/3d.png',
        screenshot_3d_sha256: hash('artifacts/desktop/3d.png'),
      },
    };
    const mobile = {
      schema: 1,
      platforms: {
        wechat: {
          status: 'ok',
          evidence: {
            device: 'self-test-device',
            bundle: 'artifacts/wechat/game.wasm',
            bundle_sha256: hash('artifacts/wechat/game.wasm'),
            runtime_report: 'artifacts/wechat/runtime.json',
          },
        },
        android: { status: 'blocked', evidence: { environment_probe: 'artifacts/wechat/env.md' } },
      },
    };
    const matrix = {
      schema: 1,
      platforms: {
        windows: { source: 'metrics/desktop-evidence.json', evidence: { registry: 'metrics/desktop-evidence.json' } },
        webgl2: { source: 'metrics/web-evidence.json', evidence: { registry: 'metrics/web-evidence.json' } },
        wechat: {
          source: 'metrics/mobile-evidence.json',
          evidence: { registry: 'metrics/mobile-evidence.json', runtime_report: 'artifacts/wechat/runtime.json' },
        },
        android: { source: 'metrics/mobile-evidence.json', evidence: { registry: 'metrics/mobile-evidence.json' } },
      },
    };
    fs.mkdirSync(path.join(root, 'metrics'), { recursive: true });
    fs.writeFileSync(path.join(root, 'metrics/web-evidence.json'), JSON.stringify(web));
    fs.writeFileSync(path.join(root, 'metrics/desktop-evidence.json'), JSON.stringify(desktop));
    fs.writeFileSync(path.join(root, 'metrics/mobile-evidence.json'), JSON.stringify(mobile));
    fs.writeFileSync(path.join(root, 'metrics/platform-evidence.json'), JSON.stringify(matrix));

    const green = audit(root);
    desktop.evidence.screenshot_sha256 = '0'.repeat(64);
    fs.writeFileSync(path.join(root, 'metrics/desktop-evidence.json'), JSON.stringify(desktop));
    const red = audit(root);
    const ok = green.errors.length === 0 && red.errors.some((error) => error.includes('SHA256 不符'));
    if (!ok) {
      for (const error of [...green.errors, ...red.errors]) console.error(`[FAIL] ${error}`);
      console.error('hardware_evidence_paths_selftest_failed');
      return 2;
    }
    console.log('hardware_evidence_paths_selftest_ok cases=2');
    return 0;
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
}

if (process.argv.includes('--self-test')) {
  process.exitCode = selfTest();
} else {
  const { errors, checkedFiles, checkedHashes } = audit(REPO_ROOT);
  if (errors.length > 0) {
    for (const error of errors) console.error(`[RED] ${error}`);
    console.error(`hardware_evidence_paths_failed files=${checkedFiles} hashes=${checkedHashes} errors=${errors.length}`);
    process.exitCode = 2;
  } else {
    console.log(`hardware_evidence_paths_ok files=${checkedFiles} hashes=${checkedHashes}`);
  }
}
