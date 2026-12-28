use rustlua_assets::dependency::recompute_edges;
use rustlua_assets::resource_db::{
    AssetId, DiskAsset, ResourceDatabase, ResourceDbError, ResourceState,
};
use rustlua_assets::resource_kind::ResourceKind;
use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

/// 一个资源浏览器条目。路径始终是相对项目根目录的正斜杠路径。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ResourceEntry {
    pub path: PathBuf,
    pub kind: ResourceKind,
    pub status: ResourceState,
    pub asset_id: Option<AssetId>,
    pub error: Option<String>,
}

impl ResourceEntry {
    pub fn path_string(&self) -> String {
        self.path.to_string_lossy().replace('\\', "/")
    }
}

/// 一个过滤词是否命中条目：`t:`/`type:` 看类型，其余看路径子串。
fn entry_matches_word(entry: &ResourceEntry, word: &str) -> bool {
    if let Some(kind_word) = word
        .strip_prefix("t:")
        .or_else(|| word.strip_prefix("type:"))
    {
        return kind_matches(entry, kind_word);
    }
    entry.path_string().to_ascii_lowercase().contains(word)
}

/// 类型词：先按稳定 token / 中文家族名，再按扩展名（`t:png`、`t:lua`）。
///
/// 三种写法都认是有意的：token 是持久化口径（`t:texture`），中文名是面板里看到的名
/// （`t:纹理`），扩展名是用户手上最熟的（`t:png`）。
fn kind_matches(entry: &ResourceEntry, word: &str) -> bool {
    let word = word.trim_start_matches('.');
    if word.is_empty() {
        return true;
    }
    if entry.kind.token().eq_ignore_ascii_case(word)
        || entry.kind.label().to_lowercase() == word
        || ResourceKind::parse(word).is_some_and(|kind| kind == entry.kind)
    {
        return true;
    }
    entry
        .path
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case(word))
}

#[derive(Debug, thiserror::Error)]
pub enum ResourceBrowserError {
    #[error("扫描资源失败：{}：{message}", path.display())]
    Io { path: PathBuf, message: String },
    #[error("资源数据库错误：{0}")]
    Database(#[from] ResourceDbError),
}

/// 编辑器资源浏览器状态：扫描、筛选、刷新和错误状态均集中在这里。
#[derive(Debug, Default)]
pub struct ResourceBrowserState {
    filter: String,
    entries: Vec<ResourceEntry>,
    last_error: Option<String>,
    last_refresh: Option<SystemTime>,
    /// 刷新代数。以它为键的 UI 缓存（资源目录树）靠它失效，所以**跨后台状态替换
    /// 必须保持单调递增**（接线见 `adopt_from`）。
    refresh_count: u64,
    /// 需要后台导入的资源（asset id + 项目相对路径），由 `refresh` 产出。
    pending_imports: Vec<(AssetId, PathBuf)>,
    /// 已启动导入的路径 → **尝试时**该文件的签名（mtime；文件不存在记 0）。
    ///
    /// 规则：**同一份内容只自动尝试一次**。文件内容再次变化后签名不同，才重新排队
    /// （`reconcile` 会把变更的文件转 `Stale`）。这条守卫对**所有**未完成状态生效，不只是
    /// `ImportFailed`——否则一个永远到不了 `Ready` 的资源（类型没有真正注册、文件已缺失等）
    /// 会让 `pending_imports` 每次刷新都非空，而 `start_resource_import` 是**每帧**调用的，
    /// 于是"导入资源"弹窗会不停重开、每轮还起一个后台线程。
    import_attempted: HashMap<PathBuf, u64>,
    /// 最近一次 `refresh` 看到的文件签名（相对路径 → mtime；不在盘上的记 0）。
    current_signatures: HashMap<PathBuf, u64>,
    /// `assets/` 缺失时记下它的绝对路径。
    ///
    /// 缺目录**不是**扫描失败：`scenes/`、`scripts/`、`ui/` 照常扫，工程仍能打开；
    /// 资源面板据此显示警告与「创建 assets 目录」按钮。真实 I/O 错误仍走
    /// [`ResourceBrowserError`]——这条只表示"这个可选目录还没有"。
    missing_assets_directory: Option<PathBuf>,
}

impl ResourceBrowserState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn filter(&self) -> &str {
        &self.filter
    }

    pub fn set_filter(&mut self, filter: impl Into<String>) {
        self.filter = filter.into();
    }

    pub fn entries(&self) -> &[ResourceEntry] {
        &self.entries
    }

    /// 可见条目：过滤词按**空白分词**，词之间是 AND。
    ///
    /// 词有两种：`t:`/`type:` 前缀按**资源类型**过滤（`t:texture`、`t:png`、`t:纹理` 都认），
    /// 其余按路径子串（大小写不敏感）。这套语法与 Unity Project 窗口的 `t:` 一致，
    /// 让"只看图集""只看预制体"不必靠记目录。
    pub fn visible_entries(&self) -> Vec<&ResourceEntry> {
        let filter = self.filter.trim().to_ascii_lowercase();
        if filter.is_empty() {
            return self.entries.iter().collect();
        }
        let words: Vec<&str> = filter.split_whitespace().collect();
        self.entries
            .iter()
            .filter(|entry| words.iter().all(|word| entry_matches_word(entry, word)))
            .collect()
    }

    pub fn last_error(&self) -> Option<&str> {
        self.last_error.as_deref()
    }

    pub fn last_refresh(&self) -> Option<SystemTime> {
        self.last_refresh
    }

    /// 最近一次刷新时 `assets/` 不存在（绝对路径）；存在则为 `None`。
    pub fn missing_assets_directory(&self) -> Option<&Path> {
        self.missing_assets_directory.as_deref()
    }

    pub fn refresh_count(&self) -> u64 {
        self.refresh_count
    }

    /// 需要后台导入的资源（相对项目根路径）。
    pub fn pending_imports(&self) -> &[(AssetId, PathBuf)] {
        &self.pending_imports
    }

    /// 记录本次已启动导入的路径**及其当时的文件签名**；同一签名的资源不再自动重试，
    /// 直到内容变化（签名不同）或用户显式刷新（`clear_import_attempts`）。
    pub fn record_import_attempts(&mut self, items: &[(AssetId, PathBuf)]) {
        for (_, path) in items {
            let signature = self.signature_of(path);
            self.import_attempted.insert(path.clone(), signature);
        }
    }

    /// 用户显式刷新（资源面板「刷新」/菜单「刷新资源」）时清空尝试记录，强制重新排队。
    pub fn clear_import_attempts(&mut self) {
        self.import_attempted.clear();
    }

    /// 把后台产出的新状态接到主线程这一支上，并按接上后的表**重算待导入队列**。
    ///
    /// 后台刷新（`RefreshHandle`）产出的是**全新**的 `ResourceBrowserState`
    /// （`import_attempted` 为空），其 `pending_imports` 是在空表下算出来的——未就绪
    /// 资源会全部重新排队。主线程应用前调用本方法：把旧表的签名搬过来（`import_attempted`
    /// 记的是**尝试时签名**，`current_signatures` 仍取新扫描的结果），再重算队列，
    /// 去重守卫才真正生效——否则未就绪资源每次刷新都重新导入，"导入资源"弹窗
    /// 无限重开、进度条反复停在 100% 进行中（第 49 轮报障的形态）。
    ///
    /// `refresh_count` 也必须接着旧值数：worker 每个状态都是从零起算的（落盘后恒为 1），
    /// 原样应用会让以它为键的 UI 缓存（资源目录树）在第一次刷新之后永远命中旧结果——
    /// 外部删掉/新增的文件不会出现在面板里。
    pub fn adopt_from(&mut self, previous: &Self) {
        self.import_attempted = previous.import_attempted.clone();
        self.refresh_count = previous.refresh_count.saturating_add(1);
        self.recompute_pending();
    }
    /// 该路径在**最近一次刷新**里的签名（不在盘上 = 0）。
    fn signature_of(&self, path: &Path) -> u64 {
        self.current_signatures.get(path).copied().unwrap_or(0)
    }

    /// 扫描项目资源目录，并同步已识别资源到 ResourceDatabase。
    ///
    /// `assets/` 是**可选**目录（`GAME_PROJECT_OPTIONAL_DIRECTORIES` 同口径）：缺失时
    /// 跳过它继续扫 `scenes/`、`scripts/`、`ui/`，并把缺失路径暴露给面板
    /// （[`Self::missing_assets_directory`]）；不把它当扫描失败——否则一个只有脚本和
    /// 场景的工程在导入阶段就直接报「资源目录不存在」，编辑器连打开都做不到。
    pub fn refresh(&mut self, project_root: impl AsRef<Path>) -> Result<(), ResourceBrowserError> {
        let project_root = project_root.as_ref();
        let assets_root = project_root.join("assets");
        self.entries.clear();
        self.last_error = None;
        self.missing_assets_directory = None;
        self.refresh_count = self.refresh_count.saturating_add(1);

        let mut found = Vec::new();
        if assets_root.is_dir() {
            collect_files(&assets_root, &mut found).inspect_err(|error| {
                self.last_error = Some(error.to_string());
            })?;
        } else {
            self.missing_assets_directory = Some(assets_root);
        }
        // 场景文件目录（scenes/）。
        let scenes_root = project_root.join("scenes");
        if scenes_root.is_dir() {
            collect_files(&scenes_root, &mut found).inspect_err(|error| {
                self.last_error = Some(error.to_string());
            })?;
        }
        // Lua 脚本目录（scripts/）：让脚本也出现在资源浏览器中。
        let scripts_root = project_root.join("scripts");
        if scripts_root.is_dir() {
            collect_files(&scripts_root, &mut found).inspect_err(|error| {
                self.last_error = Some(error.to_string());
            })?;
        }
        // UI 预设目录（ui/）：只收 `.ui.json`，不把 provenance 边车之类的普通 JSON
        // 当成场景资源去导入；双击由资源面板交给 UI Studio。
        let ui_root = project_root.join("ui");
        if ui_root.is_dir() {
            let mut ui_files = Vec::new();
            collect_files(&ui_root, &mut ui_files).inspect_err(|error| {
                self.last_error = Some(error.to_string());
            })?;
            found.extend(
                ui_files
                    .into_iter()
                    .filter(|(path, _)| is_ui_document(path)),
            );
        }
        found.sort_by(|a, b| a.0.cmp(&b.0));

        let mut database = ResourceDatabase::open(project_root)?;
        // 导入器版本只取决于 kind，整个扫描共用一份注册表（不必每文件重建）。
        let importer_registry = rustlua_assets_import::full_registry();
        let mut disk_assets = Vec::with_capacity(found.len());
        // 已注册到数据库的条目延迟到 reconcile+传播后再重建，确保 UI 展示的
        // 状态反映最新数据库（依赖断链标 Invalid、文件删除标 Missing 等）。
        // 第四列 = "本轮新建的记录"（外部移动会先建占位，再由内容认领合并回原 ID）。
        let mut registered: Vec<(PathBuf, ResourceKind, AssetId, bool)> = Vec::new();
        // 本轮看到的文件签名：判断"已尝试过的资源内容是否又变了"。
        self.current_signatures.clear();
        for (path, modified) in found {
            let relative = path
                .strip_prefix(project_root)
                .expect("asset path must be inside project root")
                .to_path_buf();
            self.current_signatures.insert(relative.clone(), modified);
            // `.ui.json` 是编辑器文档，不是可导入资产：给它一条 Ready 的资源行，
            // 但绝不注册进 ResourceDatabase（否则会被 Scene 导入器当成场景去 cook）。
            if is_ui_document(&relative) {
                self.entries.push(ResourceEntry {
                    path: relative,
                    kind: ResourceKind::Other,
                    status: ResourceState::Ready,
                    asset_id: None,
                    error: None,
                });
                continue;
            }
            disk_assets.push(DiskAsset {
                path: relative.clone(),
                modified,
            });
            let kind = ResourceKind::from_path(&path);
            if kind == ResourceKind::Other {
                self.entries.push(ResourceEntry {
                    path: relative,
                    kind,
                    status: ResourceState::ImportFailed,
                    asset_id: None,
                    error: Some("不支持的资源类型".to_owned()),
                });
                continue;
            }

            // 统一从 ImporterRegistry 取版本：assetc 与编辑器同源，避免版本漂移。
            // core 拆分后 builtin() 不含 Scene/Prefab 导入器，必须用完整注册表。
            let importer_version = importer_registry
                .get(kind)
                .map(rustlua_assets::importer::Importer::version)
                .unwrap_or(kind.token());
            let was_registered = database.find_by_path(&relative).ok().flatten().is_some();
            match database.register(&relative, kind, importer_version) {
                Ok(asset_id) => registered.push((relative, kind, asset_id, !was_registered)),
                Err(error) => {
                    self.entries.push(ResourceEntry {
                        path: relative,
                        kind,
                        status: ResourceState::ImportFailed,
                        asset_id: None,
                        error: Some(error.to_string()),
                    });
                }
            }
        }

        // 用本次扫描结果协调状态（变更/删除/移出扫描根）。
        let mut scan_roots = Vec::new();
        for dir in ["assets", "scenes", "scripts", "ui"] {
            if project_root.join(dir).is_dir() {
                scan_roots.push(PathBuf::from(dir));
            }
        }
        database.reconcile(&disk_assets, &scan_roots);
        // 编辑器之外发生的改名/移动（git mv、资源管理器拖动）：按内容 hash 认领回原
        // AssetId 并写迁移日志。只解决"身份别丢"，场景文本里的旧路径仍由
        // apply_unresolved 报出来，等作者改引用。
        if database.has_move_candidates() {
            for (relative, kind, asset_id, newly_registered) in registered.iter_mut() {
                if !*newly_registered {
                    continue;
                }
                let Ok(bytes) = fs::read(project_root.join(&*relative)) else {
                    continue;
                };
                let content_hash = rustlua_assets::hash::content_hash(&bytes);
                if let Ok(Some(adopted)) =
                    database.adopt_moved_source(&*relative, *kind, &content_hash)
                {
                    *asset_id = adopted;
                    *newly_registered = false;
                }
            }
        }

        // 重算依赖边并传播失效：场景/预制体/脚本引用的资源被删除、导入失败
        // 或已变更时，消费者标 Invalid/Stale；依赖恢复后撤销回可消费状态。
        let unresolved = recompute_edges(&mut database, &|path| {
            fs::read_to_string(project_root.join(path)).ok()
        });
        // 引用了根本不存在的路径（写错/外部改名后未改引用）也必须标 Invalid。
        // 先清上一轮标记，修好引用才能恢复；UI 文档是编辑器文档、不是可导入资产。
        database.clear_self_invalid();
        let unresolved: Vec<_> = unresolved
            .into_iter()
            .filter(|missing| {
                !is_ui_document(&missing.path)
                    && scan_roots
                        .iter()
                        .any(|root_dir| missing.path.starts_with(root_dir))
            })
            .collect();
        rustlua_assets::dependency::apply_unresolved(&mut database, &unresolved);
        database.propagate_invalidation();

        if let Err(error) = database.save() {
            self.last_error = Some(error.to_string());
            return Err(error.into());
        }

        // 用 reconcile+传播后的最新状态重建条目，并恢复按路径排序的展示顺序。
        for (relative, kind, asset_id, _) in registered {
            let record = database
                .get(asset_id)
                .expect("registered asset must be present in database");
            self.entries.push(ResourceEntry {
                path: relative,
                kind,
                status: record.status,
                asset_id: Some(asset_id),
                error: record.error.clone(),
            });
        }
        self.entries.sort_by(|a, b| a.path.cmp(&b.path));

        // 产出待导入资源：未导入/变更/丢失的都算，但**同一内容只自动尝试一次**
        // （`import_attempted` 存的是尝试时的签名）——否则一个永远到不了 `Ready` 的资源会让
        // `start_resource_import` 每帧重开"导入资源"弹窗（见字段注释）。内容变了签名就变，
        // 自然重新排队。Invalid（依赖断链）不加入——重导消费者自己无法修复，等依赖恢复后
        // 传播自动撤销。
        self.recompute_pending();
        self.last_refresh = Some(SystemTime::now());
        Ok(())
    }

    /// 按当前条目与"已尝试"签名表重算待导入队列（`refresh` 与
    /// `adopt_from` 共用）。
    fn recompute_pending(&mut self) {
        let attempted = &self.import_attempted;
        self.pending_imports = self
            .entries
            .iter()
            .filter_map(|entry| {
                let id = entry.asset_id?;
                if entry.kind == ResourceKind::Other || entry.status == ResourceState::Invalid {
                    return None;
                }
                let needs_import = matches!(
                    entry.status,
                    ResourceState::Discovered
                        | ResourceState::Stale
                        | ResourceState::Missing
                        | ResourceState::ImportFailed
                ) && attempted.get(&entry.path)
                    != Some(&self.signature_of(&entry.path));
                needs_import.then_some((id, entry.path.clone()))
            })
            .collect();
    }
}

/// `.ui.json` 的完整后缀是两段（`shop.ui.json`），不能只看 `extension()`。
/// 单独抽出来，让资源扫描、资源面板双击与测试共用同一判定。
pub fn is_ui_document(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.to_ascii_lowercase().ends_with(".ui.json"))
}

fn collect_files(
    directory: &Path,
    output: &mut Vec<(PathBuf, u64)>,
) -> Result<(), ResourceBrowserError> {
    let mut children = fs::read_dir(directory)
        .map_err(|error| ResourceBrowserError::Io {
            path: directory.to_path_buf(),
            message: error.to_string(),
        })?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| ResourceBrowserError::Io {
            path: directory.to_path_buf(),
            message: error.to_string(),
        })?;
    children.sort_by_key(|entry| entry.path());
    for child in children {
        let path = child.path();
        let file_type = child
            .file_type()
            .map_err(|error| ResourceBrowserError::Io {
                path: path.clone(),
                message: error.to_string(),
            })?;
        if file_type.is_dir() {
            collect_files(&path, output)?;
        } else if file_type.is_file() {
            // 用 DirEntry::metadata() 复用目录枚举已取得的元数据，避免每文件再 stat 一次。
            let modified = modified_nanos(&child)?;
            output.push((path, modified));
        }
    }
    Ok(())
}

fn modified_nanos(entry: &fs::DirEntry) -> Result<u64, ResourceBrowserError> {
    let modified = entry
        .metadata()
        .and_then(|metadata| metadata.modified())
        .map_err(|error| ResourceBrowserError::Io {
            path: entry.path(),
            message: error.to_string(),
        })?;
    Ok(modified
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos() as u64)
        .unwrap_or(0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_root(label: &str) -> PathBuf {
        std::env::temp_dir().join(format!("rustlua-m5-05-{label}-{}", std::process::id()))
    }

    fn file(root: &Path, relative: &str, contents: &[u8]) {
        let path = root.join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::File::create(path).unwrap().write_all(contents).unwrap();
    }

    /// 改内容，并把 mtime 显式拨到比改动前更晚的一刻。
    ///
    /// 只写内容**不保证签名变化**：文件系统时间戳有粒度（也会在同一时间片内复用），
    /// 紧接着的第二次写回可能拿到和第一次相同的 mtime；去重按 mtime 签名比较，
    /// 于是"内容变了要自动重试"的用例在负载高的 runner 上偶发红（本地通常秒过）。
    /// `File::set_modified` 给出确定性的更晚 mtime——比 `sleep(1.1s)` 快，也不依赖时钟粒度。
    fn rewrite_with_newer_mtime(root: &Path, relative: &str, contents: &[u8]) {
        let path = root.join(relative);
        let previous = fs::metadata(&path).and_then(|meta| meta.modified()).ok();
        file(root, relative, contents);
        let newer = previous.map_or_else(SystemTime::now, |previous| {
            previous + std::time::Duration::from_secs(2)
        });
        fs::File::options()
            .write(true)
            .open(&path)
            .expect("rewritten file must be openable")
            .set_modified(newer)
            .expect("set_modified must succeed for a file we just wrote");
    }

    fn unique_suffix() -> u128 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock should be valid")
            .as_nanos()
    }

    fn sample_project_root() -> PathBuf {
        rustlua_infra::games_dir().join("examples").join("game_api")
    }

    fn copy_file(from: &Path, to: &Path) -> std::io::Result<()> {
        if let Some(parent) = to.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::copy(from, to)?;
        Ok(())
    }

    fn copy_dir(from: &Path, to: &Path) -> std::io::Result<()> {
        fs::create_dir_all(to)?;
        for entry in fs::read_dir(from)? {
            let entry = entry?;
            let src = entry.path();
            let dst = to.join(entry.file_name());
            if entry.file_type()?.is_dir() {
                copy_dir(&src, &dst)?;
            } else {
                copy_file(&src, &dst)?;
            }
        }
        Ok(())
    }

    fn copy_sample_project(label: &str) -> Option<PathBuf> {
        let source = sample_project_root();
        if !source.join("project.toml").is_file() {
            return None;
        }
        let root = std::env::temp_dir().join(format!(
            "rustlua-m14-02-{label}-{}-{}",
            std::process::id(),
            unique_suffix()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        copy_file(&source.join("project.toml"), &root.join("project.toml")).unwrap();
        copy_dir(&source.join("scripts"), &root.join("scripts")).unwrap();
        copy_dir(&source.join("scenes"), &root.join("scenes")).unwrap();
        copy_dir(&source.join("assets"), &root.join("assets")).unwrap();
        Some(root)
    }

    fn replace_in_file(path: &Path, from: &str, to: &str) {
        let text = fs::read_to_string(path).unwrap();
        assert!(
            text.contains(from),
            "expected {} to contain {from}",
            path.display()
        );
        fs::write(path, text.replace(from, to)).unwrap();
    }

    #[test]
    fn refresh_scans_supported_and_unsupported_files() {
        let root = temp_root("scan");
        file(&root, "assets/player.png", b"png");
        file(&root, "assets/scripts/player.lua", b"return {}");
        file(&root, "assets/readme.txt", b"text");
        let mut browser = ResourceBrowserState::new();
        browser.refresh(&root).unwrap();
        assert_eq!(browser.entries().len(), 3);
        assert_eq!(browser.entries()[0].path_string(), "assets/player.png");
        assert_eq!(browser.entries()[0].status, ResourceState::Discovered);
        assert_eq!(
            browser
                .entries()
                .iter()
                .find(|entry| entry.path_string() == "assets/readme.txt")
                .and_then(|entry| entry.error.as_deref()),
            Some("不支持的资源类型")
        );
        assert_eq!(browser.refresh_count(), 1);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn refresh_shows_ui_documents_without_importing_them() {
        let root = temp_root("ui-documents");
        file(&root, "assets/player.png", b"png");
        file(&root, "ui/forge.ui.json", b"{\"spec_version\":1}");
        // provenance 边车是普通 JSON，不能混进资源树，更不能被当成场景去导入。
        file(&root, "ui/provenance/forge_bg.json", b"{}");
        let mut browser = ResourceBrowserState::new();
        browser.refresh(&root).unwrap();
        let entry = browser
            .entries()
            .iter()
            .find(|entry| entry.path_string() == "ui/forge.ui.json")
            .expect("UI 预设必须出现在资源浏览器里");
        assert_eq!(entry.kind, ResourceKind::Other);
        assert_eq!(entry.status, ResourceState::Ready);
        assert!(entry.asset_id.is_none());
        assert!(entry.error.is_none());
        assert!(
            !browser
                .entries()
                .iter()
                .any(|entry| entry.path_string().contains("provenance")),
            "provenance 边车不应出现在资源树：{:?}",
            browser
                .entries()
                .iter()
                .map(ResourceEntry::path_string)
                .collect::<Vec<_>>()
        );
        assert!(
            !browser
                .pending_imports()
                .iter()
                .any(|(_, path)| path.starts_with("ui")),
            "UI 预设不得进入导入队列"
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn sample_project_lists_ui_presets() {
        let root = sample_project_root();
        if !root.join("ui/forge.ui.json").is_file() {
            return;
        }
        let mut browser = ResourceBrowserState::new();
        browser.refresh(&root).unwrap();
        let paths: Vec<String> = browser
            .entries()
            .iter()
            .map(ResourceEntry::path_string)
            .collect();
        assert!(
            paths.iter().any(|path| path == "ui/forge.ui.json"),
            "示例工程的 UI 预设必须出现在资源列表：{paths:?}"
        );
    }

    #[test]
    fn refresh_registers_audio_ogg_wav_and_mp3() {
        let root = temp_root("audio");
        file(&root, "assets/audio/attack.ogg", b"ogg");
        file(&root, "assets/audio/bgm.wav", b"wav");
        file(&root, "assets/audio/theme.mp3", b"mp3");
        file(&root, "assets/readme.txt", b"text");
        let mut browser = ResourceBrowserState::new();
        browser.refresh(&root).unwrap();
        let audio: Vec<_> = browser
            .entries()
            .iter()
            .filter(|entry| entry.kind == ResourceKind::Audio)
            .map(|entry| entry.path_string())
            .collect();
        assert_eq!(
            audio.len(),
            3,
            "ogg, wav and mp3 recognized as audio: {audio:?}"
        );
        assert!(
            browser
                .entries()
                .iter()
                .filter(|entry| entry.kind == ResourceKind::Audio)
                .all(|entry| entry.status == ResourceState::Discovered),
            "audio files registered into the resource database"
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn refresh_scans_lua_scripts_from_scripts_dir() {
        let root = temp_root("scripts");
        file(&root, "assets/player.png", b"png");
        file(&root, "scripts/main.lua", b"return {}");
        file(&root, "scripts/ui/hud.lua", b"return {}");
        let mut browser = ResourceBrowserState::new();
        browser.refresh(&root).unwrap();
        let lua: Vec<_> = browser
            .entries()
            .iter()
            .filter(|entry| entry.kind == ResourceKind::LuaScript)
            .map(|entry| entry.path_string())
            .collect();
        assert_eq!(lua, vec!["scripts/main.lua", "scripts/ui/hud.lua"]);
        let _ = fs::remove_dir_all(root);
    }

    /// A3：类型过滤词（`t:` / `type:`）三种写法都认，且与路径词是 AND。
    #[test]
    fn type_filter_accepts_token_label_and_extension_and_ands_with_path_words() {
        let root = temp_root("type-filter");
        file(&root, "assets/UI/Button.PNG", b"png");
        file(&root, "assets/hero.png", b"png");
        file(&root, "assets/heroes.lua", b"return {}");
        file(&root, "assets/hero.atlas", b"texture=assets/hero.png");
        let mut browser = ResourceBrowserState::new();
        browser.refresh(&root).unwrap();

        browser.set_filter("t:png");
        let textures: Vec<String> = browser
            .visible_entries()
            .iter()
            .map(|entry| entry.path_string())
            .collect();
        assert_eq!(textures.len(), 2, "两个 PNG：{textures:?}");
        assert!(
            textures
                .iter()
                .all(|path| path.ends_with(".PNG") || path.ends_with(".png"))
        );

        // 稳定 token 与中文家族名同样有效。
        browser.set_filter("t:texture");
        assert_eq!(browser.visible_entries().len(), 2);
        browser.set_filter("t:纹理");
        assert_eq!(browser.visible_entries().len(), 2);

        // 与路径词 AND：只剩符合两者的那一个。
        browser.set_filter("hero t:png");
        let both = browser.visible_entries();
        assert_eq!(both.len(), 1);
        assert_eq!(both[0].path_string(), "assets/hero.png");

        // 不认识的类型词 ⇒ 空集合（而不是"忽略这一词"造成假命中）。
        browser.set_filter("t:nonexistent");
        assert!(browser.visible_entries().is_empty());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn filter_matches_case_insensitive_relative_path() {
        let root = temp_root("filter");
        file(&root, "assets/UI/Button.PNG", b"png");
        file(&root, "assets/player.lua", b"return {}");
        let mut browser = ResourceBrowserState::new();
        browser.refresh(&root).unwrap();
        browser.set_filter("button");
        let visible = browser.visible_entries();
        assert_eq!(visible.len(), 1);
        assert_eq!(visible[0].path_string(), "assets/UI/Button.PNG");
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn refresh_picks_up_new_file_and_keeps_database_identity() {
        let root = temp_root("refresh");
        file(&root, "assets/player.png", b"png");
        let mut browser = ResourceBrowserState::new();
        browser.refresh(&root).unwrap();
        let id = browser.entries()[0].asset_id;
        file(&root, "assets/enemy.png", b"png");
        browser.refresh(&root).unwrap();
        assert_eq!(browser.entries().len(), 2);
        assert_eq!(
            browser
                .entries()
                .iter()
                .find(|e| e.path_string() == "assets/player.png")
                .unwrap()
                .asset_id,
            id
        );
        assert_eq!(browser.refresh_count(), 2);
        let _ = fs::remove_dir_all(root);
    }

    /// 编辑器之外发生的移动（`git mv`/资源管理器）：保留 AssetId 并写迁移日志。
    #[test]
    fn external_move_keeps_database_identity_and_journals_the_move() {
        let root = temp_root("external-move");
        file(&root, "assets/player.png", b"png");
        let mut browser = ResourceBrowserState::new();
        browser.refresh(&root).unwrap();
        let id = browser.entries()[0].asset_id.expect("player registered");
        // 导入过才有内容指纹可供认领（现实里编辑器会先跑后台导入）。
        let mut database = ResourceDatabase::open(&root).unwrap();
        let content_hash = rustlua_assets::hash::content_hash(b"png");
        database
            .mark_ready(id, ".cache/cache/player", content_hash)
            .unwrap();
        database.save().unwrap();
        drop(database);

        fs::rename(root.join("assets/player.png"), root.join("assets/hero.png")).unwrap();
        browser.refresh(&root).unwrap();
        let moved = browser
            .entries()
            .iter()
            .find(|entry| entry.path_string() == "assets/hero.png")
            .expect("renamed asset visible");
        assert_eq!(moved.asset_id, Some(id), "外部移动必须保留原 AssetId");
        let journal = fs::read_to_string(root.join(".cache/migrations.log")).unwrap();
        assert!(journal.contains("\tmove\t"), "迁移日志缺少 move：{journal}");
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn refresh_produces_pending_imports_for_discovered_files() {
        let root = temp_root("pending");
        file(&root, "assets/player.png", b"png");
        file(&root, "assets/readme.txt", b"text");
        let mut browser = ResourceBrowserState::new();
        browser.refresh(&root).unwrap();
        let pending = browser.pending_imports().to_vec();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].1, PathBuf::from("assets/player.png"));
        assert_eq!(pending[0].0, browser.entries()[0].asset_id.unwrap());
        let _ = fs::remove_dir_all(root);
    }

    /// **回归**（第 49 轮）：一个永远到不了 `Ready` 的资源不得让"导入资源"弹窗每帧重开。
    ///
    /// 触发链：`start_resource_import` 每帧检查 `pending_imports`；只要它非空就再起一次导入，
    /// 弹窗随之重开。旧实现只对 `ImportFailed` 记住"已尝试"，于是 `Discovered`/`Stale`/
    /// `Missing` 的资源每次刷新都重新排队 → 弹窗（和后台线程）无限重复。
    /// 现在按**文件签名**记：同一内容只自动尝试一次；内容变化或用户显式刷新才重排。
    #[test]
    fn unchanged_assets_are_not_retried_after_attempt() {
        let root = temp_root("no-loop");
        file(&root, "assets/player.png", b"png");
        let mut browser = ResourceBrowserState::new();
        browser.refresh(&root).unwrap();
        let pending = browser.pending_imports().to_vec();
        assert_eq!(pending.len(), 1);

        // 模拟"导入跑完了但状态没变"（该资源类型没真正注册 / 文件已缺失等）。
        browser.record_import_attempts(&pending);
        browser.refresh(&root).unwrap();
        assert!(
            browser.pending_imports().is_empty(),
            "同一内容不得自动重试，否则导入弹窗每帧重开"
        );
        // 再刷新几次也必须保持空（弹窗不会自己回来）。
        browser.refresh(&root).unwrap();
        assert!(browser.pending_imports().is_empty());

        // 用户显式刷新（资源面板「刷新」/菜单「刷新资源」）→ 强制重新排队。
        browser.clear_import_attempts();
        browser.refresh(&root).unwrap();
        assert_eq!(browser.pending_imports().len(), 1, "显式刷新必须能强制重试");

        // 文件内容变化 → 签名变化 → 自动重新排队（与 staled_files 那条门一致）。
        let pending = browser.pending_imports().to_vec();
        browser.record_import_attempts(&pending);
        rewrite_with_newer_mtime(&root, "assets/player.png", b"png3");
        browser.refresh(&root).unwrap();
        assert_eq!(
            browser.pending_imports().len(),
            1,
            "内容变了就该自动再试一次"
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn failed_imports_are_not_automatically_retried_after_attempt() {
        let root = temp_root("attempted");
        file(&root, "assets/player.png", b"png");
        let mut browser = ResourceBrowserState::new();
        browser.refresh(&root).unwrap();
        let pending = browser.pending_imports().to_vec();
        assert_eq!(pending.len(), 1);
        // 模拟导入失败：DB 标 ImportFailed，并记录已尝试。
        {
            let mut db = ResourceDatabase::open(&root).unwrap();
            let record = db.find_by_path("assets/player.png").unwrap().unwrap();
            db.mark_failed(record.id, "模拟失败").unwrap();
            db.save().unwrap();
        }
        browser.record_import_attempts(&pending);
        browser.refresh(&root).unwrap();
        assert!(
            browser.pending_imports().is_empty(),
            "attempted+failed 资源不再自动重试"
        );
        let _ = fs::remove_dir_all(root);
    }

    /// **回归**（本轮报障）：去重守卫必须跨刷新存活。
    ///
    /// 生产路径里 `poll_resource_refresh` 用后台 worker 产出的**全新**状态整体替换
    /// `self.resources`（worker 的 `import_attempted` 是空的）。若不把旧状态的
    /// 已尝试签名搬过来，`unchanged_assets_are_not_retried_after_attempt` 的守卫只在
    /// "同一对象连续 refresh" 的测试里成立，真实编辑器里每次刷新都会把未就绪资源
    /// 重新排队 → "导入资源"弹窗无限重开、进度条反复停在 100% 进行中。
    #[test]
    fn attempted_dedup_survives_state_replacement() {
        let root = temp_root("state-replace");
        file(&root, "assets/player.png", b"png");
        // 第一轮刷新（模拟刷新 J1 落地后的状态）：产出待导入项。
        let mut applied = ResourceBrowserState::new();
        applied.refresh(&root).unwrap();
        let pending = applied.pending_imports().to_vec();
        assert_eq!(pending.len(), 1);
        // 导入启动：记录已尝试签名（模拟 start_resource_import 的 record_import_attempts）。
        applied.record_import_attempts(&pending);

        // 导入完成后再刷新：worker 产出全新状态（import_attempted 为空），
        // 主线程应用前必须 adopt_from 旧状态，否则去重失效。
        let mut worker_state = ResourceBrowserState::new();
        worker_state.refresh(&root).unwrap();
        assert!(
            worker_state.pending_imports().len() == 1,
            "worker 全新状态没有去重记录，待导入项重新出现"
        );
        worker_state.adopt_from(&applied);
        assert!(
            worker_state.pending_imports().is_empty(),
            "preserve 后同一内容不得再次排队"
        );
        // 再模拟几轮刷新替换：必须持续保持空（弹窗不会自己回来）。
        for _ in 0..3 {
            let mut next = ResourceBrowserState::new();
            next.refresh(&root).unwrap();
            next.adopt_from(&worker_state);
            assert!(next.pending_imports().is_empty());
            worker_state = next;
        }
        // 内容变化后签名不同 → 自动重新排队（语义不被破坏）。
        rewrite_with_newer_mtime(&root, "assets/player.png", b"png3");
        let mut changed = ResourceBrowserState::new();
        changed.refresh(&root).unwrap();
        changed.adopt_from(&worker_state);
        assert_eq!(
            changed.pending_imports().len(),
            1,
            "内容变了就该自动再试一次"
        );
        let _ = fs::remove_dir_all(root);
    }

    /// **回归**（本轮报障）：外部删掉 `ui/shop.ui.json` 后，资源面板还挂着这一行。
    ///
    /// 资源目录树按 `(filter, refresh_count)` 缓存；而后台刷新产出的是**全新**状态，
    /// 每次都是从零起算、`refresh_count` 恒为 1。主线程接线时不把旧计数接上，缓存键
    /// 自第一次刷新之后就不再变化，树永远复用第一次画出来的那份——删除（新增同理）
    /// 永远不会反映到面板里。`refresh_count` 必须跨状态替换保持单调递增。
    #[test]
    fn refresh_count_stays_monotonic_across_state_replacement() {
        let root = temp_root("count-monotonic");
        file(&root, "assets/player.png", b"png");
        let mut applied = ResourceBrowserState::new();
        applied.refresh(&root).unwrap();
        applied.refresh(&root).unwrap();
        assert_eq!(applied.refresh_count(), 2);

        // worker 的每个状态都只扫过一次。
        let mut worker_state = ResourceBrowserState::new();
        worker_state.refresh(&root).unwrap();
        assert_eq!(worker_state.refresh_count(), 1);
        worker_state.adopt_from(&applied);
        assert_eq!(
            worker_state.refresh_count(),
            3,
            "接线后的计数必须比旧值大，否则以它为键的 UI 缓存永远命中旧结果"
        );

        // 连续多轮替换也必须一直递增。
        for expected in 4..=6 {
            let mut next = ResourceBrowserState::new();
            next.refresh(&root).unwrap();
            next.adopt_from(&worker_state);
            assert_eq!(next.refresh_count(), expected);
            worker_state = next;
        }
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn staled_files_are_pending_even_after_attempt() {
        let root = temp_root("pending-stale");
        file(&root, "assets/player.png", b"png");
        let mut browser = ResourceBrowserState::new();
        browser.refresh(&root).unwrap();
        let pending = browser.pending_imports().to_vec();
        browser.record_import_attempts(&pending);
        // 修改文件内容 → mtime 变化 → reconcile 转 Stale → 应重新待导入。
        // 用 `set_modified` 显式拨后 mtime：文件系统时间戳粒度/复用会让紧接着的写回
        // 拿到同一时间戳，靠 `sleep(1.1s)` 既不快也不够可靠。
        rewrite_with_newer_mtime(&root, "assets/player.png", b"png2");
        browser.refresh(&root).unwrap();
        assert_eq!(browser.pending_imports().len(), 1);
        let _ = fs::remove_dir_all(root);
    }

    /// **回归**（TankBattle 报障「资源扫描失败：资源目录不存在 …\\assets」）：
    /// `assets/` 是可选目录，缺失时刷新不得失败；`scenes/`、`scripts/`、`ui/` 照常
    /// 扫到，缺失本身作为警告交给面板，而不是把整个工程判成打不开。
    #[test]
    fn missing_assets_directory_is_a_warning_not_a_scan_failure() {
        let root = temp_root("missing");
        file(&root, "scripts/main.lua", b"return {}");
        file(&root, "scenes/main.scene", b"[scene]\n");
        file(&root, "ui/shop.ui.json", b"{\"spec_version\":1}");
        let assets_root = root.join("assets");

        let mut browser = ResourceBrowserState::new();
        browser
            .refresh(&root)
            .expect("缺 assets 目录不能让扫描失败");
        assert!(browser.last_error().is_none(), "缺目录不是错误状态");
        assert_eq!(
            browser.missing_assets_directory(),
            Some(assets_root.as_path())
        );
        let paths: Vec<String> = browser
            .entries()
            .iter()
            .map(ResourceEntry::path_string)
            .collect();
        assert_eq!(
            paths,
            vec!["scenes/main.scene", "scripts/main.lua", "ui/shop.ui.json"],
            "没有 assets/ 也必须扫到场景、脚本与 UI 预设"
        );

        // 建好目录再刷新：警告消失，回到正常扫描。
        fs::create_dir_all(&assets_root).unwrap();
        browser.refresh(&root).unwrap();
        assert!(browser.missing_assets_directory().is_none());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn refresh_marks_scene_invalid_when_dependency_missing() {
        let root = temp_root("invalid-dep");
        file(&root, "assets/player.png", b"png");
        file(
            &root,
            "scenes/main.scene",
            b"[scene]\nSprite texture=assets/player.png;size=32\n",
        );
        let mut browser = ResourceBrowserState::new();
        browser.refresh(&root).unwrap();
        // 删除被场景引用的纹理 → 刷新后场景标 Invalid（断链）。
        fs::remove_file(root.join("assets/player.png")).unwrap();
        browser.refresh(&root).unwrap();
        let scene = browser
            .entries()
            .iter()
            .find(|entry| entry.path_string() == "scenes/main.scene")
            .expect("scene registered");
        assert_eq!(scene.status, ResourceState::Invalid);
        assert!(
            scene.error.as_deref().unwrap_or("").contains("缺失"),
            "error 应说明依赖缺失：{:?}",
            scene.error
        );
        let _ = fs::remove_dir_all(root);
    }

    /// P3-E01-4b：`.anim` 是资源浏览器里的**一等行**——不是 Other，也不是「不支持的资源类型」；
    /// 它进待导入队列（编辑器会跑真实导入器校验），并被场景里的 `AnimationPlayer clip=`
    /// 引用成依赖边（提取规则见 `rustlua_assets::dependency`）。
    #[test]
    fn anim_files_are_first_class_resources() {
        let root = temp_root("anim-asset");
        file(
            &root,
            "assets/anim/spin.anim",
            b"version=1\nname=spin\nduration=1\nlooped=false\ntrack=Transform.position;interp=linear;keys=0:0,0;1:4,0\n",
        );
        let mut browser = ResourceBrowserState::new();
        browser.refresh(&root).unwrap();

        let anim = browser
            .entries()
            .iter()
            .find(|entry| entry.path_string() == "assets/anim/spin.anim")
            .expect(".anim must be registered");
        assert_eq!(anim.kind, ResourceKind::Animation);
        assert!(anim.asset_id.is_some(), "资源库必须为 .anim 建记录");
        assert!(
            browser
                .pending_imports()
                .iter()
                .any(|(_, path)| path == &PathBuf::from("assets/anim/spin.anim")),
            "未导入的 .anim 要进待导入队列，编辑器才会跑导入器校验"
        );
        let _ = fs::remove_dir_all(root);
    }

    /// 批 E（`docs/63`）：图集在资源浏览器里是一行**真资产**，并且
    /// `scene → atlas → texture` 两级边参与失效传导；`#区域名` 后缀不参与建边。
    #[test]
    fn atlas_rows_display_and_chain_texture_to_scene() {
        let root = temp_root("atlas-chain");
        file(&root, "assets/atlases/hero-0.png", b"png");
        file(
            &root,
            "assets/atlases/hero.atlas",
            b"atlas_version=1\ntexture=assets/atlases/hero-0.png\nregion\twalk\t2\t2\t32\t16\n",
        );
        file(
            &root,
            "scenes/main.scene",
            b"component 1 Sprite texture=assets/atlases/hero.atlas#walk;size=32x16\n",
        );
        let entry = |browser: &ResourceBrowserState, relative: &str| {
            browser
                .entries()
                .iter()
                .find(|entry| entry.path_string() == relative)
                .unwrap_or_else(|| panic!("{relative} 未登记"))
                .clone()
        };

        let mut browser = ResourceBrowserState::new();
        browser.refresh(&root).unwrap();
        assert_eq!(
            entry(&browser, "assets/atlases/hero.atlas").kind,
            ResourceKind::Atlas,
            "`.atlas` 必须归到图集家族而不是 Other"
        );
        assert!(
            browser
                .pending_imports()
                .iter()
                .any(|(_, path)| path == &PathBuf::from("assets/atlases/hero.atlas")),
            "未导入的图集要进待导入队列，编辑器才会跑真实校验"
        );

        // 把三者标成 Ready，再改源图内容：变更应沿 atlas→texture 边传导。
        {
            let mut db = ResourceDatabase::open(&root).unwrap();
            for (relative, hash) in [
                ("assets/atlases/hero-0.png", "h-tex"),
                ("assets/atlases/hero.atlas", "h-atlas"),
                ("scenes/main.scene", "h-scene"),
            ] {
                let record = db.find_by_path(relative).unwrap().unwrap();
                db.mark_ready(record.id, format!("cache/{relative}"), hash)
                    .unwrap();
            }
            db.save().unwrap();
        }
        file(&root, "assets/atlases/hero-0.png", b"png2");
        browser.refresh(&root).unwrap();
        assert_eq!(
            entry(&browser, "assets/atlases/hero-0.png").status,
            ResourceState::Stale,
            "源图自身变更"
        );
        assert_eq!(
            entry(&browser, "assets/atlases/hero.atlas").status,
            ResourceState::Stale,
            "源图变化沿 atlas→texture 边弄脏图集"
        );
        assert_eq!(
            entry(&browser, "scenes/main.scene").status,
            ResourceState::Stale,
            "再沿 scene→atlas 边传导"
        );
        assert!(
            browser
                .pending_imports()
                .iter()
                .any(|(_, path)| path == &PathBuf::from("assets/atlases/hero.atlas")),
            "变脏的图集重新排队重导入"
        );

        // 删掉图集文件：场景按图集路径断链（`#walk` 只在使用点解析）。
        fs::remove_file(root.join("assets/atlases/hero.atlas")).unwrap();
        browser.refresh(&root).unwrap();
        let scene = entry(&browser, "scenes/main.scene");
        assert_eq!(scene.status, ResourceState::Invalid);
        assert!(
            scene
                .error
                .as_deref()
                .unwrap_or("")
                .contains("assets/atlases/hero.atlas"),
            "断链文案要指出图集路径而非带 # 的原始引用：{:?}",
            scene.error
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn pending_imports_exclude_invalid() {
        let root = temp_root("pending-invalid");
        file(&root, "assets/player.png", b"png");
        file(
            &root,
            "scenes/main.scene",
            b"[scene]\nSprite texture=assets/player.png;size=32\n",
        );
        let mut browser = ResourceBrowserState::new();
        browser.refresh(&root).unwrap();
        fs::remove_file(root.join("assets/player.png")).unwrap();
        browser.refresh(&root).unwrap();
        assert!(
            browser
                .pending_imports()
                .iter()
                .all(|(_, path)| path != &PathBuf::from("scenes/main.scene")),
            "Invalid 断链资源不进入待导入队列"
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn refresh_restores_ready_when_dependency_returns() {
        let root = temp_root("restore");
        file(&root, "assets/player.png", b"png");
        file(
            &root,
            "scenes/main.scene",
            b"[scene]\nSprite texture=assets/player.png;size=32\n",
        );
        let mut browser = ResourceBrowserState::new();
        browser.refresh(&root).unwrap();
        // 导入依赖纹理 → Ready。
        {
            let mut db = ResourceDatabase::open(&root).unwrap();
            let record = db.find_by_path("assets/player.png").unwrap().unwrap();
            db.mark_ready(record.id, "cache/player.png", "h1").unwrap();
            db.save().unwrap();
        }
        // 删除依赖 → 场景 Invalid。
        fs::remove_file(root.join("assets/player.png")).unwrap();
        browser.refresh(&root).unwrap();
        let scene = browser
            .entries()
            .iter()
            .find(|entry| entry.path_string() == "scenes/main.scene")
            .expect("scene registered");
        assert_eq!(scene.status, ResourceState::Invalid);
        // 恢复依赖 → 撤销 Invalid，场景回到可消费状态（依赖重写后为 Stale）。
        file(&root, "assets/player.png", b"png");
        browser.refresh(&root).unwrap();
        let scene = browser
            .entries()
            .iter()
            .find(|entry| entry.path_string() == "scenes/main.scene")
            .expect("scene registered");
        assert_ne!(scene.status, ResourceState::Invalid);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn sample_project_resource_rename_marks_consumers_invalid_and_recovers_after_fix() {
        let Some(root) = copy_sample_project("rename-fix") else {
            return;
        };
        let old_path = root.join("assets/textures/slime.png");
        let new_rel = "assets/textures/slime-renamed.png";
        let new_path = root.join(new_rel);
        let mut browser = ResourceBrowserState::new();

        browser.refresh(&root).unwrap();
        fs::rename(&old_path, &new_path).unwrap();
        browser.refresh(&root).unwrap();

        let invalid_paths: Vec<_> = browser
            .entries()
            .iter()
            .filter(|entry| entry.status == ResourceState::Invalid)
            .map(|entry| entry.path_string())
            .collect();
        assert!(
            invalid_paths.contains(&"assets/prefabs/slime_green.prefab".to_owned()),
            "green prefab should become invalid after texture rename: {invalid_paths:?}"
        );
        assert!(
            invalid_paths.contains(&"assets/prefabs/slime_red.prefab".to_owned()),
            "red prefab should become invalid after texture rename: {invalid_paths:?}"
        );
        assert!(
            invalid_paths.contains(&"scenes/api_gameplay.scene".to_owned()),
            "production scene should become invalid after texture rename: {invalid_paths:?}"
        );

        replace_in_file(
            &root.join("assets/prefabs/slime_green.prefab"),
            "assets/textures/slime.png",
            new_rel,
        );
        replace_in_file(
            &root.join("assets/prefabs/slime_red.prefab"),
            "assets/textures/slime.png",
            new_rel,
        );
        replace_in_file(
            &root.join("scenes/api_gameplay.scene"),
            "assets/textures/slime.png",
            new_rel,
        );

        browser.refresh(&root).unwrap();
        let invalid_paths: Vec<_> = browser
            .entries()
            .iter()
            .filter(|entry| entry.status == ResourceState::Invalid)
            .map(|entry| entry.path_string())
            .collect();
        assert!(
            !invalid_paths.contains(&"assets/prefabs/slime_green.prefab".to_owned())
                && !invalid_paths.contains(&"assets/prefabs/slime_red.prefab".to_owned())
                && !invalid_paths.contains(&"scenes/api_gameplay.scene".to_owned()),
            "updating consumers should clear invalid state: {invalid_paths:?}"
        );

        let _ = fs::remove_dir_all(root);
    }
}
