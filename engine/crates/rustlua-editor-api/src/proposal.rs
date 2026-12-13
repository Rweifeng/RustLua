//! M92-08：权限、路径范围与「提案 → 校验 → 确认 → 原子提交」管道。
//!
//! 插件对项目的写入**只有一条路**：[`PluginManifest`] 声明权限与路径范围，插件提交
//! [`FileProposal`]，宿主（编辑器）把它放进 [`ProposalQueue`] 并在用户确认后调用
//! [`commit_proposal`]。没有"插件直接写文件"的 API，也没有自动确认的旁路。
//!
//! # 权限档位（语义固定，UI 与文档都按这个来）
//!
//! | 权限 | 能做什么 | 确认 |
//! |---|---|---|
//! | [`Permission::ProjectRead`] | 通过宿主读取范围内文件 | 不需要 |
//! | [`Permission::ProjectSuggest`] | 提交提案 | **必须**逐条确认 |
//! | [`Permission::ProjectWrite`] | 提交提案（含删除） | **必须**逐条确认 |
//! | [`Permission::Network`] | 声明需要网络；v1 只登记，不构成放行 | — |
//! | [`Permission::Publish`] | 声明发布步骤；v1 只登记 | — |
//!
//! `ProjectWrite` 没有"自动提交"档位：静默覆盖是这条管道要防的事，给个开关就等于
//! 把防线拆了。区别只在**能提交哪些种类**：`ProjectSuggest` 只允许 `Create`/`Update`，
//! 删除（`Delete`）要求 `ProjectWrite`。
//!
//! # 路径与范围
//!
//! 提案路径必须是**项目内相对路径**：拒绝绝对路径、盘符、`..`、NUL、Windows 保留名、
//! `.git/`。范围用 [`PathScope`] 的 glob 表达（`scripts/**`、`data/*.lua`），
//! 提案必须命中至少一条；解析后的真实路径还要落在项目根内（挡符号链接逃逸）。
//!
//! # 原子提交
//!
//! 写临时文件 → 原文件改名备份 → 临时文件改名到目标 → 删备份；任一步失败都回滚。
//! 这套顺序与 `rustlua-editor-core::document` 的保存路径同源（Windows 上 rename
//! 不能覆盖已存在文件，必须先备份）。

use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::PluginManifest;

/// 单条提案的文本上限（1 MiB）。插件写资源/脚本够用；再大就该走导入器。
pub const MAX_PROPOSAL_BYTES: usize = 1024 * 1024;

/// 声明式权限。进程内 Rust 插件仍是受信代码（不能阻止它直接 `std::fs`），但**经插件
/// 通道**的读写一律按这里判定；快照与诊断页把它当可审计事实展示。
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Permission {
    ProjectRead,
    ProjectSuggest,
    ProjectWrite,
    Network,
    Publish,
}

impl Permission {
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::ProjectRead => "project-read",
            Self::ProjectSuggest => "project-suggest",
            Self::ProjectWrite => "project-write",
            Self::Network => "network",
            Self::Publish => "publish",
        }
    }
}

/// 项目内路径范围（glob）。`*`/`?` 只在一段内匹配，`**` 跨任意段。
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct PathScope {
    pub pattern: String,
}

impl PathScope {
    #[must_use]
    pub fn new(pattern: impl Into<String>) -> Self {
        Self {
            pattern: pattern.into(),
        }
    }

    /// 校验声明本身：空、绝对、带 `..`、反斜杠都拒绝（统一用 `/`）。
    pub fn validate(&self) -> Result<(), String> {
        let pattern = self.pattern.trim();
        if pattern.is_empty() {
            return Err("path scope must not be empty".to_owned());
        }
        if pattern.contains('\\') {
            return Err(format!(
                "path scope {pattern:?} must use '/' as the separator"
            ));
        }
        if pattern.starts_with('/') || pattern.contains(':') {
            return Err(format!(
                "path scope {pattern:?} must be relative to the project root"
            ));
        }
        if pattern.split('/').any(|segment| segment == "..") {
            return Err(format!(
                "path scope {pattern:?} must not contain '..' segments"
            ));
        }
        Ok(())
    }

    /// 路径必须已经[`normalize_proposal_path`]过（`/` 分隔、无 `..`）。
    #[must_use]
    pub fn matches(&self, path: &str) -> bool {
        let pattern: Vec<&str> = self.pattern.trim().split('/').collect();
        let path: Vec<&str> = path
            .split('/')
            .filter(|segment| !segment.is_empty())
            .collect();
        glob_match(&pattern, &path)
    }
}

fn glob_match(pattern: &[&str], path: &[&str]) -> bool {
    match (pattern.first(), path.first()) {
        (None, None) => true,
        (None, Some(_)) => false,
        (Some(&"**"), _) => {
            // `**` 可以吃掉零段，也可以吃掉当前段后继续尝试。
            glob_match(&pattern[1..], path) || (!path.is_empty() && glob_match(pattern, &path[1..]))
        }
        (Some(segment), Some(candidate)) => {
            segment_match(segment, candidate) && glob_match(&pattern[1..], &path[1..])
        }
        (Some(_), None) => false,
    }
}

fn segment_match(pattern: &str, text: &str) -> bool {
    let pattern: Vec<char> = pattern.chars().collect();
    let text: Vec<char> = text.chars().collect();
    segment_match_inner(&pattern, &text)
}

fn segment_match_inner(pattern: &[char], text: &[char]) -> bool {
    match (pattern.first(), text.first()) {
        (None, None) => true,
        (None, Some(_)) => false,
        (Some('*'), _) => {
            segment_match_inner(&pattern[1..], text)
                || (!text.is_empty() && segment_match_inner(pattern, &text[1..]))
        }
        (Some('?'), Some(_)) => segment_match_inner(&pattern[1..], &text[1..]),
        (Some(expected), Some(actual)) if expected == actual => {
            segment_match_inner(&pattern[1..], &text[1..])
        }
        _ => false,
    }
}

/// 提案种类。
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProposalKind {
    Create,
    Update,
    Delete,
}

impl ProposalKind {
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Create => "create",
            Self::Update => "update",
            Self::Delete => "delete",
        }
    }
}

/// 插件提交的写入提案。`contents` 是 UTF-8 文本（v1 不做二进制资源写入）。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FileProposal {
    pub path: String,
    pub kind: ProposalKind,
    pub contents: String,
    pub reason: String,
}

impl FileProposal {
    #[must_use]
    pub fn new(
        kind: ProposalKind,
        path: impl Into<String>,
        contents: impl Into<String>,
        reason: impl Into<String>,
    ) -> Self {
        Self {
            path: path.into(),
            kind,
            contents: contents.into(),
            reason: reason.into(),
        }
    }
}

/// 提案在队列里的状态。
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProposalState {
    Pending,
    Confirmed,
    Rejected,
    Failed,
}

/// 队列条目：宿主补上的归属信息 + 校验结果。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PendingProposal {
    pub id: u64,
    pub plugin: String,
    pub proposal: FileProposal,
    /// 命中的范围（诊断页显示"按哪条权限放行"）。
    pub matched_scope: String,
    pub state: ProposalState,
    pub note: Option<String>,
}

/// 校验通过后的规范化结果。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ValidatedProposal {
    pub path: String,
    pub matched_scope: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ProposalError {
    PermissionDenied {
        plugin: String,
        required: &'static str,
    },
    NoScopeMatch {
        plugin: String,
        path: String,
    },
    InvalidPath {
        path: String,
        reason: String,
    },
    TooLarge {
        bytes: usize,
        limit: usize,
    },
    EmptyReason,
    NotFound(u64),
    NotPending(u64),
    OutsideProject {
        path: String,
    },
    AlreadyExists {
        path: String,
    },
    MissingTarget {
        path: String,
    },
    NotAFile {
        path: String,
    },
    IsDirectory {
        path: String,
    },
    Io {
        path: String,
        message: String,
    },
}

impl fmt::Display for ProposalError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::PermissionDenied { plugin, required } => write!(
                formatter,
                "plugin {plugin:?} did not declare permission {required:?}"
            ),
            Self::NoScopeMatch { plugin, path } => write!(
                formatter,
                "plugin {plugin:?} may not write {path:?}: no declared path scope matches"
            ),
            Self::InvalidPath { path, reason } => {
                write!(formatter, "proposal path {path:?} is invalid: {reason}")
            }
            Self::TooLarge { bytes, limit } => write!(
                formatter,
                "proposal is {bytes} bytes, above the {limit} byte limit"
            ),
            Self::EmptyReason => write!(formatter, "a proposal must explain why it writes"),
            Self::NotFound(id) => write!(formatter, "proposal #{id} does not exist"),
            Self::NotPending(id) => write!(formatter, "proposal #{id} is not pending"),
            Self::OutsideProject { path } => write!(
                formatter,
                "proposal path {path:?} resolves outside the project root"
            ),
            Self::AlreadyExists { path } => {
                write!(formatter, "proposal creates {path:?}, which already exists")
            }
            Self::MissingTarget { path } => {
                write!(formatter, "proposal targets {path:?}, which does not exist")
            }
            Self::NotAFile { path } => write!(formatter, "{path:?} is not a regular file"),
            Self::IsDirectory { path } => write!(formatter, "{path:?} is a directory"),
            Self::Io { path, message } => write!(formatter, "{path}: {message}"),
        }
    }
}

impl std::error::Error for ProposalError {}

/// 规范化并校验一条提案（不改文件系统）。宿主在入队与提交时各跑一次。
pub fn validate_proposal(
    manifest: &PluginManifest,
    proposal: &FileProposal,
) -> Result<ValidatedProposal, ProposalError> {
    let can_suggest = manifest.permissions.contains(&Permission::ProjectSuggest);
    let can_write = manifest.permissions.contains(&Permission::ProjectWrite);
    match proposal.kind {
        ProposalKind::Create | ProposalKind::Update if !can_suggest && !can_write => {
            return Err(ProposalError::PermissionDenied {
                plugin: manifest.id.clone(),
                required: "project-suggest",
            });
        }
        ProposalKind::Delete if !can_write => {
            return Err(ProposalError::PermissionDenied {
                plugin: manifest.id.clone(),
                required: "project-write",
            });
        }
        _ => {}
    }

    if proposal.reason.trim().is_empty() {
        return Err(ProposalError::EmptyReason);
    }
    let path =
        normalize_proposal_path(&proposal.path).map_err(|reason| ProposalError::InvalidPath {
            path: proposal.path.clone(),
            reason,
        })?;
    let bytes = match proposal.kind {
        ProposalKind::Delete => 0,
        _ => proposal.contents.len(),
    };
    if bytes > MAX_PROPOSAL_BYTES {
        return Err(ProposalError::TooLarge {
            bytes,
            limit: MAX_PROPOSAL_BYTES,
        });
    }
    if proposal.kind != ProposalKind::Delete && proposal.contents.contains('\0') {
        return Err(ProposalError::InvalidPath {
            path,
            reason: "contents must not contain NUL".to_owned(),
        });
    }

    let matched_scope = manifest
        .file_scopes
        .iter()
        .find(|scope| scope.matches(&path))
        .map(|scope| scope.pattern.clone())
        .ok_or_else(|| ProposalError::NoScopeMatch {
            plugin: manifest.id.clone(),
            path: path.clone(),
        })?;
    Ok(ValidatedProposal {
        path,
        matched_scope,
    })
}

/// 规范化项目内相对路径。返回 `/` 分隔、无 `.`/`..` 的形态。
pub fn normalize_proposal_path(path: &str) -> Result<String, String> {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return Err("path must not be empty".to_owned());
    }
    let unified = trimmed.replace('\\', "/");
    if unified.starts_with('/') {
        return Err("path must be relative to the project root".to_owned());
    }
    if unified.contains(':') {
        return Err("path must not contain a drive letter or stream separator".to_owned());
    }
    if unified.contains('\0') {
        return Err("path must not contain NUL".to_owned());
    }
    let mut segments = Vec::new();
    for segment in unified.split('/') {
        if segment.is_empty() || segment == "." {
            continue;
        }
        if segment == ".." {
            return Err("path must not contain '..'".to_owned());
        }
        if segment.ends_with(' ') || segment.ends_with('.') {
            return Err(format!(
                "path segment {segment:?} must not end with a space or dot"
            ));
        }
        if is_reserved_windows_name(segment) {
            return Err(format!("path segment {segment:?} is a reserved name"));
        }
        segments.push(segment);
    }
    if segments.is_empty() {
        return Err("path must name a file".to_owned());
    }
    if segments.first() == Some(&".git") {
        return Err("path must not target VCS metadata".to_owned());
    }
    Ok(segments.join("/"))
}

/// 经插件通道读取项目内文件：要求 `ProjectRead`、命中路径范围、解析后仍在项目根内。
///
/// 这是宿主实现 [`crate::PluginHost::read_project_file`] 的参考实现；它挡的是**经插件
/// 通道**的越权读，不挡插件直接 `std::fs`（进程内 Rust 插件是受信代码，见 docs/73）。
pub fn read_scope_file(
    root: &Path,
    manifest: &PluginManifest,
    path: &str,
) -> Result<String, ProposalError> {
    if !manifest.permissions.contains(&Permission::ProjectRead) {
        return Err(ProposalError::PermissionDenied {
            plugin: manifest.id.clone(),
            required: "project-read",
        });
    }
    let normalized =
        normalize_proposal_path(path).map_err(|reason| ProposalError::InvalidPath {
            path: path.to_owned(),
            reason,
        })?;
    if !manifest
        .file_scopes
        .iter()
        .any(|scope| scope.matches(&normalized))
    {
        return Err(ProposalError::NoScopeMatch {
            plugin: manifest.id.clone(),
            path: normalized,
        });
    }
    let target = resolve_within(root, &normalized)?;
    if !target.is_file() {
        return Err(ProposalError::MissingTarget { path: normalized });
    }
    fs::read_to_string(&target).map_err(|error| ProposalError::Io {
        path: target.display().to_string(),
        message: error.to_string(),
    })
}

fn is_reserved_windows_name(segment: &str) -> bool {
    let stem = segment
        .split_once('.')
        .map_or(segment, |(stem, _extension)| stem);
    matches!(
        stem.to_ascii_uppercase().as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    )
}

/// 待确认提案队列。只有 [`ProposalQueue::confirm`] 会把条目放进"已确认"，宿主随后调
/// [`commit_proposal`]；确认与提交分开，是为了让 UI 在提交失败时还能显示原因。
#[derive(Clone, Debug, Default)]
pub struct ProposalQueue {
    next_id: u64,
    pending: Vec<PendingProposal>,
    history: Vec<PendingProposal>,
}

impl ProposalQueue {
    /// 入队并做**第一次**校验（权限、路径、范围、体积）。失败不占队列位置。
    pub fn submit(
        &mut self,
        manifest: &PluginManifest,
        proposal: FileProposal,
    ) -> Result<u64, ProposalError> {
        let validated = validate_proposal(manifest, &proposal)?;
        self.next_id += 1;
        let id = self.next_id;
        self.pending.push(PendingProposal {
            id,
            plugin: manifest.id.clone(),
            proposal,
            matched_scope: validated.matched_scope,
            state: ProposalState::Pending,
            note: None,
        });
        Ok(id)
    }

    #[must_use]
    pub fn pending(&self) -> &[PendingProposal] {
        &self.pending
    }

    #[must_use]
    pub fn history(&self) -> &[PendingProposal] {
        &self.history
    }

    #[must_use]
    pub fn get(&self, id: u64) -> Option<&PendingProposal> {
        self.pending
            .iter()
            .chain(self.history.iter())
            .find(|entry| entry.id == id)
    }

    /// 用户确认：条目移进历史并标记 `Confirmed`（尚未写盘）。
    pub fn confirm(&mut self, id: u64) -> Result<PendingProposal, ProposalError> {
        let index = self
            .pending
            .iter()
            .position(|entry| entry.id == id)
            .ok_or_else(|| {
                if self.history.iter().any(|entry| entry.id == id) {
                    ProposalError::NotPending(id)
                } else {
                    ProposalError::NotFound(id)
                }
            })?;
        let mut entry = self.pending.remove(index);
        entry.state = ProposalState::Confirmed;
        self.history.push(entry.clone());
        Ok(entry)
    }

    pub fn reject(&mut self, id: u64, reason: impl Into<String>) -> Result<(), ProposalError> {
        let index = self
            .pending
            .iter()
            .position(|entry| entry.id == id)
            .ok_or(ProposalError::NotFound(id))?;
        let mut entry = self.pending.remove(index);
        entry.state = ProposalState::Rejected;
        let reason = reason.into();
        entry.note = (!reason.trim().is_empty()).then_some(reason);
        self.history.push(entry);
        Ok(())
    }

    /// 提交失败：把历史里那条已确认记录改成 `Failed` 并写原因（条目已被 confirm 移走）。
    pub fn record_failure(&mut self, id: u64, error: impl Into<String>) {
        if let Some(entry) = self.history.iter_mut().rev().find(|entry| entry.id == id) {
            entry.state = ProposalState::Failed;
            entry.note = Some(error.into());
        }
    }

    pub fn clear(&mut self) {
        self.pending.clear();
    }
}

/// 确认后的落盘。再次校验（确认与提交之间插件/范围可能变），然后原子替换。
pub fn commit_proposal(
    root: &Path,
    manifest: &PluginManifest,
    proposal: &FileProposal,
) -> Result<CommitReport, ProposalError> {
    let validated = validate_proposal(manifest, proposal)?;
    let target = resolve_within(root, &validated.path)?;

    match proposal.kind {
        ProposalKind::Create => {
            if target.exists() {
                return Err(ProposalError::AlreadyExists {
                    path: validated.path,
                });
            }
        }
        ProposalKind::Update => {
            if !target.exists() {
                return Err(ProposalError::MissingTarget {
                    path: validated.path,
                });
            }
            if !target.is_file() {
                return Err(ProposalError::NotAFile {
                    path: validated.path,
                });
            }
        }
        ProposalKind::Delete => {
            if !target.exists() {
                return Err(ProposalError::MissingTarget {
                    path: validated.path,
                });
            }
            if !target.is_file() {
                return Err(ProposalError::IsDirectory {
                    path: validated.path,
                });
            }
        }
    }

    match proposal.kind {
        ProposalKind::Create | ProposalKind::Update => {
            if let Some(parent) = target.parent()
                && !parent.exists()
            {
                fs::create_dir_all(parent).map_err(|error| ProposalError::Io {
                    path: parent.display().to_string(),
                    message: error.to_string(),
                })?;
            }
            write_atomic(&target, proposal.contents.as_bytes())?;
            Ok(CommitReport {
                path: target,
                kind: proposal.kind,
                bytes: proposal.contents.len(),
            })
        }
        ProposalKind::Delete => {
            delete_atomic(&target)?;
            Ok(CommitReport {
                path: target,
                kind: proposal.kind,
                bytes: 0,
            })
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CommitReport {
    pub path: PathBuf,
    pub kind: ProposalKind,
    pub bytes: usize,
}

/// 项目内路径解析：先规范化，再逐级找**已存在的最长前缀**做 canonicalize，
/// 确认它不是符号链接逃逸，再拼回剩余段。
fn resolve_within(root: &Path, relative: &str) -> Result<PathBuf, ProposalError> {
    let canonical_root = fs::canonicalize(root).map_err(|error| ProposalError::Io {
        path: root.display().to_string(),
        message: error.to_string(),
    })?;
    let segments: Vec<&str> = relative.split('/').collect();
    let mut split = segments.len();
    loop {
        let mut candidate = canonical_root.clone();
        for segment in &segments[..split] {
            candidate.push(segment);
        }
        if split == 0 || candidate.exists() {
            let base = fs::canonicalize(&candidate).map_err(|error| ProposalError::Io {
                path: candidate.display().to_string(),
                message: error.to_string(),
            })?;
            if !base.starts_with(&canonical_root) {
                return Err(ProposalError::OutsideProject {
                    path: relative.to_owned(),
                });
            }
            let mut resolved = base;
            for segment in &segments[split..] {
                resolved.push(segment);
            }
            return Ok(resolved);
        }
        split -= 1;
    }
}

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), ProposalError> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let token = unique_token();
    let name = path.file_name().map_or_else(
        || "plugin-proposal".to_owned(),
        |name| name.to_string_lossy().into_owned(),
    );
    let temporary = parent.join(format!(".{name}.{token}.tmp"));
    let backup = parent.join(format!(".{name}.{token}.bak"));

    fs::write(&temporary, bytes).map_err(|error| ProposalError::Io {
        path: temporary.display().to_string(),
        message: error.to_string(),
    })?;

    let had_original = path.exists();
    if had_original {
        fs::rename(path, &backup).map_err(|error| {
            let _ = fs::remove_file(&temporary);
            ProposalError::Io {
                path: path.display().to_string(),
                message: error.to_string(),
            }
        })?;
    }
    if let Err(error) = fs::rename(&temporary, path) {
        let _ = fs::remove_file(&temporary);
        if had_original {
            let _ = fs::rename(&backup, path);
        }
        return Err(ProposalError::Io {
            path: path.display().to_string(),
            message: error.to_string(),
        });
    }
    if had_original {
        let _ = fs::remove_file(&backup);
    }
    Ok(())
}

fn delete_atomic(path: &Path) -> Result<(), ProposalError> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let token = unique_token();
    let name = path.file_name().map_or_else(
        || "plugin-proposal".to_owned(),
        |name| name.to_string_lossy().into_owned(),
    );
    let backup = parent.join(format!(".{name}.{token}.deleted"));
    fs::rename(path, &backup).map_err(|error| ProposalError::Io {
        path: path.display().to_string(),
        message: error.to_string(),
    })?;
    if let Err(error) = fs::remove_file(&backup) {
        // 删不掉备份就恢复原文件：宁可"删除失败"也不能让文件凭空消失。
        let _ = fs::rename(&backup, path);
        return Err(ProposalError::Io {
            path: path.display().to_string(),
            message: error.to_string(),
        });
    }
    Ok(())
}

fn unique_token() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let counter = COUNTER.fetch_add(1, Ordering::Relaxed);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |duration| duration.as_nanos());
    format!("{}-{counter}-{nanos}", std::process::id())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest(id: &str, permissions: &[Permission], scopes: &[&str]) -> PluginManifest {
        let mut manifest = PluginManifest::new(id, id, "1.0.0");
        for permission in permissions {
            manifest = manifest.with_permission(*permission);
        }
        for scope in scopes {
            manifest = manifest.with_path_scope(PathScope::new(*scope));
        }
        manifest
    }

    fn temp_project(tag: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!(
            "rustlua-plugin-proposal-{tag}-{}-{}",
            std::process::id(),
            unique_token()
        ));
        fs::create_dir_all(&root).unwrap();
        root
    }

    #[test]
    fn path_normalization_rejects_escapes_and_reserved_names() {
        assert_eq!(
            normalize_proposal_path("scripts\\npc.lua").unwrap(),
            "scripts/npc.lua"
        );
        assert_eq!(
            normalize_proposal_path("./data/../data/x.lua").unwrap_err(),
            "path must not contain '..'"
        );
        assert!(normalize_proposal_path("C:/x.lua").is_err());
        assert!(normalize_proposal_path("/etc/passwd").is_err());
        assert!(normalize_proposal_path(".git/config").is_err());
        assert!(normalize_proposal_path("NUL.txt").is_err());
        assert!(normalize_proposal_path("COM1").is_err());
        assert!(normalize_proposal_path("  ").is_err());
        assert!(normalize_proposal_path("a/").is_ok());
    }

    #[test]
    fn scopes_match_with_star_and_globstar() {
        assert!(PathScope::new("scripts/**").matches("scripts/npc/dialogue.lua"));
        assert!(PathScope::new("scripts/**").matches("scripts/npc.lua"));
        assert!(!PathScope::new("scripts/*.lua").matches("scripts/npc/dialogue.lua"));
        assert!(PathScope::new("scripts/*.lua").matches("scripts/npc.lua"));
        assert!(PathScope::new("data/?.json").matches("data/a.json"));
        assert!(!PathScope::new("data/?.json").matches("data/ab.json"));
        assert!(!PathScope::new("scripts/**").matches("assets/x.lua"));
        assert!(PathScope::new("**/*.lua").matches("a/b/c.lua"));
        assert!(PathScope::new("scripts/**").validate().is_ok());
        assert!(PathScope::new("../outside").validate().is_err());
        assert!(PathScope::new("C:/x").validate().is_err());
    }

    #[test]
    fn proposal_validation_enforces_permissions_scopes_and_size() {
        let reader = manifest("reader", &[Permission::ProjectRead], &["scripts/**"]);
        let error = validate_proposal(
            &reader,
            &FileProposal::new(ProposalKind::Create, "scripts/a.lua", "x", "why"),
        )
        .unwrap_err();
        assert!(matches!(error, ProposalError::PermissionDenied { .. }));

        let suggester = manifest("suggester", &[Permission::ProjectSuggest], &["scripts/**"]);
        validate_proposal(
            &suggester,
            &FileProposal::new(ProposalKind::Create, "scripts/a.lua", "x", "why"),
        )
        .unwrap();
        // Suggest 不能删除。
        let error = validate_proposal(
            &suggester,
            &FileProposal::new(ProposalKind::Delete, "scripts/a.lua", "", "why"),
        )
        .unwrap_err();
        assert!(matches!(error, ProposalError::PermissionDenied { .. }));

        let writer = manifest("writer", &[Permission::ProjectWrite], &["scripts/**"]);
        let error = validate_proposal(
            &writer,
            &FileProposal::new(ProposalKind::Update, "assets/a.lua", "x", "why"),
        )
        .unwrap_err();
        assert!(matches!(error, ProposalError::NoScopeMatch { .. }));

        let error = validate_proposal(
            &writer,
            &FileProposal::new(
                ProposalKind::Create,
                "scripts/big.lua",
                "x".repeat(MAX_PROPOSAL_BYTES + 1),
                "why",
            ),
        )
        .unwrap_err();
        assert!(matches!(error, ProposalError::TooLarge { .. }));

        let validated = validate_proposal(
            &writer,
            &FileProposal::new(ProposalKind::Delete, "scripts/a.lua", "", "cleanup"),
        )
        .unwrap();
        assert_eq!(validated.matched_scope, "scripts/**");
    }

    #[test]
    fn queue_requires_explicit_confirm_and_keeps_history() {
        let writer = manifest("writer", &[Permission::ProjectWrite], &["scripts/**"]);
        let mut queue = ProposalQueue::default();
        let id = queue
            .submit(
                &writer,
                FileProposal::new(ProposalKind::Create, "scripts/a.lua", "return 1", "add"),
            )
            .unwrap();
        assert_eq!(queue.pending().len(), 1);
        assert_eq!(queue.pending()[0].matched_scope, "scripts/**");

        let confirmed = queue.confirm(id).unwrap();
        assert_eq!(confirmed.state, ProposalState::Confirmed);
        assert!(queue.pending().is_empty());
        assert_eq!(queue.history().len(), 1);
        assert_eq!(
            queue.confirm(id).unwrap_err(),
            ProposalError::NotPending(id)
        );

        let id = queue
            .submit(
                &writer,
                FileProposal::new(ProposalKind::Update, "scripts/a.lua", "return 2", "edit"),
            )
            .unwrap();
        queue.reject(id, "not now").unwrap();
        assert_eq!(queue.history().len(), 2);
        assert_eq!(queue.history()[1].state, ProposalState::Rejected);
        assert_eq!(queue.history()[1].note.as_deref(), Some("not now"));

        let id = queue
            .submit(
                &writer,
                FileProposal::new(ProposalKind::Create, "scripts/b.lua", "return 3", "add"),
            )
            .unwrap();
        queue.confirm(id).unwrap();
        queue.record_failure(id, "disk full");
        assert_eq!(queue.history().last().unwrap().state, ProposalState::Failed);
    }

    #[test]
    fn commit_creates_updates_and_deletes_with_atomic_rollback_shape() {
        let root = temp_project("commit");
        let writer = manifest("writer", &[Permission::ProjectWrite], &["**"]);
        let create = FileProposal::new(ProposalKind::Create, "data/items.lua", "return {}", "new");
        let report = commit_proposal(&root, &writer, &create).unwrap();
        assert_eq!(report.bytes, 9);
        assert_eq!(
            fs::read_to_string(root.join("data/items.lua")).unwrap(),
            "return {}"
        );

        let create_again = commit_proposal(&root, &writer, &create).unwrap_err();
        assert!(matches!(create_again, ProposalError::AlreadyExists { .. }));

        let update = FileProposal::new(
            ProposalKind::Update,
            "data/items.lua",
            "return {a=1}",
            "edit",
        );
        commit_proposal(&root, &writer, &update).unwrap();
        assert_eq!(
            fs::read_to_string(root.join("data/items.lua")).unwrap(),
            "return {a=1}"
        );

        // 目标不存在时 Update 失败，不应创建文件。
        let missing = FileProposal::new(ProposalKind::Update, "data/none.lua", "x", "edit");
        assert!(matches!(
            commit_proposal(&root, &writer, &missing).unwrap_err(),
            ProposalError::MissingTarget { .. }
        ));
        assert!(!root.join("data/none.lua").exists());

        let delete = FileProposal::new(ProposalKind::Delete, "data/items.lua", "", "cleanup");
        commit_proposal(&root, &writer, &delete).unwrap();
        assert!(!root.join("data/items.lua").exists());
        assert!(matches!(
            commit_proposal(&root, &writer, &delete).unwrap_err(),
            ProposalError::MissingTarget { .. }
        ));

        // 目录不能被当成文件删除。
        fs::create_dir_all(root.join("data/dir")).unwrap();
        let directory = FileProposal::new(ProposalKind::Delete, "data/dir", "", "oops");
        assert!(matches!(
            commit_proposal(&root, &writer, &directory).unwrap_err(),
            ProposalError::IsDirectory { .. }
        ));
        assert!(root.join("data/dir").exists());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn commit_refuses_paths_outside_the_project_root() {
        let root = temp_project("escape");
        let writer = manifest("writer", &[Permission::ProjectWrite], &["**"]);
        let escape = FileProposal::new(ProposalKind::Create, "../outside.lua", "x", "escape");
        assert!(matches!(
            commit_proposal(&root, &writer, &escape).unwrap_err(),
            ProposalError::InvalidPath { .. }
        ));
        let _ = fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[test]
    fn commit_refuses_symlink_escape() {
        let root = temp_project("symlink");
        let outside = temp_project("symlink-outside");
        std::os::unix::fs::symlink(&outside, root.join("link")).unwrap();
        let writer = manifest("writer", &[Permission::ProjectWrite], &["**"]);
        let proposal = FileProposal::new(ProposalKind::Create, "link/evil.lua", "x", "escape");
        let error = commit_proposal(&root, &writer, &proposal).unwrap_err();
        assert!(matches!(error, ProposalError::OutsideProject { .. }));
        assert!(!outside.join("evil.lua").exists());
        let _ = fs::remove_dir_all(&root);
        let _ = fs::remove_dir_all(&outside);
    }
}
