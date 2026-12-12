# M4-02 导入缓存（M92-04 升级为 v2 增量任务图）

导入缓存位于项目根目录 `.cache/cache`，元数据位于 `.cache/import-cache.db`。缓存键由
**资源 UUID + 平台 target + 源内容指纹 + 导入器版本 + 资源类型 + 导入设置指纹 + 直接依赖指纹**
共同决定；产物字节另有独立指纹，命中时逐字节核对。

## Importer 抽象（M12-01）

每种 `ResourceKind` 对应一个内置 `Importer`。**2026-10-20 起契约与实现分居两个 crate**
（`docs/62` P1 第 3 条）：

- 契约在运行时侧的 `rustlua_assets::importer`（`Importer` trait、`ImporterRegistry`、
  `ImportArtifact`、JSON/RON 校验器）—— 引擎与浏览器产物只可能用到这一层；
- 六个内置**实现**在导入层的 `rustlua_assets_import::importers`
  （`builtin()` / `core_importers()`），它们带来的 `image`/`rodio`/`ab_glyph`/`mlua`
  只在 `assetc`/`editor` 里编译。要连 `.scene`/`.prefab` 一起导，用
  `rustlua_assets_import::full_registry()`（scene 只提供 `scene_importers()` 零件，
  装配点在导入层——scene 一旦反过来依赖导入层，运行时就会被拖回整套编解码器）。

职责仍是三段：

```rust
pub trait Importer: Send + Sync {
    fn version(&self) -> &'static str;   // 如 "texture-1"，升级强制全量重导
    fn kind(&self) -> ResourceKind;      // 统一资源族
    fn extensions(&self) -> &'static [&'static str];
    fn validate(&self, source: &Path, bytes: &[u8]) -> Result<(), String>;
    fn produce(&self, bytes: &[u8], id: AssetId, hash: &str)
        -> Result<Vec<ImportArtifact>, String>;  // 默认原样拷贝为单个 .bin
}
```

### 内置校验要点

| Kind | 扩展名 | validate |
|---|---|---|
| Texture | png, jpg, jpeg | `image::load_from_memory` 真实解码 |
| Audio | wav, ogg | `rodio::Decoder::new`；WAV 强制 `total_duration` 读头，OGG 流式格式解码器初始化成功即视为有效 |
| LuaScript | lua | `validate_lua_syntax` 只编译不执行，错误含行列定位（非空检查为其前置） |
| Scene | scene, ron, json | `.scene` 严格 `Scene::from_text`；`.ron/.json` 宽松仅非空 |
| Prefab | prefab | 严格 `Prefab::from_text` |
| Model | gltf, glb | `GltfAsset::load` 真实解析 |
| Atlas | atlas | 严格 `AtlasDefinition::from_text`（`atlas-2`）：缺版本/缺 `texture`/无 region/零尺寸/空名/语法损坏都定位到行 |
| Font | ttf, otf | `ab_glyph::FontArc::try_from_vec` |

`ImportCache::import_file(id, source, &dyn Importer)`：读源字节 → `content_hash`（FNV-1a 派生 128 位，32 位十六进制）→ 缓存命中（指纹 + importer 版本 + kind token 全匹配且产物文件在盘）直接复用 → 否则 `validate` → `produce` → 原子写入所有 artifact（`.tmp` + rename）。`webp/mp3` 本阶段归 `Other`，支持留 M12-04。

## v2 缓存键（M92-04）

`.cache/import-cache.db` 文件头为 `# rustlua-import-cache-v2`，每条记录 12 列：

| 列 | 字段 | 说明 |
|---|---|---|
| 1 | id | 资源 UUID |
| 2 | target | `native` / `web` / `wechat` |
| 3 | source_path | 项目相对路径（正斜杠） |
| 4 | fingerprint | 源内容指纹 |
| 5 | source_len | 源文件字节数（导入时快照） |
| 6 | source_mtime | 源文件 mtime（unix 纳秒，导入时快照） |
| 7 | importer_version | 导入器版本 |
| 8 | kind | 资源类型 token |
| 9 | settings_hash | 导入设置 token 的哈希（`resources.meta`） |
| 10 | deps_hash | 直接依赖指纹（见下） |
| 11 | artifact_hash | 产物字节指纹 |
| 12 | cache_path | 产物路径 |

记录按 `(id, target)` 索引：同一资源可以同时保留 native / web / wechat 三份产物。
非 native 的产物落在 `.cache/cache/<target>/…`（由 `produce` 的 `.cache/cache/…` 前缀重映射），
native 路径**逐字节保持历史形态**，旧工程与旧测试不受影响。

### 命中条件

全部成立才复用：

1. `(id, target)` 记录存在；
2. 源内容指纹、导入器版本、kind 相同；
3. `settings_hash` 相同（**只改导入设置 → 只重导该资源**，不是整个工程）；
4. `deps_hash` 相同；
5. 产物文件存在且**字节 hash == artifact_hash**。

第 5 条是自愈点：产物被截断/改坏时不会把坏文件当命中去用，而是重导并恢复字节。

### 依赖指纹（`deps_hash`）

`run_import_batch*` 为每项按 `dependencies`（DB 里已由 `recompute_edges` 建好的直接依赖边）拼出：

```
<dep id>:<dep 当前源内容指纹>:<dep 导入器版本>:<dep 设置指纹>;  …  → content_hash
```

依赖的"当前源指纹"按**源文件**算（记录已 Ready 且 mtime 未变时复用记录值，避免重复读盘）。
这样"上游改了、还没导"也不会让下游漏一次重建，且**并行准备不依赖导入顺序**。
结果：上游源内容变化只重建上游与它的下游消费者；无关资源继续命中。

### 源快照与并发刷新

`prepare` 在读取源字节前取 `(len, mtime)`，`produce` 完成后再取一次；两次不一致即返回
`SourceChangedDuringImport`，**不写记录、不动旧产物**。症状从"缓存里混进半旧半新的产物"
变成一次明确失败，下一次导入重试即可。

### 旧缓存

- v1 头（五列）打开时**丢弃记录并重导**（不是报错）：v1 无法表达设置/依赖/平台/产物身份，
  继续复用会得到"同内容不同产物"的漏更新；第一次 `save()` 升级成 v2。
- 未知头 → `UnsupportedSchemaVersion`；空文件/列数不符 → `Malformed`。

## 批量导入（`run_import_batch`）

`rustlua_assets_import::run_import_batch(project, db, cache, registry, items, cancel) -> ImportSummary`
（2026-10-20 起住在导入层：它要写 `.cache/cache/`，运行时从不写缓存）：

- 逐项 `get(ResourceKind::from_path)` → `skipped`（Other）或进任务表；
- **prepare 并行、commit 串行**：`prepare` 只读（读源 + 上下文校验 + 产出 + 产物指纹 + 源快照复核），
  按可用核数（上限 4，`BatchOptions::workers` 可覆盖）并行；`commit` 按输入顺序写产物、更新记录。
  结果顺序、进度回调与失败计数与串行实现一致；
- 成功 → `mark_imported(id, cache_path, 源指纹, 产物指纹, 设置指纹, target)`；
  失败 → `mark_failed(id, error)`；
- **单坏项不 abort**，继续下一项；每项间检查 `cancel: &AtomicBool` 可干净停止（开跑前已取消 = 零结果、
  不改状态，与旧行为一致）；
- 结束后 DB 与缓存各 `save()` 一次；返回 `ImportSummary { total, imported, reused, failed, skipped, elapsed_ms, results }`，
  每项结果带 `product_hash`。

平台选择：`assetc import <项目> --target native|web|wechat`；编辑器/默认入口使用 native。

`PACKAGE_VERSION`（当前 `assetc-package-2`）替代旧 `IMPORTER_VERSION`；assetc 与编辑器统一从 registry 取 importer 版本，消除版本双源漂移。

## 增量语义（可验收）

- 无变化的第二次导入：全部 `reused=true`，**产物字节与 mtime 都不变**（不是"内容相同"而是"没有重写"）；
- 源文件或 importer 版本变化 → 重新导入；
- 只改导入设置 → 只重导该资源（其它资源仍命中）；
- 上游依赖源内容变化 → 只重导上游与下游消费者（无关资源仍命中）；
- 换平台 target → 该 target 重导，不覆盖另一平台的产物；
- 产物被改坏 → 命中前核对失败，自愈重导；
- 导入期间源被改写 → `SourceChangedDuringImport`，旧记录保持；
- 失败不替换有效缓存（validate 通过才写盘，先写全部 `.tmp` 再统一 rename）；
- 清空缓存可重建；v1 缓存自动迁移。

## 验收命令

```powershell
cargo test -p rustlua-assets-import --lib      # 65 条：命中/设置/依赖/平台/自愈/并发/schema
cargo test -p assetc --lib                     # 74 条：批次零改动、仅下游重建、外部移动认领、target
cargo run -p engine --example import_cache_demo --release
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --all-features -- -D warnings
```

## M12-01 相关提交

- C1 `f2529a4`：统一 `ResourceKind`；
- C3 `9e98deb`：`content_hash` 指纹迁移至 `core/hash.rs`；
- C4 `6d45401`：Importer trait + 注册表 + ImportCache 重构 + assetc 闭合（真实项目 31 项全部 ready，reused=31）；
- C5 `38aaf4b`：编辑器后台批量导入（pending_imports → run_import_batch → 进度面板）。
