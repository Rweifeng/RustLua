#!/usr/bin/env node
// M92-08：插件仓库门（本地插件市场目录 + 信任库）。
//
// 判据：
//   1. `plugins/registry/catalog.json` 的每条目录项，`package` 目录的**目录指纹**与
//      `digest` 一致（算法与 Rust `rustlua-editor-api::digest_package` 逐条相同：
//      排序的相对路径、CRLF/CR 归一成 LF、跳过 target/.git/node_modules/.temp 与
//      *.tmp/*.bak）；
//   2. 目录项签名 = HMAC-SHA256(trust.json 的 key, `signature_payload`)，
//      与 `signature.value` 一致；
//   3. `trust.json` 的允许列表必须覆盖目录项的 (id, version, digest)，黑名单不得
//      命中目录项 id；
//   4. 字段体检：license 非空、capabilities 非空、id 带 `community.` 前缀。
//
// 用法：
//   node scripts/verify/check-plugin-registry.mjs            # 判红/判绿（CI/verify.ps1）
//   node scripts/verify/check-plugin-registry.mjs --bless    # 重算摘要并重签（改动插件后）
//   node scripts/verify/check-plugin-registry.mjs --self-test # 摘要/签名的正反自测
//
// 退出码：0 = 通过；1 = 判红；2 = 参数/环境错误。

import crypto from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import process from "node:process";
import { fileURLToPath } from "node:url";

const scriptDir = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = path.resolve(scriptDir, "..", "..");
const registryDir = path.join(repoRoot, "plugins", "registry");
const catalogPath = path.join(registryDir, "catalog.json");
const trustPath = path.join(registryDir, "trust.json");
const blacklistPath = path.join(registryDir, "blacklist.json");
const KEY_ID = "rustlua-dev";

const args = process.argv.slice(2);
const bless = args.includes("--bless");
const selfTest = args.includes("--self-test");

function fail(message) {
  console.error(`[plugin-registry] ${message}`);
  process.exit(1);
}

function sha256Hex(buffer) {
  return crypto.createHash("sha256").update(buffer).digest("hex");
}

function normalizeNewlines(buffer) {
  const text = buffer.toString("latin1").replace(/\r\n/g, "\n").replace(/\r/g, "\n");
  return Buffer.from(text, "latin1");
}

const EXCLUDED_DIRS = new Set(["target", ".git", "node_modules", ".temp"]);
const EXCLUDED_FILE_SUFFIXES = [".tmp", ".bak"];

function collectFiles(root) {
  const files = [];
  const walk = (directory, relative) => {
    const entries = fs.readdirSync(directory, { withFileTypes: true });
    entries.sort((left, right) => (left.name < right.name ? -1 : left.name > right.name ? 1 : 0));
    for (const entry of entries) {
      const absolute = path.join(directory, entry.name);
      const rel = relative ? `${relative}/${entry.name}` : entry.name;
      const stat = fs.lstatSync(absolute);
      if (stat.isSymbolicLink()) {
        continue;
      }
      if (stat.isDirectory()) {
        if (!EXCLUDED_DIRS.has(entry.name)) {
          walk(absolute, rel);
        }
        continue;
      }
      if (EXCLUDED_FILE_SUFFIXES.some((suffix) => entry.name.endsWith(suffix))) {
        continue;
      }
      if (entry.name === ".DS_Store") {
        continue;
      }
      files.push({ rel, bytes: fs.readFileSync(absolute) });
    }
  };
  walk(root, "");
  files.sort((left, right) => (left.rel < right.rel ? -1 : left.rel > right.rel ? 1 : 0));
  return files;
}

function digestPackage(directory) {
  if (!fs.existsSync(directory) || !fs.statSync(directory).isDirectory()) {
    throw new Error(`package directory does not exist: ${directory}`);
  }
  let listing = "";
  for (const file of collectFiles(directory)) {
    listing += `${file.rel}\n${sha256Hex(normalizeNewlines(file.bytes))}\n`;
  }
  return sha256Hex(Buffer.from(listing, "utf8"));
}

function signaturePayload(id, version, abiVersion, revision, digest) {
  return `rustlua-plugin-manifest-v1\n${id}\n${version}\n${abiVersion}\n${revision}\n${digest}\n`;
}

function signature(keyHex, payload) {
  return crypto.createHmac("sha256", Buffer.from(keyHex, "hex")).update(payload, "utf8").digest("hex");
}

function readJson(file) {
  return JSON.parse(fs.readFileSync(file, "utf8"));
}

function loadRegistry() {
  if (!fs.existsSync(catalogPath)) {
    fail(`missing ${path.relative(repoRoot, catalogPath)}`);
  }
  const catalog = readJson(catalogPath);
  const trust = readJson(trustPath);
  const blacklist = fs.existsSync(blacklistPath) ? readJson(blacklistPath) : { schema: 1, blacklist: [] };
  if (!Array.isArray(catalog.plugins)) {
    fail("catalog.json 缺少 plugins 数组");
  }
  if (!trust.keys || !trust.keys[KEY_ID]) {
    fail(`trust.json 缺少签名密钥 ${KEY_ID}`);
  }
  if (!/^[0-9a-f]+$/i.test(trust.keys[KEY_ID]) || trust.keys[KEY_ID].length % 2 !== 0) {
    fail(`trust.json 的 ${KEY_ID} 不是十六进制密钥`);
  }
  return { catalog, trust, blacklist };
}

function check({ catalog, trust, blacklist }) {
  const key = trust.keys[KEY_ID];
  const problems = [];
  const trusted = [];
  const blacklistedIds = new Set((blacklist.blacklist || []).map((entry) => entry.id));
  const seen = new Set();

  for (const entry of catalog.plugins) {
    const label = entry.id || "<missing id>";
    if (seen.has(label)) {
      problems.push(`${label}: 目录项重复`);
      continue;
    }
    seen.add(label);
    if (typeof entry.id !== "string" || !entry.id.startsWith("community.")) {
      problems.push(`${label}: id 必须是 community.*`);
    }
    if (typeof entry.license !== "string" || entry.license.trim() === "") {
      problems.push(`${label}: license 不能为空`);
    }
    if (!Array.isArray(entry.capabilities) || entry.capabilities.length === 0) {
      problems.push(`${label}: capabilities 不能为空`);
    }
    if (blacklistedIds.has(entry.id)) {
      problems.push(`${label}: 命中黑名单`);
    }
    const packageDir = path.join(repoRoot, entry.package || "");
    let digest;
    try {
      digest = digestPackage(packageDir);
    } catch (error) {
      problems.push(`${label}: ${error.message}`);
      continue;
    }
    const payload = signaturePayload(entry.id, entry.version, entry.abi_version, entry.revision, digest);
    const expectedSignature = signature(key, payload);
    if (bless) {
      entry.digest = digest;
      entry.signature = { key_id: KEY_ID, value: expectedSignature };
    } else {
      if (entry.digest !== digest) {
        problems.push(
          `${label}: 目录摘要与源码不一致（catalog=${entry.digest || "<empty>"} actual=${digest}）——改动插件后跑 --bless`,
        );
      }
      if (!entry.signature || entry.signature.value !== expectedSignature) {
        problems.push(`${label}: 签名不匹配——改动插件后跑 --bless`);
      }
    }
    trusted.push({ id: entry.id, version: entry.version, digest });
  }

  if (bless) {
    trust.trusted = trusted;
  } else {
    // 信任库允许列表必须覆盖全部目录项（运行时 RequireTrusted 依赖它）。
    const trustedKey = new Set(
      (trust.trusted || []).map((item) => `${item.id}@${item.version}@${item.digest}`),
    );
    for (const item of trusted) {
      if (!trustedKey.has(`${item.id}@${item.version}@${item.digest}`)) {
        problems.push(
          `${item.id}: trust.json 允许列表缺少 ${item.version}/${item.digest.slice(0, 12)}…`,
        );
      }
    }
    if ((trust.trusted || []).length !== trusted.length) {
      problems.push(
        `trust.json 允许列表条目数 ${(trust.trusted || []).length} 与目录项 ${trusted.length} 不一致`,
      );
    }
  }

  if (problems.length > 0) {
    for (const problem of problems) {
      console.error(`[plugin-registry] ${problem}`);
    }
    console.error(`plugin_registry_failed problems=${problems.length}`);
    process.exit(1);
  }

  if (bless) {
    fs.writeFileSync(catalogPath, `${JSON.stringify(catalog, null, 2)}\n`, "utf8");
    fs.writeFileSync(trustPath, `${JSON.stringify(trust, null, 2)}\n`, "utf8");
    console.log(`plugin_registry_blessed packages=${trusted.length}`);
    return;
  }
  console.log(
    `plugin_registry_ok packages=${trusted.length} trusted=${(trust.trusted || []).length} blacklist=${blacklistedIds.size}`,
  );
}

function runSelfTest() {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "rustlua-plugin-registry-"));
  try {
    fs.mkdirSync(path.join(root, "src"), { recursive: true });
    fs.writeFileSync(path.join(root, "plugin.toml"), "id = \"demo\"\n");
    fs.writeFileSync(path.join(root, "src", "lib.rs"), "fn a() {}\n");
    const first = digestPackage(root);
    // CRLF 检出必须得到同一个指纹。
    fs.writeFileSync(path.join(root, "src", "lib.rs"), "fn a() {}\r\n");
    fs.writeFileSync(path.join(root, "plugin.toml"), "id = \"demo\"\r\n");
    if (digestPackage(root) !== first) {
      throw new Error("CRLF 归一后指纹不一致");
    }
    // target/ 与 *.tmp 不进指纹。
    fs.mkdirSync(path.join(root, "target"));
    fs.writeFileSync(path.join(root, "target", "junk"), "junk");
    fs.writeFileSync(path.join(root, "stale.tmp"), "stale");
    if (digestPackage(root) !== first) {
      throw new Error("被排除的文件影响了指纹");
    }
    // 内容变化必须改指纹。
    fs.writeFileSync(path.join(root, "src", "lib.rs"), "fn a() {}\nfn b() {}\n");
    if (digestPackage(root) === first) {
      throw new Error("内容变化没有改变指纹");
    }
    // 签名自测：同载荷同签名、改一个字段就不同。
    const key = "00".repeat(32);
    const payload = signaturePayload("demo", "1.0.0", 2, 0, first);
    const signed = signature(key, payload);
    if (signed !== signature(key, payload)) {
      throw new Error("签名不确定");
    }
    if (signed === signature(key, signaturePayload("demo", "1.0.0", 2, 1, first))) {
      throw new Error("修订号没有进入签名载荷");
    }
    console.log("plugin_registry_selftest_ok");
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
}

if (selfTest) {
  runSelfTest();
  process.exit(0);
}

try {
  check(loadRegistry());
} catch (error) {
  fail(error && error.stack ? error.stack : String(error));
}
