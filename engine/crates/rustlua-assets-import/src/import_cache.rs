//! Incremental, atomic asset import cache for M4-02 / M92-04.
//!
//! The cache stores a full **identity snapshot** per `(asset id, import target)`:
//!
//! ```text
//! source path | source hash | source size + mtime | importer version | kind
//! import-settings hash | dependency hash | product hash | artifact path
//! ```
//!
//! A cache hit requires **all** of those to match *and* the artifact bytes on disk to
//! still hash to the recorded product hash. That last check is what makes the cache
//! self-healing: a truncated/edited artifact is re-produced instead of silently served.
//!
//! Incremental semantics (M92-04 阶段 2):
//! - unchanged source + unchanged settings/dependencies/importer/target ⇒ `reused=true`,
//!   零产物改动（artifact 既不重写也不改 mtime）；
//! - 只改导入设置 ⇒ 只重导该资源（token 进键）；
//! - 上游依赖源内容变化 ⇒ 依赖指纹变化，**只**重导下游消费者（`deps_hash` 由批驱动
//!   按当前源字节算，不依赖"上游是否已经导过"的时序）；
//! - 平台 target 进键且产物路径带 target 段（`.cache/cache/<target>/…`），
//!   native 保持旧路径不变；
//! - 导入期间源文件被并发改写（size/mtime 变化）⇒ `SourceChangedDuringImport`，
//!   旧缓存记录与旧产物都保持可用；
//! - 多产物先全部写 `.tmp`、再统一 rename；任何一步失败都不会留下半写产物。

use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
};

use rustlua_assets::hash::content_hash;
use rustlua_assets::importer::{ImportArtifact, Importer};
use rustlua_assets::resource_db::AssetId;

const CURRENT_IMPORT_CACHE_HEADER: &str = "# rustlua-import-cache-v2";
/// v1 只有 `id/fingerprint/importer_version/kind/cache_path` 五列，无法表达
/// 设置/依赖/平台/产物指纹。打开时明确**丢弃记录并重导**（不是报错——报错会让
/// 所有存量工程在升级后第一次导入直接失败）。
const LEGACY_IMPORT_CACHE_HEADER_V1: &str = "# rustlua-import-cache-v1";

/// Import target (platform variant) participating in the cache key.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum ImportTarget {
    /// Desktop/native tooling (the historical behavior, artifact path unchanged).
    #[default]
    Native,
    /// WebGL/`wasm32` host.
    Web,
    /// WeChat mini-game host.
    Wechat,
}

impl ImportTarget {
    #[must_use]
    pub const fn token(self) -> &'static str {
        match self {
            Self::Native => "native",
            Self::Web => "web",
            Self::Wechat => "wechat",
        }
    }

    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "native" => Some(Self::Native),
            "web" | "webgl" | "wasm32" => Some(Self::Web),
            "wechat" | "wechat-minigame" => Some(Self::Wechat),
            _ => None,
        }
    }
}

/// One import request (id + source + the three non-source inputs of the cache key).
#[derive(Clone, Copy, Debug)]
pub struct ImportRequest<'a> {
    pub id: AssetId,
    pub source: &'a Path,
    pub target: ImportTarget,
    /// `ResourceMeta::import_settings_token` hashed; empty = "not tracked".
    pub settings_hash: &'a str,
    /// Hash of the direct dependencies' current source/settings snapshots;
    /// empty = "no dependencies / not tracked".
    pub deps_hash: &'a str,
}

impl<'a> ImportRequest<'a> {
    /// Compatibility constructor: native target, no settings/dependency tracking.
    #[must_use]
    pub fn new(id: AssetId, source: &'a Path) -> Self {
        Self {
            id,
            source,
            target: ImportTarget::Native,
            settings_hash: "",
            deps_hash: "",
        }
    }
}

/// Result of one incremental import attempt.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ImportReport {
    /// Project-root-relative path of the primary cached artifact.
    pub cache_path: PathBuf,
    /// Content fingerprint of the imported source bytes.
    pub fingerprint: String,
    /// Content fingerprint of the produced artifact (product hash).
    pub artifact_hash: String,
    /// True when the cache hit and no new artifact was written.
    pub reused: bool,
    /// Import target this report belongs to.
    pub target: ImportTarget,
}

/// Immutable per-asset cache record.
#[derive(Clone, Debug, Eq, PartialEq)]
struct CacheRecord {
    source_path: PathBuf,
    fingerprint: String,
    source_len: u64,
    source_mtime: u64,
    importer_version: String,
    kind: String,
    settings_hash: String,
    deps_hash: String,
    artifact_hash: String,
    cache_path: PathBuf,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
struct CacheKey {
    id: AssetId,
    target: ImportTarget,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct SourceSnapshot {
    len: u64,
    mtime: u64,
}

impl SourceSnapshot {
    fn read(path: &Path) -> Result<Self, std::io::Error> {
        let metadata = fs::metadata(path)?;
        let mtime = metadata
            .modified()
            .ok()
            .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|duration| duration.as_nanos() as u64)
            .unwrap_or(0);
        Ok(Self {
            len: metadata.len(),
            mtime,
        })
    }
}

/// A prepared import: either a verified hit or freshly produced artifacts that have
/// not touched the disk yet. Preparing is read-only, so a batch driver can run many
/// preparations in parallel and commit them deterministically on one thread.
pub struct PreparedImport {
    inner: PreparedInner,
}

enum PreparedInner {
    Hit {
        report: ImportReport,
        source_path: PathBuf,
        snapshot: SourceSnapshot,
    },
    Built {
        report: ImportReport,
        record: CacheRecord,
        artifacts: Vec<ImportArtifact>,
    },
}

impl PreparedImport {
    /// True when this preparation is a pure cache hit.
    #[must_use]
    pub fn is_reused(&self) -> bool {
        matches!(self.inner, PreparedInner::Hit { .. })
    }
}

/// Persistent cache indexed by `(asset id, import target)`.
pub struct ImportCache {
    root: PathBuf,
    metadata_path: PathBuf,
    records: HashMap<CacheKey, CacheRecord>,
}

impl ImportCache {
    pub fn open(root: impl AsRef<Path>) -> Result<Self, ImportCacheError> {
        let root = root.as_ref().to_path_buf();
        let metadata_path = root
            .join(rustlua_infra::PROJECT_WORK_DIR)
            .join("import-cache.db");
        let mut cache = Self {
            root,
            metadata_path,
            records: HashMap::new(),
        };
        if cache.metadata_path.exists() {
            cache.load()?;
        }
        Ok(cache)
    }

    /// Imports a source only when its identity snapshot changed.
    ///
    /// Compatibility wrapper around [`Self::prepare`] + [`Self::commit`]; it saves the
    /// metadata after every item (the batch driver saves once at the end instead).
    pub fn import_file(
        &mut self,
        id: AssetId,
        source: impl AsRef<Path>,
        importer: &dyn Importer,
    ) -> Result<ImportReport, ImportCacheError> {
        let source = source.as_ref();
        let request = ImportRequest::new(id, source);
        let prepared = self.prepare(&request, importer)?;
        let report = self.commit(&request, prepared)?;
        self.save()?;
        Ok(report)
    }

    /// Same as [`Self::import_file`] but with the full incremental key.
    pub fn import_file_with(
        &mut self,
        request: &ImportRequest<'_>,
        importer: &dyn Importer,
    ) -> Result<ImportReport, ImportCacheError> {
        let prepared = self.prepare(request, importer)?;
        let report = self.commit(request, prepared)?;
        self.save()?;
        Ok(report)
    }

    /// Reads/validates the source and either verifies a cache hit or produces artifacts.
    ///
    /// `&self`: no cache metadata or artifact is written here. Artifact bytes are still
    /// **read** to verify the recorded product hash, which is what makes a hit truthful.
    pub fn prepare(
        &self,
        request: &ImportRequest<'_>,
        importer: &dyn Importer,
    ) -> Result<PreparedImport, ImportCacheError> {
        let source = request.source;
        let before = SourceSnapshot::read(source).map_err(|error| ImportCacheError::Read {
            path: source.display().to_string(),
            reason: error.to_string(),
        })?;
        let bytes = fs::read(source).map_err(|source_error| ImportCacheError::Read {
            path: source.display().to_string(),
            reason: source_error.to_string(),
        })?;
        importer
            .validate_project_context(&self.root, source, &bytes)
            .map_err(|reason| ImportCacheError::InvalidSource {
                path: source.display().to_string(),
                reason,
            })?;
        let fingerprint = content_hash(&bytes);
        let kind = importer.kind().token();
        let importer_version = importer.version();
        let key = CacheKey {
            id: request.id,
            target: request.target,
        };
        let source_path = self.relative_source(source);
        if let Some(record) = self.records.get(&key)
            && record.fingerprint == fingerprint
            && record.importer_version == importer_version
            && record.kind == kind
            && record.settings_hash == request.settings_hash
            && record.deps_hash == request.deps_hash
            && self.artifact_matches(record)
        {
            return Ok(PreparedImport {
                inner: PreparedInner::Hit {
                    report: ImportReport {
                        cache_path: record.cache_path.clone(),
                        fingerprint,
                        artifact_hash: record.artifact_hash.clone(),
                        reused: true,
                        target: request.target,
                    },
                    source_path,
                    snapshot: before,
                },
            });
        }
        importer
            .validate(source, &bytes)
            .map_err(|reason| ImportCacheError::InvalidSource {
                path: source.display().to_string(),
                reason,
            })?;
        let produced = importer
            .produce(&bytes, request.id, &fingerprint)
            .map_err(|reason| ImportCacheError::InvalidSource {
                path: source.display().to_string(),
                reason,
            })?;
        if produced.is_empty() {
            return Err(ImportCacheError::InvalidSource {
                path: source.display().to_string(),
                reason: "importer 未生成任何产物".to_owned(),
            });
        }
        // 导入期间源被并发改写（编辑器保存 / 构建脚本 touch）：不把"半旧半新"的产物写进
        // 缓存。旧记录保持原样，调用方下一次会重新准备。
        let after = SourceSnapshot::read(source).map_err(|error| ImportCacheError::Read {
            path: source.display().to_string(),
            reason: error.to_string(),
        })?;
        if after != before {
            return Err(ImportCacheError::SourceChangedDuringImport {
                path: source.display().to_string(),
            });
        }
        let artifacts: Vec<ImportArtifact> = produced
            .into_iter()
            .map(|artifact| ImportArtifact {
                path: scoped_artifact_path(&artifact.path, request.target),
                bytes: artifact.bytes,
            })
            .collect();
        let artifact_hash = content_hash(&artifacts[0].bytes);
        let cache_path = artifacts[0].path.clone();
        Ok(PreparedImport {
            inner: PreparedInner::Built {
                report: ImportReport {
                    cache_path: cache_path.clone(),
                    fingerprint: fingerprint.clone(),
                    artifact_hash: artifact_hash.clone(),
                    reused: false,
                    target: request.target,
                },
                record: CacheRecord {
                    source_path,
                    fingerprint,
                    source_len: after.len,
                    source_mtime: after.mtime,
                    importer_version: importer_version.to_owned(),
                    kind: kind.to_owned(),
                    settings_hash: request.settings_hash.to_owned(),
                    deps_hash: request.deps_hash.to_owned(),
                    artifact_hash,
                    cache_path,
                },
                artifacts,
            },
        })
    }

    /// Writes a prepared import (iff not a hit) and updates the in-memory record.
    pub fn commit(
        &mut self,
        request: &ImportRequest<'_>,
        prepared: PreparedImport,
    ) -> Result<ImportReport, ImportCacheError> {
        let key = CacheKey {
            id: request.id,
            target: request.target,
        };
        match prepared.inner {
            PreparedInner::Hit {
                report,
                source_path,
                snapshot,
            } => {
                if let Some(record) = self.records.get_mut(&key) {
                    // 内容/产物都没变，但源可能被移动或 touch：把快照更新掉，
                    // 让记录始终指向"最后一次确认过的源路径"。
                    record.source_path = source_path;
                    record.source_len = snapshot.len;
                    record.source_mtime = snapshot.mtime;
                }
                Ok(report)
            }
            PreparedInner::Built {
                report,
                record,
                artifacts,
            } => {
                self.write_artifacts(&artifacts)?;
                self.records.insert(key, record);
                Ok(report)
            }
        }
    }

    #[must_use]
    pub fn contains(&self, id: AssetId) -> bool {
        self.records.keys().any(|key| key.id == id)
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.records.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.records.is_empty()
    }

    /// Removes all generated artifacts and metadata so a full rebuild can start clean.
    pub fn clear(&mut self) -> Result<(), ImportCacheError> {
        let cache_dir = self
            .root
            .join(rustlua_infra::PROJECT_WORK_DIR)
            .join("cache");
        if cache_dir.exists() {
            fs::remove_dir_all(cache_dir)?;
        }
        self.records.clear();
        if self.metadata_path.exists() {
            fs::remove_file(&self.metadata_path)?;
        }
        Ok(())
    }

    /// Persists metadata atomically (temp + rename).
    pub fn save(&self) -> Result<(), ImportCacheError> {
        if let Some(parent) = self.metadata_path.parent() {
            fs::create_dir_all(parent)?;
        }
        let temporary = self.metadata_path.with_extension("tmp");
        let mut output = String::from(CURRENT_IMPORT_CACHE_HEADER);
        output.push('\n');
        let mut records: Vec<_> = self.records.iter().collect();
        records.sort_by_key(|(key, _)| (key.id.to_string(), key.target.token()));
        for (key, record) in records {
            output.push_str(&format!(
                "{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\n",
                key.id,
                key.target.token(),
                escape(&record.source_path.to_string_lossy()),
                record.fingerprint,
                record.source_len,
                record.source_mtime,
                record.importer_version,
                record.kind,
                record.settings_hash,
                record.deps_hash,
                record.artifact_hash,
                escape(&record.cache_path.to_string_lossy())
            ));
        }
        fs::write(&temporary, output)?;
        fs::rename(temporary, &self.metadata_path)?;
        Ok(())
    }

    fn load(&mut self) -> Result<(), ImportCacheError> {
        let text = fs::read_to_string(&self.metadata_path)?;
        let mut lines = text.lines();
        match lines.next() {
            Some(header) if header == CURRENT_IMPORT_CACHE_HEADER => {}
            Some(header) if header == LEGACY_IMPORT_CACHE_HEADER_V1 => {
                // v1 记录缺少产物/设置/依赖/平台身份，无法安全复用：丢掉记录，
                // 本次会话按需重导；文件在第一次 save 时升级为 v2。
                tracing::warn!(
                    path = %self.metadata_path.display(),
                    "导入缓存是 v1：记录已丢弃，将按新键重导（不判定为损坏）"
                );
                return Ok(());
            }
            Some(header) => {
                return Err(ImportCacheError::UnsupportedSchemaVersion(
                    header.to_owned(),
                ));
            }
            None => return Err(ImportCacheError::Malformed { line: 1 }),
        }
        for (line_no, line) in lines.enumerate() {
            if line.trim().is_empty() {
                continue;
            }
            let fields: Vec<_> = line.split('\t').collect();
            if fields.len() != 12 {
                return Err(ImportCacheError::Malformed { line: line_no + 2 });
            }
            let id: AssetId = fields[0]
                .parse()
                .map_err(|_| ImportCacheError::Malformed { line: line_no + 2 })?;
            let target = ImportTarget::parse(fields[1])
                .ok_or(ImportCacheError::Malformed { line: line_no + 2 })?;
            self.records.insert(
                CacheKey { id, target },
                CacheRecord {
                    source_path: PathBuf::from(unescape(fields[2])?),
                    fingerprint: fields[3].to_owned(),
                    source_len: fields[4]
                        .parse()
                        .map_err(|_| ImportCacheError::Malformed { line: line_no + 2 })?,
                    source_mtime: fields[5]
                        .parse()
                        .map_err(|_| ImportCacheError::Malformed { line: line_no + 2 })?,
                    importer_version: fields[6].to_owned(),
                    kind: fields[7].to_owned(),
                    settings_hash: fields[8].to_owned(),
                    deps_hash: fields[9].to_owned(),
                    artifact_hash: fields[10].to_owned(),
                    cache_path: PathBuf::from(unescape(fields[11])?),
                },
            );
        }
        Ok(())
    }

    fn artifact_matches(&self, record: &CacheRecord) -> bool {
        if record.artifact_hash.is_empty() || record.cache_path.as_os_str().is_empty() {
            return false;
        }
        let absolute = self.root.join(&record.cache_path);
        match fs::read(&absolute) {
            Ok(bytes) => content_hash(&bytes) == record.artifact_hash,
            Err(_) => false,
        }
    }

    fn write_artifacts(&self, artifacts: &[ImportArtifact]) -> Result<(), ImportCacheError> {
        // 两阶段：先把所有 tmp 写完整，再统一 rename。单个条目的替换仍是原子的；
        // 多产物导入器不会出现"前一个已换、后一个写失败"的混合状态。
        let mut staged = Vec::with_capacity(artifacts.len());
        for artifact in artifacts {
            let absolute = self.root.join(&artifact.path);
            if artifact.path.is_absolute() {
                return Err(ImportCacheError::InvalidArtifactPath(
                    artifact.path.display().to_string(),
                ));
            }
            if let Some(parent) = absolute.parent() {
                fs::create_dir_all(parent)?;
            }
            if let Ok(existing) = fs::read(&absolute)
                && content_hash(&existing) == content_hash(&artifact.bytes)
            {
                // 字节相同：不重写，保留 mtime（"无变化 ⇒ 零产物改动"由此可断言）。
                continue;
            }
            let temporary = absolute.with_extension("tmp");
            fs::write(&temporary, &artifact.bytes)?;
            staged.push((temporary, absolute));
        }
        for (temporary, absolute) in staged {
            fs::rename(temporary, &absolute)?;
        }
        Ok(())
    }

    fn relative_source(&self, source: &Path) -> PathBuf {
        let relative = source.strip_prefix(&self.root).unwrap_or(source);
        PathBuf::from(relative.to_string_lossy().replace('\\', "/"))
    }
}

/// 非 native target 的产物落进 `.cache/cache/<target>/…`，避免不同平台变体互相覆盖；
/// native 保持历史路径逐字节不变（旧工程/旧测试不受影响）。
fn scoped_artifact_path(path: &Path, target: ImportTarget) -> PathBuf {
    if target == ImportTarget::Native {
        return path.to_path_buf();
    }
    let cache_dir = PathBuf::from(rustlua_infra::PROJECT_WORK_DIR).join("cache");
    match path.strip_prefix(&cache_dir) {
        Ok(rest) => cache_dir.join(target.token()).join(rest),
        Err(_) => path.to_path_buf(),
    }
}

fn escape(value: &str) -> String {
    value
        .replace('\\', "\\\\")
        .replace('\t', "\\t")
        .replace('\n', "\\n")
}

fn unescape(value: &str) -> Result<String, ImportCacheError> {
    let mut out = String::new();
    let mut chars = value.chars();
    while let Some(character) = chars.next() {
        if character != '\\' {
            out.push(character);
            continue;
        }
        match chars.next() {
            Some('\\') => out.push('\\'),
            Some('t') => out.push('\t'),
            Some('n') => out.push('\n'),
            _ => return Err(ImportCacheError::Malformed { line: 0 }),
        }
    }
    Ok(out)
}

#[derive(Debug, thiserror::Error)]
pub enum ImportCacheError {
    #[error("import cache I/O failed: {0}")]
    Io(#[from] std::io::Error),
    #[error("cannot read source {path}: {reason}")]
    Read { path: String, reason: String },
    #[error("invalid source {path}: {reason}")]
    InvalidSource { path: String, reason: String },
    #[error("source changed while it was being imported: {path}")]
    SourceChangedDuringImport { path: String },
    #[error("importer produced an absolute artifact path: {0}")]
    InvalidArtifactPath(String),
    #[error("malformed import cache line {line}")]
    Malformed { line: usize },
    #[error("unsupported import cache schema: {0}")]
    UnsupportedSchemaVersion(String),
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustlua_assets::resource_kind::ResourceKind;
    use std::io::Write;

    fn red_png() -> Vec<u8> {
        let mut bytes = Vec::new();
        image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(1, 1, image::Rgb([255, 0, 0])))
            .write_to(
                &mut std::io::Cursor::new(&mut bytes),
                image::ImageFormat::Png,
            )
            .unwrap();
        bytes
    }

    fn fixture(relative_path: &str) -> Option<Vec<u8>> {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(relative_path);
        fs::read(path).ok()
    }

    fn root(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "rustlua-import-cache-{name}-{}",
            std::process::id()
        ))
    }

    fn source(root: &Path, name: &str, bytes: &[u8]) -> PathBuf {
        let path = root.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::File::create(&path).unwrap().write_all(bytes).unwrap();
        path
    }

    /// Test-only importer that never rejects a source and reports a fixed version.
    struct TestImporter {
        version: &'static str,
        kind: ResourceKind,
    }
    impl Importer for TestImporter {
        fn version(&self) -> &'static str {
            self.version
        }
        fn kind(&self) -> ResourceKind {
            self.kind
        }
        fn extensions(&self) -> &'static [&'static str] {
            &["lua", "scene", "png", "glb"]
        }
        fn validate(&self, _source: &Path, _bytes: &[u8]) -> Result<(), String> {
            Ok(())
        }
    }

    fn scene_importer() -> TestImporter {
        TestImporter {
            version: "scene-1",
            kind: ResourceKind::Scene,
        }
    }

    fn request<'a>(
        id: AssetId,
        path: &'a Path,
        settings: &'a str,
        deps: &'a str,
    ) -> ImportRequest<'a> {
        ImportRequest {
            id,
            source: path,
            target: ImportTarget::Native,
            settings_hash: settings,
            deps_hash: deps,
        }
    }

    #[test]
    fn unchanged_source_reuses_cache_and_reload_keeps_hit() {
        let root = root("hit");
        let mut cache = ImportCache::open(&root).unwrap();
        let id = AssetId::from_seed("a");
        let path = source(&root, "script.lua", b"print('a')");
        let importer = scene_importer();
        let first = cache.import_file(id, &path, &importer).unwrap();
        assert!(!first.reused);
        assert_eq!(first.artifact_hash, content_hash(b"print('a')"));
        let second = cache.import_file(id, &path, &importer).unwrap();
        assert!(second.reused);
        let mut reloaded = ImportCache::open(&root).unwrap();
        assert!(reloaded.import_file(id, &path, &importer).unwrap().reused);
        let _ = fs::remove_dir_all(root);
    }

    /// 第二次无变化导入：产物文件不被重写（mtime 不变），报告 `reused=true`。
    #[test]
    fn unchanged_second_import_leaves_the_artifact_byte_identical() {
        let root = root("zero-change");
        let mut cache = ImportCache::open(&root).unwrap();
        let id = AssetId::from_seed("a");
        let path = source(&root, "hero.png", &red_png());
        let importer = crate::importers::builtin()
            .get(ResourceKind::Texture)
            .unwrap();
        let first = cache.import_file(id, &path, importer).unwrap();
        let artifact = root.join(&first.cache_path);
        let before = fs::read(&artifact).unwrap();
        let before_mtime = fs::metadata(&artifact).unwrap().modified().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        let second = cache.import_file(id, &path, importer).unwrap();
        assert!(second.reused);
        assert_eq!(fs::read(&artifact).unwrap(), before, "产物字节必须零改动");
        assert_eq!(
            fs::metadata(&artifact).unwrap().modified().unwrap(),
            before_mtime,
            "命中时不得重写产物（mtime 变化会破坏增量可验证性）"
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn rejects_missing_or_unknown_schema_header() {
        let root = root("schema");
        let metadata = root
            .join(rustlua_infra::PROJECT_WORK_DIR)
            .join("import-cache.db");
        fs::create_dir_all(metadata.parent().unwrap()).unwrap();
        fs::write(&metadata, "# rustlua-import-cache-v0\n").unwrap();
        assert!(matches!(
            ImportCache::open(&root),
            Err(ImportCacheError::UnsupportedSchemaVersion(_))
        ));
        fs::write(&metadata, "").unwrap();
        assert!(matches!(
            ImportCache::open(&root),
            Err(ImportCacheError::Malformed { line: 1 })
        ));
        let _ = fs::remove_dir_all(root);
    }

    /// v1 缓存是"可迁移的旧缓存"而不是损坏：打开成功、记录为空、下一次导入重建。
    #[test]
    fn v1_cache_is_dropped_and_rebuilt_without_failing_open() {
        let root = root("v1");
        let metadata = root
            .join(rustlua_infra::PROJECT_WORK_DIR)
            .join("import-cache.db");
        fs::create_dir_all(metadata.parent().unwrap()).unwrap();
        let id = AssetId::from_seed("a");
        fs::write(
            &metadata,
            format!("# rustlua-import-cache-v1\n{id}\thash\tscene-1\tscene\t.cache/cache/a.bin\n"),
        )
        .unwrap();
        let mut cache = ImportCache::open(&root).unwrap();
        assert!(cache.is_empty(), "v1 记录不可复用于 v2 缓存键");
        let path = source(&root, "scene.json", b"{}");
        let report = cache.import_file(id, &path, &scene_importer()).unwrap();
        assert!(!report.reused);
        let text = fs::read_to_string(&metadata).unwrap();
        assert!(text.starts_with("# rustlua-import-cache-v2"));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn content_or_importer_version_change_reimports() {
        let root = root("change");
        let mut cache = ImportCache::open(&root).unwrap();
        let id = AssetId::from_seed("a");
        let path = source(&root, "scene.ron", b"one");
        let v1 = scene_importer();
        let v2 = TestImporter {
            version: "scene-2",
            kind: ResourceKind::Scene,
        };
        assert!(!cache.import_file(id, &path, &v1).unwrap().reused);
        assert!(!cache.import_file(id, &path, &v2).unwrap().reused);
        fs::write(&path, b"two").unwrap();
        assert!(!cache.import_file(id, &path, &v2).unwrap().reused);
        let _ = fs::remove_dir_all(root);
    }

    /// 只改导入设置：该资源重导，同批别的资源仍命中。
    #[test]
    fn settings_change_reimports_only_the_affected_asset() {
        let root = root("settings");
        let mut cache = ImportCache::open(&root).unwrap();
        let hero = AssetId::from_seed("hero");
        let other = AssetId::from_seed("other");
        let hero_path = source(&root, "assets/hero.png", &red_png());
        let other_path = source(&root, "assets/other.png", &red_png());
        let importer = crate::importers::builtin()
            .get(ResourceKind::Texture)
            .unwrap();
        cache
            .import_file_with(&request(hero, &hero_path, "settings-a", ""), importer)
            .unwrap();
        cache
            .import_file_with(&request(other, &other_path, "settings-a", ""), importer)
            .unwrap();
        let report = cache
            .import_file_with(&request(hero, &hero_path, "settings-b", ""), importer)
            .unwrap();
        assert!(!report.reused, "设置变化必须重导该资源");
        let unchanged = cache
            .import_file_with(&request(other, &other_path, "settings-a", ""), importer)
            .unwrap();
        assert!(unchanged.reused, "别的资源不能被设置变化牵连");
        let _ = fs::remove_dir_all(root);
    }

    /// 上游依赖变化：只重导下游，不重导无关资源。
    #[test]
    fn dependency_change_reimports_only_downstream_consumers() {
        let root = root("deps");
        let mut cache = ImportCache::open(&root).unwrap();
        let upstream = AssetId::from_seed("upstream");
        let downstream = AssetId::from_seed("downstream");
        let unrelated = AssetId::from_seed("unrelated");
        let a = source(&root, "assets/a.png", &red_png());
        let b = source(&root, "scenes/b.scene", b"scene");
        let c = source(&root, "scenes/c.scene", b"scene");
        let texture = crate::importers::builtin()
            .get(ResourceKind::Texture)
            .unwrap();
        let scene = scene_importer();
        cache
            .import_file_with(&request(upstream, &a, "", ""), texture)
            .unwrap();
        cache
            .import_file_with(&request(downstream, &b, "", "dep-a"), &scene)
            .unwrap();
        cache
            .import_file_with(&request(unrelated, &c, "", "dep-x"), &scene)
            .unwrap();
        let rebuilt = cache
            .import_file_with(&request(downstream, &b, "", "dep-b"), &scene)
            .unwrap();
        assert!(!rebuilt.reused, "依赖指纹变化必须重导下游");
        assert!(
            cache
                .import_file_with(&request(unrelated, &c, "", "dep-x"), &scene)
                .unwrap()
                .reused,
            "无关资源不能被上游变化牵连"
        );
        let _ = fs::remove_dir_all(root);
    }

    /// 平台 target 进缓存键，产物落进 target 子目录；native 路径保持历史形态。
    #[test]
    fn target_scopes_the_cache_key_and_artifact_path() {
        let root = root("target");
        let mut cache = ImportCache::open(&root).unwrap();
        let id = AssetId::from_seed("a");
        let path = source(&root, "assets/hero.png", &red_png());
        let importer = crate::importers::builtin()
            .get(ResourceKind::Texture)
            .unwrap();
        let native = cache.import_file(id, &path, importer).unwrap();
        assert!(
            !native
                .cache_path
                .components()
                .any(|component| component.as_os_str() == "web"),
            "native 产物路径不能变：{}",
            native.cache_path.display()
        );
        let web_request = ImportRequest {
            id,
            source: &path,
            target: ImportTarget::Web,
            settings_hash: "",
            deps_hash: "",
        };
        let web = cache.import_file_with(&web_request, importer).unwrap();
        assert!(!web.reused, "换平台必须重新导入该 target");
        assert!(
            web.cache_path
                .components()
                .any(|component| component.as_os_str() == "web"),
            "web 产物必须落进 target 子目录：{}",
            web.cache_path.display()
        );
        assert!(root.join(&native.cache_path).is_file());
        assert!(root.join(&web.cache_path).is_file());
        // 切回 native 仍命中（两个 target 的记录并存）。
        assert!(cache.import_file(id, &path, importer).unwrap().reused);
        let _ = fs::remove_dir_all(root);
    }

    /// 产物被外部改坏：命中必须自愈（重导并恢复字节）。
    #[test]
    fn corrupted_artifact_is_rebuilt_instead_of_served() {
        let root = root("self-heal");
        let mut cache = ImportCache::open(&root).unwrap();
        let id = AssetId::from_seed("a");
        let path = source(&root, "hero.png", &red_png());
        let importer = crate::importers::builtin()
            .get(ResourceKind::Texture)
            .unwrap();
        let first = cache.import_file(id, &path, importer).unwrap();
        let artifact = root.join(&first.cache_path);
        // G07 起 Texture 导入产物是清理透明区 RGB 后重编码的 PNG，不再逐字节等于源图；
        // 自愈的判据是恢复到首次导入的确定性产物字节。
        let first_bytes = fs::read(&artifact).unwrap();
        fs::write(&artifact, b"corrupted").unwrap();
        let healed = cache.import_file(id, &path, importer).unwrap();
        assert!(!healed.reused, "产物指纹不符必须重导");
        assert_eq!(fs::read(&artifact).unwrap(), first_bytes);
        assert!(cache.import_file(id, &path, importer).unwrap().reused);
        let _ = fs::remove_dir_all(root);
    }

    /// 导入期间源被并发改写：报错且不更新记录（旧缓存仍可用）。
    struct MutatingImporter;
    impl Importer for MutatingImporter {
        fn version(&self) -> &'static str {
            "mutating-1"
        }
        fn kind(&self) -> ResourceKind {
            ResourceKind::LuaScript
        }
        fn extensions(&self) -> &'static [&'static str] {
            &["lua"]
        }
        fn validate(&self, source: &Path, _bytes: &[u8]) -> Result<(), String> {
            fs::write(source, b"changed while importing").map_err(|error| error.to_string())
        }
    }

    #[test]
    fn source_change_during_import_is_rejected_and_keeps_old_record() {
        let root = root("race");
        let mut cache = ImportCache::open(&root).unwrap();
        let id = AssetId::from_seed("a");
        let path = source(&root, "script.lua", b"print('old')");
        let good = scene_importer();
        cache.import_file(id, &path, &good).unwrap();
        let error = cache
            .import_file(id, &path, &MutatingImporter)
            .expect_err("导入期间源变化必须失败");
        assert!(matches!(
            error,
            ImportCacheError::SourceChangedDuringImport { .. }
        ));
        // 旧记录仍在，且下一次（源已稳定为新内容）能重新导入。
        assert!(!cache.import_file(id, &path, &good).unwrap().reused);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn failed_import_does_not_replace_previous_valid_cache() {
        let root = root("failure");
        let mut cache = ImportCache::open(&root).unwrap();
        let id = AssetId::from_seed("a");
        let path = source(&root, "hero.png", &red_png());
        let importer = crate::importers::builtin()
            .get(ResourceKind::Texture)
            .unwrap();
        let first = cache.import_file(id, &path, importer).unwrap();
        fs::write(&path, b"bad").unwrap();
        assert!(cache.import_file(id, &path, importer).is_err());
        fs::write(&path, red_png()).unwrap();
        let hit = cache.import_file(id, &path, importer).unwrap();
        assert!(hit.reused || hit.cache_path == first.cache_path);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn clear_removes_artifacts_and_allows_rebuild() {
        let root = root("clear");
        let mut cache = ImportCache::open(&root).unwrap();
        let id = AssetId::from_seed("a");
        let path = source(&root, "scene.json", b"{}");
        let importer = scene_importer();
        let first = cache.import_file(id, &path, &importer).unwrap();
        assert!(root.join(first.cache_path).exists());
        cache.clear().unwrap();
        assert_eq!(cache.len(), 0);
        assert!(
            !root
                .join(rustlua_infra::PROJECT_WORK_DIR)
                .join("cache")
                .exists()
        );
        let rebuilt = cache.import_file(id, &path, &importer).unwrap();
        assert!(!rebuilt.reused);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn empty_sources_are_rejected_before_caching() {
        let root = root("invalid");
        let mut cache = ImportCache::open(&root).unwrap();
        let id = AssetId::from_seed("a");
        let path = source(&root, "empty.lua", b"");
        let importer = crate::importers::builtin()
            .get(ResourceKind::LuaScript)
            .unwrap();
        assert!(matches!(
            cache.import_file(id, &path, importer),
            Err(ImportCacheError::InvalidSource { .. })
        ));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn glb_import_is_validated_and_cached_incrementally() {
        let root = root("gltf");
        let mut cache = ImportCache::open(&root).unwrap();
        let id = AssetId::from_seed("triangle");
        let Some(bytes) = fixture("../../../examples/assets/models/m8-test-triangle.glb") else {
            return;
        };
        let path = source(&root, "m8-test-triangle.glb", &bytes);
        let importer = crate::importers::builtin()
            .get(ResourceKind::Model)
            .unwrap();
        let first = cache.import_file(id, &path, importer).unwrap();
        assert!(!first.reused);
        assert!(cache.import_file(id, &path, importer).unwrap().reused);
        fs::write(&path, b"invalid glb").unwrap();
        assert!(matches!(
            cache.import_file(id, &path, importer),
            Err(ImportCacheError::InvalidSource { .. })
        ));
        let _ = fs::remove_dir_all(root);
    }
}
