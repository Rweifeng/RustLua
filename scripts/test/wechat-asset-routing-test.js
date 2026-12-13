// 微信适配层「资源路由」单元测试（无头、不需要 zig / wasm 产物）。
//
// 为什么需要它：`wechat-adapter.js` 的三条路由（主体 pack/pack、代码包改名、
// 远端缓存）过去只由整包 harness 覆盖，而 harness 必须先构建出 wasm 产物才能跑。
// 结果是这几条规则**改坏了也看不出来**——历史上"首屏音频指向不存在的 pack/ 路径"与
// "换版本后旧缓存永久遮蔽新内容"都属这一类。这里用假 wx 直接加载适配层，把这两条
// 规则的判据钉住（不依赖产物，可以在任何一次改动后立刻跑）。
//
// 用法：node scripts/test/wechat-asset-routing-test.js
'use strict';

const fs = require('fs');
const path = require('path');
const vm = require('vm');

const ROOT = path.resolve(__dirname, '..', '..');
const ADAPTER = path.join(ROOT, 'plugins', 'wechat-minigame', 'wechat-adapter.js');

const failures = [];
function check(name, condition, detail) {
  if (condition) {
    console.log(`  ok  ${name}`);
  } else {
    failures.push(name);
    console.log(`  FAIL ${name}${detail ? ' -> ' + detail : ''}`);
  }
}

// ------------------------------------------------------------------ 假宿主

const USER_ROOT = 'http://usr';

function makeVirtualFs() {
  const files = new Map(); // path -> Uint8Array
  const removed = [];
  const toBytes = value => (value instanceof Uint8Array ? value : new Uint8Array(Buffer.from(String(value), 'utf8')));
  const missing = target => {
    const error = new Error('no such file or directory: ' + target);
    error.errMsg = 'accessSync:fail no such file or directory ' + target;
    return error;
  };
  return {
    files,
    removed,
    put(target, value) { files.set(target, toBytes(value)); },
    has(target) { return files.has(target); },
    text(target) {
      const bytes = files.get(target);
      return bytes ? Buffer.from(bytes).toString('utf8') : null;
    },
    accessSync(target) { if (!files.has(target)) throw missing(target); },
    readFileSync(target, encoding) {
      if (!files.has(target)) throw missing(target);
      const bytes = files.get(target);
      return encoding ? Buffer.from(bytes).toString(encoding) : bytes;
    },
    writeFileSync(target, value) { files.set(target, toBytes(value)); },
    mkdirSync() { /* 虚拟 FS 不需要目录 */ },
    rmdirSync(target) {
      removed.push(target);
      for (const key of Array.from(files.keys())) {
        if (key === target || key.indexOf(target + '/') === 0) files.delete(key);
      }
    },
    readdirSync(target) {
      const out = [];
      for (const key of files.keys()) {
        if (key.indexOf(target + '/') === 0) out.push(key.slice(target.length + 1).split('/')[0]);
      }
      return Array.from(new Set(out));
    }
  };
}

// 加载一份适配层，返回 { api, vfs, storage, frames }。
// 每次加载都在**独立的 vm 上下文**里执行：适配层会把 window/document/Image 等一批
// 全局装到自己的 g 上，共用主 realm 会互相污染（第二个用例读到第一个的安装结果）。
function loadAdapter(options) {
  const opts = options || {};
  const vfs = makeVirtualFs();
  const storage = new Map();
  const rmdirCalls = vfs.removed;
  const mountCalls = [];
  const warns = [];

  const canvas = {
    width: 1280,
    height: 720,
    getContext() { return makeContext(canvas); }
  };

  const wx = {
    env: { USER_DATA_PATH: USER_ROOT },
    getSystemInfoSync() {
      return { windowWidth: 1280, windowHeight: 720, pixelRatio: 1, platform: 'android' };
    },
    createCanvas() { return canvas; },
    getFileSystemManager() { return vfs; },
    getStorageSync(key) { return storage.has(key) ? storage.get(key) : ''; },
    setStorageSync(key, value) { storage.set(key, value); },
    downloadFile() { throw new Error('本用例不应触发远端下载'); },
    request() { throw new Error('本用例不应触发网络请求'); },
    // 多根用例：记录 loadSubpackage 的根名，并异步兑现（与真机形态一致）。
    loadSubpackage(task) {
      mountCalls.push(task && task.name);
      setTimeout(() => { if (task && typeof task.success === 'function') task.success({}); }, 0);
      return { onProgressUpdate() {} };
    },
    // 适配层注册的各种生命周期回调：全部收下即可。
    onShow() {}, onHide() {}, onMemoryWarning() {}, onError() {}, onKeyDown() {}, onKeyUp() {},
    offKeyDown() {}, offKeyUp() {},
    getLaunchOptionsSync() { return { scene: 1001, query: {} }; }
  };
  if (opts.wxPatch) opts.wxPatch(wx, vfs, storage);

  const sandbox = {
    wx,
    console: {
      log() {},
      warn() { warns.push(Array.prototype.map.call(arguments, String).join(' ')); },
      error() {}
    },
    setTimeout, clearTimeout, setInterval, clearInterval,
    Promise, Date, Math, JSON, Object, Array, String, Number, Boolean, Error, Map, Set,
    Uint8Array, Uint8ClampedArray, ArrayBuffer, DataView, RegExp, Symbol, Proxy, Reflect,
    parseInt, parseFloat, isNaN, TextEncoder: global.TextEncoder, TextDecoder: global.TextDecoder,
    // 适配层 require('./bundle-roots.js')：让单测跑**同一份**路由规则（不在测试里重写一份）。
    require: (id) => require(path.resolve(path.dirname(ADAPTER), id))
  };
  // 适配层把宿主 API 装到自己的全局对象上；`wx` 必须**在加载前**就在这个上下文里。
  // 故意不提供 window/document/Image：适配层要自己补出来（那正是它在真机上的职责）。
  const context = vm.createContext(sandbox);
  sandbox.globalThis = context;
  const source = fs.readFileSync(ADAPTER, 'utf8');
  vm.runInContext(source, context, { filename: 'wechat-adapter.js' });

  const api = context.__RustLuaWechat;
  if (!api) throw new Error('适配层没有导出 __RustLuaWechat');
  return { api, vfs, storage, canvas, rmdirCalls, mountCalls, context, warns };
}

function makeContext(canvas) {
  const state = {};
  return new Proxy(state, {
    get(target, prop) {
      if (prop === 'canvas') return canvas;
      if (prop === 'measureText') return () => ({ width: 8 });
      if (prop === 'getImageData') return (x, y, w, h) => ({ data: new Uint8ClampedArray(w * h * 4) });
      if (prop === 'createLinearGradient') return () => ({ addColorStop() {} });
      if (prop in target) return target[prop];
      return () => undefined;
    },
    set(target, prop, value) { target[prop] = value; return true; }
  });
}

// 适配层算发布标识的口径：逐字符拆成两个字节（小端），再走同一份 FNV-1a。
function utf16Bytes(text) {
  const out = new Uint8Array(text.length * 2);
  for (let i = 0; i < text.length; i += 1) {
    const code = text.charCodeAt(i);
    out[i * 2] = code & 0xff;
    out[i * 2 + 1] = (code >>> 8) & 0xff;
  }
  return out;
}

// ------------------------------------------------------------------ 用例

// ① 音频/任何"宿主自己加载"的资源：分包形态下首屏文件在 pack/，不能自己拼 pack/。
function caseMainpackRouting() {
  console.log('\n[1] 首屏资源（mainpack 主体路由）');
  const host = loadAdapter({
    wxPatch(wx, vfs) {
      // `entries` 是**列表**（不是对象）：适配层按 list.length 判"清单形态"，
      // 写成对象会被当成"无首屏清单"而静默不启用主包路由。
      vfs.put('pack.json', JSON.stringify({
        entries: ['assets/audio/title.mp3'],
        layout: { subpackage_root: 'pack-sub' }
      }));
      vfs.put('pack/assets/audio/title.mp3', 'ID3');
      // 微信 `InnerAudioContext.src` 只吃真实文件：分包里的 MP3 必须留在目录里。
      vfs.put('pack-sub/assets/audio/step.mp3', 'ID3');
    }
  });
  const routed = host.api.assetSrcFor('pack/assets/audio/title.mp3');
  check('首屏音频路由到 pack/', routed.src === 'pack/assets/audio/title.mp3',
    `实际 ${routed.src}`);
  check('来源标记为 package', routed.source === 'package', `实际 ${routed.source}`);

  // 非首屏资源仍走 pack/（分包挂载后才可读）
  const later = host.api.assetSrcFor('pack/assets/audio/step.mp3');
  check('非首屏音频指向 pack-sub/ 真实文件', later.src === 'pack-sub/assets/audio/step.mp3', `实际 ${later.src}`);
  check('音频路径可被宿主直接播放', later.source === 'package', `实际 ${later.source}`);
}

// ② 远端形态：包内没有、配了远端 → 必须交远端 URL（不是那个不存在的包内路径）。
function caseRemoteUrl() {
  console.log('\n[2] 远端形态（包内没有时交远端 URL）');
  const host = loadAdapter({
    wxPatch(wx, vfs) {
      vfs.put('remote-assets.json', JSON.stringify({ packBaseUrl: 'https://cdn.example.com/assets/' }));
      // 远端形态下清单也会落地（`ensureManifest` 先下载它，再据此校验其余文件）。
      vfs.put('pack-sub/manifest.txt', 'assetc_manifest\t1\nassets/audio/step.mp3\t3\t0123456789abcdef\n');
    }
  });
  const remote = host.api.assetSrcFor('pack/assets/audio/title.mp3');
  check('交远端 URL', remote.src === 'https://cdn.example.com/assets/assets/audio/title.mp3',
    `实际 ${remote.src}`);
  check('来源标记为 remote', remote.source === 'remote', `实际 ${remote.source}`);

  // 用户目录里已有**本版本**的缓存时优先用缓存（离线可播，而不是每次去拉网络）
  const key = host.api.releaseKey();
  if (key) {
    host.vfs.put(`${USER_ROOT}/v-${key}/pack/assets/audio/step.mp3`, 'ID3');
    const hit = host.api.assetSrcFor('pack/assets/audio/step.mp3');
    check('本版本缓存命中优先用缓存', hit.src === `${USER_ROOT}/v-${key}/pack/assets/audio/step.mp3`,
      `实际 ${hit.src}`);
    check('来源标记为 cache', hit.source === 'cache', `实际 ${hit.source}`);
  } else {
    check('远端用例应算得出发布标识', false, 'releaseKey 为空（清单不可得）');
  }
}

// ③ 缓存版本隔离：换一版资源后，旧的同名缓存**不得**再被命中。
function caseCacheVersioning() {
  console.log('\n[3] 远端缓存版本隔离');
  const manifestV1 = 'assetc_manifest\t1\nscripts/main.lua\t11\t1111111111111111\n';
  const manifestV2 = 'assetc_manifest\t1\nscripts/main.lua\t22\t2222222222222222\n';

  const host = loadAdapter({
    wxPatch(wx, vfs) {
      vfs.put('pack-sub/manifest.txt', manifestV1);
    }
  });
  const before = host.api.cachePathFor('pack/scripts/main.lua');
  check('缓存路径带发布标识', /\/v-[0-9a-f]{16}\/pack\/scripts\/main\.lua$/.test(before), `实际 ${before}`);
  // 发布标识必须**只由清单内容决定**：按同样的口径（逐字符拆两个字节）在这里独立算一遍。
  const expectedKey = host.api.checksumOf(utf16Bytes(manifestV1));
  check('发布标识 = 清单文本指纹', host.api.releaseKey() === expectedKey,
    `实际 ${host.api.releaseKey()} 期望 ${expectedKey}`);

  // 同一个清单必须给出同一个键（否则每次启动都会当成新版本、整批重下）
  check('同一清单键稳定', host.api.cachePathFor('pack/scripts/main.lua') === before);

  // 清单自己**永远**不带标识：远端形态是"先落盘清单 → 再据它算标识"，清单若带标识就会
  // 用上一版的键写入，于是新清单永远读不回来、发布标识永远停在上一版。
  check('清单路径不带发布标识',
    host.api.cachePathFor('pack/manifest.txt') === USER_ROOT + '/pack/manifest.txt',
    `实际 ${host.api.cachePathFor('pack/manifest.txt')}`);

  // 换一版清单：路径必须变
  host.vfs.put('pack-sub/manifest.txt', manifestV2);
  const reloaded = loadAdapter({
    wxPatch(wx, vfs) { vfs.put('pack-sub/manifest.txt', manifestV2); }
  });
  const after = reloaded.api.cachePathFor('pack/scripts/main.lua');
  check('清单变化后键随之变化', after !== before, `v1=${before} v2=${after}`);

  // 这条才是原故障本身：盘上留着**旧版**的同名缓存（不带标识的历史路径 + 旧版本目录），
  // 读取**绝不能**命中它。修好之前 user-data 是第一候选且命中即返回，于是"改了 Lua，
  // 真机上还是老样子"，而且不会自愈。
  const shadowed = loadAdapter({
    wxPatch(wx, vfs) {
      vfs.put('pack-sub/manifest.txt', manifestV1);
      vfs.put(`${USER_ROOT}/pack/scripts/main.lua`, '旧版本内容（历史路径）');
      vfs.put(`${USER_ROOT}/v-0000000000000000/pack/scripts/main.lua`, '旧版本内容（旧标识目录）');
    }
  });
  // 触发发布标识计算（真实启动里由第一次资源读取驱动）
  shadowed.api.releaseKey();
  const staleRead = shadowed.api.readText('pack/scripts/main.lua');
  check('旧版本缓存不再被读到', staleRead === null, `实际 ${JSON.stringify(staleRead)}`);
}

// ④ 旧版本目录必须被清掉（否则用户目录配额被一代代缓存吃满）。
function casePruneStaleCache() {
  console.log('\n[4] 清理上一版缓存目录');
  const manifest = 'assetc_manifest\t1\nscripts/main.lua\t11\tabcdefabcdefabcd\n';
  let staleRoot = null;
  const host = loadAdapter({
    wxPatch(wx, vfs, storage) {
      vfs.put('pack-sub/manifest.txt', manifest);
      staleRoot = USER_ROOT + '/v-0000000000000000';
      vfs.put(staleRoot + '/pack/scripts/main.lua', '旧版本内容');
      storage.set('rustlua_asset_cache_root', staleRoot);
    }
  });
  // 触发一次：releaseKey() 里做这件事（只有算得出标识才谈得上"上一版"）
  host.api.releaseKey();
  check('旧版本目录被删除', host.rmdirCalls.indexOf(staleRoot) >= 0,
    `调用=${JSON.stringify(host.rmdirCalls)}`);
  check('旧缓存文件真的没了', !host.vfs.has(staleRoot + '/pack/scripts/main.lua'));
  check('当前版本目录被记下', host.storage.get('rustlua_asset_cache_root') === USER_ROOT + '/v-' + host.api.releaseKey(),
    `实际 ${host.storage.get('rustlua_asset_cache_root')}`);

  // 标记不是我们写的（例如玩家目录里别的 v-* 目录）时**不许**删
  const foreign = loadAdapter({
    wxPatch(wx, vfs, storage) {
      vfs.put('pack-sub/manifest.txt', manifest);
      vfs.put(USER_ROOT + '/v-9999999999999999/pack/keep.bin', 'x');
      storage.set('rustlua_asset_cache_root', 'http://usr/other/thing');
    }
  });
  foreign.api.releaseKey();
  check('不删非我标记的目录', foreign.rmdirCalls.length === 0, `调用=${JSON.stringify(foreign.rmdirCalls)}`);
}

// ⑤ 清单不可得时必须**回落**到不带标识的旧路径，而不是把整批缓存判成未命中。
function caseNoManifestFallback() {
  console.log('\n[5] 清单缺失时的回落');
  const host = loadAdapter({});
  const target = host.api.cachePathFor('pack/scripts/main.lua');
  check('无清单时用旧路径', target === USER_ROOT + '/pack/scripts/main.lua', `实际 ${target}`);
  check('无清单时不报发布标识', !host.api.releaseKey(), `实际 ${host.api.releaseKey()}`);
}

// ⑥ 递归保护：读清单本身要走缓存路径，而缓存路径要读清单 —— 必须能自己停下来。
function caseNoRecursion() {
  console.log('\n[6] 读清单不得无限递归');
  const host = loadAdapter({
    wxPatch(wx, vfs) { vfs.put('pack-sub/manifest.txt', 'assetc_manifest\t1\nscripts/main.lua\t11\t0123456789abcdef\n'); }
  });
  // 触发的路径：assetSrcFor → hostSrcFor → readSubjects（不读清单）
  // 真正会递归的是 readWithStrategies 的 user-data 候选 → cachePathFor → loadManifestChecksums。
  const routed = host.api.assetSrcFor('pack/scripts/main.lua');
  check('读取路径可用（未卡死）', !!routed && !!routed.src, `实际 ${JSON.stringify(routed)}`);
}

// ⑦ 多根布局：bundle_plan 决定"读哪个根"与"读之前挂哪个根"（docs/67 §5.4）。
function caseBundleRoots() {
  console.log('\n[7] 多根布局（bundle_plan 路由 + 按根挂载）');
  const plan = {
    schema: 1,
    format: 'assetc-bundle-plan-1',
    block_size: 262144,
    checksum: '',
    groups: [
      { name: 'core', unit: 'main', bundle: 'bundles/core.rlb', entries: 2, raw_bytes: 0, bundle_bytes: 0, hash: '', paths: ['project.toml', 'scripts/main.lua'] },
      { name: 'art', unit: 'sub', bundle: 'bundles/art.rlb', entries: 1, raw_bytes: 0, bundle_bytes: 0, hash: '', paths: ['assets/art/a.png'] },
      { name: 'audio', unit: 'sub:audio', bundle: 'bundles/audio.rlb', entries: 1, raw_bytes: 0, bundle_bytes: 0, hash: '', paths: ['assets/audio/bgm.mp3'] }
    ]
  };
  const gate = { mounted: new Set() };
  // 单分包形态的真实产物会把 bundle_plan.json 当首屏文件搬进 pack/：不能据此启用多根
  // （计划里的 pack-<name> 根在物理上并不存在）。
  const buried = loadAdapter({
    wxPatch(wx, vfs) { vfs.put('pack/bundle_plan.json', JSON.stringify(plan)); }
  });
  check('mainpack 里的计划表不启用多根', buried.api.bundleInfo().plan === false,
    `实际 ${JSON.stringify(buried.api.bundleInfo())}`);

  const host = loadAdapter({
    wxPatch(wx, vfs) {
      vfs.put('bundle_plan.json', JSON.stringify(Object.assign({ launcher_root: true }, plan)));
      vfs.put('pack/manifest.txt', 'assetc_manifest=1\tassetc-package-2\nbundles/audio.rlb\t1\tabc\n');
      vfs.put('pack-sub/manifest.txt', 'assetc_manifest=1\tassetc-package-2\nbundles/audio.rlb\t1\tabc\n');
      vfs.put('pack-audio/assets/audio/bgm.mp3', 'ID3');
      // 真机语义：分包根未挂载时目录不存在。用它证明"读之前真的先挂了根"。
      const mounted = gate.mounted;
      const rawRead = vfs.readFileSync.bind(vfs);
      const rawAccess = vfs.accessSync.bind(vfs);
      vfs.readFileSync = (target, encoding) => {
        if (target.indexOf('pack-audio/') === 0 && !mounted.has('pack-audio')) throw new Error('permission denied: ' + target);
        return rawRead(target, encoding);
      };
      vfs.accessSync = (target) => {
        if (target.indexOf('pack-audio/') === 0 && !mounted.has('pack-audio')) throw new Error('permission denied: ' + target);
        return rawAccess(target);
      };
      const rawLoad = wx.loadSubpackage;
      wx.loadSubpackage = (task) => {
        mounted.add(task && task.name);
        return rawLoad(task);
      };
    }
  });
  const info = host.api.bundleInfo();
  check('计划表被读到', info.plan === true, `实际 ${JSON.stringify(info)}`);
  check('根名来自计划表', info.root_names.join(',') === 'pack,pack-audio,pack-sub', `实际 ${info.root_names}`);
  check('wasm 缺省落默认分包根', info.wasm_root === 'pack-sub', `实际 ${info.wasm_root}`);

  const main = host.api.mountInfoForPath('pack/scripts/main.lua');
  check('main 单元 → pack', main.plan_root === 'pack' && main.root === null &&
    main.subject === 'pack/scripts/main.lua', `实际 ${JSON.stringify(main)}`);
  const art = host.api.mountInfoForPath('pack/assets/art/a.png');
  check('sub 单元 → pack-sub', art.plan_root === 'pack-sub' && art.root === 'pack-sub' &&
    art.subject === 'pack-sub/assets/art/a.png', `实际 ${JSON.stringify(art)}`);
  const audio = host.api.mountInfoForPath('pack/assets/audio/bgm.mp3');
  check('sub:audio 单元 → pack-audio',
    audio.plan_root === 'pack-audio' && audio.root === 'pack-audio' &&
    audio.subject === 'pack-audio/assets/audio/bgm.mp3',
    `实际 ${JSON.stringify(audio)}`);
  // 引擎按 `pack/bundles/*.rlb` 读容器；容器路径本身也必须在计划路由里。
  const container = host.api.mountInfoForPath('pack/bundles/audio.rlb');
  check('容器路径按所属单元路由',
    container.plan_root === 'pack-audio' && container.root === 'pack-audio' &&
    container.subject === 'pack-audio/bundles/audio.rlb',
    `实际 ${JSON.stringify(container)}`);
  // 未挂载的具名分包：宿主读不到它下面的文件 ⇒ 音频应报 pending（不是 missing）。
  // 这条必须在任何 `assetSrcFor` 之前：它会 fire-and-forget 触发 ensureRoot。
  const pending = host.api.assetSrcFor('pack/assets/audio/bgm.mp3');
  check('未挂载的具名分包报 pending', pending.source === 'pending' && pending.pending === true,
    `实际 ${JSON.stringify(pending)}`);
  check('assetSrcFor 按根给宿主路径',
    host.api.assetSrcFor('pack/assets/audio/bgm.mp3').src === 'pack-audio/assets/audio/bgm.mp3',
    `实际 ${host.api.assetSrcFor('pack/assets/audio/bgm.mp3').src}`);

  // 计划外路径不能炸掉整条读取链：回落旧单根规则并计数（诊断里能看到样本）。
  const miss = host.api.mountInfoForPath('pack/runtime/notes.txt');
  check('计划外路径回落 pack-sub/ 且计数',
    miss.subject === 'pack-sub/runtime/notes.txt' && host.api.bundleInfo().plan_misses > 0,
    `实际 ${JSON.stringify(miss)} / ${host.api.bundleInfo().plan_misses}`);

  return host.api.ensureRootForPath('pack/scripts/main.lua').then((mainMount) => {
    const callsBeforeMain = host.mountCalls.length;
    check('主包路径不触发新的 loadSubpackage',
      mainMount.root === null && mainMount.mounted === true && host.mountCalls.length === callsBeforeMain,
      `实际 ${JSON.stringify(mainMount)} calls=${host.mountCalls}`);
    return host.api.ensureRootForPath('pack/assets/audio/bgm.mp3');
  }).then((mounted) => {
    check('具名分包按需挂载',
      mounted.root === 'pack-audio' && mounted.mounted === true && host.mountCalls.join(',') === 'pack-audio',
      `实际 ${JSON.stringify(mounted)} calls=${host.mountCalls}`);
    return host.api.ensureRootForPath('pack/assets/audio/bgm.mp3');
  }).then((again) => {
    check('已挂载的根不重复 loadSubpackage',
      again.mounted === true && host.mountCalls.length === 1,
      `calls=${host.mountCalls}`);
    check('诊断里根的最终状态是 ready',
      host.api.bundleInfo().roots['pack-audio'].state === 'ready',
      `实际 ${host.api.bundleInfo().roots['pack-audio'].state}`);
    const after = host.api.assetSrcFor('pack/assets/audio/bgm.mp3');
    check('挂载后同一路径从 pending 变 package',
      after.source === 'package' && after.src === 'pack-audio/assets/audio/bgm.mp3',
      `实际 ${JSON.stringify(after)}`);
    // 懒加载编排：partial 只挂当前可读根；具名根 ready 后按 root 补容器（引擎侧去重）。
    const lazyCalls = [];
    const fakeWasmHost = {
      mount_from_reader_partial(manifest) {
        lazyCalls.push(['partial', manifest.indexOf('assetc_manifest=1') >= 0]);
        return 3;
      },
      mount_bundles_from_reader(json) {
        lazyCalls.push(['more', JSON.parse(json)]);
        return 1;
      }
    };
    const fakeReader = function () {};
    check('partial 只挂当前可读根',
      host.api.preparePlanBootBundles(fakeWasmHost, fakeReader) === true &&
      lazyCalls.length === 1 && lazyCalls[0][0] === 'partial' && lazyCalls[0][1] === true,
      `实际 ${JSON.stringify(lazyCalls)}`);
    check('根 ready 后按 root 补挂容器',
      host.api.mountPlanBundlesForRoot('pack-audio', fakeWasmHost, fakeReader) === true &&
      lazyCalls.length === 2 && lazyCalls[1][0] === 'more' &&
      JSON.stringify(lazyCalls[1][1]) === JSON.stringify(['bundles/audio.rlb']),
      `实际 ${JSON.stringify(lazyCalls)}`);
    check('同一根容器不重复补挂',
      host.api.mountPlanBundlesForRoot('pack-audio', fakeWasmHost, fakeReader) === true &&
      lazyCalls.filter((call) => call[0] === 'more').length === 1,
      `实际 ${JSON.stringify(lazyCalls)}`);
    return host.api.prepareBundleRootsForBoot();
  }).then((prepared) => {
    const calls = host.mountCalls;
    check('boot 预挂覆盖全部非主包根',
      prepared === true && calls.indexOf('pack-sub') >= 0 && calls.indexOf('pack-audio') >= 0,
      `prepared=${prepared} calls=${calls}`);
    check('boot 预挂不重复已挂载的根',
      calls.filter((name) => name === 'pack-audio').length === 1,
      `calls=${calls}`);
    check('boot 预挂不挂主包',
      calls.indexOf('mainpack') < 0,
      `calls=${calls}`);
    check('boot 预挂结束后 pending=0',
      host.api.bundleInfo().boot_mount_pending === 0,
      `实际 ${host.api.bundleInfo().boot_mount_pending}`);
  });
}

// ⑧ 可选发布元数据缺失是常态：`resources.meta` / `atlas_redirect.json` 不在包里时
//    不得刷“读取失败”warning；真实素材缺件仍然要报，避免把 loud 路径一起关掉。
function caseOptionalMetadataIsQuiet() {
  console.log('\n[8] 可选元数据缺失不刷 warning');
  const host = loadAdapter({});
  host.warns.length = 0;
  check('resources.meta 缺失返回 null', host.api.readText('resources.meta') === null);
  check('atlas_redirect.json 缺失返回 null', host.api.readText('atlas_redirect.json') === null);
  check('可选元数据缺失不产生 warning', host.warns.length === 0, host.warns.join(' | '));
  host.api.readText('assets/missing.png');
  check('真实素材缺件仍报 warning',
    host.warns.some((line) => /读取失败 assets\/missing\.png/.test(line)),
    host.warns.join(' | '));
}

const cases = [
  ['mainpack 主体路由', caseMainpackRouting],
  ['远端 URL', caseRemoteUrl],
  ['缓存版本隔离', caseCacheVersioning],
  ['清理旧缓存目录', casePruneStaleCache],
  ['清单缺失回落', caseNoManifestFallback],
  ['读清单不递归', caseNoRecursion],
  ['多根布局', caseBundleRoots],
  ['可选元数据缺失不刷 warning', caseOptionalMetadataIsQuiet]
];

(async () => {
  for (const [, run] of cases) {
    try {
      await run();
    } catch (error) {
      failures.push('异常: ' + (error && error.message));
      console.log('  FAIL 抛异常 -> ' + (error && error.stack ? error.stack.split('\n').slice(0, 4).join('\n        ') : error));
    }
  }

  console.log('');
  if (failures.length) {
    console.log(`wechat_asset_routing_test_failed cases=${cases.length} failed=${failures.length}`);
    for (const name of failures) console.log('  - ' + name);
    process.exit(1);
  }
  console.log(`wechat_asset_routing_test_ok cases=${cases.length}`);
})();
