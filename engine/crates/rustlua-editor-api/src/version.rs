//! M92-08：插件版本语义（`Version` / `VersionReq` / 依赖声明）。
//!
//! 没有引入 `semver` crate：Cargo 的版本要求与这里要表达的**是一回事**，但依赖
//! 面要留在叶子 crate 里（`rustlua-editor-api` 不拉 workspace 外的 crate）。实现覆盖
//! manifest 真正用得到的子集：
//!
//! - 版本：`1` / `1.2` / `1.2.3`（允许 `v` 前缀、忽略 `-prerelease` 与 `+build`）；
//! - 要求：`*`、裸版本（= caret）、`^`、`~`、`=`、`>`、`>=`、`<`、`<=`、`1.*`，
//!   逗号或空白分隔的多段取合取（`>=0.1.0 <0.2.0`）。
//!
//! 预发布版本在这里**不参与比较**（解析时直接丢掉后缀）：插件 ABI 1→2 的迁移窗口
//! 靠 `remove_after` 表达，不靠 prerelease 字符串排序。

use std::fmt;

use serde::{Deserialize, Serialize};

/// 语义化版本（major.minor.patch）。
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Version {
    major: u64,
    minor: u64,
    patch: u64,
}

impl Version {
    #[must_use]
    pub const fn new(major: u64, minor: u64, patch: u64) -> Self {
        Self {
            major,
            minor,
            patch,
        }
    }

    /// 解析 `1` / `1.2` / `1.2.3`（可带 `v`、`-pre`、`+build` 后缀）。
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        let trimmed = text.trim();
        let trimmed = trimmed.strip_prefix('v').unwrap_or(trimmed);
        // 丢掉 build / prerelease：本实现不排序预发布版本。
        let trimmed = trimmed.split(['-', '+']).next()?;
        if trimmed.is_empty() {
            return None;
        }
        let mut parts = trimmed.split('.');
        let major = parse_component(parts.next()?)?;
        let minor = match parts.next() {
            Some(part) => parse_component(part)?,
            None => 0,
        };
        let patch = match parts.next() {
            Some(part) => parse_component(part)?,
            None => 0,
        };
        if parts.next().is_some() {
            return None;
        }
        Some(Self::new(major, minor, patch))
    }

    #[must_use]
    pub const fn major(self) -> u64 {
        self.major
    }

    #[must_use]
    pub const fn minor(self) -> u64 {
        self.minor
    }

    #[must_use]
    pub const fn patch(self) -> u64 {
        self.patch
    }
}

fn parse_component(text: &str) -> Option<u64> {
    if text.is_empty() || !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    text.parse().ok()
}

impl fmt::Display for Version {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}.{}.{}", self.major, self.minor, self.patch)
    }
}

impl TryFrom<String> for Version {
    type Error = String;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        Self::parse(&text)
            .ok_or_else(|| format!("version {text:?} is not [v]MAJOR[.MINOR[.PATCH]]"))
    }
}

impl From<Version> for String {
    fn from(version: Version) -> Self {
        version.to_string()
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Op {
    Any,
    Exact,
    Greater,
    GreaterEq,
    Less,
    LessEq,
    Caret,
    Tilde,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Comparator {
    op: Op,
    version: Version,
    /// 写了几个数字段（1..=3）。`1.2` 的精度是 2，caret/tilde/`=` 的边界据此算。
    precision: u8,
}

impl Comparator {
    fn matches(self, version: Version) -> bool {
        match self.op {
            Op::Any => true,
            Op::Exact => within(version, self.version, self.precision),
            Op::Greater => version > self.lower(),
            Op::GreaterEq => version >= self.lower(),
            Op::Less => version < self.version,
            Op::LessEq => version <= self.version,
            Op::Caret => version >= self.lower() && version < self.caret_upper(),
            Op::Tilde => version >= self.lower() && version < self.tilde_upper(),
        }
    }

    fn lower(self) -> Version {
        match self.precision {
            0 | 1 => Version::new(self.version.major, 0, 0),
            2 => Version::new(self.version.major, self.version.minor, 0),
            _ => self.version,
        }
    }

    fn caret_upper(self) -> Version {
        let lower = self.lower();
        if lower.major > 0 {
            Version::new(lower.major.saturating_add(1), 0, 0)
        } else if self.precision >= 2 && lower.minor > 0 {
            Version::new(0, lower.minor.saturating_add(1), 0)
        } else if self.precision >= 3 {
            Version::new(0, 0, lower.patch.saturating_add(1))
        } else if self.precision == 2 {
            Version::new(0, 1, 0)
        } else {
            Version::new(1, 0, 0)
        }
    }

    fn tilde_upper(self) -> Version {
        if self.precision <= 1 {
            Version::new(self.version.major.saturating_add(1), 0, 0)
        } else {
            Version::new(self.version.major, self.version.minor.saturating_add(1), 0)
        }
    }
}

fn within(candidate: Version, target: Version, precision: u8) -> bool {
    match precision {
        0 | 1 => candidate.major == target.major,
        2 => candidate.major == target.major && candidate.minor == target.minor,
        _ => candidate == target,
    }
}

/// 版本要求。多段比较器取**合取**（全满足才算命中）。
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct VersionReq {
    text: String,
    comparators: Vec<Comparator>,
}

impl VersionReq {
    /// 任意版本（`*`）。
    #[must_use]
    pub fn any() -> Self {
        Self {
            text: "*".to_owned(),
            comparators: vec![Comparator {
                op: Op::Any,
                version: Version::new(0, 0, 0),
                precision: 0,
            }],
        }
    }

    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        if text == "*" {
            return Some(Self::any());
        }
        if text.is_empty() {
            return None;
        }
        let mut comparators = Vec::new();
        for token in tokenize(text) {
            comparators.push(parse_comparator(&token)?);
        }
        if comparators.is_empty() {
            return None;
        }
        Some(Self {
            text: text.to_owned(),
            comparators,
        })
    }

    #[must_use]
    pub fn matches(&self, version: Version) -> bool {
        self.comparators
            .iter()
            .all(|comparator| comparator.matches(version))
    }

    #[must_use]
    pub fn text(&self) -> &str {
        &self.text
    }
}

impl fmt::Display for VersionReq {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.text)
    }
}

impl TryFrom<String> for VersionReq {
    type Error = String;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        Self::parse(&text).ok_or_else(|| format!("version requirement {text:?} is not supported"))
    }
}

impl From<VersionReq> for String {
    fn from(requirement: VersionReq) -> Self {
        requirement.text
    }
}

/// `>=0.1.0 <0.2.0` / `>=0.1.0, <0.2.0` 都切成一串**完整比较器**；
/// `>= 0.1.0` 这种运算符与版本分开写的也合并（Blank 之后紧跟版本）。
fn tokenize(text: &str) -> Vec<String> {
    let mut tokens: Vec<String> = Vec::new();
    for raw in text
        .split([',', ' ', '\t', '\n'])
        .filter(|part| !part.is_empty())
    {
        // `>= 0.1.0`：运算符与版本分开写时合并成 `>=0.1.0`。
        if tokens.last().is_some_and(|last| is_operator(last)) {
            let operator = tokens.pop().unwrap_or_default();
            tokens.push(format!("{operator}{raw}"));
        } else {
            tokens.push(raw.to_owned());
        }
    }
    tokens
}

fn is_operator(token: &str) -> bool {
    matches!(token, ">=" | "<=" | ">" | "<" | "=" | "^" | "~")
}

fn parse_comparator(token: &str) -> Option<Comparator> {
    if token.is_empty() || token == "*" || token == "x" || token == "X" {
        return Some(Comparator {
            op: Op::Any,
            version: Version::new(0, 0, 0),
            precision: 0,
        });
    }
    let (op, rest) = if let Some(rest) = token.strip_prefix(">=") {
        (Op::GreaterEq, rest)
    } else if let Some(rest) = token.strip_prefix("<=") {
        (Op::LessEq, rest)
    } else if let Some(rest) = token.strip_prefix('>') {
        (Op::Greater, rest)
    } else if let Some(rest) = token.strip_prefix('<') {
        (Op::Less, rest)
    } else if let Some(rest) = token.strip_prefix('=') {
        (Op::Exact, rest)
    } else if let Some(rest) = token.strip_prefix('^') {
        (Op::Caret, rest)
    } else if let Some(rest) = token.strip_prefix('~') {
        (Op::Tilde, rest)
    } else {
        (Op::Caret, token)
    };

    let rest = rest.trim();
    if rest.is_empty() {
        return None;
    }
    // 通配符：`1.*` / `1.2.x` 等价于 tilde 到对应精度（`1.2.x` 只到 1.3 之前，
    // 不是 caret 的 2.0 之前）。
    let (version_text, wildcard) = split_wildcard(rest);
    let op = if wildcard && op == Op::Caret {
        Op::Tilde
    } else {
        op
    };
    let version = Version::parse(&version_text)?;
    let precision = version_text
        .trim_start_matches('v')
        .split('.')
        .filter(|part| !part.is_empty())
        .count()
        .clamp(1, 3) as u8;
    Some(Comparator {
        op,
        version,
        precision,
    })
}

/// 返回（数字前缀, 是否出现通配符）。`1.2.*` → (`1.2`, true)；`1.2.3` → (`1.2.3`, false)。
fn split_wildcard(text: &str) -> (String, bool) {
    if let Some(prefix) = text.strip_suffix(".*") {
        return (prefix.to_owned(), true);
    }
    if let Some(prefix) = text.strip_suffix(".x").or_else(|| text.strip_suffix(".X")) {
        return (prefix.to_owned(), true);
    }
    (text.to_owned(), false)
}

/// 依赖声明：`id` + 版本要求（缺省 `*`，与 Cargo 的裸 `id` 同义）。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DependencySpec {
    pub id: String,
    pub requirement: VersionReq,
}

impl DependencySpec {
    #[must_use]
    pub fn new(id: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            requirement: VersionReq::any(),
        }
    }

    #[must_use]
    pub fn with_requirement(mut self, requirement: VersionReq) -> Self {
        self.requirement = requirement;
        self
    }

    /// `base` 或 `base@^1.2`。
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        if text.is_empty() {
            return None;
        }
        match text.split_once('@') {
            Some((id, requirement)) => Some(Self {
                id: id.trim().to_owned(),
                requirement: VersionReq::parse(requirement)?,
            }),
            None => Some(Self::new(text)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn version(text: &str) -> Version {
        Version::parse(text).expect("版本可解析")
    }

    fn requirement(text: &str) -> VersionReq {
        VersionReq::parse(text).expect("要求可解析")
    }

    #[test]
    fn version_parsing_accepts_short_forms_and_rejects_junk() {
        assert_eq!(version("1"), Version::new(1, 0, 0));
        assert_eq!(version("1.2"), Version::new(1, 2, 0));
        assert_eq!(version("v1.2.3"), Version::new(1, 2, 3));
        assert_eq!(version("1.2.3-beta.1"), Version::new(1, 2, 3));
        assert_eq!(version("1.2.3+build.7"), Version::new(1, 2, 3));
        assert!(Version::parse("").is_none());
        assert!(Version::parse("abc").is_none());
        assert!(Version::parse("1.2.3.4").is_none());
        assert!(Version::parse("1.-2").is_none());
        assert!(Version::new(1, 0, 0) < Version::new(1, 10, 0));
    }

    #[test]
    fn caret_requirements_follow_zero_major_rules() {
        assert!(requirement("^1.2.3").matches(version("1.2.3")));
        assert!(requirement("^1.2.3").matches(version("1.9.0")));
        assert!(!requirement("^1.2.3").matches(version("2.0.0")));
        assert!(!requirement("^1.2.3").matches(version("1.2.2")));

        assert!(requirement("^0.1.2").matches(version("0.1.9")));
        assert!(!requirement("^0.1.2").matches(version("0.2.0")));

        assert!(requirement("^0.0.3").matches(version("0.0.3")));
        assert!(!requirement("^0.0.3").matches(version("0.0.4")));

        // 裸版本等价于 caret（与 Cargo 一致）。
        assert!(requirement("1.2.3").matches(version("1.5.0")));
        assert!(!requirement("1.2.3").matches(version("2.0.0")));
    }

    #[test]
    fn tilde_exact_and_ranges_match_expected_bounds() {
        assert!(requirement("~1.2.3").matches(version("1.2.9")));
        assert!(!requirement("~1.2.3").matches(version("1.3.0")));
        assert!(requirement("~1").matches(version("1.9.9")));
        assert!(!requirement("~1").matches(version("2.0.0")));

        assert!(requirement("=1.2.3").matches(version("1.2.3")));
        assert!(!requirement("=1.2.3").matches(version("1.2.4")));
        assert!(requirement("=1.2").matches(version("1.2.9")));

        assert!(requirement(">=0.1.0 <0.2.0").matches(version("0.1.1")));
        assert!(!requirement(">=0.1.0 <0.2.0").matches(version("0.2.0")));
        assert!(requirement(">=0.1.0, <0.2.0").matches(version("0.1.9")));
        assert!(requirement(">0.1.0").matches(version("0.1.1")));
        assert!(!requirement(">0.1.0").matches(version("0.1.0")));
    }

    #[test]
    fn wildcards_and_any_accept_everything_in_range() {
        assert!(requirement("*").matches(version("99.0.0")));
        assert!(requirement("1.*").matches(version("1.7.0")));
        assert!(!requirement("1.*").matches(version("2.0.0")));
        assert!(requirement("1.2.x").matches(version("1.2.4")));
        assert!(!requirement("1.2.x").matches(version("1.3.0")));
        assert!(requirement(">= 0.1.0").matches(version("0.1.0")));
    }

    #[test]
    fn invalid_requirements_are_rejected() {
        assert!(VersionReq::parse("").is_none());
        assert!(VersionReq::parse(">=").is_none());
        assert!(VersionReq::parse("abc").is_none());
        assert!(VersionReq::parse("1.2.3.4").is_none());
    }

    #[test]
    fn serde_round_trips_through_strings() {
        let version: Version = serde_json::from_str("\"1.2.3\"").unwrap();
        assert_eq!(version, Version::new(1, 2, 3));
        assert_eq!(serde_json::to_string(&version).unwrap(), "\"1.2.3\"");

        let req: VersionReq = serde_json::from_str("\">=1.0.0 <2.0.0\"").unwrap();
        assert_eq!(req.text(), ">=1.0.0 <2.0.0");
        assert_eq!(serde_json::to_string(&req).unwrap(), "\">=1.0.0 <2.0.0\"");
        assert!(serde_json::from_str::<VersionReq>("\"nonsense\"").is_err());
    }

    #[test]
    fn dependency_spec_parses_id_and_requirement() {
        let plain = DependencySpec::parse("base").unwrap();
        assert_eq!(plain.id, "base");
        assert!(plain.requirement.matches(version("123.0.0")));

        let pinned = DependencySpec::parse("base@^1.2").unwrap();
        assert_eq!(pinned.id, "base");
        assert!(pinned.requirement.matches(version("1.9.0")));
        assert!(!pinned.requirement.matches(version("2.0.0")));
        assert!(DependencySpec::parse("").is_none());
        assert!(DependencySpec::parse("base@").is_none());
    }
}
