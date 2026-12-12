//! 批量导入驱动：逐项导入、逐项写回资源库，**一项坏不打断整批**。
//!
//! 住在导入层而不是运行时：它要 [`ImportCache`]（写 `.cache/cache/`）与注册表，这两样
//! 运行时都不碰——运行时只读已经写好的资源库与产物。
//!
//! M92-04 阶段 2 把它从"串行 for 循环"升级为**增量任务图**：
//!
//! 1. 每项先算出三个非源文件输入：导入器版本（由注册表取）、导入设置指纹
//!    （`resources.meta` 的稳定 token）、直接依赖指纹（按依赖**当前源字节**算，
//!    不依赖"上游是否已经导过"的时序）；
//! 2. `prepare` 是只读的，按 `workers` 并行执行（读源 + 校验 + 产出 + 产物指纹 +
//!    源快照复核）；
//! 3. `commit` 在单线程按输入顺序执行（写产物 + 更新内存记录），批次结束统一 `save()`；
//! 4. 结果顺序、进度回调与失败计数与串行实现逐项一致（调用方无需感知并行）。
//!
//! 并行只重叠"读/解码/编码"这类 CPU + IO 工作；批次结果仍由输入顺序决定，
//! 因此同一批输入重复运行会得到同一份资源库与同一组进度读数。

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Instant;

use rustlua_assets::hash::content_hash;
use rustlua_assets::import_settings::ResourceMeta;
use rustlua_assets::importer::{Importer, ImporterRegistry};
use rustlua_assets::resource_db::{AssetId, ResourceDatabase};
use rustlua_assets::resource_kind::ResourceKind;

use crate::import_cache::{ImportCache, ImportRequest, ImportTarget, PreparedImport};

/// 一批导入的非源文件输入。
#[derive(Clone, Copy, Debug)]
pub struct BatchOptions {
    /// 平台变体；进缓存键，非 native 的产物落进 `.cache/cache/<target>/`。
    pub target: ImportTarget,
    /// 并行准备的上限。`0` = 由机器核数决定（最多 4）。
    pub workers: usize,
}

impl Default for BatchOptions {
    fn default() -> Self {
        Self {
            target: ImportTarget::Native,
            workers: 0,
        }
    }
}

impl BatchOptions {
    fn effective_workers(self, task_count: usize) -> usize {
        let requested = if self.workers == 0 {
            std::thread::available_parallelism()
                .map(|value| value.get())
                .unwrap_or(1)
                .min(4)
        } else {
            self.workers
        };
        requested.max(1).min(task_count.max(1))
    }
}

/// Result of importing one item within a batch.
#[derive(Clone, Debug)]
pub struct ImportItemResult {
    /// Absolute path of the source that was imported.
    pub source: PathBuf,
    /// True when the cache hit and no new artifact was written.
    pub reused: bool,
    /// Cache artifact path when the item succeeded, project-root relative.
    pub cache_path: Option<PathBuf>,
    /// Product fingerprint when the item succeeded.
    pub product_hash: Option<String>,
    /// Error message when the item failed, otherwise `None`.
    pub error: Option<String>,
}

/// Aggregate counts for a batch run; one bad item never aborts the batch.
#[derive(Clone, Debug, Default)]
pub struct ImportSummary {
    pub total: usize,
    pub imported: usize,
    pub reused: usize,
    pub failed: usize,
    pub skipped: usize,
    /// Wall-clock time of the whole batch in milliseconds.
    pub elapsed_ms: u64,
    /// Per-item results, in the same order as `items`.
    pub results: Vec<ImportItemResult>,
}

/// 一项资源导入成功后，把需要"派生产物"的源文件补齐（P3-R03-4）。
///
/// `Environment` 的运行时真源是同名 `.rlenv`（导入期烘焙），组件串里作者写的却是
/// `.hdr` 源文件；如果只在离线工具里烘焙，设计者往编辑器里丢一个 `.hdr` 就会得到
/// "读取 xxx.rlenv 失败"。所以这里在导入这一步补齐产物，失败就整项判失败（原因可读）。
fn bake_companion(source: &Path, kind: ResourceKind) -> Result<(), String> {
    if kind != ResourceKind::Environment {
        return Ok(());
    }
    let extension = source
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    if extension != "hdr" {
        return Ok(());
    }
    crate::environment::bake_hdr_file(source, crate::environment::BakeOptions::default())
        .map(|_| ())
        .map_err(|error| error.to_string())
}

/// 一个依赖的当前快照：源内容 + 导入器版本 + 导入设置。三者都会影响下游产物。
struct DependencySnapshot {
    source_hash: String,
    importer_version: String,
    settings_hash: String,
}

/// 依赖的当前源内容指纹。
///
/// 不能用 `record.content_hash` 了事：源改了但还没导时那份值仍是旧的，下游会"漏一次"
/// 重建。这里按源文��重新算；只有"记录已 Ready 且 mtime 与扫描时一致"才复用旧指纹，
/// 这是最高频的路径（没改动 ⇒ 零额外读盘）。
fn current_source_hash(
    project: &Path,
    record: &rustlua_assets::resource_db::AssetRecord,
) -> String {
    let path = project.join(&record.source_path);
    let unchanged_since_import = record.status == rustlua_assets::resource_db::ResourceState::Ready
        && std::fs::metadata(&path)
            .and_then(|metadata| metadata.modified())
            .ok()
            .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|duration| duration.as_nanos() as u64)
            .is_some_and(|mtime| mtime == record.last_modified);
    if unchanged_since_import && !record.content_hash.is_empty() {
        return record.content_hash.clone();
    }
    match std::fs::read(&path) {
        Ok(bytes) => content_hash(&bytes),
        Err(_) => record.content_hash.clone(),
    }
}

fn settings_hash(meta: &ResourceMeta, project: &Path, source: &Path, kind: ResourceKind) -> String {
    let relative = source.strip_prefix(project).unwrap_or(source);
    content_hash(meta.import_settings_token(relative, kind).as_bytes())
}

/// 直接依赖指纹：按 `dep id` 升序把每个依赖的 (源内容, 导入器版本, 设置) 拼起来再哈希。
fn dependencies_hash(
    db: &ResourceDatabase,
    snapshots: &HashMap<AssetId, DependencySnapshot>,
    id: AssetId,
) -> String {
    let mut dependencies = db
        .get(id)
        .map(|record| record.dependencies.clone())
        .unwrap_or_default();
    dependencies.sort_by_key(AssetId::to_string);
    if dependencies.is_empty() {
        return String::new();
    }
    let mut token = String::new();
    for dependency in dependencies {
        match snapshots.get(&dependency) {
            Some(snapshot) => token.push_str(&format!(
                "{dependency}:{}:{}:{};",
                snapshot.source_hash, snapshot.importer_version, snapshot.settings_hash
            )),
            None => token.push_str(&format!("{dependency}:missing;")),
        }
    }
    content_hash(token.as_bytes())
}

struct ImportTask {
    id: AssetId,
    source: PathBuf,
    importer: &'static dyn Importer,
    settings_hash: String,
    deps_hash: String,
}

impl ImportTask {
    fn request(&self, target: ImportTarget) -> ImportRequest<'_> {
        ImportRequest {
            id: self.id,
            source: &self.source,
            target,
            settings_hash: &self.settings_hash,
            deps_hash: &self.deps_hash,
        }
    }
}

/// Runs a batch of imports, writing per-item state back to the database.
///
/// Items are imported one at a time logically; a failing item is recorded via
/// `mark_failed` and the batch continues. `cancel` is checked between items so
/// a caller can stop the batch cleanly. The database is saved once at the end.
pub fn run_import_batch(
    project: &Path,
    db: &mut ResourceDatabase,
    cache: &mut ImportCache,
    registry: &ImporterRegistry,
    items: &[(AssetId, PathBuf)],
    cancel: &AtomicBool,
) -> ImportSummary {
    run_import_batch_with_options(
        project,
        db,
        cache,
        registry,
        items,
        cancel,
        BatchOptions::default(),
        |_, _| {},
    )
}

/// Runs a batch of imports with a per-item progress callback.
///
/// Same behavior as [`crate::batch::run_import_batch`], but `on_progress(processed, total)`
/// is called after each item so a caller can drive a determinate progress bar
/// from real work. `processed` is the number of items already examined
/// (including the current one); `total` is the batch size.
pub fn run_import_batch_with_progress<F>(
    project: &Path,
    db: &mut ResourceDatabase,
    cache: &mut ImportCache,
    registry: &ImporterRegistry,
    items: &[(AssetId, PathBuf)],
    cancel: &AtomicBool,
    on_progress: F,
) -> ImportSummary
where
    F: FnMut(usize, usize),
{
    run_import_batch_with_options(
        project,
        db,
        cache,
        registry,
        items,
        cancel,
        BatchOptions::default(),
        on_progress,
    )
}

/// 完整形态：显式 target / 并行度 / 进度回调。
///
/// 参数就是原有 `run_import_batch*` 的六个 + options + 进度回调；拆成两三个配置结构
/// 只是把调用点变长，不增加可读性。
#[allow(clippy::too_many_arguments)]
pub fn run_import_batch_with_options<F>(
    project: &Path,
    db: &mut ResourceDatabase,
    cache: &mut ImportCache,
    registry: &ImporterRegistry,
    items: &[(AssetId, PathBuf)],
    cancel: &AtomicBool,
    options: BatchOptions,
    mut on_progress: F,
) -> ImportSummary
where
    F: FnMut(usize, usize),
{
    let started = Instant::now();
    let total = items.len();
    let mut summary = ImportSummary {
        total,
        ..Default::default()
    };
    let mut results: Vec<Option<ImportItemResult>> = (0..total).map(|_| None).collect();
    // 调用方在开跑前已取消：保持"本次什么都没做"的既有语义（无结果条目、不改状态）。
    if cancel.load(Ordering::Relaxed) {
        summary.elapsed_ms = started.elapsed().as_millis() as u64;
        return summary;
    }

    // 设置表只读一次；读不动（或损坏）按"全部默认"处理——一份元数据文件不该拖垮整批导入。
    let meta = match ResourceMeta::open(project) {
        Ok(meta) => meta,
        Err(error) => {
            tracing::warn!("resources.meta 读取失败，按默认设置导入: {error}");
            ResourceMeta::default()
        }
    };

    // 依赖快照：每个被引用的资源只读一次源文件（未改动时直接复用记录指纹）。
    let mut dependency_snapshots: HashMap<AssetId, DependencySnapshot> = HashMap::new();
    for (id, _) in items {
        let Some(record) = db.get(*id) else {
            continue;
        };
        for dependency in &record.dependencies {
            if dependency_snapshots.contains_key(dependency) {
                continue;
            }
            let Some(dep_record) = db.get(*dependency) else {
                continue;
            };
            dependency_snapshots.insert(
                *dependency,
                DependencySnapshot {
                    source_hash: current_source_hash(project, dep_record),
                    importer_version: dep_record.importer_version.clone(),
                    settings_hash: content_hash(
                        meta.import_settings_token(&dep_record.source_path, dep_record.kind)
                            .as_bytes(),
                    ),
                },
            );
        }
    }

    // 解析导入器并预先算好每项的增量键；不支持的类型在此处记为 skipped。
    let mut tasks: Vec<Option<ImportTask>> = Vec::with_capacity(total);
    for (index, (id, source)) in items.iter().enumerate() {
        let Some(importer) = registry.from_path(source) else {
            summary.skipped += 1;
            results[index] = Some(ImportItemResult {
                source: source.clone(),
                reused: false,
                cache_path: None,
                product_hash: None,
                error: Some("不支持的资源类型".to_owned()),
            });
            tasks.push(None);
            continue;
        };
        let deps_hash = dependencies_hash(db, &dependency_snapshots, *id);
        let item_settings = settings_hash(&meta, project, source, importer.kind());
        tasks.push(Some(ImportTask {
            id: *id,
            source: source.clone(),
            importer,
            settings_hash: item_settings,
            deps_hash,
        }));
    }

    // 并行 prepare：只读缓存 + 只读源文件；结果按 task 下标回填。
    let task_indices: Vec<usize> = tasks
        .iter()
        .enumerate()
        .filter_map(|(index, task)| task.as_ref().map(|_| index))
        .collect();
    let task_count = task_indices.len();
    let mut prepared: Vec<Option<Result<PreparedImport, String>>> =
        (0..task_count).map(|_| None).collect();
    if task_count > 0 {
        let workers = options.effective_workers(task_count);
        let next = AtomicUsize::new(0);
        let prepared_slots: Vec<Mutex<Option<Result<PreparedImport, String>>>> =
            (0..task_count).map(|_| Mutex::new(None)).collect();
        std::thread::scope(|scope| {
            for _ in 0..workers {
                scope.spawn(|| {
                    loop {
                        let index = next.fetch_add(1, Ordering::Relaxed);
                        if index >= task_count || cancel.load(Ordering::Relaxed) {
                            break;
                        }
                        let task = tasks[task_indices[index]]
                            .as_ref()
                            .expect("task index points at a resolved task");
                        let request = task.request(options.target);
                        let outcome = cache
                            .prepare(&request, task.importer)
                            .map_err(|error| error.to_string());
                        *prepared_slots[index]
                            .lock()
                            .expect("prepared slot poisoned") = Some(outcome);
                    }
                });
            }
        });
        for (slot, outcome) in prepared_slots.into_iter().zip(prepared.iter_mut()) {
            *outcome = slot.into_inner().expect("prepared slot poisoned");
        }
    }

    // 串行 commit：写盘与资源库状态更新保持确定的输入顺序。
    let mut task_cursor = 0usize;
    for (index, (id, source)) in items.iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let Some(task) = tasks[index].as_ref() else {
            on_progress(index + 1, total);
            continue;
        };
        let outcome = prepared
            .get_mut(task_cursor)
            .and_then(Option::take)
            .unwrap_or_else(|| Err("并行准备结果缺失（内部错误）".to_owned()));
        task_cursor += 1;
        match outcome {
            Ok(preparation) => {
                let request = task.request(options.target);
                match cache.commit(&request, preparation) {
                    Ok(report) => {
                        if report.reused {
                            summary.reused += 1;
                        } else {
                            summary.imported += 1;
                        }
                        let cache_path = report.cache_path.clone();
                        let content_hash = report.fingerprint.clone();
                        let product_hash = report.artifact_hash.clone();
                        match db.mark_imported(
                            *id,
                            cache_path,
                            content_hash,
                            product_hash.clone(),
                            task.settings_hash.clone(),
                            options.target.token(),
                        ) {
                            Ok(()) => match bake_companion(source, task.importer.kind()) {
                                Ok(()) => {
                                    results[index] = Some(ImportItemResult {
                                        source: source.clone(),
                                        reused: report.reused,
                                        cache_path: Some(report.cache_path),
                                        product_hash: Some(product_hash),
                                        error: None,
                                    });
                                }
                                Err(error) => {
                                    summary.failed += 1;
                                    let message = format!("{}: {error}", source.display());
                                    results[index] = Some(ImportItemResult {
                                        source: source.clone(),
                                        reused: false,
                                        cache_path: None,
                                        product_hash: None,
                                        error: Some(message.clone()),
                                    });
                                    if let Err(db_error) = db.mark_failed(*id, message) {
                                        tracing::warn!("mark_failed({id}) 失败: {db_error}");
                                    }
                                }
                            },
                            Err(error) => {
                                summary.failed += 1;
                                results[index] = Some(ImportItemResult {
                                    source: source.clone(),
                                    reused: false,
                                    cache_path: None,
                                    product_hash: None,
                                    error: Some(format!("{}: {error}", source.display())),
                                });
                            }
                        }
                    }
                    Err(error) => {
                        summary.failed += 1;
                        let message = format!("{}: {error}", source.display());
                        results[index] = Some(ImportItemResult {
                            source: source.clone(),
                            reused: false,
                            cache_path: None,
                            product_hash: None,
                            error: Some(message.clone()),
                        });
                        if let Err(db_error) = db.mark_failed(*id, message) {
                            tracing::warn!("mark_failed({id}) 失败: {db_error}");
                        }
                    }
                }
            }
            Err(error) => {
                summary.failed += 1;
                let message = format!("{}: {error}", source.display());
                results[index] = Some(ImportItemResult {
                    source: source.clone(),
                    reused: false,
                    cache_path: None,
                    product_hash: None,
                    error: Some(message.clone()),
                });
                if let Err(db_error) = db.mark_failed(*id, message) {
                    tracing::warn!("mark_failed({id}) 失败: {db_error}");
                }
            }
        }
        on_progress(index + 1, total);
    }

    summary.results = results.into_iter().flatten().collect();
    summary.elapsed_ms = started.elapsed().as_millis() as u64;
    if let Err(error) = cache.save() {
        tracing::warn!("导入后保存导入缓存失败: {error}");
    }
    if let Err(error) = db.save() {
        tracing::warn!("导入后保存资源数据库失败: {error}");
    }
    summary
}
