//! M92-08：能力快照与事件日志。
//!
//! 快照回答「这台编辑器此刻对外暴露了哪些插件能力」，事件日志回答「它是怎么变成
//! 这个样子的」。两者都可落盘、可比对、可重放：
//!
//! - [`CapabilitySnapshot`] 是确定性 JSON（插件按 id 排序、字段顺序固定），
//!   自带 `digest`（对不含 `digest` 的快照体做 SHA-256）。仓库里的 golden
//!   （`editor/tests/fixtures/plugin_capabilities.golden.json`）与
//!   `scripts/verify/check-plugin-registry.mjs` 都读这一份事实。
//! - [`PluginEvent`] 是注册/加载/卸载/启停的**唯一**状态迁移记录；
//!   `PluginRegistry::replay_events` 在同一组插件上重放事件，重放后的快照摘要必须
//!   与录制时一致——这就是「可回放」的机器判据。
//!
//! 快照只写**有界、可审计**的事实：id/权限/范围/扩展点 id/锁/信任结论。面板标题、
//! 错误正文这类会随文案变化的东西不进摘要，否则 golden 每天都要刷。

use serde::{Deserialize, Serialize};

use crate::digest::sha256_hex;
use crate::version::Version;

/// 快照格式版本：字段增删必须进位，读端不认就拒绝（不猜）。
pub const CAPABILITY_SCHEMA_VERSION: u32 = 1;

/// 单个插件的可审计事实。
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct PluginCapabilityEntry {
    pub id: String,
    pub name: String,
    pub version: String,
    pub revision: u32,
    pub abi_version: u32,
    pub enabled: bool,
    pub loaded: bool,
    /// `builtin`（编译进编辑器）或 `external`（经信任库校验的包）。
    pub origin: String,
    pub permissions: Vec<String>,
    pub file_scopes: Vec<String>,
    pub capabilities: Vec<String>,
    pub panels: Vec<String>,
    pub menu_items: Vec<String>,
    pub commands: Vec<String>,
    pub inspector_sections: Vec<String>,
    pub asset_importers: Vec<String>,
    pub tools: Vec<String>,
    pub gizmos: Vec<String>,
    pub publish_steps: Vec<String>,
    pub lua_modules: Vec<String>,
    pub diagnostics_windows: Vec<String>,
    pub visual_script_nodes: Vec<String>,
    pub settings_pages: Vec<String>,
    /// `shared:<resource>` / `exclusive:<resource>`。
    pub resource_locks: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deprecation: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub digest: Option<String>,
    pub signed: bool,
    pub trusted: bool,
}

impl PluginCapabilityEntry {
    /// 空能力项的统一构造：所有向量空、信任结论为默认（内置插件未签名）。
    #[must_use]
    pub fn new(id: impl Into<String>, name: impl Into<String>, version: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            version: version.into(),
            origin: "builtin".to_owned(),
            ..Self::default()
        }
    }
}

/// 能力快照（确定性 + 自校验摘要）。
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct CapabilitySnapshot {
    pub schema_version: u32,
    pub abi_version: u32,
    pub engine_version: String,
    pub plugins: Vec<PluginCapabilityEntry>,
    pub digest: String,
}

#[derive(Serialize)]
struct SnapshotBody<'a> {
    schema_version: u32,
    abi_version: u32,
    engine_version: &'a str,
    plugins: &'a [PluginCapabilityEntry],
}

impl CapabilitySnapshot {
    /// 构造快照：按 id 排序后计算摘要。调用方不需要预排序。
    #[must_use]
    pub fn new(
        abi_version: u32,
        engine_version: Version,
        mut plugins: Vec<PluginCapabilityEntry>,
    ) -> Self {
        plugins.sort_by(|left, right| left.id.cmp(&right.id));
        let engine_version = engine_version.to_string();
        let digest = snapshot_digest(abi_version, &engine_version, &plugins);
        Self {
            schema_version: CAPABILITY_SCHEMA_VERSION,
            abi_version,
            engine_version,
            plugins,
            digest,
        }
    }

    /// 自校验：字段被改过而摘要没重算时返回 `false`。
    #[must_use]
    pub fn verify(&self) -> bool {
        snapshot_digest(self.abi_version, &self.engine_version, &self.plugins) == self.digest
    }

    /// 紧凑 JSON（摘要输入同一条序列化路径，避免"算的和存的不一样"）。
    #[must_use]
    pub fn to_json(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }

    /// 给人看的 JSON（golden 与诊断导出都用它）。
    #[must_use]
    pub fn to_pretty_json(&self) -> String {
        serde_json::to_string_pretty(self).unwrap_or_default()
    }

    /// 读回并校验格式版本与摘要。
    pub fn from_json(text: &str) -> Result<Self, SnapshotError> {
        let snapshot: Self =
            serde_json::from_str(text).map_err(|error| SnapshotError::Json(error.to_string()))?;
        if snapshot.schema_version != CAPABILITY_SCHEMA_VERSION {
            return Err(SnapshotError::UnsupportedSchema(snapshot.schema_version));
        }
        if !snapshot.verify() {
            return Err(SnapshotError::DigestMismatch);
        }
        Ok(snapshot)
    }

    #[must_use]
    pub fn plugin(&self, id: &str) -> Option<&PluginCapabilityEntry> {
        self.plugins.iter().find(|entry| entry.id == id)
    }
}

fn snapshot_digest(
    abi_version: u32,
    engine_version: &str,
    plugins: &[PluginCapabilityEntry],
) -> String {
    let body = SnapshotBody {
        schema_version: CAPABILITY_SCHEMA_VERSION,
        abi_version,
        engine_version,
        plugins,
    };
    let json = serde_json::to_string(&body).unwrap_or_default();
    sha256_hex(json.as_bytes())
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SnapshotError {
    Json(String),
    UnsupportedSchema(u32),
    DigestMismatch,
}

impl std::fmt::Display for SnapshotError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Json(message) => write!(formatter, "snapshot is not valid JSON: {message}"),
            Self::UnsupportedSchema(found) => write!(
                formatter,
                "snapshot schema v{found} is not supported (expected v{CAPABILITY_SCHEMA_VERSION})"
            ),
            Self::DigestMismatch => {
                write!(formatter, "snapshot digest does not match its contents")
            }
        }
    }
}

impl std::error::Error for SnapshotError {}

/// 注册表的一次状态迁移。字段是「可回放」所需的最小集。
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum PluginEvent {
    Registered {
        id: String,
        version: String,
        revision: u32,
        origin: String,
    },
    Loaded {
        id: String,
    },
    LoadFailed {
        id: String,
        error: String,
    },
    Unloaded {
        id: String,
    },
    Enabled {
        id: String,
    },
    Disabled {
        id: String,
    },
}

impl PluginEvent {
    #[must_use]
    pub fn id(&self) -> &str {
        match self {
            Self::Registered { id, .. }
            | Self::Loaded { id }
            | Self::LoadFailed { id, .. }
            | Self::Unloaded { id }
            | Self::Enabled { id }
            | Self::Disabled { id } => id,
        }
    }

    /// JSONL（一行一个事件）：追加写、尾部截断只丢最后一条。
    #[must_use]
    pub fn to_jsonl(events: &[Self]) -> String {
        let mut text = String::new();
        for event in events {
            if let Ok(line) = serde_json::to_string(event) {
                text.push_str(&line);
                text.push('\n');
            }
        }
        text
    }

    pub fn parse_jsonl(text: &str) -> Result<Vec<Self>, String> {
        let mut events = Vec::new();
        for (index, line) in text.lines().enumerate() {
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            let event: Self = serde_json::from_str(line)
                .map_err(|error| format!("line {}: {error}", index + 1))?;
            events.push(event);
        }
        Ok(events)
    }
}

/// 重放结果：重放后的快照必须与录制时的摘要一致。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ReplayReport {
    pub replayed: usize,
    pub snapshot: CapabilitySnapshot,
}

impl ReplayReport {
    #[must_use]
    pub fn matches(&self, expected: &CapabilitySnapshot) -> bool {
        self.snapshot.verify()
            && self.snapshot.digest == expected.digest
            && self.snapshot.plugins == expected.plugins
    }
}

/// 事件里不存在的插件 id 在重放时被拒绝，而不是静默跳过。
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ReplayError {
    UnknownPlugin(String),
    VersionMismatch {
        id: String,
        recorded: String,
        actual: String,
    },
    Apply(String),
}

impl std::fmt::Display for ReplayError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnknownPlugin(id) => {
                write!(
                    formatter,
                    "event log references plugin {id:?}, which is not registered"
                )
            }
            Self::VersionMismatch {
                id,
                recorded,
                actual,
            } => write!(
                formatter,
                "plugin {id:?} is v{actual} but the event log recorded v{recorded}"
            ),
            Self::Apply(message) => write!(formatter, "cannot replay event: {message}"),
        }
    }
}

impl std::error::Error for ReplayError {}

/// 目录导出用文件名（编辑器诊断页的「导出能力快照」）。
pub const SNAPSHOT_FILE_NAME: &str = "plugin-capabilities.json";
/// 事件日志文件名。
pub const JOURNAL_FILE_NAME: &str = "plugin-events.jsonl";

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(id: &str, loaded: bool) -> PluginCapabilityEntry {
        PluginCapabilityEntry {
            loaded,
            panels: vec![format!("{id}.panel")],
            ..PluginCapabilityEntry::new(id, id, "1.0.0")
        }
    }

    #[test]
    fn snapshot_is_deterministic_regardless_of_input_order() {
        let first = CapabilitySnapshot::new(
            2,
            Version::new(0, 1, 1),
            vec![entry("b", true), entry("a", false)],
        );
        let second = CapabilitySnapshot::new(
            2,
            Version::new(0, 1, 1),
            vec![entry("a", false), entry("b", true)],
        );
        assert_eq!(first, second);
        assert!(first.verify());
        assert_eq!(first.plugins[0].id, "a");
        assert!(!first.digest.is_empty());
    }

    #[test]
    fn snapshot_digest_changes_with_content_and_detects_tampering() {
        let snapshot = CapabilitySnapshot::new(2, Version::new(0, 1, 1), vec![entry("a", true)]);
        let rebuilt = CapabilitySnapshot::new(2, Version::new(0, 1, 1), vec![entry("a", false)]);
        assert_ne!(snapshot.digest, rebuilt.digest);
        assert!(rebuilt.verify());

        // 改了内容却不重算摘要：verify 必须发现。
        let mut tampered = snapshot.clone();
        tampered.plugins[0].loaded = false;
        assert!(!tampered.verify());
    }

    #[test]
    fn json_round_trip_rejects_unknown_schema_and_bad_digest() {
        let snapshot = CapabilitySnapshot::new(2, Version::new(0, 1, 1), vec![entry("a", true)]);
        let text = snapshot.to_pretty_json();
        assert_eq!(CapabilitySnapshot::from_json(&text).unwrap(), snapshot);

        let mut future = serde_json::to_value(&snapshot).unwrap();
        future["schema_version"] = serde_json::json!(99);
        assert_eq!(
            CapabilitySnapshot::from_json(&future.to_string()).unwrap_err(),
            SnapshotError::UnsupportedSchema(99)
        );

        let mut broken = serde_json::to_value(&snapshot).unwrap();
        broken["digest"] = serde_json::json!("00");
        assert_eq!(
            CapabilitySnapshot::from_json(&broken.to_string()).unwrap_err(),
            SnapshotError::DigestMismatch
        );
    }

    #[test]
    fn jsonl_round_trip_and_error_line_numbers() {
        let events = vec![
            PluginEvent::Registered {
                id: "a".to_owned(),
                version: "1.0.0".to_owned(),
                revision: 0,
                origin: "builtin".to_owned(),
            },
            PluginEvent::Loaded { id: "a".to_owned() },
            PluginEvent::Disabled { id: "a".to_owned() },
        ];
        let text = PluginEvent::to_jsonl(&events);
        assert_eq!(PluginEvent::parse_jsonl(&text).unwrap(), events);
        assert_eq!(events[1].id(), "a");

        let error = PluginEvent::parse_jsonl("{\"event\":\"loaded\"}\nnot json").unwrap_err();
        assert!(error.starts_with("line 1:"), "{error}");
    }
}
