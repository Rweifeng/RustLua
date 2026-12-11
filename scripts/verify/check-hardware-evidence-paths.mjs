#!/usr/bin/env node
// 本地硬件证据路径/哈希审计（M90-02）。
//
// 为什么单独一扇门：CI checkout 不保留 artifacts/ 下的本地证据，不能把“文件存在”塞进
// 默认质量门；但本地登记一旦写错路径或哈希，策略门只会校验字段非空，发现不了。
// 本脚本只在持有原始证据的机器上运行：
//   node scripts/verify/check-hardware-evidence-paths.mjs
//   node scripts/verify/check-hardware-evidence-paths.mjs --self-test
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

function requireFile(repoRoot, relative, label, errors) {
  const file = path.join(repoRoot, relative);
  if (!fs.existsSync(file) || !fs.statSync(file).isFile()) {
    errors.push(`${label} 文件不存在：${relative}`);
    return false;
  }
  return true;
}

function requireHash(repoRoot, relative, expected, label, errors) {
  if (!requireFile(repoRoot, relative, label, errors)) return;
  const actual = sha256(repoRoot, relative);
  if (actual.toLowerCase() !== String(expected).toLowerCase()) {
    errors.push(`${label} SHA256 不符：${relative} actual=${actual} expected=${expected}`);
  }
}

function audit(repoRoot) {
  const errors = [];
  let checkedFiles = 0;
  let checkedHashes = 0;

  const web = readJson(repoRoot, 'metrics/web-evidence.json');
  if (web.status === 'ok') {
    const evidence = web.evidence;
    if (!evidence || typeof evidence !== 'object') {
      errors.push('web-evidence.json status=ok 但缺 evidence');
    } else {
      for (const key of ['bundle', 'runtime_report', 'log', 'screenshot', 'capability_probe']) {
        if (typeof evidence[key] !== 'string' || evidence[key].trim().length === 0) {
          errors.push(`web evidence.${key} 缺失或不是路径字符串`);
          continue;
        }
        if (requireFile(repoRoot, evidence[key], `web.${key}`, errors)) checkedFiles += 1;
      }
      if (evidence.bundle && evidence.bundle_sha256) {
        requireHash(repoRoot, evidence.bundle, evidence.bundle_sha256, 'web.bundle', errors);
        checkedHashes += 1;
      }
      if (evidence.screenshot && evidence.screenshot_sha256) {
        requireHash(repoRoot, evidence.screenshot, evidence.screenshot_sha256, 'web.screenshot', errors);
        checkedHashes += 1;
      }
    }
  }

  const mobile = readJson(repoRoot, 'metrics/mobile-evidence.json');
  for (const [platform, entry] of Object.entries(mobile.platforms ?? {})) {
    for (const [key, value] of Object.entries(entry.evidence ?? {})) {
      if (typeof value !== 'string' || value.trim().length === 0) continue;
      if (/^(artifacts|metrics)[\\/]/.test(value)) {
        if (requireFile(repoRoot, value, `${platform}.${key}`, errors)) checkedFiles += 1;
      }
    }
  }

  return { errors, checkedFiles, checkedHashes };
}

function selfTest() {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'hardware-evidence-paths-'));
  try {
    fs.mkdirSync(path.join(root, 'metrics/mobile'), { recursive: true });
    fs.mkdirSync(path.join(root, 'artifacts'), { recursive: true });
    fs.writeFileSync(path.join(root, 'artifacts/bundle.wasm'), 'bundle');
    fs.writeFileSync(path.join(root, 'artifacts/shot.png'), 'shot');
    fs.writeFileSync(path.join(root, 'artifacts/report.json'), '{}');
    fs.writeFileSync(path.join(root, 'artifacts/log.txt'), 'log');
    fs.writeFileSync(path.join(root, 'artifacts/probe.html'), 'probe');
    fs.writeFileSync(path.join(root, 'metrics/mobile/probe.md'), 'probe');
    const hash = (relative) => sha256(root, relative);
    const web = {
      schema: 1,
      status: 'ok',
      evidence: {
        bundle: 'artifacts/bundle.wasm',
        bundle_sha256: hash('artifacts/bundle.wasm'),
        runtime_report: 'artifacts/report.json',
        log: 'artifacts/log.txt',
        screenshot: 'artifacts/shot.png',
        screenshot_sha256: hash('artifacts/shot.png'),
        capability_probe: 'artifacts/probe.html',
      },
    };
    const mobile = {
      schema: 1,
      platforms: {
        wechat: { status: 'blocked', evidence: { environment_probe: 'metrics/mobile/probe.md' } },
        android: { status: 'blocked', evidence: { environment_probe: 'metrics/mobile/probe.md' } },
      },
    };
    fs.writeFileSync(path.join(root, 'metrics/web-evidence.json'), JSON.stringify(web));
    fs.writeFileSync(path.join(root, 'metrics/mobile-evidence.json'), JSON.stringify(mobile));

    const green = audit(root);
    web.evidence.screenshot_sha256 = '0'.repeat(64);
    fs.writeFileSync(path.join(root, 'metrics/web-evidence.json'), JSON.stringify(web));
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
