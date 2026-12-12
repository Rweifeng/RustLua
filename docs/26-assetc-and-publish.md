# 资源管线与发布（assetc）

- 适用范围：项目数据模型（`project.toml`）、资源数据库/导入缓存、`assetc` CLI、发布包格式与编码、存档格式。
- 配套文档：[资源数据库](14-resource-database.md)、[导入缓存](15-import-cache.md)、[场景格式](16-scene-format.md)、[技术决策 ADR-0014/0015](02-technical-decisions.md)。

## 1. 工程配置 `project.toml`

游戏工程（数据型目录，非 Rust crate）在根目录用 `project.toml` 声明：

```toml
[project]
name = "game"                  # 工程名，发布包名默认取此值
version = "0.1.0"
engine = "RustLua"
main_script = "scripts/main.lua"
startup_scene = "scenes/main.scene"   # 可为空（headless 无场景）
font = "assets/fonts/NotoSansSC-VF.ttf"
font_fallback = "assets/fonts/NotoSansSC-Fallback.ttf"
font_weight = 400.0
wechat_appid = "wx0123456789abcdef"   # 微信小游戏 appid（编辑器发布面板填，只有微信用到）
```

`startup_scene` 为空时运行器/编辑器只加载脚本不实例化场景。
`font` 缺省为 `assets/fonts/NotoSansSC-VF.ttf`；可变字体默认使用 `font_weight`
实例化，缺省 400（Regular），避免 CJK 字体默认 Thin 在小字号下发虚。
`wechat_appid` 可缺省：它是编辑器「发布项目」面板在选微信小游戏时填的 appid，
编辑过之后（失焦/关面板/点发布三个提交点）会写回**本段内**、同值不动文件；没编辑过就不回写，
换工程时面板按新工程重新播种（否则会拿上一个工程的值覆写本工程）。发布时随 `-WechatAppId`
带进 `project.config.json`。appid 会随包分发给玩家，不是密钥，可以入库。

## 2. assetc CLI

`assetc` 是资源构建工具（`engine/crates/assetc`），命令见其 `--help`：

| 命令 | 作用 |
|---|---|
| `scan <项目>` | 扫描并注册资源到 ResourceDatabase（含外部改名/移动的内容认领与迁移日志） |
| `import <项目> [--target native\|web\|wechat]` | 增量导入资源到 ImportCache；平台进缓存键，非 native 产物落 `.cache/cache/<target>/` |
| `clean <项目>` | 清空导入缓存 |
| `list <项目>` | 列出已注册资源 |
| `benchmark <项目>` | 输出各类资产压缩/解压基准 |
| `package <项目> -o <输出>` | 打包发布资源目录并生成清单（可选 `--compress` / `--encrypt`） |
| `--check-deps <项目>` | 检查依赖链路，列出 `Invalid` 断链 |
| `--check` | 冒烟检查（临时项目闭环验证） |

退出码：`0` 成功、`1` 失败。

`package` 的资源包形态为 `--bundle none|single|grouped`（CLI 默认 `none` = 目录形态；
`package.ps1` 默认 `grouped`）。`single` 把整棵数据树收进 `bundles/all-<hash8>.rlb`，
`grouped` 按核心/资产等组生成多个容器；两者都使用块压缩 + 尾部索引，输出根保留
`project.toml`、清单与 `package-report.json` 骨架。格式、分组与迁移计划见
[资源分包压缩与打包方案](67-资源分包压缩与打包方案.md)。容器逐块决定压缩，`--compress`
只用于目录形态且与容器形态互斥；`--encrypt` 在 `single/grouped` 下走块级 AEAD。
运行时 `game --pack <容器包>` 会自动挂载 `bundles/*.rlb`，`--check` 走容器读取路径。

### 扫描范围

`scan` 覆盖 `project.toml`、`scenes/`、`scripts/`、`assets/`、`data/`；跳过本地工作目录 `.cache`、`.temp`、`.git`、`target`。`data/` 是随包发布的只读工程数据（玩家存档仍写用户数据目录）。资源族统一为 `ResourceKind`（[resource_kind.rs](../engine/crates/rustlua-assets/src/resource_kind.rs)）。

**外部改名/移动的身份认领**：reconcile 之后，新路径若与某条 `Missing/Orphaned` 记录
`kind + 源内容 hash` 相同，则保留原 `AssetId` 并把路径搬过去，同时在
`.cache/migrations.log` 记一行 `move`；删除记 `delete`。认领只保证"身份别丢"——
场景/预制体文本里的旧路径不会自动改写，因此 `apply_unresolved` 仍把引用者标成
`Invalid`（`引用不存在：…`），作者修好引用后恢复。

**增量导入**：`import` 的缓存键含平台 target、导入设置指纹、直接依赖指纹；
第二次无变化导入必须零产物改动，上游源变化只重建下游消费者。契约与验收命令见
[导入缓存](15-import-cache.md)。

### 打包内容（`package`）

`assetc package <项目> -o <out>` 输出自包含数据包 `out/`：

```
out/
├── project.toml
├── scenes/        # .scene，encrypt 时编码
├── scripts/       # .lua，encrypt 时编码
├── assets/        # compress 时压缩；子集化后的主字体落在 assets/fonts/…（工程里的 font 路径被原样保留）
├── data/          # 随包复制的只读工程数据，供 data.load 使用
├── chars.txt      # 收集到的项目用字字符清单
└── manifest.txt   # 路径、大小、校验和清单
```

- `--compress`：仅对 `assets/` 下支持压缩的资产生效。
- `--encrypt`：仅对 Lua 与场景文件生效。
- **字体子集化**：`package` 用 `char_collect` 收集场景 `Text` + Lua 字符串字符，`font_subset` 把主字体裁剪到用到的字符（如 19.7MB 完整字体 → 约 33KB）；子集化失败（如 CFF 字体）时保留完整字体。

### 清单 `manifest.txt`

```
assetc_manifest=1\tassetc-package-2
{相对路径}\t{大小}\t{fnv1a 校验和(16 hex)}
```

版本号 `PACKAGE_VERSION = "assetc-package-2"` 变更会触发发布脚本重新打包。
`dependencies.json` 是打包时生成的静态资源依赖索引（格式版本 1），记录可证明的依赖边与
必须保守处理的动态引用；WebGL 启动按入口闭包预载，闭包遇到动态/缺失依赖或旧包无此索引时
全量预载，避免静态分析漏项改变同步 Lua/VFS 的可见资源。Lua `require` 仍同步，因此脚本会全部纳入入口集合。

两条容易写错、一写错就退化成"全量预载"的换算，写在这里备查：

- **点号模块名是路径分隔符**：`require("data.buildings")` 指的是 `scripts/data/buildings.lua`
  （换算只有一份定义：[`module_path`](../engine/crates/rustlua-assets/src/dependency.rs)）。
  拼成 `scripts/data.buildings.lua` 会让**每一条 `require` 边都连不上**，于是所有被 require 的模块
  都被标 opaque（真实工程实测：155 个 Lua 里 83 个，`full_fallback=true`、预载集 == 清单全集）。
- **`audio.*` 不参与 opaque 判定**：音频由宿主在播放时按名字取回（浏览器拼
  `pack/assets/audio/<name>.mp3` 走 HTTP、微信走适配层路由），不读同步 VFS 预载表。
  把它算进"必须证明完整"的同步读取里，会让每个放过音效的脚本都拖垮预载集。

opaque 只留给"索引确实证明不了"的引用；**目录常量 + 变量名拼出的路径不算**——`"assets/ui/prefabs/"`
这类前缀能按包内命中展开成确定的边，命中集为空则说明运行期同样读不到，两种情况都不需要回退全量。

## 3. 发布资源编码（RustLua）

编码文件布局（[pack.rs](../engine/crates/rustlua-infra/src/pack.rs)，ADR-0015）：

```
RustLua <flags> [12B nonce] <payload>
```

- `flags`：`0x01` 已 gzip 压缩、`0x02` 已加密（ChaCha20Poly1305）。
- 先压缩再加密；加密时生成随机 nonce。
- `decode` 自动检测：非 `RustLua` 文件（开发明文）原样返回，因此同一套运行时代码既能加载开发明文也能加载发布加密包。
- 加密密钥固定内嵌于可执行文件，属于防随意读取的混淆，非强加密。

## 4. 发布流程（`scripts/build/package.ps1`）

**脚本结构（2026-11-02 按功能拆分）**：入口现在只剩 `param()` 与阶段编排，各阶段落在
[scripts/build/package/](../scripts/build/package/) 下、按文件名顺序被 **dot-source**——跑在入口的脚本作用域里，
所以阶段之间共享变量、`$ErrorActionPreference`、`throw`/`return` 行为都与拆分前一致（**阶段文件不是函数**，
别按函数调；原因是主体共享约 200 个跨阶段变量，改成函数要么传巨型参数表、要么全改 `$script:` 前缀，
两者都会让「逐字节等价」失去可验证性）。

| 阶段文件 | 负责 |
|---|---|
| `00-context.ps1` | 工作区/输出根/cargo target 解析、发布名归一化、微信 appid、资源形态开关 |
| `10-helpers.ps1` | wasm 优化与降级、JS 压缩、体积断言、清单校验等工具函数 |
| `20-staging.ps1` | 锁检查、残留 staging 清理、staging 目录命名 |
| `30-build.ps1` | Release 构建（`-SkipBuild` 时复用既有产物） |
| `40-assets.ps1` | `assetc package`、容器形态（`-BundleMode`）、微信音频声明 |
| `50-runner.ps1` | 运行器与文档、品牌图、`wasm-opt`、no-modules 胶水补丁 |
| `60-settings.ps1` | 打包 `project.toml`、`release = true` 标记与回读 |
| `70-first-screen.ps1` | 调试残留拦截、首屏清单、代码包改名映射 |
| `72-subpackage.ps1` | 微信分包形态：首屏资源切到 `mainpack/` |
| `74-pack-export.ps1` | 资源包导出与瘦身、CDN 镜像 |
| `76-code-rename.ps1` | 代码包后缀合规（按白名单改名，必须最后做） |
| `80-validate.ps1` | 平台产物校验（骨架/体积/白名单/CommonJS/ECMA） |
| `82-manifest.ps1` | `deps.txt` / `build-info.txt` / 说明文件、多分包根 |
| `83-release-manifest.ps1` | `release-manifest.json`（产物哈希/SBOM/许可/签名状态/前次制品/已知限制） |
| `84-swap.ps1` | 原子交换（staging → 发布根）与体积汇报 |
| `90-selftest.ps1` | `-SelfTest` 目录隔离自测与收尾清理 |

验收口径：三平台（pc/webgl/wechat-minigame）各打一次包，产物**逐文件 SHA256 与拆分前一致**，
只有 `build-info.txt` 的 `build_time` 行不同；`==>` 阶段标记序列也逐条一致（编辑器进度解析依赖它）。
编辑器「发布」动作后台启动 [scripts/build/package.ps1](../scripts/build/package.ps1)（不弹终端窗，进度解析 `==>` 阶段标记）。脚本执行：

1. Release 构建（`cargo build --workspace --release`；web 平台改为 `cargo build -p game_web --release --target wasm32-unknown-unknown` + `wasm-bindgen`）。
2. `assetc package` 生成数据包 `pack/`（按平台）。
3. 复制运行器到发布目录：
   - **pc**：`game.exe` + `pack/` + `run.txt` + `deps.txt` + `build-info.txt`。
     字体**在包内**（`pack/assets/fonts/NotoSansSC-VF.ttf`）：PC 不把 17 MB 完整字体复制到发布根，
     运行时以 `pack/` 为工程根、按 `project.toml` 的 `font` 路径读取（`package.ps1` 会在打包时
     真查这一条；发布根下的 `fonts/` 只有 webgl 的 `index.html` 需要）。
   - **webgl**：`index.html`（由 `plugins/webgl/index.html` 模板替换工程名/字体路径生成）+ `web-runtime.js` + `pkg/game_web.js` + `pkg/game_web_bg.wasm` + `pkg/fengari-web.js` + `fonts/` + `pack/`。
   - **wechat-minigame**：`game.js` + `wechat-adapter.js` + `game.json` + `project.config.json` + `web-runtime.js` + `pkg/fengari-web.js` + `pack/` + `run.txt` + `deps.txt` + `build-info.txt`；
     默认形态（`-AssetPack subpackage`）下另有 `pack.json` + `mainpack/`（主包侧首屏资源）+ `pack/game.js`（分包入口）。
     平台文件来自 `plugins/wechat-minigame/`；发布脚本会检查入口/配置/资源齐全、拒绝混入 `game.exe`/`index.html`、**拒绝任何非 CommonJS 脚本**（小游戏不支持 ES Module）、并强制**主包 ≤ 4 MB / 单分包 ≤ 4 MB / 总计 ≤ 20 MB**。
     `project.config.json` 由模板复制后再改写两处：`projectname` 取发布名、`appid` 取 `-WechatAppId`
     （编辑器面板填的 `wechat_appid`；没填保留模板的 `touristappid`，形状不像正式 appid 时告警但照写）。
     不发行 wasm-bindgen 产物（浏览器 ESM 胶水，小游戏用不到也解析不了）；字体只分发 assetc 子集化产物。
     发布脚本还会做**代码包后缀合规**：微信只上传后缀在白名单内的文件（69 个，见
     `scripts/lib/code-package-rules.js`），`.lua`/`.toml`/`.md` 传不上去（真机上读它们是
     `permission denied`），因此构建期把这些文件名追加 `.txt` 并把映射写进产物根的
     `code-package.json`（运行时只查表）；分包 `pack/` 的后缀本来都合规，改名不动分包与 CDN 导出。
     资源形态三选一，详见 [微信小游戏分包发布](52-微信小游戏分包发布.md) 与
     [plugins/wechat-minigame/README.md](../plugins/wechat-minigame/README.md)。
4. 用 `game.exe --pack <pack> --check` 做无窗口完整性校验（退出码 0 = 通过）；`-SelfTest` 把包复制到带空格的临时目录再校验，验证目录隔离（无源码/无 target 依赖）。web 平台的 `-SelfTest` 改为断言静态产物齐全，并（小游戏）在隔离目录里跑一次无头运行时验证。
5. 生成 `run.txt`（运行说明）、`build-info.txt`（引擎版本、toolchain、内容清单）。发布包判定标记由包内 `project.toml` 的 `release = true` 承担（旧 `release.toml` 已退役）：`package.ps1` 从工程根复制 `project.toml` 进 `pack/`，随后**由脚本向包内副本追加** `release = true`（工程源那份不带、也不该带这个键——它是发布形态标记，不是开发配置），追加后立刻回读该文件，读不到就 `throw`；`-PublishName` 自定义发布名时再追加 `publish_name` 键。只有 pc 形态注入：webgl/微信没有文件系统（`user_dir::platform_data_dir` 在 wasm 上是虚拟根 `/rustlua-user`），翻开 packaged 形态等于换掉它们 settings 的落点。第 4 步的 `game --check` 会打印 `player_data_roots packaged=… save_dir=… settings_dir=…`，发布后**必须看这一行**：2026-10-07 退役 `release.toml` 时漏了注入，PC 包实测以 `packaged=false` 运行（存档/日志写进 `pack/.cache`，`%APPDATA%\<app>\project.toml` 的玩家设置与首次播种整条不走），而当时的 build-info 文案已硬编码写着 `release=true`。

**平台差异**：web/微信在容器形态（`single/grouped`）下可读取块级压缩与 AEAD 解密后的资源；只有目录形态（`BundleMode=none`）拒绝 `-Encrypt`/`-Compress`，避免产出运行时读不了的明文目录包。

**主包 + 单分包（小游戏默认形态）**。`-AssetPack subpackage`（微信平台不传时的默认值）先把首屏资源
从 `pack/` **搬**到兄弟目录 `mainpack/`（搬运依据是 `scripts/build/first-screen-pack.js` 生成的 `pack.json`，
清单项在 `pack/` 下随即消失——两侧互斥，切分不全过不了字节守恒断言），再把 `pack/`
写进 `game.json` 的 `subpackages` 并生成分包入口 `pack/game.js`。运行时首屏读主包 `mainpack/`、
其余读分包 `pack/`（`wx.loadSubpackage` 按需挂载）。产物形态：

```
examples\<game>\builds\wechat-minigame\<PublishName>\
└── launcher\            # 代码包：整目录一次上传微信（就是它，没有第二个目录）
    ├── pack.json    # 首屏清单：构建/运行时/harness 三方共用的路由依据
    ├── mainpack\        # 首屏资源（在**主包**里，启动即用，不等分包）
    ├── pack\            # 分包 root（含入口 game.js；目录下所有文件都进分包）
    └── …
```

**瘦首包 / 资源包放 CDN（小游戏可选形态）**。`-AssetPack remote -RemotePackBaseUrl https://cdn.example.com/games/x`
会把 `pack/` 的重资源裁掉（包内只留 `project.toml`/`manifest.txt`/`settings.toml`/`chars.txt` 骨架，约 44 KB），
并把完整资源树导出到发布根下的 `assets/`（形如 `<发布根>/assets/pack/**`，整目录上传 CDN），
在首包根写入 `remote-assets.json`。微信的发布根此时是 `<PublishName>/{launcher,assets}`：

```
examples\<game>\builds\wechat-minigame\<PublishName>\
├── launcher\   # 首包：上传微信 / 导入开发者工具的就是它（含 pack/ 骨架、remote-assets.json）
└── assets\     # 资源包：整目录上传 CDN（形如 <目录>/pack/**）
```

两者在**同一个 staging 里生成、由一次原子交换一起落地**，因此不存在"新首包配旧资源包"的半更新状态；
`launcher\pack\manifest.txt` 与 `assets\pack\manifest.txt` 必须逐字节相同（远端校验用的是包内那份清单）。
`-CdnPackDir <目录>` 是镜像导出：权威位置仍是 `assets/`，给了它就额外再导出一份（方便 rsync/s3 sync）。

```json
{ "packBaseUrl": "https://cdn.example.com/games/x/pack/", "verifyChecksum": true, "timeoutMs": 15000 }
```

语义是**包内优先 + 远端兜底**，不配 `-RemotePackBaseUrl` 时行为完全不变（且会删除陈旧配置，避免真机去拉已经不存在的地址）。
下载后按 `pack/manifest.txt` 的体积 + FNV-1a 校验和比对，不符即丢弃（校验通过才写入缓存）。
发布脚本会校验导出目录与包内 manifest 的文件数/字节数逐一相等，不等就报错（避免发出一个"少资源"的包）。
本地联调：`scripts/dev/serve-pack.ps1 -Root <发布根>\assets -Port 8787`（或直接双击 `scripts\dev\serve-wechat-pack.bat`）
用 Node 起一个只读静态服务托管资源包（`scripts/dev/pack-server.js`，防目录穿越、带请求日志），
并在开发者工具勾选「不校验合法域名…」。
瘦首包的运行时验证默认就能找到资源包（`<发布根>/assets`），也可显式指定
`scripts/verify/verify-wechat-minigame.ps1 -BundleRoot <发布根>\launcher -AssetPackRoot <资源包目录>`。
注意这只是**开发者工具侧的自测替身**：真机需要公网 HTTPS + 公众平台 `downloadFile` 白名单，且手机访问不到 `127.0.0.1`。
平台细节与边界见 [plugins/wechat-minigame/README.md](../plugins/wechat-minigame/README.md)。

PC 发布包是自包含目录，运行方式：`game.exe --pack pack --title "名称"`；无需源码或 Rust 环境。

## 5. 存档格式

运行时存档（[save.rs](../engine/crates/rustlua-gameplay/src/save.rs)）：

```
save_version=2
<key>\t<value>
...
```

- 文件命名 `save_<slot>.sav`（`save.slot(name)` 指定槽位）。
- 头部 `save_version=<n>`，当前 `CURRENT_SAVE_VERSION = 2`；`MIN_READABLE_SAVE_VERSION = 1`。
  写入 v2（对 `\\`、`\n`、`\r`、`\t` 及其它控制字符做 `\xNN` 转义），因此**多行文本、
  制表符与 CJK 都能安全往返**，不会再出现"一条带换行的值破坏整档行结构"。
  读取接受 v1（原始行格式，原样读入、下次保存升级为 v2）与 v2；无版本头、`0`
  或高于当前版本的存档明确失败且**不覆盖原文件**。
- `save.load()` 返回 `(ok, reason)`，`reason ∈ {"no_save_path", "missing", "corrupt: <err>"}`，
  调用方可区分"没有存档"（正常首启动）与"存档损坏"（必须提示、保留文件）。
- `save.clear()` 丢弃内存中的全部键值；`map.state_clear(name?)` 清理 `__mapstate:*`。
  新游戏必须用它们（连同 `__map:*`/`__blob:*`）确保上一局状态不残留，见
  [18-lua-api.md](18-lua-api.md)。
- Lua 任意值经 `save.blob_*` 序列化后按键值写入同一存档（原生侧是 JSON，稀疏整数键读回会变成
  字符串键，所以游戏侧快照要稠密输出槽位）。
- **web/微信不是这份 Rust 实现**：那两个宿主上 `save` 是 `plugins/webgl/web-runtime.js` 里 Lua
  补丁自己写的第三份后端——行层与本节逐字节同形（含排序键、四种坏档整档拒绝），值层换成
  **长度前缀树**（比 JSON 更忠实：整数键与整数/浮点之分都保留），落点是 `localStorage` /
  `wx.setStorageSync`，键名 `rustlua:save` / `rustlua:save_<slot>` 镜像 `save_path_for_slot`。
  代价与验收见 [51-平台插件适配.md](51-平台插件适配.md)「存档落盘」一节。
- v1→v2 的读兼容是**读路径**：旧二进制读新档会以 `UnsupportedVersion` 明确拒绝，
  不会静默误读。

## 8. 原子发布与失败回滚（M20-03）

发布流程按「临时目录构建 → 原子替换 → 失败回滚」组织，发布目录不会处于半更新状态：

```
<release>/                     最终目录（构建期不被触碰）
  .staging-<时间戳>-<随机>/    本次发布全部内容在此生成与自检
  .backup-<时间戳>-<随机>/     交换期间暂存旧内容
```

- **构建阶段**：`scripts/build/package.ps1` 把所有产物写进 `.staging-*`（assetc 打包、运行器/字体/文档、
  包内 `project.toml`（PC 注入 `release=true`）、`deps.txt`、`build-info.txt`、`run.txt`、pack 自检）。此阶段失败 → 丢弃 staging，
  打印 `==> Release failed before swap; existing release kept at <dir>`，旧版本原样可用。
- **替换阶段**：旧内容整体重命名进 `.backup-*`（同卷重命名，原子），再把 staging 顶层项重命名进最终目录，
  最后删除 backup 与 staging；成功打印 `==> Release swapped in: N entries replaced, M entries moved aside`。
- **回滚**：替换中任一步失败（文件占用/磁盘错误等）→ 新内容退回 staging、旧内容从 backup 放回原位、
  删除 backup，并以 `release swap failed (old release restored at <dir>): <原因>` 抛错；staging 保留用于诊断。
- **遗留清理**：每次发布开始时按 `.staging-`/`.backup-` 前缀 + 24 小时阈值清理中断遗留目录
  （不触碰发布内容）。`-SelfTest` 的隔离临时目录清理为尽力而为（退避重试 + 告警路径），不阻断发布。
- **`-SkipBuild`**：复用 `target/release` 既有产物重复发布（缺少产物时明确报错）。
- **回归**：`scripts/test/test-release-atomic.ps1` 覆盖成功交换、文件占用回滚、交换前失败丢弃、遗留清理四个场景，
  输出 `release_atomic_ok cases=4`。

发布目录布局与 RustLua 资源包格式未变（pc：`game.exe + pack/ + run.txt + deps.txt`，
包内 `project.toml` 带 `release = true` 承担发布判定；字体在 `pack/assets/fonts/` 内；webgl 另加 `index.html + pkg/ + web-runtime.js + fonts/`——根下的
`fonts/` 只服务 webgl 的 `index.html`）。

### assetc 打包的输入/输出安全边界（M23）

`assetc package` 只负责"复制 + 编码 + 清单"，因此边界必须自己守住（`engine/crates/assetc/src/lib.rs`）：

- **输出目录与项目目录的关系**：`out == project`、`out` 位于 `scenes/`/`scripts/`/`assets/`
  之内、以及项目位于 `out` 之内三种情况**明确报错**。前两者会直接覆写项目文件或让
  `collect_files` 一边遍历一边写入（自我复制，且下次打包把产物当输入）。**允许**
  `out` 位于项目内的其它位置（如 `builds/`）——`scan`/`collect_data_files` 只遍历
  `project.toml` 与那三个子目录，`scripts/build/package.ps1` 的原子发布正是这样布局的
  （`<project>/builds/<platform>/.staging-*/pack`）。比较前先规范化路径
  （`canonical_or_absolute`：输出目录通常不存在，按"最近存在的祖先 + 剩余分量"规范化），
  因此 `assets/dist/../dist` 这类写法绕不过检查。
  > 回归记录：这条规则最初写成"输出目录位于项目内部一律拒绝"，`verify.ps1 -Mvp`
   > 的干净发行目录自测立刻以 `assetc error: 输出目录不能位于项目目录内部` 失败——
   > 规则必须按**真实发布布局**收窄，而不是按直觉扩大。
- **符号链接**：`collect_files` 遇到符号链接会先 `canonicalize` 再校验是否仍在被扫描的根目录内；
  指向项目外的链接**报错而不是跟随**——`fs::copy` 会跟随链接，把项目外文件悄悄塞进发布包。
  （本机无符号链接权限时对应回归用例自动跳过，纯路径判定 `path_escapes_root` 仍有独立单测。）
- **清单路径**：`strip_prefix(out)` 失败时返回可定位错误，不再 `expect` panic——打包中途 panic 会
  留下半成品发布目录。
