//! Persistent resource database for editor-facing asset identity and metadata.
//!
//! The database deliberately uses a small, dependency-free line format so the
//! first editor can open projects without requiring a serialization runtime.
//!
//! Schema v2 (header `# rustlua-resource-db-v2`) adds the resource family, a
//! content hash and timing metadata. Older schemas are rejected.

use crate::resource_kind::ResourceKind;
use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

/// Stable 128-bit asset identifier rendered in canonical UUID form.
///
/// 定义已下沉到 `rustlua_infra::ids`（P1 依赖倒置）：`rustlua-scripting` 只为了两个字段
/// 类型就得依赖整个资源库 crate，而 `AssetId` 是纯值对象。这里 `pub use` 保持对外路径不变
/// （`rustlua_assets::resource_db::AssetId` 仍是既有调用点的写法）。
pub use rustlua_infra::ids::{AssetId, AssetIdParseError};

/// Lifecycle state of a resource.
///
/// Six states are durable (persisted on disk); the three transient states
/// (`ImportQueued` / `Importing` / `Removed`) describe in-session work and fall
/// back when the database is saved.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ResourceState {
    /// Discovered on disk but not yet imported.
    Discovered,
    /// Last import succeeded; the cached artifact is consumable.
    Ready,
    /// Last import failed; the error is recorded on the asset.
    ImportFailed,
    /// Source changed on disk since the last import.
    Stale,
    /// Source no longer exists on disk.
    Missing,
    /// Source moved outside the scanned roots.
    Orphaned,
    /// Dependency graph is broken: a referenced asset is missing, failed, or
    /// itself invalid, so re-importing this asset alone cannot fix it.
    Invalid,
    /// Transient: queued for import in the current session.
    ImportQueued,
    /// Transient: import in progress in the current session.
    Importing,
    /// Transient: marked for removal; not written on save.
    Removed,
}

impl ResourceState {
    /// True for states that are meaningful across editor restarts.
    #[must_use]
    pub fn is_durable(self) -> bool {
        matches!(
            self,
            Self::Discovered
                | Self::Ready
                | Self::ImportFailed
                | Self::Stale
                | Self::Missing
                | Self::Orphaned
                | Self::Invalid
        )
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Discovered => "discovered",
            Self::Ready => "ready",
            Self::ImportFailed => "import_failed",
            Self::Stale => "stale",
            Self::Missing => "missing",
            Self::Orphaned => "orphaned",
            Self::Invalid => "invalid",
            Self::ImportQueued => "import_queued",
            Self::Importing => "importing",
            Self::Removed => "removed",
        }
    }

    fn parse(value: &str) -> Result<Self, ResourceDbError> {
        match value {
            "discovered" => Ok(Self::Discovered),
            "ready" => Ok(Self::Ready),
            "import_failed" => Ok(Self::ImportFailed),
            "stale" => Ok(Self::Stale),
            "missing" => Ok(Self::Missing),
            "orphaned" => Ok(Self::Orphaned),
            "invalid" => Ok(Self::Invalid),
            "import_queued" => Ok(Self::ImportQueued),
            "importing" => Ok(Self::Importing),
            "removed" => Ok(Self::Removed),
            _ => Err(ResourceDbError::InvalidStatus(value.to_owned())),
        }
    }

    /// The durable state to persist for this state, or `None` when the record
    /// should be dropped entirely (`Removed`).
    fn durable_fallback(self) -> Option<Self> {
        match self {
            Self::Discovered
            | Self::Ready
            | Self::ImportFailed
            | Self::Stale
            | Self::Missing
            | Self::Orphaned
            | Self::Invalid => Some(self),
            Self::ImportQueued | Self::Importing => Some(Self::Discovered),
            Self::Removed => None,
        }
    }
}

/// One file discovered during a scan, with the mtime needed for change detection.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DiskAsset {
    pub path: PathBuf,
    /// Source file mtime in unix nanoseconds.
    pub modified: u64,
}

/// One source asset and the metadata needed by an importer/editor.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AssetRecord {
    pub id: AssetId,
    pub source_path: PathBuf,
    pub kind: ResourceKind,
    pub status: ResourceState,
    pub importer_version: String,
    pub cache_path: PathBuf,
    /// Content fingerprint of the last successful import (empty until imported).
    pub content_hash: String,
    /// Content fingerprint of the artifact produced by the last successful import
    /// (empty until imported). This is the *product* hash: two sources with the same
    /// content can still produce different products when import settings change.
    pub product_hash: String,
    /// Fingerprint of the import-settings snapshot used by the last successful import.
    pub import_settings_hash: String,
    /// Import target/platform of the last successful import (`native`, `web`, `wechat`).
    pub platform: String,
    /// True when the asset is `Invalid` for a reason of its **own** (an unresolvable
    /// reference written in its source), not merely because a dependency is broken.
    /// Dependency propagation must not revoke this state.
    pub self_invalid: bool,
    /// Source file mtime in unix nanoseconds when it was last seen.
    pub last_modified: u64,
    /// Unix seconds of the last successful import.
    pub last_success: u64,
    /// Unix seconds of the last failed import.
    pub last_error_at: u64,
    pub dependencies: Vec<AssetId>,
    pub error: Option<String>,
}

/// Persistent project resource database.
pub struct ResourceDatabase {
    root: PathBuf,
    db_path: PathBuf,
    records: HashMap<AssetId, AssetRecord>,
    by_path: HashMap<PathBuf, AssetId>,
}

enum SchemaVersion {
    V2,
    V3,
    V4,
}

/// 原子保存用的临时文件名：**每个写入者唯一**。
///
/// 为什么不能用固定的 `resources.tmp`：保存是「写临时文件 → rename 覆盖正式文件」，
/// 两个写入者（例如编辑器导入后台线程 + `game/editor --check`，或并行跑的测试）同时保存
/// 同一份数据库时，先完成的那个 rename 会把临时文件**取走**，另一个的 rename 立刻以
/// 「系统找不到指定的文件（os error 2）」失败——表现为随机失败，与数据本身无关。
/// 唯一名让两个写入者各写各的临时文件，最后一个 rename 胜出（内容等价，都是完整快照）。
fn unique_temp_path(db_path: &Path) -> PathBuf {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let sequence = COUNTER.fetch_add(1, Ordering::Relaxed);
    let token = format!("tmp-{}-{}", std::process::id(), sequence);
    db_path.with_extension(token)
}

impl ResourceDatabase {
    /// Opens an existing database or creates an empty one under `root/.cache`.
    pub fn open(root: impl AsRef<Path>) -> Result<Self, ResourceDbError> {
        let root = root.as_ref().to_path_buf();
        let db_path = root
            .join(rustlua_infra::PROJECT_WORK_DIR)
            .join("resources.db");
        let mut db = Self {
            root,
            db_path,
            records: HashMap::new(),
            by_path: HashMap::new(),
        };
        if db.db_path.exists() {
            db.load()?;
        }
        Ok(db)
    }

    /// Opens a database, quarantining a corrupt file (renamed `.corrupt-<ts>`)
    /// and returning an empty database instead of failing.
    pub fn open_recoverable(root: impl AsRef<Path>) -> Result<Self, ResourceDbError> {
        let root = root.as_ref().to_path_buf();
        let db_path = root
            .join(rustlua_infra::PROJECT_WORK_DIR)
            .join("resources.db");
        match Self::open(&root) {
            Ok(db) => Ok(db),
            Err(_) if db_path.is_file() => {
                let ts = unix_seconds();
                let quarantine = db_path.with_extension(format!("corrupt-{ts}"));
                fs::rename(&db_path, &quarantine)?;
                Self::open(&root)
            }
            Err(error) => Err(error),
        }
    }

    /// Registers a source, preserving its ID when the same path is seen again
    /// while refreshing the recorded kind and importer version.
    pub fn register(
        &mut self,
        source: impl AsRef<Path>,
        kind: ResourceKind,
        importer_version: &str,
    ) -> Result<AssetId, ResourceDbError> {
        let path = self.normalize(source)?;
        if let Some(id) = self.by_path.get(&path).copied() {
            let record = self
                .records
                .get_mut(&id)
                .expect("path index and records stay in sync");
            record.kind = kind;
            record.importer_version = importer_version.to_owned();
            return Ok(id);
        }
        let id = AssetId::from_seed(&format!("{}:{importer_version}", path.display()));
        let record = AssetRecord {
            id,
            source_path: path.clone(),
            kind,
            status: ResourceState::Discovered,
            importer_version: importer_version.to_owned(),
            cache_path: PathBuf::from(rustlua_infra::PROJECT_WORK_DIR)
                .join("cache")
                .join(id.to_string()),
            content_hash: String::new(),
            product_hash: String::new(),
            import_settings_hash: String::new(),
            platform: String::new(),
            self_invalid: false,
            last_modified: 0,
            last_success: 0,
            last_error_at: 0,
            dependencies: Vec::new(),
            error: None,
        };
        self.by_path.insert(path, id);
        self.records.insert(id, record);
        Ok(id)
    }

    /// Records a successful import: status becomes `Ready` and the content
    /// fingerprint and cache artifact are stored.
    ///
    /// This is the compatibility entry point that only knows the source fingerprint;
    /// new callers should use [`Self::mark_imported`] so the product hash, import-settings
    /// fingerprint and platform are persisted as part of the same identity.
    pub fn mark_ready(
        &mut self,
        id: AssetId,
        cache_path: impl Into<PathBuf>,
        content_hash: impl Into<String>,
    ) -> Result<(), ResourceDbError> {
        self.mark_imported(
            id,
            cache_path,
            content_hash,
            String::new(),
            String::new(),
            String::new(),
        )
    }

    /// Records a successful import together with the full identity snapshot:
    /// source fingerprint, product fingerprint, import-settings fingerprint and
    /// the import target/platform.
    pub fn mark_imported(
        &mut self,
        id: AssetId,
        cache_path: impl Into<PathBuf>,
        content_hash: impl Into<String>,
        product_hash: impl Into<String>,
        import_settings_hash: impl Into<String>,
        platform: impl Into<String>,
    ) -> Result<(), ResourceDbError> {
        let record = self
            .records
            .get_mut(&id)
            .ok_or(ResourceDbError::NotFound(id))?;
        record.status = ResourceState::Ready;
        record.cache_path = cache_path.into();
        record.content_hash = content_hash.into();
        record.product_hash = product_hash.into();
        record.import_settings_hash = import_settings_hash.into();
        record.platform = platform.into();
        record.self_invalid = false;
        record.error = None;
        record.last_success = unix_seconds();
        Ok(())
    }

    /// Records a failed import: status becomes `ImportFailed` with the error.
    pub fn mark_failed(
        &mut self,
        id: AssetId,
        error: impl Into<String>,
    ) -> Result<(), ResourceDbError> {
        let record = self
            .records
            .get_mut(&id)
            .ok_or(ResourceDbError::NotFound(id))?;
        record.status = ResourceState::ImportFailed;
        record.self_invalid = false;
        record.error = Some(error.into());
        record.last_error_at = unix_seconds();
        Ok(())
    }

    /// Marks an asset `Invalid` with a readable reason (e.g. an unresolvable
    /// reference). Unlike `mark_failed`, this does not claim the source itself
    /// failed to import.
    pub fn mark_invalid(
        &mut self,
        id: AssetId,
        error: impl Into<String>,
    ) -> Result<(), ResourceDbError> {
        let record = self
            .records
            .get_mut(&id)
            .ok_or(ResourceDbError::NotFound(id))?;
        record.status = ResourceState::Invalid;
        record.self_invalid = true;
        record.error = Some(error.into());
        record.last_error_at = unix_seconds();
        Ok(())
    }

    /// Clears the "invalid for its own reasons" flag on every record.
    ///
    /// Called before re-applying unresolved-reference diagnostics: a reference that
    /// was broken last scan but fixed this scan must return to a consumable state.
    /// Returns how many records were actually cleared.
    pub fn clear_self_invalid(&mut self) -> usize {
        let mut cleared = 0;
        for record in self.records.values_mut() {
            if record.self_invalid {
                record.self_invalid = false;
                cleared += 1;
            }
        }
        cleared
    }

    /// Reconciles recorded assets against a fresh scan. New paths are handled by
    /// `register`; this transitions existing records based on disk state:
    /// changed sources become `Stale`, deleted files `Missing`, and files that
    /// moved outside the scanned roots `Orphaned`. Restored files go back to
    /// `Ready` (or `Discovered` if they never imported successfully).
    pub fn reconcile(&mut self, scan: &[DiskAsset], scan_roots: &[PathBuf]) {
        let mut scanned = HashMap::with_capacity(scan.len());
        for asset in scan {
            // 与 register 的 normalize 一致：路径统一为正斜杠再比较。
            let normalized = PathBuf::from(asset.path.to_string_lossy().replace('\\', "/"));
            scanned.insert(normalized, asset.modified);
        }
        let roots: Vec<PathBuf> = scan_roots
            .iter()
            .map(|root| PathBuf::from(root.to_string_lossy().replace('\\', "/")))
            .collect();
        for asset in scan {
            let normalized = PathBuf::from(asset.path.to_string_lossy().replace('\\', "/"));
            let Some(&id) = self.by_path.get(&normalized) else {
                continue;
            };
            let record = self
                .records
                .get_mut(&id)
                .expect("path index and records stay in sync");
            let changed = record.last_modified != 0 && record.last_modified != asset.modified;
            match record.status {
                ResourceState::Missing | ResourceState::Orphaned => {
                    record.status = if changed {
                        ResourceState::Stale
                    } else if record.content_hash.is_empty() {
                        ResourceState::Discovered
                    } else {
                        ResourceState::Ready
                    };
                    // 物理态变化后引用要重新解析，旧的"自身无效"不能继续钉住。
                    record.self_invalid = false;
                }
                ResourceState::Ready
                | ResourceState::Stale
                | ResourceState::ImportFailed
                | ResourceState::Invalid
                    if changed =>
                {
                    // Invalid 的源内容变化时物理态优先：转 Stale 重导，传播会重算依赖。
                    record.status = ResourceState::Stale;
                    record.self_invalid = false;
                }
                _ => {}
            }
            record.last_modified = asset.modified;
        }
        for record in self.records.values_mut() {
            if scanned.contains_key(&record.source_path) || record.status == ResourceState::Missing
            {
                continue;
            }
            let inside_root = roots
                .iter()
                .any(|root| record.source_path.starts_with(root));
            record.status = if inside_root {
                ResourceState::Missing
            } else {
                ResourceState::Orphaned
            };
        }
    }

    /// Replaces dependency edges for an asset.
    pub fn set_dependencies(
        &mut self,
        id: AssetId,
        dependencies: Vec<AssetId>,
    ) -> Result<(), ResourceDbError> {
        let record = self
            .records
            .get_mut(&id)
            .ok_or(ResourceDbError::NotFound(id))?;
        record.dependencies = dependencies;
        Ok(())
    }

    /// All assets that directly depend on `id` (linear scan; the graph is small).
    pub fn consumers_of(&self, id: AssetId) -> Vec<AssetId> {
        self.records
            .values()
            .filter(|record| record.dependencies.contains(&id))
            .map(|record| record.id)
            .collect()
    }

    /// Propagates dependency invalidation after a reconcile or import batch.
    ///
    /// The caller guarantees statuses already reflect the latest physical state
    /// (reconcile or `run_import_batch` with `mark_ready`/`mark_failed`), so the
    /// snapshot the pure `dependency::propagate` sees is the physical truth.
    pub fn propagate_invalidation(&mut self) {
        let outcome = crate::dependency::propagate(&self.records);
        for (id, (state, error)) in outcome {
            if let Some(record) = self.records.get_mut(&id) {
                record.status = state;
                record.error = error;
            }
        }
    }

    /// Moves/renames a source while preserving its UUID and references.
    pub fn move_resource(
        &mut self,
        old: impl AsRef<Path>,
        new: impl AsRef<Path>,
    ) -> Result<AssetId, ResourceDbError> {
        let old = self.normalize(old)?;
        let new = self.normalize(new)?;
        let id = self
            .by_path
            .remove(&old)
            .ok_or_else(|| ResourceDbError::PathNotFound(old.clone()))?;
        if self.by_path.contains_key(&new) {
            self.by_path.insert(old, id);
            return Err(ResourceDbError::PathAlreadyRegistered(new));
        }
        self.records
            .get_mut(&id)
            .expect("path index and records stay in sync")
            .source_path = new.clone();
        self.by_path.insert(new.clone(), id);
        self.append_migration("move", id, &old, Some(&new));
        Ok(id)
    }

    /// Removes an asset and returns assets that still depend on it.
    pub fn remove(&mut self, source: impl AsRef<Path>) -> Result<Vec<AssetId>, ResourceDbError> {
        let path = self.normalize(source)?;
        let id = self
            .by_path
            .remove(&path)
            .ok_or_else(|| ResourceDbError::PathNotFound(path.clone()))?;
        self.records.remove(&id);
        self.append_migration("delete", id, &path, None);
        Ok(self
            .records
            .values()
            .filter(|r| r.dependencies.contains(&id))
            .map(|r| r.id)
            .collect())
    }

    /// 改名/移动/删除的可复核迁移日志（`.cache/migrations.log`）。
    ///
    /// 任务契约允许两种做法之一："同步所有引用"或"提供明确迁移记录"。编辑器走前者
    /// （改写场景/预制体引用），但在编辑器之外发生的移动（`git mv`、资源管理器拖动、
    /// 脚本批处理）没有任何地方留下痕迹。这份日志就是那条痕迹：每行
    /// `<unix 秒>\t<move|delete>\t<asset id>\t<旧路径>\t<新路径>`，只追加不改写。
    pub fn migration_log_path(&self) -> PathBuf {
        self.root
            .join(rustlua_infra::PROJECT_WORK_DIR)
            .join("migrations.log")
    }

    /// 读回迁移日志原文（不存在 = 空串）。供证据脚本与测试复核。
    pub fn migration_log(&self) -> Result<String, ResourceDbError> {
        let path = self.migration_log_path();
        if !path.is_file() {
            return Ok(String::new());
        }
        Ok(fs::read_to_string(path)?)
    }

    fn append_migration(&self, op: &str, id: AssetId, from: &Path, to: Option<&Path>) {
        use std::io::Write;
        let path = self.migration_log_path();
        if let Some(parent) = path.parent()
            && fs::create_dir_all(parent).is_err()
        {
            return;
        }
        let line = format!(
            "{}\t{}\t{}\t{}\t{}\n",
            unix_seconds(),
            op,
            id,
            escape(&from.to_string_lossy()),
            escape(
                &to.map(|p| p.to_string_lossy().to_string())
                    .unwrap_or_default()
            )
        );
        match fs::OpenOptions::new().create(true).append(true).open(&path) {
            Ok(mut file) => {
                if let Err(error) = file.write_all(line.as_bytes()) {
                    tracing::warn!("写迁移日志失败 {}: {error}", path.display());
                }
            }
            Err(error) => tracing::warn!("打开迁移日志失败 {}: {error}", path.display()),
        }
    }

    /// 是否存在"上次导入过、这次不在盘上、且带内容指纹"的候选（外部移动认领用）。
    ///
    /// 扫描器只有在存在候选时才去读新文件的字节算指纹——正常工程零额外 IO。
    pub fn has_move_candidates(&self) -> bool {
        self.records.values().any(|record| {
            matches!(
                record.status,
                ResourceState::Missing | ResourceState::Orphaned
            ) && !record.content_hash.is_empty()
        })
    }

    /// 盘上移动（编辑器之外）的内容认领：新路径与某条 `Missing/Orphaned` 记录
    /// **kind 相同且源内容 hash 相同**时，保留原 `AssetId`、把路径搬过去并记迁移日志。
    ///
    /// 为什么必须做：`reconcile` 只按路径匹配，盘上改名会被当成"删旧 + 建新"——
    /// 旧记录 `Missing`、消费者 `Invalid`，新文件拿一个新 ID，场景里的引用永久断链。
    /// 这会直接违反阶段 1 的"重命名、移动必须同步引用或留下迁移记录"。
    ///
    /// 同内容多候选（复制粘贴出来的两份）不猜：歧义时不认领，返回 `None` 并告警，
    /// 让正常的"删旧建新"路径继续走——猜错会把两份不同的资源合成一个身份。
    pub fn adopt_moved_source(
        &mut self,
        new_source: impl AsRef<Path>,
        kind: ResourceKind,
        content_hash: &str,
    ) -> Result<Option<AssetId>, ResourceDbError> {
        if content_hash.is_empty() {
            return Ok(None);
        }
        let new_path = self.normalize(new_source)?;
        // 先找候选：没有唯一命中就**什么都不改**（包括新路径上的占位记录）。
        let candidates: Vec<(AssetId, PathBuf)> = self
            .records
            .values()
            .filter(|record| {
                matches!(
                    record.status,
                    ResourceState::Missing | ResourceState::Orphaned
                ) && record.kind == kind
                    && record.content_hash == content_hash
            })
            .map(|record| (record.id, record.source_path.clone()))
            .collect();
        let (id, old_path) = match candidates.as_slice() {
            [(id, old_path)] => (*id, old_path.clone()),
            [] => return Ok(None),
            _ => {
                tracing::warn!(
                    path = %new_path.display(),
                    candidates = candidates.len(),
                    "内容相同的缺失记录不止一条：拒绝猜测身份，按删旧建新处理"
                );
                return Ok(None);
            }
        };
        if let Some(placeholder) = self.by_path.get(&new_path).copied() {
            // 扫描器先注册新路径、再按内容认领：新路径上通常有一个刚建的占位记录。
            // 只有当它是"从未导入、无产物、无依赖、也无人依赖"的空白记录时才允许合并，
            // 否则宁可放弃认领也不能把两份真实资源合成一个身份。
            let removable = self.records.get(&placeholder).is_some_and(|record| {
                record.status == ResourceState::Discovered
                    && record.content_hash.is_empty()
                    && record.product_hash.is_empty()
                    && record.dependencies.is_empty()
                    && self.consumers_of(placeholder).is_empty()
            });
            if !removable {
                return Ok(None);
            }
            self.by_path.remove(&new_path);
            self.records.remove(&placeholder);
        }
        self.move_resource(&old_path, &new_path)?;
        let record = self
            .records
            .get_mut(&id)
            .expect("adopted record must still exist");
        // 产物按 AssetId 命名，内容没变时缓存仍有效；产物文件不在盘上则退回待导入。
        record.status = if self.root.join(&record.cache_path).is_file() {
            ResourceState::Ready
        } else {
            ResourceState::Discovered
        };
        record.self_invalid = false;
        record.error = None;
        Ok(Some(id))
    }

    pub fn get(&self, id: AssetId) -> Option<&AssetRecord> {
        self.records.get(&id)
    }
    /// Iterates over every record (extractor/reporting/propagation traversal).
    pub fn iter(&self) -> impl Iterator<Item = &AssetRecord> {
        self.records.values()
    }
    pub fn find_by_path(
        &self,
        source: impl AsRef<Path>,
    ) -> Result<Option<&AssetRecord>, ResourceDbError> {
        let path = self.normalize(source)?;
        Ok(self.by_path.get(&path).and_then(|id| self.records.get(id)))
    }
    /// Case-insensitive path lookup, used as a Windows fallback when a reference's
    /// spelling differs in case from the on-disk path.
    pub fn find_by_path_ci(&self, source: impl AsRef<Path>) -> Option<AssetId> {
        let normalized = self
            .normalize(source)
            .ok()
            .map(|path| path.to_string_lossy().to_ascii_lowercase())?;
        self.by_path
            .iter()
            .find(|(path, _)| path.to_string_lossy().to_ascii_lowercase() == normalized)
            .map(|(_, id)| *id)
    }
    pub fn len(&self) -> usize {
        self.records.len()
    }
    pub fn is_empty(&self) -> bool {
        self.records.is_empty()
    }

    /// Atomically replaces the database file, so failed imports cannot corrupt it.
    /// Transient states fall back: `Removed` records are dropped.
    pub fn save(&self) -> Result<(), ResourceDbError> {
        if let Some(parent) = self.db_path.parent() {
            fs::create_dir_all(parent)?;
        }
        let temp = unique_temp_path(&self.db_path);
        let mut output = String::from("# rustlua-resource-db-v4\n");
        let mut records: Vec<_> = self.records.values().collect();
        records.sort_by_key(|r| r.id.to_string());
        for r in records {
            let Some(status) = r.status.durable_fallback() else {
                continue;
            };
            output.push_str(&format!(
                "{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\n",
                r.id,
                escape(&r.source_path.to_string_lossy()),
                r.kind.token(),
                status.as_str(),
                escape(&r.importer_version),
                escape(&r.cache_path.to_string_lossy()),
                escape(&r.content_hash),
                r.last_modified,
                r.last_success,
                r.last_error_at,
                r.dependencies
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join(","),
                escape(r.error.as_deref().unwrap_or("")),
                escape(&r.product_hash),
                escape(&r.import_settings_hash),
                escape(&r.platform),
                u8::from(r.self_invalid)
            ));
        }
        // 写临时文件 + rename 才是原子保存；失败时把临时文件收掉，避免留下垃圾。
        if let Err(error) = fs::write(&temp, output) {
            let _ = fs::remove_file(&temp);
            return Err(error.into());
        }
        if let Err(error) = fs::rename(&temp, &self.db_path) {
            let _ = fs::remove_file(&temp);
            return Err(error.into());
        }
        Ok(())
    }

    fn normalize(&self, path: impl AsRef<Path>) -> Result<PathBuf, ResourceDbError> {
        let path = path.as_ref();
        let relative = path.strip_prefix(&self.root).unwrap_or(path);
        let normalized = relative.to_string_lossy().replace('\\', "/");
        if normalized.is_empty() || normalized == "." || normalized.starts_with("../") {
            return Err(ResourceDbError::InvalidPath(path.display().to_string()));
        }
        Ok(PathBuf::from(normalized))
    }

    fn load(&mut self) -> Result<(), ResourceDbError> {
        let text = fs::read_to_string(&self.db_path)?;
        match header_version(&text)? {
            SchemaVersion::V2 => self.load_fields(&text, 12, SchemaVersion::V2)?,
            SchemaVersion::V3 => self.load_fields(&text, 15, SchemaVersion::V3)?,
            SchemaVersion::V4 => self.load_fields(&text, 16, SchemaVersion::V4)?,
        }
        Ok(())
    }

    /// Reads a database of `expected_fields` columns per record.
    ///
    /// v2 rows are upgraded in memory to the full identity (empty product/settings/platform);
    /// the next save writes v3. A v2 file is therefore readable but never ambiguous:
    /// "unknown identity" is an empty string, not a guessed value.
    fn load_fields(
        &mut self,
        text: &str,
        expected_fields: usize,
        version: SchemaVersion,
    ) -> Result<(), ResourceDbError> {
        for (line_no, line) in text.lines().enumerate() {
            if line.starts_with('#') || line.trim().is_empty() {
                continue;
            }
            let fields: Vec<_> = line.split('\t').collect();
            if fields.len() != expected_fields {
                return Err(ResourceDbError::Malformed { line: line_no + 1 });
            }
            let id = fields[0].parse()?;
            let path = PathBuf::from(unescape(fields[1])?);
            let kind = ResourceKind::parse(fields[2])
                .ok_or_else(|| ResourceDbError::InvalidKind(fields[2].to_owned()))?;
            let status = ResourceState::parse(fields[3])?;
            let field = |index: usize| {
                fields[index]
                    .parse()
                    .map_err(|_| ResourceDbError::Malformed { line: line_no + 1 })
            };
            let record = AssetRecord {
                id,
                source_path: path.clone(),
                kind,
                status,
                importer_version: unescape(fields[4])?,
                cache_path: PathBuf::from(unescape(fields[5])?),
                content_hash: unescape(fields[6])?,
                last_modified: field(7)?,
                last_success: field(8)?,
                last_error_at: field(9)?,
                dependencies: parse_dependencies(fields[10])?,
                error: {
                    let e = unescape(fields[11])?;
                    (!e.is_empty()).then_some(e)
                },
                product_hash: match version {
                    SchemaVersion::V2 => String::new(),
                    SchemaVersion::V3 | SchemaVersion::V4 => unescape(fields[12])?,
                },
                import_settings_hash: match version {
                    SchemaVersion::V2 => String::new(),
                    SchemaVersion::V3 | SchemaVersion::V4 => unescape(fields[13])?,
                },
                platform: match version {
                    SchemaVersion::V2 => String::new(),
                    SchemaVersion::V3 | SchemaVersion::V4 => unescape(fields[14])?,
                },
                self_invalid: match version {
                    SchemaVersion::V2 | SchemaVersion::V3 => false,
                    SchemaVersion::V4 => fields[15] == "1",
                },
            };
            self.by_path.insert(path, id);
            self.records.insert(id, record);
        }
        Ok(())
    }
}

fn header_version(text: &str) -> Result<SchemaVersion, ResourceDbError> {
    if let Some(header) = text.lines().find(|line| line.starts_with('#')) {
        return match header {
            "# rustlua-resource-db-v2" => Ok(SchemaVersion::V2),
            "# rustlua-resource-db-v3" => Ok(SchemaVersion::V3),
            "# rustlua-resource-db-v4" => Ok(SchemaVersion::V4),
            other => Err(ResourceDbError::UnsupportedSchemaVersion(
                other.trim().to_owned(),
            )),
        };
    }
    if text.trim().is_empty() {
        // An empty file is treated as an empty database.
        return Ok(SchemaVersion::V4);
    }
    Err(ResourceDbError::Malformed { line: 1 })
}

fn parse_dependencies(value: &str) -> Result<Vec<AssetId>, ResourceDbError> {
    if value.is_empty() {
        return Ok(Vec::new());
    }
    value
        .split(',')
        .map(|item| item.parse::<AssetId>().map_err(ResourceDbError::from))
        .collect()
}

fn unix_seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0)
}

fn escape(value: &str) -> String {
    value
        .replace('\\', "\\\\")
        .replace('\t', "\\t")
        .replace('\n', "\\n")
}
fn unescape(value: &str) -> Result<String, ResourceDbError> {
    let mut out = String::new();
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('\\') => out.push('\\'),
            Some('t') => out.push('\t'),
            Some('n') => out.push('\n'),
            _ => return Err(ResourceDbError::InvalidEscape(value.to_owned())),
        }
    }
    Ok(out)
}

#[derive(Debug, thiserror::Error)]
pub enum ResourceDbError {
    #[error("resource database I/O failed: {0}")]
    Io(#[from] std::io::Error),
    #[error("invalid asset UUID: {0}")]
    InvalidId(String),
    #[error("invalid resource state: {0}")]
    InvalidStatus(String),
    #[error("invalid resource kind: {0}")]
    InvalidKind(String),
    #[error("invalid escaped field: {0}")]
    InvalidEscape(String),
    #[error("unsupported resource database schema: {0}")]
    UnsupportedSchemaVersion(String),
    #[error("malformed resource database line {line}")]
    Malformed { line: usize },
    #[error("invalid project-relative asset path: {0}")]
    InvalidPath(String),
    #[error("asset not found: {0}")]
    NotFound(AssetId),
    #[error("asset path not found: {}", .0.display())]
    PathNotFound(PathBuf),
    #[error("asset path already registered: {}", .0.display())]
    PathAlreadyRegistered(PathBuf),
}

/// `AssetId` 的解析错误来自 `rustlua-infra`（值类型下沉），这里并回本模块的错误枚举：
/// 调用点看到的仍然是 `ResourceDbError`，`?` 的用法不变。
impl From<AssetIdParseError> for ResourceDbError {
    fn from(error: AssetIdParseError) -> Self {
        Self::InvalidId(error.0)
    }
}

#[cfg(test)]
impl ResourceDatabase {
    pub(crate) fn get_mut_for_test(&mut self, id: AssetId) -> &mut AssetRecord {
        self.records.get_mut(&id).expect("record exists")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("rustlua-resource-db-{name}-{}", std::process::id()))
    }

    #[test]
    fn id_round_trips() {
        let id = AssetId::from_seed("hero.png");
        assert_eq!(id, id.to_string().parse().unwrap());
        assert_eq!(id.to_string().len(), 36);
    }

    #[test]
    fn move_preserves_identity_and_remove_reports_dependents() {
        let root = temp("move");
        let mut db = ResourceDatabase::open(&root).unwrap();
        let a = db
            .register("hero.png", ResourceKind::Texture, "texture-1")
            .unwrap();
        let b = db
            .register("scene.ron", ResourceKind::Scene, "scene-1")
            .unwrap();
        db.set_dependencies(b, vec![a]).unwrap();
        assert_eq!(db.move_resource("hero.png", "player.png").unwrap(), a);
        assert_eq!(db.find_by_path("player.png").unwrap().unwrap().id, a);
        assert_eq!(db.remove("player.png").unwrap(), vec![b]);
        let _ = fs::remove_dir_all(root);
    }

    /// 两个写入者同时保存同一份数据库必须**都成功**。
    ///
    /// 复现的是真实随机失败：临时文件用固定名 `resources.tmp` 时，先完成的 rename 会把临时
    /// 文件取走，后一个 rename 立即以「系统找不到指定的文件（os error 2）」失败。编辑器里
    /// 「导入项目」后台线程 + `--check` 扫描同一工程就会撞上，表现为偶发的资源扫描失败。
    #[test]
    fn concurrent_saves_on_the_same_database_both_succeed() {
        let root = temp("concurrent-save");
        let mut first = ResourceDatabase::open(&root).unwrap();
        let mut second = ResourceDatabase::open(&root).unwrap();
        first
            .register("hero.png", ResourceKind::Texture, "texture-1")
            .unwrap();
        second
            .register("hero.png", ResourceKind::Texture, "texture-1")
            .unwrap();
        // 每个写入者各自的临时文件名必须唯一（这也是修复点本身）。
        let db_path = root
            .join(rustlua_infra::PROJECT_WORK_DIR)
            .join("resources.db");
        assert_ne!(unique_temp_path(&db_path), unique_temp_path(&db_path));

        let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
        let mut handles = Vec::new();
        for db in [first, second] {
            let barrier = std::sync::Arc::clone(&barrier);
            handles.push(std::thread::spawn(move || {
                barrier.wait();
                db.save()
            }));
        }
        for handle in handles {
            let outcome = handle.join().expect("保存线程不应 panic");
            assert!(outcome.is_ok(), "并发保存必须都成功，实际：{outcome:?}");
        }
        // 落盘结果仍然是一份可读的完整快照，且没有残留临时文件。
        let reloaded = ResourceDatabase::open(&root).unwrap();
        assert_eq!(reloaded.len(), 1);
        let leftovers: Vec<_> = fs::read_dir(db_path.parent().unwrap())
            .unwrap()
            .filter_map(Result::ok)
            .map(|entry| entry.file_name().to_string_lossy().to_string())
            .filter(|name| name.contains("tmp"))
            .collect();
        assert!(leftovers.is_empty(), "残留临时文件：{leftovers:?}");
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn persistence_keeps_failed_state_and_metadata() {
        let root = temp("persist");
        let mut db = ResourceDatabase::open(&root).unwrap();
        let id = db
            .register("bad.png", ResourceKind::Texture, "texture-1")
            .unwrap();
        db.mark_failed(id, "decode error").unwrap();
        db.save().unwrap();
        let db = ResourceDatabase::open(&root).unwrap();
        let record = db.get(id).unwrap();
        assert_eq!(record.status, ResourceState::ImportFailed);
        assert_eq!(record.error.as_deref(), Some("decode error"));
        assert!(record.last_error_at > 0);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn duplicate_registration_is_idempotent() {
        let root = temp("duplicate");
        let mut db = ResourceDatabase::open(&root).unwrap();
        assert_eq!(
            db.register("hero.png", ResourceKind::Texture, "texture-1")
                .unwrap(),
            db.register("hero.png", ResourceKind::Texture, "texture-1")
                .unwrap()
        );
        assert_eq!(db.len(), 1);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn duplicate_registration_refreshes_kind_and_version() {
        let root = temp("refresh-version");
        let mut db = ResourceDatabase::open(&root).unwrap();
        let id = db
            .register("hero.png", ResourceKind::Texture, "texture-1")
            .unwrap();
        db.mark_ready(id, ".cache/cache/hero", "hash").unwrap();
        let again = db
            .register("hero.png", ResourceKind::Model, "model-2")
            .unwrap();
        assert_eq!(again, id);
        let record = db.get(id).unwrap();
        assert_eq!(record.kind, ResourceKind::Model);
        assert_eq!(record.importer_version, "model-2");
        // Re-registration never downgrades an imported asset's state.
        assert_eq!(record.status, ResourceState::Ready);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn mark_ready_records_hash_and_clears_error() {
        let root = temp("ready");
        let mut db = ResourceDatabase::open(&root).unwrap();
        let id = db
            .register("ok.png", ResourceKind::Texture, "texture-1")
            .unwrap();
        db.mark_failed(id, "boom").unwrap();
        db.mark_ready(id, ".cache/cache/ok", "aabb").unwrap();
        let record = db.get(id).unwrap();
        assert_eq!(record.status, ResourceState::Ready);
        assert_eq!(record.content_hash, "aabb");
        assert!(record.error.is_none());
        assert!(record.last_success > 0);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn transient_states_fall_back_on_save() {
        let root = temp("transient");
        let mut db = ResourceDatabase::open(&root).unwrap();
        let queued = db
            .register("q.png", ResourceKind::Texture, "texture-1")
            .unwrap();
        let importing = db
            .register("i.png", ResourceKind::Texture, "texture-1")
            .unwrap();
        let removed = db
            .register("r.png", ResourceKind::Texture, "texture-1")
            .unwrap();
        db.get_mut_for_test(queued).status = ResourceState::ImportQueued;
        db.get_mut_for_test(importing).status = ResourceState::Importing;
        db.get_mut_for_test(removed).status = ResourceState::Removed;
        db.save().unwrap();
        let db = ResourceDatabase::open(&root).unwrap();
        assert_eq!(db.get(queued).unwrap().status, ResourceState::Discovered);
        assert_eq!(db.get(importing).unwrap().status, ResourceState::Discovered);
        assert!(
            db.get(removed).is_none(),
            "Removed records are dropped on save"
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn rejects_v1_database() {
        let root = temp("v1-reject");
        let db_path = root
            .join(rustlua_infra::PROJECT_WORK_DIR)
            .join("resources.db");
        fs::create_dir_all(db_path.parent().unwrap()).unwrap();
        let id = AssetId::from_seed("assets/hero.png:texture-1");
        fs::write(
            &db_path,
            format!(
                "# rustlua-resource-db-v1\n{id}\tassets/hero.png\timported\ttexture-1\t.cache/cache/{id}\t\t\n"
            ),
        )
        .unwrap();
        assert!(matches!(
            ResourceDatabase::open(&root),
            Err(ResourceDbError::UnsupportedSchemaVersion(_))
        ));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn open_recoverable_quarantines_corrupt_database() {
        let root = temp("recover");
        let db_path = root
            .join(rustlua_infra::PROJECT_WORK_DIR)
            .join("resources.db");
        fs::create_dir_all(db_path.parent().unwrap()).unwrap();
        fs::write(
            &db_path,
            "# rustlua-resource-db-v2\nnot-a-valid-line-without-tabs",
        )
        .unwrap();
        assert!(ResourceDatabase::open(&root).is_err());
        let db = ResourceDatabase::open_recoverable(&root).unwrap();
        assert!(db.is_empty());
        let quarantine = fs::read_dir(db_path.parent().unwrap())
            .unwrap()
            .filter_map(|entry| entry.ok())
            .any(|entry| entry.file_name().to_string_lossy().contains("corrupt-"));
        assert!(quarantine, "corrupt database is quarantined");
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn reconcile_tracks_add_change_delete_and_restore() {
        let root = temp("reconcile");
        let mut db = ResourceDatabase::open(&root).unwrap();
        let id = db
            .register("assets/hero.png", ResourceKind::Texture, "texture-1")
            .unwrap();
        db.reconcile(
            &[DiskAsset {
                path: "assets/hero.png".into(),
                modified: 100,
            }],
            &[PathBuf::from("assets")],
        );
        assert_eq!(db.get(id).unwrap().status, ResourceState::Discovered);
        assert_eq!(db.get(id).unwrap().last_modified, 100);
        db.mark_ready(id, ".cache/cache/hero", "h1").unwrap();
        // 无变化扫描：保持 Ready。
        db.reconcile(
            &[DiskAsset {
                path: "assets/hero.png".into(),
                modified: 100,
            }],
            &[PathBuf::from("assets")],
        );
        assert_eq!(db.get(id).unwrap().status, ResourceState::Ready);
        // 文件修改：Stale。
        db.reconcile(
            &[DiskAsset {
                path: "assets/hero.png".into(),
                modified: 200,
            }],
            &[PathBuf::from("assets")],
        );
        assert_eq!(db.get(id).unwrap().status, ResourceState::Stale);
        // 文件删除：Missing。
        db.reconcile(&[], &[PathBuf::from("assets")]);
        assert_eq!(db.get(id).unwrap().status, ResourceState::Missing);
        // 文件恢复（mtime 与删除前一致）：Ready。
        db.reconcile(
            &[DiskAsset {
                path: "assets/hero.png".into(),
                modified: 200,
            }],
            &[PathBuf::from("assets")],
        );
        assert_eq!(db.get(id).unwrap().status, ResourceState::Ready);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn reconcile_marks_out_of_scope_as_orphaned() {
        let root = temp("orphan");
        let mut db = ResourceDatabase::open(&root).unwrap();
        let id = db
            .register("assets/hero.png", ResourceKind::Texture, "texture-1")
            .unwrap();
        // 扫描只覆盖 scenes；assets/hero.png 不再出现在任何扫描根下 → Orphaned。
        db.reconcile(
            &[DiskAsset {
                path: "scenes/main.scene".into(),
                modified: 5,
            }],
            &[PathBuf::from("scenes")],
        );
        assert_eq!(db.get(id).unwrap().status, ResourceState::Orphaned);
        // 移回扫描根：恢复为 Discovered（从未成功导入过）。
        db.reconcile(
            &[DiskAsset {
                path: "assets/hero.png".into(),
                modified: 9,
            }],
            &[PathBuf::from("assets"), PathBuf::from("scenes")],
        );
        assert_eq!(db.get(id).unwrap().status, ResourceState::Discovered);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn reconcile_normalizes_backslash_scan_paths() {
        // Windows 上 collect_files 返回反斜杠路径；必须与 register 的正斜杠键对齐，
        // 否则 reconcile 把在盘资源误判为 Missing/Orphaned。
        let root = temp("backslash");
        let mut db = ResourceDatabase::open(&root).unwrap();
        let id = db
            .register("assets\\hero.png", ResourceKind::Texture, "texture-1")
            .unwrap();
        db.reconcile(
            &[DiskAsset {
                path: "assets\\hero.png".into(),
                modified: 9,
            }],
            &[PathBuf::from("assets")],
        );
        assert_eq!(db.get(id).unwrap().status, ResourceState::Discovered);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn unsupported_schema_version_is_rejected() {
        let root = temp("schema");
        let db_path = root
            .join(rustlua_infra::PROJECT_WORK_DIR)
            .join("resources.db");
        fs::create_dir_all(db_path.parent().unwrap()).unwrap();
        fs::write(&db_path, "# rustlua-resource-db-v99\n").unwrap();
        assert!(matches!(
            ResourceDatabase::open(&root),
            Err(ResourceDbError::UnsupportedSchemaVersion(_))
        ));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn invalid_state_persists_roundtrip() {
        let root = temp("invalid-persist");
        let mut db = ResourceDatabase::open(&root).unwrap();
        let id = db
            .register("scenes/main.scene", ResourceKind::Scene, "scene-1")
            .unwrap();
        db.get_mut_for_test(id).status = ResourceState::Invalid;
        db.get_mut_for_test(id).error = Some("依赖 assets/textures/player.png 缺失".to_owned());
        db.save().unwrap();
        let db = ResourceDatabase::open(&root).unwrap();
        let record = db.get(id).unwrap();
        assert_eq!(record.status, ResourceState::Invalid);
        assert!(
            record.error.as_deref().unwrap().contains("缺失"),
            "Invalid 的断链文案随状态持久化"
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn iter_returns_all_records() {
        let root = temp("iter");
        let mut db = ResourceDatabase::open(&root).unwrap();
        let a = db
            .register("a.png", ResourceKind::Texture, "texture-1")
            .unwrap();
        let b = db
            .register("b.png", ResourceKind::Texture, "texture-1")
            .unwrap();
        let ids: Vec<_> = db.iter().map(|record| record.id).collect();
        assert_eq!(ids.len(), 2);
        assert!(ids.contains(&a) && ids.contains(&b));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn consumers_of_reports_dependents() {
        let root = temp("consumers");
        let mut db = ResourceDatabase::open(&root).unwrap();
        let tex = db
            .register(
                "assets/textures/player.png",
                ResourceKind::Texture,
                "texture-1",
            )
            .unwrap();
        let scene = db
            .register("scenes/main.scene", ResourceKind::Scene, "scene-1")
            .unwrap();
        db.set_dependencies(scene, vec![tex]).unwrap();
        assert_eq!(db.consumers_of(tex), vec![scene]);
        assert!(db.consumers_of(scene).is_empty());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn find_by_path_ci_falls_back_on_case() {
        let root = temp("ci");
        let mut db = ResourceDatabase::open(&root).unwrap();
        let id = db
            .register("assets/UI/Button.PNG", ResourceKind::Texture, "texture-1")
            .unwrap();
        // 精确路径命中（与 register 键一致）。
        assert_eq!(
            db.find_by_path("assets/UI/Button.PNG").unwrap().unwrap().id,
            id
        );
        // 大小写不同：精确查找 miss，CI 兜底命中。
        assert!(db.find_by_path("assets/ui/button.png").unwrap().is_none());
        assert_eq!(db.find_by_path_ci("assets/ui/button.png"), Some(id));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn reconcile_changed_invalid_becomes_stale() {
        let root = temp("reconcile-invalid");
        let mut db = ResourceDatabase::open(&root).unwrap();
        let id = db
            .register("scenes/main.scene", ResourceKind::Scene, "scene-1")
            .unwrap();
        db.reconcile(
            &[DiskAsset {
                path: "scenes/main.scene".into(),
                modified: 100,
            }],
            &[PathBuf::from("scenes")],
        );
        db.get_mut_for_test(id).status = ResourceState::Invalid;
        // 源文件 mtime 变化 → Invalid 转 Stale（物理态优先，传播会重算依赖）。
        db.reconcile(
            &[DiskAsset {
                path: "scenes/main.scene".into(),
                modified: 200,
            }],
            &[PathBuf::from("scenes")],
        );
        assert_eq!(db.get(id).unwrap().status, ResourceState::Stale);
        let _ = fs::remove_dir_all(root);
    }

    /// v2 库必须**可读**（升级不破坏存量工程），但写回时升到 v4 并带上新身份列。
    #[test]
    fn v2_database_is_upgraded_to_v4_on_save() {
        let root = temp("v2-upgrade");
        let db_path = root
            .join(rustlua_infra::PROJECT_WORK_DIR)
            .join("resources.db");
        fs::create_dir_all(db_path.parent().unwrap()).unwrap();
        let id = AssetId::from_seed("assets/hero.png:texture-1");
        fs::write(
            &db_path,
            format!(
                "# rustlua-resource-db-v2\n{id}\tassets/hero.png\ttexture\tready\ttexture-1\t.cache/cache/{id}\th1\t7\t8\t0\t\t\n"
            ),
        )
        .unwrap();
        let db = ResourceDatabase::open(&root).unwrap();
        let record = db.get(id).unwrap();
        assert_eq!(record.content_hash, "h1");
        assert_eq!(record.product_hash, "");
        assert_eq!(record.platform, "");
        db.save().unwrap();
        let text = fs::read_to_string(&db_path).unwrap();
        assert!(text.starts_with("# rustlua-resource-db-v4\n"));
        let line = text.lines().find(|line| !line.starts_with('#')).unwrap();
        assert_eq!(line.split('\t').count(), 16, "v4 行必须是 16 列：{line}");
        let _ = fs::remove_dir_all(root);
    }

    /// 自身无效（引用写错）不能被依赖传播撤销；引用修好后由 `clear_self_invalid` 释放。
    #[test]
    fn self_invalid_survives_propagation_until_cleared() {
        let root = temp("self-invalid");
        let mut db = ResourceDatabase::open(&root).unwrap();
        let scene = db
            .register("scenes/main.scene", ResourceKind::Scene, "scene-1")
            .unwrap();
        db.mark_invalid(scene, "引用不存在：assets/ghost.png")
            .unwrap();
        db.propagate_invalidation();
        let record = db.get(scene).unwrap();
        assert_eq!(record.status, ResourceState::Invalid);
        assert!(
            record.error.as_deref().unwrap_or("").contains("ghost.png"),
            "自身无效的原因必须保留：{:?}",
            record.error
        );
        assert_eq!(db.clear_self_invalid(), 1);
        db.mark_ready(scene, ".cache/cache/main", "h1").unwrap();
        db.save().unwrap();
        let reloaded = ResourceDatabase::open(&root).unwrap();
        assert_eq!(reloaded.get(scene).unwrap().status, ResourceState::Ready);
        assert!(!reloaded.get(scene).unwrap().self_invalid);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn mark_imported_persists_product_settings_and_platform() {
        let root = temp("identity-roundtrip");
        let mut db = ResourceDatabase::open(&root).unwrap();
        let id = db
            .register("assets/hero.png", ResourceKind::Texture, "texture-1")
            .unwrap();
        db.mark_imported(
            id,
            ".cache/cache/web/hero.bin",
            "source-hash",
            "product-hash",
            "settings-hash",
            "web",
        )
        .unwrap();
        db.save().unwrap();
        let db = ResourceDatabase::open(&root).unwrap();
        let record = db.get(id).unwrap();
        assert_eq!(record.content_hash, "source-hash");
        assert_eq!(record.product_hash, "product-hash");
        assert_eq!(record.import_settings_hash, "settings-hash");
        assert_eq!(record.platform, "web");
        assert_eq!(record.status, ResourceState::Ready);
        let _ = fs::remove_dir_all(root);
    }

    /// 盘上改名（编辑器之外）必须保留身份与消费者，并留下可复核的迁移日志。
    #[test]
    fn adopt_moved_source_preserves_identity_consumers_and_journal() {
        let root = temp("adopt-move");
        let mut db = ResourceDatabase::open(&root).unwrap();
        let texture = db
            .register("assets/hero.png", ResourceKind::Texture, "texture-1")
            .unwrap();
        let scene = db
            .register("scenes/main.scene", ResourceKind::Scene, "scene-1")
            .unwrap();
        db.set_dependencies(scene, vec![texture]).unwrap();
        let artifact = ".cache/cache/hero.bin";
        fs::create_dir_all(root.join(".cache/cache")).unwrap();
        fs::write(root.join(artifact), b"product").unwrap();
        db.mark_ready(texture, artifact, "h1").unwrap();
        // 旧路径从扫描里消失 → Missing（编辑器之外的 move 在 reconcile 后就是这个形态）。
        db.reconcile(
            &[DiskAsset {
                path: "scenes/main.scene".into(),
                modified: 5,
            }],
            &[PathBuf::from("assets"), PathBuf::from("scenes")],
        );
        assert_eq!(db.get(texture).unwrap().status, ResourceState::Missing);
        assert!(db.has_move_candidates());

        let adopted = db
            .adopt_moved_source("assets/player.png", ResourceKind::Texture, "h1")
            .unwrap();
        assert_eq!(adopted, Some(texture), "移动后的资源必须保留原 ID");
        let record = db.get(texture).unwrap();
        assert_eq!(record.source_path, PathBuf::from("assets/player.png"));
        assert_eq!(record.status, ResourceState::Ready);
        assert_eq!(
            db.consumers_of(texture),
            vec![scene],
            "消费者仍指向原 ID，引用不能断"
        );
        let journal = db.migration_log().unwrap();
        assert!(journal.contains("\tmove\t"), "迁移日志缺少 move：{journal}");
        assert!(journal.contains("assets/hero.png"));
        assert!(journal.contains("assets/player.png"));
        let _ = fs::remove_dir_all(root);
    }

    /// 同内容多候选是歧义，不能猜：不认领，交回"删旧建新"路径。
    #[test]
    fn adopt_moved_source_refuses_ambiguous_matches() {
        let root = temp("adopt-ambiguous");
        let mut db = ResourceDatabase::open(&root).unwrap();
        let a = db
            .register("assets/a.png", ResourceKind::Texture, "texture-1")
            .unwrap();
        let b = db
            .register("assets/b.png", ResourceKind::Texture, "texture-1")
            .unwrap();
        db.mark_ready(a, ".cache/cache/a.bin", "same").unwrap();
        db.mark_ready(b, ".cache/cache/b.bin", "same").unwrap();
        db.reconcile(&[], &[PathBuf::from("assets")]);
        assert_eq!(db.get(a).unwrap().status, ResourceState::Missing);
        assert_eq!(db.get(b).unwrap().status, ResourceState::Missing);
        assert_eq!(
            db.adopt_moved_source("assets/c.png", ResourceKind::Texture, "same")
                .unwrap(),
            None
        );
        assert!(db.find_by_path("assets/c.png").unwrap().is_none());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn delete_is_recorded_in_the_migration_journal() {
        let root = temp("delete-journal");
        let mut db = ResourceDatabase::open(&root).unwrap();
        let id = db
            .register("assets/gone.png", ResourceKind::Texture, "texture-1")
            .unwrap();
        db.remove("assets/gone.png").unwrap();
        let journal = db.migration_log().unwrap();
        assert!(journal.contains("\tdelete\t"));
        assert!(journal.contains(&id.to_string()));
        assert!(journal.contains("assets/gone.png"));
        let _ = fs::remove_dir_all(root);
    }
}
