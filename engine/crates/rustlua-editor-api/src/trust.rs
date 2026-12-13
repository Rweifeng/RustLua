//! M92-08：插件信任库（摘要白名单、黑名单、本地签名密钥）。
//!
//! 信任库是**仓库里可审的文件**，不是运行期从网络拉的东西：`plugins/registry/trust.json`
//! 与 `plugins/registry/blacklist.json`（编辑器启动时合并加载，见 `docs/73`）。这里只做
//! 三件事的判定，不碰文件系统布局：
//!
//! 1. **黑名单**：id（可带版本范围/摘要）命中即拒绝，优先于一切白名单；
//! 2. **摘要**：[`TrustPolicy`] 决定「必须带摘要 / 摘要必须在白名单里」；
//! 3. **签名**：manifest 带签名时用本地信任密钥验 HMAC-SHA256，载荷见
//!    [`crate::digest::signature_payload`]。
//!
//! **v1 的信任边界**：签名只证明「包与仓库登记的密钥/摘要匹配」，不证明发布者身份；
//! 密钥本身在仓库里（开发期信任），生产化要换离线密钥/CI secret 或公钥签名——这是
//! `docs/73` §版本兼容 写明的未完成项，不是这里假装做到了的事。

use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::digest::{Digest, from_hex, hmac_sha256_hex, signature_payload};
use crate::version::{Version, VersionReq};

/// 信任判定策略。
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrustPolicy {
    /// 只查黑名单；摘要与签名存在时才验（内置插件走这一档：它们是编译进二进制的代码）。
    #[default]
    AllowUnsigned,
    /// 外部插件必须声明包摘要（并验签名，如果带签名）。
    RequireDigest,
    /// 外部插件必须命中摘要白名单（并验签名，如果带签名）。
    RequireTrusted,
}

impl TrustPolicy {
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::AllowUnsigned => "allow-unsigned",
            Self::RequireDigest => "require-digest",
            Self::RequireTrusted => "require-trusted",
        }
    }
}

/// manifest 里的签名声明。
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct PluginSignature {
    /// 信任库 `keys` 段的键名（例如 `rustlua-dev`）。
    pub key_id: String,
    /// HMAC-SHA256 的小写十六进制。
    pub value: String,
}

/// 白名单条目：哪个 id/版本/包摘要被允许。
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct TrustedPlugin {
    pub id: String,
    pub version: Version,
    pub digest: Digest,
}

/// 黑名单条目。三个条件都写时取合取；只写 id 就是整包拉黑。
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct DenyEntry {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub versions: Option<VersionReq>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub digest: Option<Digest>,
    #[serde(default)]
    pub reason: String,
}

impl DenyEntry {
    #[must_use]
    pub fn matches(&self, id: &str, version: Version, digest: Option<Digest>) -> bool {
        self.id == id
            && self
                .versions
                .as_ref()
                .is_none_or(|req| req.matches(version))
            && self
                .digest
                .is_none_or(|denied| digest.is_some_and(|actual| actual == denied))
    }
}

/// 仓库里的信任库（`plugins/registry/trust.json` + `blacklist.json` 合并后的形态）。
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct TrustStore {
    #[serde(default = "default_schema")]
    pub schema: u32,
    /// 本地签名密钥：`key_id → 十六进制密钥字节`。
    #[serde(default)]
    pub keys: BTreeMap<String, String>,
    #[serde(default)]
    pub trusted: Vec<TrustedPlugin>,
    #[serde(default)]
    pub blacklist: Vec<DenyEntry>,
}

fn default_schema() -> u32 {
    TRUST_SCHEMA_VERSION
}

/// 信任库文件格式版本；不认识就拒绝，而不是猜。
pub const TRUST_SCHEMA_VERSION: u32 = 1;

impl TrustStore {
    #[must_use]
    pub fn empty() -> Self {
        Self {
            schema: TRUST_SCHEMA_VERSION,
            ..Self::default()
        }
    }

    pub fn from_json(text: &str) -> Result<Self, TrustError> {
        let store: Self =
            serde_json::from_str(text).map_err(|error| TrustError::Json(error.to_string()))?;
        if store.schema != TRUST_SCHEMA_VERSION {
            return Err(TrustError::UnsupportedSchema(store.schema));
        }
        for (key_id, value) in &store.keys {
            if from_hex(value).is_none() {
                return Err(TrustError::InvalidKey {
                    key_id: key_id.clone(),
                });
            }
        }
        Ok(store)
    }

    pub fn from_path(path: &Path) -> Result<Self, TrustError> {
        let text = std::fs::read_to_string(path).map_err(|error| TrustError::Io {
            path: path.display().to_string(),
            message: error.to_string(),
        })?;
        Self::from_json(&text)
    }

    /// 追加另一个信任库（例如 `trust.json` + `blacklist.json` 两份分开维护）。
    pub fn merge(&mut self, other: Self) {
        self.keys.extend(other.keys);
        self.trusted.extend(other.trusted);
        self.blacklist.extend(other.blacklist);
    }

    fn deny_hit(&self, request: &TrustRequest<'_>) -> Option<&DenyEntry> {
        self.blacklist
            .iter()
            .find(|entry| entry.matches(request.id, request.version, request.digest))
    }

    #[must_use]
    pub fn is_trusted(&self, id: &str, version: Version, digest: Digest) -> bool {
        self.trusted
            .iter()
            .any(|entry| entry.id == id && entry.version == version && entry.digest == digest)
    }

    fn key(&self, key_id: &str) -> Result<Vec<u8>, TrustError> {
        let text = self
            .keys
            .get(key_id)
            .ok_or_else(|| TrustError::UnknownKey {
                key_id: key_id.to_owned(),
            })?;
        from_hex(text).ok_or_else(|| TrustError::InvalidKey {
            key_id: key_id.to_owned(),
        })
    }

    /// 一次完整判定。内置插件由调用方传 [`TrustPolicy::AllowUnsigned`]；外部插件
    /// 用宿主配置的策略（社区插件默认 [`TrustPolicy::RequireTrusted`]）。
    pub fn verify(
        &self,
        request: &TrustRequest<'_>,
        policy: TrustPolicy,
    ) -> Result<TrustVerdict, TrustError> {
        if let Some(entry) = self.deny_hit(request) {
            return Err(TrustError::Blacklisted {
                id: request.id.to_owned(),
                reason: if entry.reason.trim().is_empty() {
                    "denied by trust store".to_owned()
                } else {
                    entry.reason.clone()
                },
            });
        }

        if policy != TrustPolicy::AllowUnsigned && request.digest.is_none() {
            return Err(TrustError::MissingDigest {
                id: request.id.to_owned(),
            });
        }

        let signed = if let Some(signature) = request.signature {
            let digest = request.digest.ok_or_else(|| TrustError::MissingDigest {
                id: request.id.to_owned(),
            })?;
            let key = self.key(&signature.key_id)?;
            let payload = signature_payload(
                request.id,
                &request.version.to_string(),
                request.abi_version,
                request.revision,
                digest,
            );
            let expected = hmac_sha256_hex(&key, payload.as_bytes());
            if !expected.eq_ignore_ascii_case(signature.value.trim()) {
                return Err(TrustError::BadSignature {
                    id: request.id.to_owned(),
                });
            }
            true
        } else {
            false
        };

        let trusted = request
            .digest
            .is_some_and(|digest| self.is_trusted(request.id, request.version, digest));
        if policy == TrustPolicy::RequireTrusted && !trusted {
            return Err(TrustError::Untrusted {
                id: request.id.to_owned(),
                digest: request.digest,
            });
        }

        Ok(TrustVerdict {
            digest: request.digest,
            signed,
            trusted,
        })
    }
}

/// 判定输入：manifest 的五个可签字段 + 调用方算出来的包摘要。
#[derive(Clone, Copy, Debug)]
pub struct TrustRequest<'a> {
    pub id: &'a str,
    pub version: Version,
    pub abi_version: u32,
    pub revision: u32,
    /// 外部插件由宿主计算（`digest_package`）；内置插件没有。
    pub digest: Option<Digest>,
    pub signature: Option<&'a PluginSignature>,
}

/// 判定结果：诊断页/快照要显示的三个事实。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TrustVerdict {
    pub digest: Option<Digest>,
    pub signed: bool,
    pub trusted: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum TrustError {
    Json(String),
    Io { path: String, message: String },
    UnsupportedSchema(u32),
    UnknownKey { key_id: String },
    InvalidKey { key_id: String },
    BadSignature { id: String },
    MissingDigest { id: String },
    Untrusted { id: String, digest: Option<Digest> },
    Blacklisted { id: String, reason: String },
}

impl std::fmt::Display for TrustError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Json(message) => write!(formatter, "trust store is not valid JSON: {message}"),
            Self::Io { path, message } => {
                write!(formatter, "cannot read trust store {path:?}: {message}")
            }
            Self::UnsupportedSchema(found) => write!(
                formatter,
                "trust store schema v{found} is not supported (expected v{TRUST_SCHEMA_VERSION})"
            ),
            Self::UnknownKey { key_id } => {
                write!(
                    formatter,
                    "signature key {key_id:?} is not in the trust store"
                )
            }
            Self::InvalidKey { key_id } => {
                write!(formatter, "signature key {key_id:?} is not hexadecimal")
            }
            Self::BadSignature { id } => write!(
                formatter,
                "plugin {id:?} has a signature that does not match its manifest digest"
            ),
            Self::MissingDigest { id } => write!(
                formatter,
                "plugin {id:?} must declare a package digest under the current trust policy"
            ),
            Self::Untrusted { id, digest } => match digest {
                Some(digest) => write!(
                    formatter,
                    "plugin {id:?} package digest {} is not in the trust store allow list",
                    digest.short()
                ),
                None => write!(
                    formatter,
                    "plugin {id:?} has no package digest and cannot be trusted"
                ),
            },
            Self::Blacklisted { id, reason } => {
                write!(formatter, "plugin {id:?} is blacklisted: {reason}")
            }
        }
    }
}

impl std::error::Error for TrustError {}

#[cfg(test)]
mod tests {
    use super::*;

    const DEV_KEY: &str = "00112233445566778899aabbccddeeff";

    fn digest(text: &str) -> Digest {
        Digest::of(text.as_bytes())
    }

    fn signature_for(
        id: &str,
        version: &str,
        abi: u32,
        revision: u32,
        package: Digest,
        key_hex: &str,
    ) -> PluginSignature {
        let key = from_hex(key_hex).unwrap();
        let payload = signature_payload(id, version, abi, revision, package);
        PluginSignature {
            key_id: "dev".to_owned(),
            value: hmac_sha256_hex(&key, payload.as_bytes()),
        }
    }

    fn store() -> TrustStore {
        TrustStore::from_json(&format!(
            r#"{{
                "schema": 1,
                "keys": {{ "dev": "{DEV_KEY}" }},
                "trusted": [
                    {{ "id": "demo", "version": "1.0.0", "digest": "{}" }}
                ],
                "blacklist": [
                    {{ "id": "evil", "reason": "exfiltrates project files" }},
                    {{ "id": "old", "versions": "<1.0.0", "reason": "CVE-0000" }},
                    {{ "id": "pinned", "digest": "{}", "reason": "revoked build" }}
                ]
            }}"#,
            digest("demo-package"),
            digest("bad-package")
        ))
        .unwrap()
    }

    #[test]
    fn json_round_trips_and_rejects_unknown_schema_or_bad_keys() {
        let store = store();
        let text = serde_json::to_string(&store).unwrap();
        assert_eq!(TrustStore::from_json(&text).unwrap(), store);

        let error = TrustStore::from_json(r#"{ "schema": 9 }"#).unwrap_err();
        assert_eq!(error, TrustError::UnsupportedSchema(9));

        let error =
            TrustStore::from_json(r#"{ "schema": 1, "keys": { "dev": "zz" } }"#).unwrap_err();
        assert!(matches!(error, TrustError::InvalidKey { .. }));
    }

    #[test]
    fn blacklist_beats_allow_list_and_matches_ranges_and_digests() {
        let store = store();
        let request = TrustRequest {
            id: "evil",
            version: Version::new(1, 0, 0),
            abi_version: 2,
            revision: 0,
            digest: Some(digest("demo-package")),
            signature: None,
        };
        let error = store
            .verify(&request, TrustPolicy::AllowUnsigned)
            .unwrap_err();
        assert!(matches!(error, TrustError::Blacklisted { .. }));

        let mut old = request;
        old.id = "old";
        old.version = Version::new(0, 9, 0);
        assert!(matches!(
            store.verify(&old, TrustPolicy::AllowUnsigned).unwrap_err(),
            TrustError::Blacklisted { .. }
        ));
        old.version = Version::new(1, 0, 0);
        assert!(store.verify(&old, TrustPolicy::AllowUnsigned).is_ok());

        let mut pinned = request;
        pinned.id = "pinned";
        pinned.version = Version::new(1, 0, 0);
        pinned.digest = Some(digest("bad-package"));
        assert!(matches!(
            store
                .verify(&pinned, TrustPolicy::AllowUnsigned)
                .unwrap_err(),
            TrustError::Blacklisted { .. }
        ));
    }

    #[test]
    fn signed_external_plugin_must_match_payload_and_key() {
        let store = store();
        let package = digest("demo-package");
        let signature = signature_for("demo", "1.0.0", 2, 3, package, DEV_KEY);
        let request = TrustRequest {
            id: "demo",
            version: Version::new(1, 0, 0),
            abi_version: 2,
            revision: 3,
            digest: Some(package),
            signature: Some(&signature),
        };
        let verdict = store.verify(&request, TrustPolicy::RequireTrusted).unwrap();
        assert!(verdict.signed);
        assert!(verdict.trusted);

        // 改任何一件被签的事都得红。
        let mut tampered = request;
        tampered.revision = 4;
        assert!(matches!(
            store
                .verify(&tampered, TrustPolicy::RequireTrusted)
                .unwrap_err(),
            TrustError::BadSignature { .. }
        ));

        let mut unknown_key = request;
        let mut bad_signature = signature.clone();
        bad_signature.key_id = "missing".to_owned();
        unknown_key.signature = Some(&bad_signature);
        assert!(matches!(
            store
                .verify(&unknown_key, TrustPolicy::RequireTrusted)
                .unwrap_err(),
            TrustError::UnknownKey { .. }
        ));
    }

    #[test]
    fn trust_policies_require_digest_and_allow_list() {
        let store = store();
        let unsigned = TrustRequest {
            id: "demo",
            version: Version::new(1, 0, 0),
            abi_version: 2,
            revision: 0,
            digest: Some(digest("demo-package")),
            signature: None,
        };
        let verdict = store.verify(&unsigned, TrustPolicy::RequireDigest).unwrap();
        assert!(!verdict.signed);
        assert!(verdict.trusted);

        let mut untrusted = unsigned;
        untrusted.id = "stranger";
        assert!(matches!(
            store
                .verify(&untrusted, TrustPolicy::AllowUnsigned)
                .unwrap(),
            TrustVerdict { trusted: false, .. }
        ));
        assert!(matches!(
            store
                .verify(&untrusted, TrustPolicy::RequireTrusted)
                .unwrap_err(),
            TrustError::Untrusted { .. }
        ));

        let missing = TrustRequest {
            digest: None,
            ..untrusted
        };
        assert!(matches!(
            store
                .verify(&missing, TrustPolicy::RequireDigest)
                .unwrap_err(),
            TrustError::MissingDigest { .. }
        ));
    }

    #[test]
    fn merging_two_files_keeps_both_blacklists() {
        let mut store = store();
        let extra = TrustStore::from_json(r#"{ "schema": 1, "blacklist": [ { "id": "extra" } ] }"#)
            .unwrap();
        store.merge(extra);
        let request = TrustRequest {
            id: "extra",
            version: Version::new(1, 0, 0),
            abi_version: 2,
            revision: 0,
            digest: None,
            signature: None,
        };
        assert!(store.verify(&request, TrustPolicy::AllowUnsigned).is_err());
    }
}
