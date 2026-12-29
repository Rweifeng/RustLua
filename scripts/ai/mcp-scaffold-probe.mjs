#!/usr/bin/env node
/**
 * M92-18 端到端探针：空目录起步，只经真实编辑器进程的 MCP stdio JSON-RPC 工具面
 * 完成「create_project（T3 脚手架）→ import_asset（T2 字体导入）→ open_scene → get_scene_tree」。
 *
 * 关键点：
 *  - 起点是一个空目录（编辑器以 `--mcp-stdio --project <空目录>` 启动，允许「未初始化工程」）；
 *  - 授权仅显式白名单 create_project / import_asset / open_scene（只读工具无需授权），
 *    走 `RUSTLUA_EDITOR_AI_UNATTENDED_GRANT`，审计逐条落盘；
 *  - 审计文件 `artifacts/ai-unattended-audit.jsonl` 会在首次写工具执行前就写进工作区根，
 *    骨架仍须判为「空目录可初始化」，这是 `create_project` 的空目录判定的真进程回归。
 *
 * 用法：
 *   node scripts/ai/mcp-scaffold-probe.mjs [--editor <exe>] [--report <path>] [--keep]
 *
 * 前置：engine/ 下 `cargo build -p editor` 已产出 target/debug/editor.exe。
 */
import { spawn } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const here = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = path.resolve(here, '..', '..');

function parseArgs(argv) {
  const out = { keep: false };
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === '--keep') out.keep = true;
    else if (arg === '--editor') out.editor = argv[++i];
    else if (arg === '--report') out.report = argv[++i];
    else if (arg === '--help' || arg === '-h') out.help = true;
    else throw new Error(`未知参数：${arg}`);
  }
  return out;
}

const args = parseArgs(process.argv.slice(2));
if (args.help) {
  console.log('用法：node scripts/ai/mcp-scaffold-probe.mjs [--editor <exe>] [--report <file>] [--keep]');
  process.exit(0);
}

const editor = path.resolve(repoRoot, args.editor ?? path.join('engine', 'target', 'debug', 'editor.exe'));
const reportPath = args.report
  ? path.resolve(repoRoot, args.report)
  : path.join(repoRoot, 'artifacts', 'reports', 'mcp-scaffold-probe.json');
const tmpRoot = path.join(repoRoot, 'artifacts', 'tmp', 'mcp-scaffold-probe');
const workspace = path.join(tmpRoot, 'empty-workspace');
const grantPath = path.join(repoRoot, 'artifacts', 'ai', 'scaffold-probe.grant.json');

if (!fs.existsSync(editor)) {
  console.error(`editor.exe 不存在：${editor}（先 cargo build -p editor）`);
  process.exit(2);
}

// 授权白名单只列写工具（只读工具无需授权，写进白名单会被授权校验拒绝）。
const ALLOWED_TOOLS = ['create_project', 'import_asset', 'open_scene'];

function assert(condition, message) {
  if (!condition) throw new Error(`断言失败：${message}`);
}

function prepare() {
  // 只清理探针自己专用的临时目录（固定在 artifacts/tmp 下、自己持有）。
  const tmpGuard = path.join(repoRoot, 'artifacts', 'tmp');
  if (!tmpRoot.startsWith(tmpGuard + path.sep)) throw new Error(`临时目录越界：${tmpRoot}`);
  fs.rmSync(tmpRoot, { recursive: true, force: true });
  fs.mkdirSync(workspace, { recursive: true });
  fs.mkdirSync(path.dirname(grantPath), { recursive: true });
  const grant = {
    version: 1,
    workspace_root: workspace,
    purpose: 'M92-18 create_project + import_asset probe',
    allowed_tools: ALLOWED_TOOLS,
    expires_at: Math.floor(Date.now() / 1000) + 3600,
  };
  fs.writeFileSync(grantPath, JSON.stringify(grant, null, 2) + '\n', 'utf8');
}

function startMcp() {
  const child = spawn(editor, ['--project', workspace, '--mcp-stdio'], {
    cwd: path.join(repoRoot, 'engine'),
    env: {
      ...process.env,
      RUSTLUA_EDITOR_AI_UNATTENDED_GRANT: grantPath,
    },
    stdio: ['pipe', 'pipe', 'pipe'],
  });
  let buffer = '';
  let nextId = 1;
  const pending = new Map();
  let stderr = '';
  child.stderr.on('data', (chunk) => {
    stderr += chunk.toString();
  });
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
      } catch {
        // stdout 只走协议帧；忽略非协议行。
      }
    }
  });
  function call(method, params, timeoutMs = 60_000) {
    const id = nextId++;
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => {
        pending.delete(id);
        reject(new Error(`MCP 超时：${method}（stderr=${stderr.slice(-400)}）`));
      }, timeoutMs);
      pending.set(id, (message) => {
        clearTimeout(timer);
        resolve(message);
      });
      child.stdin.write(`${JSON.stringify({ jsonrpc: '2.0', id, method, params })}\n`);
    });
  }
  function stop() {
    try { child.stdin.end(); } catch { /* ignore */ }
    child.kill();
  }
  return { child, call, stop, stderr: () => stderr };
}

function toolText(result) {
  return (result?.content ?? []).map((block) => block.text ?? '').join(' ').trim();
}

async function main() {
  prepare();
  const mcp = startMcp();
  const stats = { tools_call: 0, tools_ok: 0, expected_rejections: 0 };
  const evidence = {};

  async function call(method, params, timeoutMs) {
    const response = await mcp.call(method, params, timeoutMs);
    if (response.error) throw new Error(`JSON-RPC ${method} 错误：${JSON.stringify(response.error)}`);
    return response.result;
  }
  function structured(result) {
    if (result.structuredContent && Object.keys(result.structuredContent).length > 0) {
      return result.structuredContent;
    }
    try {
      return JSON.parse(toolText(result));
    } catch {
      return {};
    }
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
    assert(!expectedError, `预期被拒绝的 tool ${name} 竟然成功了`);
    stats.tools_ok += 1;
    return structured(result);
  }

  try {
    const init = await call('initialize', {
      protocolVersion: '2024-11-05',
      capabilities: {},
      clientInfo: { name: 'rustlua-scaffold-probe', version: '1' },
    });
    assert(String(init.instructions ?? '').includes('rustlua://'), 'initialize.instructions 指向资源');

    // 工具面与快照基线一致（含本轮新增两个工具，共 48 个）。
    const toolList = await call('tools/list', {});
    const surface = JSON.parse(fs.readFileSync(
      path.join(repoRoot, 'engine', 'crates', 'rustlua-editor-ai', 'ai_tool_surface.json'), 'utf8'));
    const remoteNames = (toolList.tools ?? []).map((t) => t.name).sort();
    const baselineNames = surface.tools.map((t) => t.name).sort();
    assert(JSON.stringify(remoteNames) === JSON.stringify(baselineNames), 'MCP tool 面与 ai_tool_surface.json 不一致');
    assert(remoteNames.includes('create_project') && remoteNames.includes('import_asset'), '缺 create_project / import_asset');
    evidence.tool_count = remoteNames.length;
    evidence.tool_names = remoteNames;

    // ① 空目录就地初始化（blank 模板）。
    const created = await tool('create_project', {});
    assert(created.result === 'created', `create_project 应返回 created：${JSON.stringify(created)}`);
    assert(created.template === 'blank', `模板应为 blank：${created.template}`);
    for (const key of ['project_toml', 'main_script', 'main_scene', 'font']) {
      assert(created.files?.[key] === true, `骨架缺 ${key}：${JSON.stringify(created.files)}`);
    }
    for (const rel of ['project.toml', 'scripts/main.lua', 'scenes/main.scene', 'assets/fonts/NotoSansSC-VF.ttf']) {
      assert(fs.existsSync(path.join(workspace, rel)), `骨架文件未落盘：${rel}`);
    }
    evidence.create_project = created;

    // ② 已有工程：不覆盖，拒绝理由明确。
    const duplicate = await tool('create_project', {}, true);
    assert(/已有 project\.toml/.test(duplicate.error), `重复初始化应报已有工程：${duplicate.error}`);

    // ③ 内置 CJK 字体导入（真实字节 + 字体魔数校验）。
    const imported = await tool('import_asset', {
      source: 'builtin:font.cjk',
      path: 'assets/fonts/ProbeFont.ttf',
    });
    assert(imported.result === 'imported', `import_asset 应返回 imported：${JSON.stringify(imported)}`);
    assert(imported.font_kind === 'ttf', `字体类型应为 ttf：${imported.font_kind}`);
    assert(Number(imported.bytes) > 100_000, `导入字节数异常：${imported.bytes}`);
    const probeFont = path.join(workspace, 'assets/fonts/ProbeFont.ttf');
    assert(fs.statSync(probeFont).size === imported.bytes, '落盘字节数与返回值不一致');
    const head = fs.readFileSync(probeFont).subarray(0, 4);
    assert(head.equals(Buffer.from([0x00, 0x01, 0x00, 0x00])), `字体头魔数不符：${head.toString('hex')}`);
    evidence.import_asset = imported;

    // ④ 同字节再次导入：幂等 unchanged。
    const again = await tool('import_asset', {
      source: 'builtin:font.cjk',
      path: 'assets/fonts/ProbeFont.ttf',
    });
    assert(again.result === 'unchanged', `同字节应返回 unchanged：${JSON.stringify(again)}`);

    // ⑤ 假字体（工程内 project.toml 当 .ttf 导入）：魔数校验拒绝，不落盘。
    const fake = await tool('import_asset', {
      source: 'project.toml',
      path: 'assets/fonts/Fake.ttf',
    }, true);
    assert(/魔数不符/.test(fake.error), `非字体内容应被魔数校验拒绝：${fake.error}`);
    assert(!fs.existsSync(path.join(workspace, 'assets/fonts/Fake.ttf')), '假字体不应落盘');

    // ⑥ 骨架可用：打开启动场景并读到模板实体。
    await tool('open_scene', { path: 'scenes/main.scene' });
    const tree = await tool('get_scene_tree', {});
    const treeText = JSON.stringify(tree);
    assert(treeText.includes('Camera') && treeText.includes('Backdrop'), `场景树缺模板实体：${treeText.slice(0, 300)}`);

    // ⑦ 审计：两个新工具的放行都落了日志。
    const auditPath = path.join(workspace, 'artifacts', 'ai-unattended-audit.jsonl');
    assert(fs.existsSync(auditPath), '审计日志应已落盘');
    const auditText = fs.readFileSync(auditPath, 'utf8');
    const lines = auditText.split('\n').filter((line) => line.trim().length > 0);
    const has = (tool, decision) => lines.some((line) => {
      try {
        const entry = JSON.parse(line);
        return entry.tool === tool && entry.decision === decision;
      } catch {
        return line.includes(`"tool":"${tool}"`) && line.includes(`"decision":"${decision}"`);
      }
    });
    assert(has('create_project', 'allow'), `审计缺 create_project allow：${auditText.slice(0, 400)}`);
    assert(has('import_asset', 'allow'), `审计缺 import_asset allow：${auditText.slice(0, 400)}`);
    evidence.audit_lines = lines.length;

    const report = { verdict: 'pass', stats, evidence };
    fs.mkdirSync(path.dirname(reportPath), { recursive: true });
    fs.writeFileSync(reportPath, JSON.stringify(report, null, 2) + '\n', 'utf8');
    console.log(`[scaffold] PASS tools=${evidence.tool_count} called=${stats.tools_call} ok=${stats.tools_ok} rejected=${stats.expected_rejections}`);
    console.log(`[scaffold] 报告：${reportPath}`);
    if (!args.keep) fs.rmSync(tmpRoot, { recursive: true, force: true });
  } finally {
    mcp.stop();
  }
}

main().catch((error) => {
  console.error(`[scaffold] FAIL：${error.message}`);
  try {
    const report = { verdict: 'fail', error: error.message };
    fs.mkdirSync(path.dirname(reportPath), { recursive: true });
    fs.writeFileSync(reportPath, JSON.stringify(report, null, 2) + '\n', 'utf8');
  } catch { /* ignore */ }
  process.exit(1);
});
