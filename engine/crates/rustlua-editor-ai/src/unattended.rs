//! 无人值守显式授权（工作区级白名单 + 审计日志）。
//!
//! 设计边界（见 `docs/92` §2 与 `tasks/plan/M92-09` §5）：
//! - **默认关闭**：没有 `RUSTLUA_EDITOR_AI_UNATTENDED_GRANT` 时行为与 STRICT 完全一致；
//!   不把「关掉确认门」当成闭环能力，也不新增/放宽任何 MCP tool 的 tier。
//! - **显式范围**：授权文件把「允许自动放行的 T2/T3 工具」钉死在一个工程根内，
//!   过期失效、工具必须在 `ai_tool_surface.json` 中存在、路径参数不得越出工程根。
//! - **最高操作权限档**：`allowed_tools` 只为 `["*"]` 时放行工具面全部 T1/T2/T3 写工具，
//!   用于「AI 驱动编辑器拿满权限」的显式无人值守会话；仍需授权文件与环境
//!   变量显式开启，默认关闭、工程根绑定、路径边界与审计一条不减。
//! - **可审计**：每条写动作的授权裁决（allow / deny）都追加到工作区内 JSONL 审计日志，
//!   落盘失败即拒绝执行，不允许「静默无审计」的写。

use crate::bridge::ToolError;
use crate::surface::{ToolTier, tool_by_name};
use serde_json::Value;
use std::path::{Component, Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// 指向授权 JSON 文件的环境变量；文件本身由启动无人值守流程的一方显式提供。
pub const GRANT_ENV: &str = "RUSTLUA_EDITOR_AI_UNATTENDED_GRANT";

/// 审计日志相对工作区根的路径。
pub const AUDIT_RELATIVE: &str = "artifacts/ai-unattended-audit.jsonl";

/// 最高操作权限档标记：`allowed_tools` 只含此项时覆盖全部非只读工具。
pub const ALL_TOOLS: &str = "*";

#[derive(Clone, Debug, serde::Deserialize, serde::Serialize)]
pub struct UnattendedGrant {
    pub version: u32,
    /// 授权只在这个工程根内生效（规范化路径比较）。
    pub workspace_root: String,
    /// 用途说明，写入审计日志，便于事后区分不同自动化流程。
    pub purpose: String,
    /// 允许自动放行的写工具名；`["*"]` 为最高操作权限档（全部 T1/T2/T3）。
    pub allowed_tools: Vec<String>,
    /// Unix 秒；过期后授权失效。
    pub expires_at: Option<u64>,
}

/// 尽最大可能规范化路径：文件尚不存在时规范化其最近存在的祖先，
/// 避免 Windows 短路径（`ADMINI~1`）与已规范化根路径比较时误判越界。
fn canonicalize_best_effort(path: &Path) -> PathBuf {
    let mut tail: Vec<std::ffi::OsString> = Vec::new();
    let mut ancestor = path;
    loop {
        if let Ok(canonical) = std::fs::canonicalize(ancestor) {
            let mut out = canonical;
            for part in tail.iter().rev() {
                out.push(part);
            }
            return out;
        }
        let Some(name) = ancestor.file_name() else {
            return path.to_path_buf();
        };
        tail.push(name.to_os_string());
        let Some(parent) = ancestor.parent() else {
            return path.to_path_buf();
        };
        ancestor = parent;
    }
}

fn normalize_path(path: &Path) -> String {
    let canonical = canonicalize_best_effort(path);
    let text = canonical.to_string_lossy().replace('\\', "/");
    text.trim_end_matches('/').to_ascii_lowercase()
}

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0)
}

impl UnattendedGrant {
    /// 读取并校验授权文件。未设置环境变量时返回 `Ok(None)`（默认关闭）。
    pub fn load(workspace_root: &Path) -> Result<Option<Self>, String> {
        let Ok(raw) = std::env::var(GRANT_ENV) else {
            return Ok(None);
        };
        if raw.trim().is_empty() {
            return Err(format!("{GRANT_ENV} 不能为空"));
        }
        let text = std::fs::read_to_string(&raw)
            .map_err(|error| format!("读取无人值守授权文件失败：{error}"))?;
        let grant: Self = serde_json::from_str(&text)
            .map_err(|error| format!("解析无人值守授权文件失败：{error}"))?;
        grant.validate(workspace_root)?;
        Ok(Some(grant))
    }

    pub fn validate(&self, workspace_root: &Path) -> Result<(), String> {
        if self.version != 1 {
            return Err(format!("不支持的授权版本：{}（需要 1）", self.version));
        }
        if self.purpose.trim().is_empty() {
            return Err("授权 purpose 不能为空".to_owned());
        }
        if normalize_path(Path::new(&self.workspace_root)) != normalize_path(workspace_root) {
            return Err(format!(
                "授权工作区不匹配：{} != {}",
                self.workspace_root,
                workspace_root.display()
            ));
        }
        if self.expires_at.is_some_and(|expires| now_unix() >= expires) {
            return Err("无人值守授权已过期".to_owned());
        }
        if self.allowed_tools.is_empty() {
            return Err("授权 allowed_tools 不能为空".to_owned());
        }
        if self.full_access() {
            if self.allowed_tools.len() != 1 {
                return Err("最高操作权限档（*）不得与其他工具名混用".to_owned());
            }
        } else {
            for name in &self.allowed_tools {
                let Some(spec) = tool_by_name(name) else {
                    return Err(format!("授权包含未知工具：{name}"));
                };
                if !matches!(spec.tier, ToolTier::T1 | ToolTier::T2 | ToolTier::T3) {
                    return Err(format!("只读工具无需授权：{name}"));
                }
            }
        }
        Ok(())
    }

    /// 是否为最高操作权限档（`allowed_tools == ["*"]`）。
    pub fn full_access(&self) -> bool {
        self.allowed_tools.iter().any(|item| item == ALL_TOOLS)
    }

    /// 白名单是否覆盖该写动作。T0 恒真；最高权限档放行全部写工具，
    /// 普通档仅放行显式列出的 T1/T2/T3。
    pub fn allows(&self, name: &str, tier: ToolTier) -> bool {
        match tier {
            ToolTier::Read => true,
            ToolTier::T1 | ToolTier::T2 | ToolTier::T3 => {
                self.full_access() || self.allowed_tools.iter().any(|item| item == name)
            }
        }
    }

    /// 检查路径类参数是否越出授权工作区。禁止 `..`、禁止绝对路径逃逸。
    pub fn check_args(&self, args: &Value, workspace_root: &Path) -> Result<(), ToolError> {
        let root = normalize_path(workspace_root);
        for key in ["path", "document", "source", "output_dir"] {
            let Some(value) = args.get(key).and_then(Value::as_str) else {
                continue;
            };
            let candidate = Path::new(value);
            if candidate
                .components()
                .any(|part| part == Component::ParentDir)
            {
                return Err(ToolError::Rejected(format!(
                    "无人值守授权禁止路径回溯：{key}={value}"
                )));
            }
            let resolved = if candidate.is_absolute() {
                candidate.to_path_buf()
            } else {
                workspace_root.join(candidate)
            };
            if normalize_path(&resolved) != root
                && !normalize_path(&resolved).starts_with(&format!("{root}/"))
            {
                return Err(ToolError::Rejected(format!(
                    "无人值守授权禁止越出工作区：{key}={value}"
                )));
            }
        }
        Ok(())
    }

    /// 把一条写动作的裁决追加到工作区审计日志；任何 IO 失败都转成宿主错误。
    pub fn audit(
        &self,
        workspace_root: &Path,
        name: &str,
        tier: ToolTier,
        args: &Value,
        decision: &str,
    ) -> Result<(), ToolError> {
        let dir = workspace_root.join("artifacts");
        std::fs::create_dir_all(&dir)
            .map_err(|error| ToolError::Host(format!("创建审计日志目录失败：{error}")))?;
        let rendered = serde_json::to_string(args).unwrap_or_else(|_| "{}".to_owned());
        // 短哈希 + 字节数：既能关联参数又不把整段 Lua 源码塞进日志。
        let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
        for byte in rendered.bytes() {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x100_0000_01b3);
        }
        let entry = serde_json::json!({
            "ts": now_unix(),
            "purpose": self.purpose,
            "tool": name,
            "tier": crate::bridge::tier_label(tier),
            "full_access": self.full_access(),
            "decision": decision,
            "args_bytes": rendered.len(),
            "args_hash": format!("{hash:016x}"),
        });
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(dir.join("ai-unattended-audit.jsonl"))
            .map_err(|error| ToolError::Host(format!("打开审计日志失败：{error}")))?;
        use std::io::Write;
        writeln!(
            file,
            "{}",
            serde_json::to_string(&entry).unwrap_or_default()
        )
        .map_err(|error| ToolError::Host(format!("写入审计日志失败：{error}")))
    }
}

/// 审计日志的绝对路径（供脚本/验证读取）。
pub fn audit_path(workspace_root: &Path) -> PathBuf {
    workspace_root.join(AUDIT_RELATIVE)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn grant(root: &Path) -> UnattendedGrant {
        UnattendedGrant {
            version: 1,
            workspace_root: root.to_string_lossy().into_owned(),
            purpose: "probe".to_owned(),
            allowed_tools: vec!["new_scene".to_owned(), "write_lua_script".to_owned()],
            expires_at: Some(now_unix() + 3600),
        }
    }

    fn temp_root(name: &str) -> PathBuf {
        let root =
            std::env::temp_dir().join(format!("rustlua-unattended-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    #[test]
    fn default_closed_without_env() {
        let root = temp_root("default");
        assert!(UnattendedGrant::load(&root).unwrap().is_none());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn allowlist_and_path_guard() {
        let root = temp_root("allowlist");
        let grant = grant(&root);
        grant.validate(&root).unwrap();
        assert!(grant.allows("new_scene", ToolTier::T3));
        assert!(!grant.allows("open_project", ToolTier::T3));
        assert!(!grant.allows("create_entity", ToolTier::T1));
        assert!(
            grant
                .check_args(&json!({"path": "scripts/main.lua"}), &root)
                .is_ok()
        );
        assert!(
            grant
                .check_args(&json!({"path": "../escape.lua"}), &root)
                .is_err()
        );
        assert!(
            grant
                .check_args(&json!({"path": "C:/Windows/win.ini"}), &root)
                .is_err()
        );
        grant
            .audit(
                &root,
                "new_scene",
                ToolTier::T3,
                &json!({"name": "match3"}),
                "allow",
            )
            .unwrap();
        let text = std::fs::read_to_string(audit_path(&root)).unwrap();
        assert!(text.contains("\"decision\":\"allow\"") && text.contains("\"tool\":\"new_scene\""));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn rejects_expired_and_foreign_workspace() {
        let root = temp_root("expired");
        let mut grant = grant(&root);
        grant.validate(&root).unwrap();
        grant.expires_at = Some(now_unix().saturating_sub(1));
        assert!(grant.validate(&root).is_err());
        grant.expires_at = Some(now_unix() + 3600);
        grant.workspace_root = root.join("elsewhere").to_string_lossy().into_owned();
        assert!(grant.validate(&root).is_err());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn full_access_grant_covers_every_write_tier_but_keeps_path_guard() {
        let root = temp_root("full");
        let mut grant = grant(&root);
        grant.allowed_tools = vec![ALL_TOOLS.to_owned()];
        grant.expires_at = None;
        grant.validate(&root).unwrap();
        assert!(grant.full_access());
        for (name, tier) in [
            ("open_project", ToolTier::T3),
            ("set_play_state", ToolTier::T3),
            ("delete_entity", ToolTier::T2),
            ("create_entity", ToolTier::T1),
            ("get_scene_tree", ToolTier::Read),
        ] {
            assert!(grant.allows(name, tier), "{name} 应在最高权限档下放行");
        }
        // 最高权限不放宽路径范围，也不去掉审计。
        assert!(
            grant
                .check_args(&json!({"path": "../escape.lua"}), &root)
                .is_err()
        );
        grant
            .audit(
                &root,
                "set_play_state",
                ToolTier::T3,
                &json!({"action": "start"}),
                "allow",
            )
            .unwrap();
        let text = std::fs::read_to_string(audit_path(&root)).unwrap();
        assert!(text.contains("\"full_access\":true"));
        assert!(text.contains("\"tier\":\"T3\""));
        // 混用档位必须判错，避免「*」被当成一个未知工具名悄悄退化。
        grant.allowed_tools = vec![ALL_TOOLS.to_owned(), "new_scene".to_owned()];
        assert!(grant.validate(&root).is_err());
        let _ = std::fs::remove_dir_all(&root);
    }
}
