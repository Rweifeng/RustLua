#!/usr/bin/env node
// 硬件运行时证据链门（M90-02）。
//
// WebGL2 仍由 metrics/web-evidence.json 单独登记；本门把微信/Android 真机证据纳入同一裁定面，
// 并同时复核 WebGL2 登记。status=ok 必须给出 required_evidence 的每一项；status=blocked 必须带
// 原因、起始日与评审日，过期仍 blocked 判红。跳过/BLOCKED 永远不等于通过。
//
// 用法：
//   node scripts/verify/check-hardware-evidence-policy.mjs --check
//   node scripts/verify/check-hardware-evidence-policy.mjs --list
//   node scripts/verify/check-hardware-evidence-policy.mjs --self-test
//
// 退出码：0 = 通过（ok，或 blocked 但未到期）；2 = 判红（到期 / 缺件 / 格式坏 / 自测失败）。
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import process from 'node:process';
import { fileURLToPath } from 'node:url';
import {
  audit as auditWebEvidence,
  readRegistry as readWebEvidenceRegistry,
} from './check-web-evidence-policy.mjs';

const HERE = path.dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = path.resolve(HERE, '..', '..');
const MOBILE_REGISTRY_REL = 'metrics/mobile-evidence.json';
const REQUIRED_PLATFORMS = ['wechat', 'android'];

function isNonEmptyString(value) {
  return typeof value === 'string' && value.trim().length > 0;
}

function isIsoDate(value) {
  return typeof value === 'string' && /^\d{4}-\d{2}-\d{2}$/.test(value);
}

/** 读微信/Android 真机证据登记并做结构校验。 */
export function readMobileRegistry(repoRoot) {
  const file = path.join(repoRoot, MOBILE_REGISTRY_REL);
  if (!fs.existsSync(file)) throw new Error(`登记文件缺失：${MOBILE_REGISTRY_REL}`);
  const data = JSON.parse(fs.readFileSync(file, 'utf8'));
  if (data?.schema !== 1) throw new Error(`${MOBILE_REGISTRY_REL} 的 schema 必须是 1`);
  if (!data?.platforms || typeof data.platforms !== 'object') {
    throw new Error(`${MOBILE_REGISTRY_REL} 必须有 platforms 对象`);
  }
  for (const platform of REQUIRED_PLATFORMS) {
    const entry = data.platforms[platform];
    if (!entry || typeof entry !== 'object') {
      throw new Error(`${MOBILE_REGISTRY_REL} 缺少平台 ${platform}`);
    }
    if (entry.status !== 'ok' && entry.status !== 'blocked') {
      throw new Error(`${platform}.status 只能是 ok 或 blocked（实际 ${JSON.stringify(entry.status)}）`);
    }
    if (!Array.isArray(entry.required_evidence) || entry.required_evidence.length === 0) {
      throw new Error(`${platform}.required_evidence 必须是非空数组`);
    }
    for (const key of entry.required_evidence) {
      if (!isNonEmptyString(key)) throw new Error(`${platform}.required_evidence 含空键名`);
    }
    if (entry.status === 'blocked') {
      for (const key of ['reason', 'since', 'review_by']) {
        if (!isNonEmptyString(entry[key])) throw new Error(`${platform}.${key} 缺失或不是字符串`);
      }
      if (!isIsoDate(entry.review_by)) {
        throw new Error(`${platform}.review_by 必须是 YYYY-MM-DD（实际 ${entry.review_by}）`);
      }
      const evidence = entry.evidence;
      if (!evidence || typeof evidence !== 'object' || Array.isArray(evidence) || Object.keys(evidence).length === 0) {
        throw new Error(`${platform}.status=blocked 时必须有非空 evidence 对象（至少一条静态/环境证据路径）`);
      }
      for (const [key, value] of Object.entries(evidence)) {
        if (!isNonEmptyString(value)) throw new Error(`${platform}.evidence.${key} 必须是非空路径字符串`);
      }
    } else {
      if (!entry.evidence || typeof entry.evidence !== 'object' || Array.isArray(entry.evidence)) {
        throw new Error(`${platform}.status=ok 时必须有 evidence 对象`);
      }
      for (const key of entry.required_evidence) {
        if (!isNonEmptyString(entry.evidence[key])) {
          throw new Error(`${platform}.status=ok 但缺少 evidence.${key}`);
        }
      }
    }
  }
  return data;
}

/** 到期与缺件裁定；返回 errors 数组。 */
export function auditMobileRegistry(registry, today) {
  const errors = [];
  for (const platform of REQUIRED_PLATFORMS) {
    const entry = registry.platforms[platform];
    if (entry.status !== 'blocked') continue;
    const reviewBy = new Date(`${entry.review_by}T23:59:59Z`);
    if (Number.isNaN(reviewBy.getTime())) {
      errors.push(`${platform}.review_by 不是合法日期：${entry.review_by}`);
      continue;
    }
    if (today.getTime() > reviewBy.getTime()) {
      errors.push(
        `${platform} 真机运行时证据仍 BLOCKED，且已过评审日 review_by=${entry.review_by}` +
          `（since=${entry.since}）：${entry.reason}。不允许继续静默受限。`,
      );
    }
  }
  return errors;
}

function printStatus(web, mobile) {
  if (web.status === 'ok') {
    console.log('hardware_evidence_policy webgl2=ok');
  } else {
    console.log(
      `hardware_evidence_policy webgl2=blocked since=${web.blocked.since} review_by=${web.blocked.review_by}`,
    );
  }
  for (const platform of REQUIRED_PLATFORMS) {
    const entry = mobile.platforms[platform];
    if (entry.status === 'ok') {
      console.log(`hardware_evidence_policy ${platform}=ok evidence=${Object.keys(entry.evidence).length}`);
    } else {
      console.log(
        `hardware_evidence_policy ${platform}=blocked since=${entry.since} review_by=${entry.review_by} reason=${entry.reason}`,
      );
    }
  }
}

function selfTest() {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'hardware-evidence-policy-'));
  const cases = [];
  const writeMobile = (name, payload) => {
    const root = path.join(dir, name);
    fs.mkdirSync(path.join(root, 'metrics'), { recursive: true });
    fs.writeFileSync(path.join(root, MOBILE_REGISTRY_REL), JSON.stringify(payload), 'utf8');
    return root;
  };
  const writeWeb = (name, payload) => {
    const root = path.join(dir, name);
    fs.mkdirSync(path.join(root, 'metrics'), { recursive: true });
    fs.writeFileSync(path.join(root, 'metrics/web-evidence.json'), JSON.stringify(payload), 'utf8');
    return root;
  };
  const future = new Date(Date.now() + 24 * 3600 * 1000);
  const past = new Date(Date.now() - 24 * 3600 * 1000);
  const iso = (d) => d.toISOString().slice(0, 10);
  const blockedEntry = (reviewBy) => ({
    status: 'blocked',
    reason: 'self-test',
    since: '2026-01-01',
    review_by: reviewBy,
    required_evidence: ['device', 'runtime_report'],
    evidence: { environment_probe: 'self-test-environment.md' },
  });
  const okEntry = () => ({
    status: 'ok',
    required_evidence: ['device', 'runtime_report'],
    evidence: { device: 'self-test-device', runtime_report: 'self-test-report.json' },
  });
  const mobileRegistry = (wechat, android) => ({
    schema: 1,
    platforms: { wechat, android },
  });

  {
    const root = writeMobile('green-blocked-future', mobileRegistry(blockedEntry(iso(future)), blockedEntry(iso(future))));
    const reg = readMobileRegistry(root);
    const errs = auditMobileRegistry(reg, new Date());
    cases.push({ name: 'blocked_not_expired_is_green', ok: errs.length === 0, errors: errs });
  }
  {
    const root = writeMobile('green-ok-complete', mobileRegistry(okEntry(), okEntry()));
    const reg = readMobileRegistry(root);
    const errs = auditMobileRegistry(reg, new Date());
    cases.push({ name: 'ok_with_all_evidence_is_green', ok: errs.length === 0, errors: errs });
  }
  {
    const root = writeMobile('red-expired', mobileRegistry(blockedEntry(iso(past)), okEntry()));
    const reg = readMobileRegistry(root);
    const errs = auditMobileRegistry(reg, new Date());
    cases.push({ name: 'blocked_expired_is_red', ok: errs.length === 1, errors: errs });
  }
  {
    const root = writeMobile('red-ok-missing-evidence', mobileRegistry(okEntry(), {
      status: 'ok',
      required_evidence: ['device', 'runtime_report'],
      evidence: { device: 'self-test-device' },
    }));
    let threw = false;
    try {
      readMobileRegistry(root);
    } catch {
      threw = true;
    }
    cases.push({ name: 'ok_missing_evidence_is_red', ok: threw, errors: [] });
  }
  {
    const root = writeMobile('red-blocked-missing-evidence', mobileRegistry({
      status: 'blocked',
      reason: 'self-test',
      since: '2026-01-01',
      review_by: iso(future),
      required_evidence: ['device', 'runtime_report'],
      evidence: {},
    }, okEntry()));
    let threw = false;
    try {
      readMobileRegistry(root);
    } catch {
      threw = true;
    }
    cases.push({ name: 'blocked_missing_evidence_is_red', ok: threw, errors: [] });
  }
  {
    const root = writeWeb('red-web-expired', {
      schema: 1,
      status: 'blocked',
      blocked: { reason: 'self-test', since: '2026-01-01', review_by: iso(past) },
    });
    const reg = readWebEvidenceRegistry(root);
    const errs = auditWebEvidence(reg, new Date());
    cases.push({ name: 'web_blocked_expired_is_red', ok: errs.length === 1, errors: errs });
  }

  fs.rmSync(dir, { recursive: true, force: true });
  const failed = cases.filter((c) => !c.ok);
  for (const c of cases) {
    console.log(`  ${c.ok ? 'ok  ' : 'FAIL'} ${c.name}`);
    for (const e of c.errors) console.log(`       ${e}`);
  }
  if (failed.length > 0) {
    console.error(`hardware_evidence_policy_selftest_failed cases=${cases.length} failed=${failed.length}`);
    return 2;
  }
  console.log(`hardware_evidence_policy_selftest_ok cases=${cases.length}`);
  return 0;
}

function main(argv) {
  const args = new Set(argv.slice(2));
  if (args.has('--self-test')) return selfTest();

  let web;
  let mobile;
  try {
    web = readWebEvidenceRegistry(REPO_ROOT);
    mobile = readMobileRegistry(REPO_ROOT);
  } catch (error) {
    console.error(`[RED] ${error.message}`);
    return 2;
  }
  printStatus(web, mobile);
  if (args.has('--list')) return 0;

  const errors = [...auditWebEvidence(web, new Date()), ...auditMobileRegistry(mobile, new Date())];
  for (const error of errors) console.error(`[RED] ${error}`);
  if (errors.length > 0) return 2;
  console.log('hardware_evidence_policy_ok');
  return 0;
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  process.exitCode = main(process.argv);
}
