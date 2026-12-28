// Lua API 文档桩生成器（docs/61）
//
// 做什么：从**运行期 API 面基线** `lua_api_surface.json` 出发，为每个 Lua 模块表生成一节
// markdown 文档桩（每个绑定函数一个小节，含从 Rust 绑定源码推断出的 Lua 侧签名），并生成
// `engine::lua_api::<模块>` 这个纯文档模块把它们挂进 rustdoc——发布站上可以直接按模块浏览。
// 同一趟再生成还产出 LuaLS 类型定义 `rustlua_api.d.lua`（`---@meta`，给外部编辑器的补全与
// 拼写检查用）：签名推断只有一份，文档桩与类型提示不该各活一份、互相说不清谁是真的。
//
// 为什么事实源是基线而不是源码：运行期真正暴露的函数清单由快照门（`rustlua-scripting` 的
// `src/api_surface_snapshot/`）钉成基线；而源码里的注册点有 ①直写 ②宏展开 ③循环注册 三种形状（见下）。以基线为主、源码为辅，
// 才能同时发现两类失真：
//   - 「基线有、源码定位不到」→ 注册形状变了，本解析器该修（不会静默降级成没签名）；
//   - 「源码注册了、运行期不可见」→ 死绑定（docs/37 记过 `input.action` 注册两次、旧的那份成为
//     死代码这类坑），门直接判红。
//
// 用法：
//   node scripts/docgen/gen-lua-api-docs.js                 # 生成 / 增量更新文档桩
//   node scripts/docgen/gen-lua-api-docs.js --check        # 门：漂移、桩数超标、死绑定 → 退出码 1
//   node scripts/docgen/gen-lua-api-docs.js --update-baseline
//                                                    # 把「待补桩」上限收紧到当前值
//
// 保留规则：人工在 `## \`模块.函数(…)\`` 小节里写下的说明会被保留（识别方式：正文不再含
// `TODO(文档桩)`）；模块标题与第一个小节之间的散文是「模块说明」，同样原样保留。
// 再生成只做三件事：补齐缺失的小节、按基线删掉已不存在的小节、刷新标题里的签名。

import fs from 'node:fs';
import path from 'node:path';
import process from 'node:process';

const REPO_ROOT = path.resolve(import.meta.dirname, '..', '..');
const SURFACE_JSON = path.join(
  REPO_ROOT,
  'engine/crates/rustlua-scripting/src/api_surface_snapshot/lua_api_surface.json',
);
const API_DIR = path.join(REPO_ROOT, 'engine/crates/rustlua-scripting/src/script/api');
const DOC_RS = path.join(REPO_ROOT, 'engine/crates/engine/src/lua_api.rs');
const DOC_DIR = path.join(REPO_ROOT, 'engine/crates/engine/src/lua_api/doc');
const BASELINE_JSON = path.join(DOC_DIR, 'baseline.json');
// M92-03 阶段 1：每条 API 的稳定性分级（与快照同一目录）。
const META_JSON = path.join(path.dirname(SURFACE_JSON), 'lua_api_meta.json');
const API_STATUSES = new Set(['stable', 'supported', 'experimental', 'deprecated']);
// LuaLS 类型定义（`---@meta`）与文档桩同源：同一个签名推断、同一次运行，免得两份"事实"漂移。
const META_LUA = path.join(
  REPO_ROOT,
  'engine/crates/rustlua-scripting/src/api_surface_snapshot/rustlua_api.d.lua',
);
const STUB_MARKER = 'TODO(文档桩)';
const HEADER_END = '<!-- 以上为自动生成头，以下第一段散文是模块说明（再生成时保留） -->';

const args = new Set(process.argv.slice(2));
const CHECK = args.has('--check');
const UPDATE_BASELINE = args.has('--update-baseline');
// M81 批 3：`--surface <json>` 只影响 LuaLS 产物——按给定 API 面基线裁剪函数集，
// 写到同目录 `rustlua_api_<名>.d.lua`（名取基线文件名去掉 `lua_api_surface` 前缀）。
// 文档桩/rustdoc/桩数基线永远全量（引擎文档不按维度残缺），默认行为逐字节不变。
const surfaceArgIndex = process.argv.indexOf('--surface');
const SURFACE_OVERRIDE =
  surfaceArgIndex >= 0 ? process.argv[surfaceArgIndex + 1] : null;
if (surfaceArgIndex >= 0 && !SURFACE_OVERRIDE) {
  console.error('--surface 需要一个基线 JSON 路径');
  process.exit(1);
}
if (SURFACE_OVERRIDE && UPDATE_BASELINE) {
  console.error('--surface 与 --update-baseline 互斥（桩数基线永远全量）');
  process.exit(1);
}

function rel(target) {
  return path.relative(REPO_ROOT, target).split(path.sep).join('/');
}

function readText(file) {
  return fs.readFileSync(file, 'utf8').replace(/\r\n/g, '\n');
}

function fail(messages) {
  for (const line of messages) console.error(`  - ${line}`);
  process.exit(1);
}

// ------------------------------------------------------------------ 运行期 API 面
const surface = JSON.parse(readText(SURFACE_JSON));
/** @type {Map<string, string[]>} 模块名 → 排序后的函数名列表 */
const modules = new Map();
for (const table of surface.tables ?? []) {
  modules.set(table.name, [...(table.funcs ?? [])].sort());
}
// --surface 的裁剪面：只用于 LuaLS 产物，不进文档桩/签名解析/桩数统计。
let surfaceSubset = null;
let surfaceMetaPath = META_LUA;
let surfaceLabel = null;
if (SURFACE_OVERRIDE) {
  const file = path.resolve(REPO_ROOT, SURFACE_OVERRIDE);
  const subset = JSON.parse(readText(file));
  surfaceSubset = new Map();
  for (const table of subset.tables ?? []) {
    surfaceSubset.set(table.name, new Set(table.funcs ?? []));
  }
  const stem = path.basename(file, '.json').replace(/^lua_api_surface_?/, '');
  if (!stem) {
    console.error('--surface 需要一份带维度后缀的基线（如 lua_api_surface_2d.json）');
    process.exit(1);
  }
  surfaceLabel = stem;
  surfaceMetaPath = path.join(path.dirname(META_LUA), `rustlua_api_${stem}.d.lua`);
}

// ------------------------------------------------------------------ API 稳定性分级（M92-03）
//
// 分级是**标注层**，不改变"函数清单以运行期快照为唯一真源"：这里只给快照里的每个模块
// 声明 status（functions 只写与模块不同的函数级例外），并校验键集合恰好覆盖快照。
const meta = JSON.parse(readText(META_JSON));
const metaModules = meta.modules ?? {};
const metaFunctions = meta.functions ?? {};
const metaClasses = meta.classes ?? {};
const metaProblems = [];
const REMOVE_IN_PATTERN = /^\d+\.\d+(\.\d+)?$/;
/** 校验一条分级条目；`where` 只用于报错定位。 */
function checkMetaEntry(where, entry) {
  if (typeof entry !== 'object' || entry === null) {
    metaProblems.push(`${where}：分级条目必须是对象`);
    return;
  }
  if (entry.status !== undefined && !API_STATUSES.has(entry.status)) {
    metaProblems.push(
      `${where}：status=${JSON.stringify(entry.status)} 不是 ${[...API_STATUSES].join('/')} 之一`,
    );
  }
  if (entry.status === 'deprecated') {
    if (typeof entry.remove_in !== 'string' || !REMOVE_IN_PATTERN.test(entry.remove_in)) {
      metaProblems.push(`${where}：deprecated 必须给 remove_in（形如 0.2），当前 ${JSON.stringify(entry.remove_in)}`);
    }
    const hasReplacement = typeof entry.replacement === 'string' && entry.replacement.trim() !== '';
    const hasReason = typeof entry.no_replacement_reason === 'string' && entry.no_replacement_reason.trim() !== '';
    if (!hasReplacement && !hasReason) {
      metaProblems.push(`${where}：deprecated 必须给 replacement 或 no_replacement_reason（说明为什么没有替代）`);
    }
    if (entry.replacement !== undefined && entry.replacement !== null && typeof entry.replacement !== 'string') {
      metaProblems.push(`${where}：replacement 必须是字符串或 null`);
    }
    if (entry.note !== undefined && typeof entry.note !== 'string') {
      metaProblems.push(`${where}：note 必须是字符串`);
    }
  }
}
for (const [name, list] of modules.entries()) {
  if (!Object.prototype.hasOwnProperty.call(metaModules, name)) {
    metaProblems.push(`lua_api_meta.json 缺模块 ${name} 的稳定性声明（快照里的每个模块都必须显式分级）`);
  }
  void list;
}
for (const [name, entry] of Object.entries(metaModules)) {
  if (!modules.has(name)) {
    metaProblems.push(`lua_api_meta.json 多出模块 ${name}（运行期 API 面基线里没有）`);
  }
  checkMetaEntry(`模块 ${name}`, entry);
}
for (const [key, entry] of Object.entries(metaFunctions)) {
  const dot = key.indexOf('.');
  const module = dot > 0 ? key.slice(0, dot) : '';
  const func = dot > 0 ? key.slice(dot + 1) : '';
  if (!modules.has(module)) {
    metaProblems.push(`lua_api_meta.json 的函数级例外 ${key} 指向不存在的模块`);
  } else if (!modules.get(module).includes(func)) {
    metaProblems.push(`lua_api_meta.json 的函数级例外 ${key} 指向不存在的函数`);
  }
  if (entry.returns !== undefined) {
    if (typeof entry.returns !== 'string' || !(entry.returns in metaClasses)) {
      metaProblems.push(`${key}：returns=${JSON.stringify(entry.returns)} 没有对应的 classes 定义`);
    }
  }
  checkMetaEntry(`函数 ${key}`, entry);
}
const LUA_TYPES = new Set([
  'any', 'boolean', 'integer', 'number', 'string', 'table', 'fun(...)',
]);
const referencedClasses = new Set(
  Object.values(metaFunctions)
    .map((entry) => entry.returns)
    .filter((name) => typeof name === 'string'),
);
for (const [name, entry] of Object.entries(metaClasses)) {
  const fields = entry.fields;
  if (typeof fields !== 'object' || fields === null || Object.keys(fields).length === 0) {
    metaProblems.push(`class ${name}：fields 必须是非空对象`);
    continue;
  }
  for (const [field, type] of Object.entries(fields)) {
    if (typeof type !== 'string' || !LUA_TYPES.has(type)) {
      metaProblems.push(`class ${name}.${field}：类型 ${JSON.stringify(type)} 不在 ${[...LUA_TYPES].join('/')} 里`);
    }
  }
  if (!referencedClasses.has(name)) {
    metaProblems.push(`class ${name} 没有被任何函数的 returns 引用（死类型）`);
  }
}

/** 生效的分级：函数级例外优先，否则继承模块。 */
function effectiveStatus(module, func) {
  const base = metaModules[module] ?? { status: 'stable' };
  const entry = metaFunctions[`${module}.${func}`];
  return entry === undefined ? base : { ...base, ...entry };
}
// ------------------------------------------------------------------ 绑定源码解析
//
// 三种注册形状（实测覆盖 `api/*.rs` 全部 267 处 `create_function`）：
//
//     ① 直写   camera.set("set_active", lua.create_function(move |_, id: i64| { … })?)
//              模块名 = 该变量**之后**第一次 `lua.globals().set("<模块>", <变量>)`；
//              `ui` 表由 mod.rs 建好后传给 ui / ui_panel / ui_nav 共享，没有收尾时退回变量名。
//     ② 宏内   macro_rules! bind_events { ($table:expr, …) => { $table.set("events", …) } }
//              一个宏展开进多张表（`physics` 与 `physics3d` 共用一份实现），按 `NAME!(<变量>, …)`
//              调用点分别记账，签名相同。
//     ③ 循环   for (name, mode) in [("is_down", 0), ("just_pressed", 1)] { input.set(name, …) }
//              名字不在 `.set` 上，取自数组字面量每个元组的第一个字符串，逐个展开。
//
// 另外必须容忍字符串与 `lua.create_function` 之间的 `//` 注释行（`cargo fmt` 不搬注释，
// `ui.text_get` / `input.rumble` 都是这种写法）。

/** @type {{module:string, func:string, sig:string, file:string, line:number, shape:string}[]} */
const bindings = [];
/** @type {string[]} 解析器自己发现的可疑之处（报给人，别让它静默降级） */
const notes = [];

const GLOBALS_PATTERN = /lua\.globals\(\)\.set\(\s*"(?<module>[^"]+)"\s*,\s*(?<var>[A-Za-z_]\w*)/g;
// 变量位可能是宏参数 `$table`（②），所以不能用 `\b` 起头——`$` 不是词字符，`\b` 会让
// 匹配从 `table` 中间开始、把宏注册错认成一张叫 `table` 的表。
const BINDING_PATTERN =
  /(?<![\w$])(?<var>\$?[A-Za-z_]\w*)\.set\(\s*(?:"(?<literal>[A-Za-z_]\w*)"|(?<loopvar>[a-z_]\w*))\s*,(?<gap>(?:\s|\/\/[^\n]*|\/\*[\s\S]*?\*\/)+)lua\.create_function(?:_mut)?\(\s*(?:move\s*)?\|(?<params>[^|]*)\|/g;
const LOOP_PATTERN = /for\s*\((?<patterns>[^)]*)\)\s*in\s*\[(?<items>[\s\S]*?)\]/g;
const MACRO_DEF_PATTERN = /macro_rules!\s*(?<name>[A-Za-z_]\w*)\s*\{/g;
const macroInvocationPattern = (name) =>
  new RegExp(String.raw`(?<![\w$])${name}!\(\s*(?<var>\$?[A-Za-z_]\w*)`, 'g');

function splitTopLevel(text, separator = ',') {
  const parts = [];
  let depth = 0;
  let current = '';
  for (const ch of text) {
    if (ch === '(' || ch === '[' || ch === '{' || ch === '<') depth += 1;
    else if (ch === ')' || ch === ']' || ch === '}' || ch === '>') depth -= 1;
    if (ch === separator && depth === 0) {
      parts.push(current.trim());
      current = '';
    } else {
      current += ch;
    }
  }
  if (current.trim().length > 0) parts.push(current.trim());
  return parts;
}

/** 从闭包参数表推断 Lua 侧参数列表：`|lua, (x, y): (f32, f32)|` → `x: f32, y: f32`。 */
function signatureOf(paramText) {
  const params = splitTopLevel(paramText);
  // 第一个参数恒为 `&Lua` 句柄（`lua` / `_`），真正的 Lua 参数是第二个。
  const raw = params.length >= 2 ? params.slice(1).join(',').trim() : '';
  if (raw === '' || raw === '()') return '';
  const annotated = /^\((?<names>[^)]*)\)\s*:\s*\((?<types>.*)\)$/s.exec(raw);
  if (annotated) {
    const names = splitTopLevel(annotated.groups.names);
    const types = splitTopLevel(annotated.groups.types);
    if (names.length === types.length && names.length > 0) {
      return names.map((name, index) => `${name}: ${types[index]}`).join(', ');
    }
    return `(${annotated.groups.names.replace(/\s+/g, ' ')})`;
  }
  const single = /^(?<name>[A-Za-z_]\w*)\s*:\s*(?<type>.+)$/s.exec(raw);
  if (single) return `${single.groups.name}: ${single.groups.type.replace(/\s+/g, ' ')}`;
  if (/^[A-Za-z_]\w*$/.test(raw)) return `${raw}: ?`;
  return `(${raw.replace(/\s+/g, ' ')})`;
}

/** ②③ 需要的辅助索引：globals 收尾、循环头、宏定义与宏调用点。 */
function indexFileShapes(text) {
  const globals = [];
  for (const match of text.matchAll(GLOBALS_PATTERN)) {
    globals.push({ module: match.groups.module, var: match.groups.var, offset: match.index ?? 0 });
  }
  const loops = [];
  for (const match of text.matchAll(LOOP_PATTERN)) {
    const bound = splitTopLevel(match.groups.patterns ?? '')[0] ?? '';
    const items = match.groups.items ?? '';
    let names = [...items.matchAll(/\(\s*"(?<name>[A-Za-z_]\w*)"/g)].map((entry) => entry.groups.name);
    if (names.length === 0) {
      names = [...items.matchAll(/"(?<name>[A-Za-z_]\w*)"/g)].map((entry) => entry.groups.name);
    }
    loops.push({
      bound,
      names,
      start: match.index ?? 0,
      end: (match.index ?? 0) + match[0].length,
    });
  }
  const macroDefs = [...text.matchAll(MACRO_DEF_PATTERN)].map((match) => ({
    name: match.groups.name,
    offset: match.index ?? 0,
  }));
  const macroCalls = new Map();
  for (const def of macroDefs) {
    // 记下**调用点**的变量与位置：宏体里的偏移没法区分它展开进了哪张表
    // （`bind_events!(physics, …)` 与 `bind_events!(physics3d, …)` 共用同一段源码），
    // 归属必须按调用点之后的 `globals().set("<模块>", <变量>)` 判断。
    const calls = [...text.matchAll(macroInvocationPattern(def.name))].map((match) => ({
      var: match.groups.var,
      offset: match.index ?? 0,
    }));
    const unique = new Map();
    for (const call of calls) {
      // 同一个宏可能用**同名变量**展开进多张表（`physics` 与 `physics3d` 都叫 `table`），
      // 不能只按变量名去重，否则 3D 那张表的展开点会被 2D 的第一次调用吃掉。
      const key = `${call.var}@${call.offset}`;
      if (!unique.has(key)) unique.set(key, call);
    }
    macroCalls.set(def.name, [...unique.values()]);
  }
  return { globals, loops, macroDefs, macroCalls };
}

/** ①：变量 → 模块名（该变量之后的第一次 `globals().set("<模块>", <变量>)`）。 */
function moduleOfVar(index, varName, offset) {
  for (const candidate of index.globals) {
    if (candidate.var === varName && candidate.offset >= offset) return candidate.module;
  }
  // `ui` 表由 api/mod.rs 建好后传进三个文件共享：本文件里没有收尾的 globals().set。
  return varName;
}

function parseBindingFile(file) {
  const text = readText(file);
  const relFile = rel(file);
  const index = indexFileShapes(text);
  let sites = 0;
  for (const match of text.matchAll(BINDING_PATTERN)) {
    const offset = match.index ?? 0;
    const line = text.slice(0, offset).split('\n').length;
    const sig = signatureOf(match.groups.params);
    sites += 1;

    // 目标函数名：① 字面量；③ 循环变量 → 展开成数组里的每个名字。
    let names = [match.groups.literal];
    let shape = 'direct';
    if (match.groups.literal === undefined) {
      // 取**最近的前置**循环：同一个文件里可以有好几个 `for (name, …) in [...]`
      // （`input.is_down` 系与 `input.mouse_is_down` 系就是两处），按起点最近者归属。
      const loop = index.loops
        .filter((entry) => entry.bound === match.groups.loopvar && entry.start < offset)
        .sort((a, b) => b.start - a.start)[0];
      if (loop === undefined || loop.names.length === 0) {
        notes.push(
          `${relFile}:${line} .set(${match.groups.loopvar}, …) 的名字来源没解析出来（新的注册形状？）`,
        );
        continue;
      }
      names = loop.names;
      shape = 'loop';
    }

    // 目标表：② 宏参数 `$table` 按宏调用点展开成多张表。
    let targets = [{ var: match.groups.var, offset }];
    if (match.groups.var.startsWith('$')) {
      shape = 'macro';
      const enclosing = [...index.macroDefs].reverse().find((def) => def.offset < offset);
      targets = (enclosing === undefined ? undefined : index.macroCalls.get(enclosing.name)) ?? [];
      if (targets.length === 0) {
        notes.push(
          `${relFile}:${line} 宏 ${enclosing?.name ?? '?'} 的调用点没找到，${names.join('/')} 的归属表未定`,
        );
        continue;
      }
    }

    for (const target of targets) {
      const module = moduleOfVar(index, target.var, target.offset);
      for (const name of names) {
        bindings.push({ module, func: name, sig, file: relFile, line, shape });
      }
    }
  }
  // `create_function` 出现次数 ≠ 识别到的绑定点 ⇒ 有解析器没覆盖的注册形状。
  const rawCalls = (text.match(/lua\.create_function/g) ?? []).length;
  if (rawCalls !== sites) {
    notes.push(
      `${relFile} create_function ${rawCalls} 处、只解析到 ${sites} 个绑定点（注册形状变了，签名推断有遗漏）`,
    );
  }
}

for (const entry of fs.readdirSync(API_DIR, { withFileTypes: true })) {
  if (entry.isFile() && entry.name.endsWith('.rs')) {
    parseBindingFile(path.join(API_DIR, entry.name));
  }
}

// 绑定下沉（docs/62 P1）之后，一部分模块表的绑定不再住在 `scripting/src/script/api`，
// 而是落在 **owning crate 的 `lua.rs`**（`rustlua-audio` / `rustlua-input`）。
// 事实源仍是运行期基线 `lua_api_surface.json`；这里只决定"签名从哪个文件读"。
// 不加这一段，这些模块的每个函数都会被当成"没有绑定源码"的桩（门就红了）。
const OWNING_BINDING_FILES = [
  'engine/crates/rustlua-animation/src/animation_lua.rs',
  'engine/crates/rustlua-audio/src/lua.rs',
  'engine/crates/rustlua-camera/src/camera_lua.rs',
  'engine/crates/rustlua-ecs/src/entity_lua.rs',
  'engine/crates/rustlua-ecs/src/transform_lua.rs',
  'engine/crates/rustlua-gameplay/src/clock_lua.rs',
  'engine/crates/rustlua-gameplay/src/grid_lua.rs',
  'engine/crates/rustlua-gameplay/src/inventory_lua.rs',
  'engine/crates/rustlua-gameplay/src/nav_lua.rs',
  'engine/crates/rustlua-gameplay/src/net_lua.rs',
  'engine/crates/rustlua-gameplay/src/rollback_lua.rs',
  'engine/crates/rustlua-gameplay/src/save_lua.rs',
  'engine/crates/rustlua-gameplay/src/world_data_lua.rs',
  'engine/crates/rustlua-input/src/lua.rs',
  'engine/crates/rustlua-physics/src/physics_lua.rs',
  'engine/crates/rustlua-physics/src/character_lua.rs',
  'engine/crates/rustlua-physics/src/tilemap_lua.rs',
  'engine/crates/rustlua-render/src/renderable_lua.rs',
  'engine/crates/rustlua-render/src/texture_lua.rs',
  'engine/crates/rustlua-render/src/visibility_lua.rs',
  // M84：`spine` 表的绑定住在 Spine 领域 crate 里（组合根只负责装它）。
  'engine/crates/rustlua-spine/src/spine_lua.rs',
  'engine/crates/rustlua-ui/src/lua_advanced.rs',
  'engine/crates/rustlua-ui/src/lua_nav.rs',
  'engine/crates/rustlua-ui/src/prefab_lua.rs',
  'engine/crates/rustlua-ui/src/ui_controls_lua.rs',
  'engine/crates/rustlua-ui/src/ui_layout_lua.rs',
  'engine/crates/rustlua-ui/src/ui_lua.rs',
  'engine/crates/rustlua-ui/src/ui_panel_lua.rs',
  'engine/crates/rustlua-ui/src/world_text_lua.rs',
  // M92-03：interact.prompt/clear_prompt/get_prompt 由组合根补装（deferred installer）。
  'engine/crates/engine/src/host/script_packs.rs',
];
for (const relPath of OWNING_BINDING_FILES) {
  const file = path.join(REPO_ROOT, relPath);
  if (fs.existsSync(file)) parseBindingFile(file);
}

// 同一个 `模块.函数` 注册两次：后者静默覆盖前者，画面与样例都可能照跑。
const byKey = new Map();
const duplicated = [];
for (const binding of bindings) {
  const key = `${binding.module}.${binding.func}`;
  const previous = byKey.get(key);
  if (previous === undefined) byKey.set(key, binding);
  else {
    duplicated.push(
      `${key}（${previous.file}:${previous.line} 与 ${binding.file}:${binding.line}）`,
    );
  }
}

// ------------------------------------------------------------------ 现有文档桩（保留人工说明）
/**
 * @param {string} module
 * @returns {{preamble: string, sections: Map<string, string>}}
 */
function readExistingDoc(module) {
  const file = path.join(DOC_DIR, `${module}.md`);
  const result = { preamble: '', sections: new Map() };
  if (!fs.existsSync(file)) return result;
  const text = readText(file);
  const headerEnd = text.indexOf(HEADER_END);
  const rest = headerEnd >= 0 ? text.slice(headerEnd + HEADER_END.length) : text;
  const firstSection = rest.search(/^## /m);
  // 模块前言里**排除生成器自己写的稳定性/弃用行**：它们每次再生成都会重新追加，
  // 若算进前言就会"生成一次、前言多一遍"，`--check` 永远红。
  result.preamble = (firstSection >= 0 ? rest.slice(0, firstSection) : rest)
    .split('\n')
    .filter((line) => !/^> (稳定性|弃用|说明|函数级稳定性例外)：/.test(line))
    .join('\n')
    .replace(/\n{3,}/g, '\n\n')
    .trim();
  if (firstSection < 0) return result;
  for (const chunk of rest.slice(firstSection).split(/^## /m).slice(1)) {
    const heading = chunk.split('\n', 1)[0].trim();
    const name = /^`[^`.]+\.([^`(]+)\(/.exec(heading)?.[1];
    if (name !== undefined) result.sections.set(name, `## ${chunk.replace(/\n+$/, '')}\n`);
  }
  return result;
}

// ------------------------------------------------------------------ 生成
const RUST_KEYWORDS = new Set([
  'as', 'break', 'const', 'continue', 'crate', 'dyn', 'else', 'enum', 'extern', 'false', 'fn',
  'for', 'if', 'impl', 'in', 'let', 'loop', 'match', 'mod', 'move', 'mut', 'pub', 'ref', 'return',
  'self', 'static', 'struct', 'super', 'trait', 'true', 'type', 'unsafe', 'use', 'where', 'while',
  'async', 'await', 'box', 'become', 'do', 'final', 'macro', 'override', 'priv', 'try', 'typeof',
  'unsized', 'virtual', 'yield',
]);

const SHAPE_TEXT = { direct: '直写', macro: '宏展开', loop: '循环注册' };

function sectionHeading(module, func, sig) {
  return `## \`${module}.${func}(${sig === undefined ? '…' : sig})\``;
}

function stubBody(module, func, binding) {
  const source = binding
    ? `绑定：\`${binding.file}:${binding.line}\`（${SHAPE_TEXT[binding.shape]}）`
    : '绑定：未定位（注册形状不在解析器覆盖范围内，签名待人工补）';
  return [
    sectionHeading(module, func, binding?.sig),
    '',
    `> ${source}；签名由 \`scripts/docgen/gen-lua-api-docs.js\` 从绑定源码推断，需人工核对。`,
    '',
    `${STUB_MARKER}：一句话说明这个函数做什么、什么时候该用它。`,
    '',
    '- 参数：',
    '- 返回：',
    '- 失败：',
    '- 示例：',
    '',
  ].join('\n');
}

const drift = [];
let stubs = 0;
let funcs = 0;
const generatedModules = [];
/** `---@meta` 的正文按模块累加（与文档桩同一趟生成：签名与说明只有一份来源）。 */
const metaLines = [];
/** 类型推断覆盖率：具名参数 / 参数未知 / 零参数，供读这份定义的人知道它有多"实"。 */
let metaTyped = 0;
let metaUnknown = 0;
let metaZero = 0;

// ------------------------------------------------------------------ LuaLS 类型定义
//
// LuaLS（`lua-language-server`，VS Code / Neovim / Helix 的 Lua 插件都用它）把带 `---@meta`
// 的文件当"环境定义"：不进运行时、只喂补全与拼写检查。脚本作者真正的痛点是 `audio.plat` 这种
// 打错的名字——没有定义文件时 LuaLS 只会提示"未知全局"，有了它才会在补全列表里给出真实名字。
//
// 类型来自同一份签名推断（`byKey`），因此**继承它的两个边界**：定位不到绑定点的函数只能发
// `---@param ... any`；返回类型在绑定源码里没有事实可依据，一律 `any`（宁可不收窄，也不发一条
// 会让 `local h = audio.play(x)` 被判成"拿到 nil"的假声明）。

const LUA_KEYWORDS = new Set([
  'and', 'break', 'do', 'else', 'elseif', 'end', 'false', 'for', 'function', 'if', 'in', 'local',
  'nil', 'not', 'or', 'repeat', 'return', 'then', 'true', 'until', 'while', 'goto',
]);

/** 参数位上的关键字改名（`goto` 在 Lua 5.4 是保留字，做参数名同样解析失败）。 */
function keywordSafe(name) {
  return LUA_KEYWORDS.has(name) ? `${name}_` : name;
}

/** Rust 类型 → LuaLS 类型；认不出的落到 `any`，不猜。 */
function luaTypeOf(rustType) {
  const text = rustType.trim();
  const option = /^Option<(.+)>$/.exec(text);
  if (option) return `${luaTypeOf(option[1])}?`;
  const vec = /^Vec<(.+)>$/.exec(text);
  if (vec) return `${luaTypeOf(vec[1])}[]`;
  const map = /^HashMap</.test(text) || /^BTreeMap</.test(text);
  if (map) return 'table<string, any>';
  switch (text.replace(/^mlua::/, '')) {
    case 'String':
    case '&str':
    case 'str':
      return 'string';
    case 'f32':
    case 'f64':
      return 'number';
    case 'i64':
    case 'u64':
    case 'i32':
    case 'u32':
    case 'i16':
    case 'u16':
    case 'i8':
    case 'u8':
    case 'usize':
    case 'isize':
      return 'integer';
    case 'bool':
      return 'boolean';
    case 'Table':
    case 'LuaTable':
      return 'table';
    case 'Function':
    case 'LuaFunction':
      return 'fun(...)';
    default:
      return 'any';
  }
}

/**
 * 签名字符串 → 一个函数的全部 `---@meta` 行（注解 + 空实现）。
 *
 * 发射形状有三种（零参数与"参数未知"绝不能合并，见 `metaFunction` 里的 `shape`）：
 * - 具名参数：`---@param` + `function 模块.名(a, b) end`（LuaLS 对这种写法支持最直接）。
 * - 零参数：`function 模块.名() end`，不带 `---@param`。
 * - 参数未知：`---@param ... any` + `function 模块.名(...) end`。
 *
 * 另外，名字撞 Lua 关键字时（实测只有 `map.goto`）**不能**写 `function map.goto(...) end`——
 * `goto` 是 Lua 5.4 保留字，整份定义文件解析失败。改发 `---@type fun(...)` +
 * `map["goto"] = function(...) end`，字段名走字符串下标，LuaLS 仍把它认成 `map.goto`。
 */
function metaFunction(module, func, sig, returns) {
  const returnType = returns === undefined ? 'any' : returns;
  const identifier = /^[A-Za-z_]\w*$/;
  /** `[{name, type}]`，仅在 `shape === 'typed'` 时非空。 */
  let typed = [];
  /**
   * 三种形状必须分开：**未知**（发 `...`，不收参数检查）/ **零参数**（`sig === ''`，就是不收
   * 参数，发空括号——LuaLS 于是能对 `physics.events(1)` 报"不该有实参"）/ **具名**。
   * 把零参数并进未知会让 52 个零参函数在补全里显示成"接受任意参数"；把未知并进零参数更糟，
   * 调用 `physics.set_velocity(id, comp)` 会被判成实参过多——两种都是假诊断。
   */
  let shape = 'typed';
  if (sig === undefined || sig === '…') shape = 'unknown';
  else if (sig === '') shape = 'zero';
  else {
    const bare = /^\((?<names>.*)\)$/.exec(sig);
    const parts = (bare
      ? splitTopLevel(bare.groups.names).map((name) => [name, 'any'])
      : splitTopLevel(sig).map((part) => {
          const pair = /^(?<name>[A-Za-z_]\w*)\s*:\s*(?<type>.+)$/s.exec(part);
          return pair === null ? null : [pair.groups.name, luaTypeOf(pair.groups.type)];
        })
    ).filter((entry) => entry !== null && identifier.test(entry[0]));
    // 一条都对不上就是推断器给出的第三种兜底形状（实测有宏的 `id $(, $component)+` 与
    // 结构体入参 `(id, x, …): Transform3dSetArgs`）：降级成未知，也不发名字是乱码的声明。
    if (parts.length === 0) shape = 'unknown';
    else typed = parts.map(([name, type]) => ({ name: keywordSafe(name), type }));
  }
  if (shape === 'typed') metaTyped += 1;
  else if (shape === 'zero') metaZero += 1;
  else metaUnknown += 1;

  const argList = typed.map((p) => `${p.name}: ${p.type}`).join(', ');
  const args = shape === 'unknown' ? '...' : typed.map((p) => p.name).join(', ');
  if (LUA_KEYWORDS.has(func)) {
    // 关键字名只能走字符串下标 + `---@type`（注解行里的 `---@param` 对下标赋值不生效）。
    const signature =
      shape === 'unknown' ? `fun(...): ${returnType}` : `fun(${argList}): ${returnType}`;
    return [`---@type ${signature}`, `${module}["${func}"] = function(${args}) end`];
  }
  const lines = shape === 'typed'
    ? typed.map((p) => `---@param ${p.name} ${p.type}`)
    : shape === 'unknown'
      ? ['---@param ... any']
      : [];
  lines.push(`---@return ${returnType}`);
  lines.push(`function ${module}.${func}(${args}) end`);
  return lines;
}

/** 小节正文里第一句人话（补过说明的函数才有）；文档桩标题下的引用行与列表不算。 */
function metaDescription(sectionBody) {
  if (sectionBody === undefined || sectionBody.includes(STUB_MARKER)) return null;
  for (const line of sectionBody.split('\n').slice(1)) {
    const text = line.trim();
    if (
      text === '' ||
      text.startsWith('#') ||
      text.startsWith('>') ||
      text.startsWith('- ') ||
      text.startsWith('```')
    ) {
      continue;
    }
    return text.length > 160 ? `${text.slice(0, 160)}…` : text;
  }
  return null;
}

fs.mkdirSync(DOC_DIR, { recursive: true });

for (const [module, list] of [...modules.entries()].sort((a, b) => a[0].localeCompare(b[0]))) {
  const existing = readExistingDoc(module);
  // --surface 时 LuaLS 只收子集里的表/函数；文档桩仍走全量 list。
  const metaFuncs = surfaceSubset
    ? list.filter((func) => surfaceSubset.get(module)?.has(func))
    : list;
  const emitMeta = !surfaceSubset || surfaceSubset.has(module);
  if (emitMeta) {
    const moduleNote = metaDescription(`## ${module}\n${existing.preamble}`);
    if (moduleNote !== null) metaLines.push(`--- ${moduleNote}`);
    metaLines.push(`--- ${module}：运行期 API 面基线里的 ${metaFuncs.length} 个函数`);
    metaLines.push(`${module} = {}`);
    metaLines.push('');
  }
  const out = [
    `# Lua 模块 \`${module}\``,
    '',
    `> 运行期 API 面基线里本模块有 ${list.length} 个函数。本页由 \`scripts/docgen/gen-lua-api-docs.js\` 生成：`,
    '> **函数清单与标题里的签名**不要手改；在每个小节里把',
    `> \`${STUB_MARKER}\` 换成真实说明即可，再生成会保留已补的内容。`,
    '',
    HEADER_END,
    '',
  ];
  // M92-03：模块级的稳定性与弃用契约（分级事实源在 `lua_api_meta.json`）。
  const moduleEntry = metaModules[module] ?? { status: 'stable' };
  out.push(`> 稳定性：\`${moduleEntry.status}\`（每条 API 的分级见 ` + '`' +
    'api_surface_snapshot/lua_api_meta.json' + '`' + `）`, '');
  if (moduleEntry.status === 'deprecated') {
    const removeIn = moduleEntry.remove_in ?? '未声明';
    const replacement = moduleEntry.replacement
      ? `替代：\`${moduleEntry.replacement}\``
      : `无直接替代：${moduleEntry.no_replacement_reason ?? '未说明'}`;
    out.push(`> 弃用：移除版本 \`${removeIn}\`；${replacement}`);
    if (moduleEntry.note) out.push(`> 说明：${moduleEntry.note}`);
    out.push('');
  }
  // 只列"与模块分级不同"的函数级例外；`returns` 这类条目没有 status，缺省继承模块，
  // 不能渲染成 `undefined`（M92-03 阶段 5 踩过）。
  const statusExceptions = Object.entries(metaFunctions)
    .filter(([key]) => key.startsWith(`${module}.`))
    .map(([key]) => {
      const func = key.slice(module.length + 1);
      const status = effectiveStatus(module, func).status;
      return status === moduleEntry.status ? null : `\`${key}\` = \`${status}\``;
    })
    .filter((line) => line !== null);
  if (statusExceptions.length > 0) {
    out.push(`> 函数级稳定性例外：${statusExceptions.join('；')}`, '');
  }
  if (existing.preamble !== '') out.push(existing.preamble, '');
  for (const func of list) {
    funcs += 1;
    const binding = byKey.get(`${module}.${func}`);
    const previous = existing.sections.get(func);
    const keep = previous !== undefined && !previous.includes(STUB_MARKER);
    const note = metaDescription(previous);
    if (emitMeta && metaFuncs.includes(func)) {
      // M92-03：弃用函数给 LuaLS 一条 @deprecated（模块级弃用则整表函数都带上）。
      const status = effectiveStatus(module, func);
      if (status.status === 'deprecated') {
        const why = status.note
          ? `${status.note}（移除版本 ${status.remove_in ?? '未声明'}）`
          : `移除版本 ${status.remove_in ?? '未声明'}`;
        metaLines.push(`---@deprecated ${why.replace(/\n/g, ' ')}`);
      }
      if (note !== null) metaLines.push(`--- ${note}`);
      metaLines.push(...metaFunction(module, func, binding?.sig, metaFunctions[`${module}.${func}`]?.returns));
      metaLines.push('');
    }
    // 人工说明保留，但标题里的签名跟着源码走（绑定参数变了，文档桩立刻反映）。
    const section = keep
      ? `${sectionHeading(module, func, binding?.sig)}\n${previous.split('\n').slice(1).join('\n')}`
      : stubBody(module, func, binding);
    if (!keep) stubs += 1;
    out.push(section.trimEnd(), '');
  }
  const expected = `${out.join('\n').replace(/\n+$/, '')}\n`;
  const file = path.join(DOC_DIR, `${module}.md`);
  const current = fs.existsSync(file) ? readText(file) : null;
  if (current !== expected) {
    if (CHECK) drift.push(`${rel(file)} 与再生成结果不一致（函数清单或签名变了：跑生成器并提交）`);
    else fs.writeFileSync(file, expected);
  }
  generatedModules.push({ module, count: list.length });
}

// ------------------------------------------------------------------ `---@meta` 落盘
const metaHeader = surfaceSubset
  ? [
      '---@meta',
      `-- 生成物，请勿手改：\`node scripts/docgen/gen-lua-api-docs.js --surface ${SURFACE_OVERRIDE}\`。`,
      `-- 事实源：\`${path.basename(SURFACE_OVERRIDE)}\`——${surfaceLabel} 构建面的运行期基线，由快照门钉住；`,
      '-- 签名与说明同全量 `rustlua_api.d.lua`（同一份绑定源码推断），这里只裁函数集。',
      '-- 装进工程：与全量定义二选一挂进 `.luarc.json` 的 `workspace.library`（两份同挂会互相覆盖）。',
      '',
    ]
  : [
      '---@meta',
      '-- 生成物，请勿手改：`node scripts/docgen/gen-lua-api-docs.js`（与 `doc/*.md` 文档桩同源、同一次运行）。',
      '-- 事实源：同目录 `lua_api_surface.json`——运行期 `_G` 探针导出的 API 面基线，由快照门钉住。',
      '-- 参数名与类型来自绑定源码的签名推断；推断不到的（未定位到绑定点、或签名形状解析不出）' +
        '发成 `---@param ... any`，本文件 ' +
        metaUnknown +
        ' 个；另有 ' +
        metaZero +
        ' 个真的不收参数。两种声明不合并（合并 = 假诊断）。',
      '-- 返回类型在绑定源码里没有事实可依据，一律 `any`：不拿"没有信息"冒充"返回 nil"，否则',
      '-- `local h = audio.play(x)` 会被 LuaLS 判成拿到 nil。',
      '-- 装进工程：编辑器菜单「项目 → 导出 Lua 类型提示（LuaLS）」会把这份写到工程根 `.cache/`，',
      '-- 并保证 `.luarc.json` 的 `workspace.library` 挂着它。',
      '',
    ];
const classLines = [];
for (const [name, entry] of Object.entries(metaClasses)) {
  if (entry.description) classLines.push(`--- ${entry.description}`);
  classLines.push(`---@class ${name}`);
  for (const [field, type] of Object.entries(entry.fields)) {
    classLines.push(`---@field ${field} ${type}`);
  }
  classLines.push('');
}
const metaExpected = `${[...metaHeader, ...classLines, ...metaLines].join('\n').replace(/\n+$/, '')}\n`;
const metaCurrent = fs.existsSync(surfaceMetaPath) ? readText(surfaceMetaPath) : null;
if (metaCurrent !== metaExpected) {
  if (CHECK) {
    drift.push(`${rel(surfaceMetaPath)} 与再生成结果不一致（API 面或签名变了：跑生成器并提交）`);
  } else {
    fs.mkdirSync(path.dirname(surfaceMetaPath), { recursive: true });
    fs.writeFileSync(surfaceMetaPath, metaExpected);
  }
}

// 基线里有、源码定位不到 ⇒ 解析器覆盖不足（打印出来，别当成"没有签名"就行）。
const unmatched = [];
for (const [module, list] of modules.entries()) {
  for (const func of list) {
    if (!byKey.has(`${module}.${func}`)) unmatched.push(`${module}.${func}`);
  }
}
// 源码注册了、运行期基线里没有 ⇒ 死绑定。
const dead = [...byKey.keys()].filter((key) => {
  const dot = key.indexOf('.');
  const list = modules.get(key.slice(0, dot));
  return list === undefined || !list.includes(key.slice(dot + 1));
});

const rsOut = [
  '//! Lua API 参考（**本文件与 `src/lua_api/doc/*.md` 由脚本生成，勿手改**）。',
  '//!',
  '//! - 事实源：运行期 `_G` 探针导出的 API 面基线（`rustlua-scripting` 的 api_surface_snapshot 快照门，',
  `//!   \`lua_api_surface.json\`，${generatedModules.length} 个模块表 / ${funcs} 个函数）；`,
  '//! - 再生成：`node scripts/docgen/gen-lua-api-docs.js`；说明文字写在各模块的 markdown 里',
  '//!   （`src/lua_api/doc/<模块>.md`），Lua 侧签名从绑定源码推断；',
  '//! - 门：`node scripts/docgen/gen-lua-api-docs.js --check`——再生成必须是 no-op、待补桩数不得',
  '//!   超标、不许出现死绑定与重复注册；',
  `//! - 还没补的函数在小节里标着 \`${STUB_MARKER}\`（计数见 \`doc/baseline.json\`）。`,
  '//!',
  '//! 这些模块只带文档、不带任何条目：Lua 侧的名字才是脚本契约，Rust 侧不放同名函数，',
  '//! 免得两边各活一份、互相说不清谁是真的。',
  '',
];
for (const { module } of generatedModules) {
  const ident = RUST_KEYWORDS.has(module) ? `r#${module}` : module;
  rsOut.push(`pub mod ${ident} {`);
  rsOut.push(`    #![doc = include_str!("lua_api/doc/${module}.md")]`);
  rsOut.push('}');
  rsOut.push('');
}
const rsExpected = `${rsOut.join('\n').replace(/\n+$/, '')}\n`;
const rsCurrent = fs.existsSync(DOC_RS) ? readText(DOC_RS) : null;
if (rsCurrent !== rsExpected) {
  if (CHECK) drift.push(`${rel(DOC_RS)} 与再生成结果不一致（模块清单或函数数量变了）`);
  else fs.writeFileSync(DOC_RS, rsExpected);
}

// ------------------------------------------------------------------ 桩数基线
const baseline = fs.existsSync(BASELINE_JSON)
  ? JSON.parse(readText(BASELINE_JSON))
  : { funcs: 0, stubs: Number.MAX_SAFE_INTEGER, documented: 0 };
const payload = `${JSON.stringify({ funcs, stubs, documented: funcs - stubs }, null, 2)}\n`;
const currentPayload = fs.existsSync(BASELINE_JSON) ? readText(BASELINE_JSON) : null;
if (UPDATE_BASELINE) {
  if (currentPayload !== payload) fs.writeFileSync(BASELINE_JSON, payload);
} else if (CHECK) {
  if (stubs > baseline.stubs) {
    drift.push(
      `待补文档桩 ${stubs} > 基线 ${baseline.stubs}：补文档应当让桩数下降；确属新增 API 时跑 --update-baseline 并说明理由`,
    );
  } else if (stubs < baseline.stubs) {
    drift.push(
      `待补文档桩已降到 ${stubs}（基线 ${baseline.stubs}）：这是好事，跑 --update-baseline 收紧基线再提交`,
    );
  }
} else if (currentPayload !== payload) {
  fs.writeFileSync(BASELINE_JSON, payload);
}

// ------------------------------------------------------------------ 汇报
const mode = CHECK ? 'check' : UPDATE_BASELINE ? 'update-baseline' : 'write';
console.log(
  `lua_api_docs mode=${mode} tables=${modules.size} funcs=${funcs} stubs=${stubs} documented=${funcs - stubs} meta_typed=${metaTyped} meta_zero=${metaZero} meta_unknown=${metaUnknown}`,
);
if (unmatched.length > 0) {
  console.log(
    `unmatched=${unmatched.length}（基线有、源码未定位到绑定点）: ${unmatched.slice(0, 12).join(', ')}${unmatched.length > 12 ? ', …' : ''}`,
  );
}
if (dead.length > 0) console.log(`dead_bindings=${dead.length}: ${dead.join(', ')}`);
for (const note of notes) console.log(`note: ${note}`);

if (CHECK) {
  const problems = [
    ...drift,
    ...metaProblems,
    ...dead.map((key) => `死绑定 ${key}：注册了但运行期 API 面里没有`),
    ...duplicated.map((text) => `重复注册 ${text}：后者静默覆盖前者`),
    // M92-03：基线里有、源码定位不到 = 签名会退化成 `... any`；这是可修的（补白名单/解析形状），
    // 不允许它静默降级。
    ...unmatched.map(
      (key) =>
        `未定位到绑定源码 ${key}：文档签名与 LuaLS 会退化成 any（把注册点文件加进 OWNING_BINDING_FILES 或补解析形状）`,
    ),
  ];
  if (problems.length > 0) {
    console.error('[RED] lua_api_docs_check_failed');
    fail(problems);
  }
  console.log('lua_api_docs_ok 再生成是 no-op、桩数未超标、无死绑定/重复注册');
}
