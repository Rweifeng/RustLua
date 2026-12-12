//! Versioned, human-readable scene format with strict validation.

use rustlua_assets::resource_db::AssetId;
use std::{
    collections::BTreeMap,
    fmt::Write as _,
    fs,
    path::{Path, PathBuf},
    str::FromStr,
};

/// The version written by `Scene::save` and required by `Scene::validate`.
///
/// Version 2 requires separate `UiLayout` geometry and also includes the 3D
/// render components. Older and future versions are rejected.
pub const CURRENT_SCENE_VERSION: u32 = 2;

/// 场景级特效叠加层的元数据键（`meta\teffect_overlay\t<工程内 .sgraph 路径>`）。
///
/// 为什么在场景这里而不在 `project.toml [render]`：叠加层是**场景语义**——"这一关的
/// 刀光颜色/强度"属于这一关，不该让所有场景共用一套。放在工程级时，配置一个特效后
/// 切到任何场景都会带上它（包括纯 2D 的 api_spine、纯音频的 api_audio），那是个
/// 设计错误而非使用问题。
///
/// 缺省（键不存在）表示该场景没有叠加层，像素与旧版相同。
pub const EFFECT_OVERLAY_META_KEY: &str = "effect_overlay";

/// 稳定实体标识。
///
/// 权威定义在 `rustlua_ecs::spatial_transform`（层级传播 `propagate_all` 等按它建表）；
/// 场景侧复用它、不再各自定义，文档侧与运行时侧因此共用同一份实体标识类型。
pub use rustlua_ecs::spatial_transform::SceneEntityId;

/// 标记组件：实体（及其整棵子树）在运行时切场景时不销毁。
///
/// 这是一个**无载荷**标记组件：`components` 里出现该键即为开启，移除组件即关闭。
/// 语义由 [`Scene::is_entity_persistent_with_ancestors`] 定义——父实体的标记会向下
/// 影响全部子实体，因此作者只需要挂在子树根上。
pub use rustlua_ecs::component_schema::PERSISTENT_COMPONENT;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SceneEntity {
    pub id: SceneEntityId,
    pub name: String,
    pub parent: Option<SceneEntityId>,
    pub children: Vec<SceneEntityId>,
    pub components: BTreeMap<String, String>,
    pub resources: BTreeMap<String, AssetId>,
    pub metadata: BTreeMap<String, String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Scene {
    pub version: u32,
    pub name: String,
    pub entities: BTreeMap<SceneEntityId, SceneEntity>,
    pub metadata: BTreeMap<String, String>,
}

impl Scene {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            version: CURRENT_SCENE_VERSION,
            name: name.into(),
            entities: BTreeMap::new(),
            metadata: BTreeMap::new(),
        }
    }

    /// 本场景的特效叠加层路径（工程内 `.sgraph`）。`None` = 该场景不带叠加层。
    ///
    /// 空白值与缺键同义，都是"没有"：编辑器里清空输入框就等于关闭，
    /// 不必额外写一个 `false` 或手动删键。
    #[must_use]
    pub fn effect_overlay(&self) -> Option<&str> {
        self.metadata
            .get(EFFECT_OVERLAY_META_KEY)
            .map(|path| path.trim())
            .filter(|path| !path.is_empty())
    }

    /// 设置本场景的特效叠加层；传 `None` 或空白串表示清除。
    pub fn set_effect_overlay(&mut self, path: Option<&str>) {
        match path.map(str::trim).filter(|path| !path.is_empty()) {
            Some(path) => {
                self.metadata
                    .insert(EFFECT_OVERLAY_META_KEY.to_owned(), path.to_owned());
            }
            None => {
                self.metadata.remove(EFFECT_OVERLAY_META_KEY);
            }
        }
    }

    /// 实体自身或任一祖先带 `editor.hidden` 标记时返回 true。
    /// 父实体隐藏会级联遮蔽整棵子树（Unity 语义）；子实体自身的
    /// 标记保持不变，父级恢复显示后各自状态仍然生效。
    pub fn is_entity_hidden_with_ancestors(&self, id: SceneEntityId) -> bool {
        let mut cursor = Some(id);
        // P3-④：复用同一个 key 缓冲，不再每个祖先 `format!` 分配一次。
        let mut key = String::with_capacity("editor.hidden.".len() + 20);
        // 环保护：正常层级深度不可能超过实体数。
        for _ in 0..=self.entities.len() {
            let Some(entity_id) = cursor else {
                return false;
            };
            let Some(entity) = self.entities.get(&entity_id) else {
                return false;
            };
            key.clear();
            key.push_str("editor.hidden.");
            let _ = write!(key, "{}", entity_id.0);
            if self.metadata.get(&key).is_some_and(|value| value == "true") {
                return true;
            }
            cursor = entity.parent;
        }
        false
    }

    /// 实体自身或任一祖先带 [`PERSISTENT_COMPONENT`] 时返回 true。
    ///
    /// 与 `editor.hidden` 一样是**向下级联**的语义：父节点挂上组件就等于整棵子树
    /// 都是持久实体；子节点自己的组件状态不受影响（父级移除后子级各自恢复本来的判定）。
    #[must_use]
    pub fn is_entity_persistent_with_ancestors(&self, id: SceneEntityId) -> bool {
        let mut cursor = Some(id);
        // 环保护：正常层级深度不可能超过实体数。
        for _ in 0..=self.entities.len() {
            let Some(entity_id) = cursor else {
                return false;
            };
            let Some(entity) = self.entities.get(&entity_id) else {
                return false;
            };
            if entity.components.contains_key(PERSISTENT_COMPONENT) {
                return true;
            }
            cursor = entity.parent;
        }
        false
    }

    pub fn add_entity(
        &mut self,
        id: SceneEntityId,
        name: impl Into<String>,
        parent: Option<SceneEntityId>,
    ) -> Result<(), SceneError> {
        if self.entities.contains_key(&id) {
            return Err(SceneError::DuplicateEntity(id));
        }
        if let Some(parent_id) = parent
            && !self.entities.contains_key(&parent_id)
        {
            return Err(SceneError::MissingParent(parent_id));
        }
        let entity = SceneEntity {
            id,
            name: name.into(),
            parent,
            children: Vec::new(),
            components: BTreeMap::new(),
            resources: BTreeMap::new(),
            metadata: BTreeMap::new(),
        };
        self.entities.insert(id, entity);
        if let Some(parent_id) = parent {
            self.entities.get_mut(&parent_id).unwrap().children.push(id);
        }
        Ok(())
    }
    pub fn save(&self, path: impl AsRef<Path>) -> Result<(), SceneError> {
        self.validate()?;
        let path = path.as_ref();
        let temp = path.with_extension("tmp");
        if let Some(p) = path.parent() {
            fs::create_dir_all(p)?;
        }
        fs::write(&temp, self.to_text())?;
        fs::rename(temp, path)?;
        Ok(())
    }
    pub fn load(path: impl AsRef<Path>) -> Result<Self, SceneError> {
        let path = path.as_ref();
        let bytes = fs::read(path).map_err(|e| SceneError::Io {
            path: path.display().to_string(),
            reason: e.to_string(),
        })?;
        Self::from_packed_bytes(path, &bytes)
    }

    /// 从**已经在内存里的字节**建场景（发布包字节：压缩/加密自动解开，明文原样）。
    ///
    /// 与 [`Scene::load`] 同一套解码与解析，只把"读字节"这一步留给调用方：
    /// web / 微信小游戏没有 `std::fs`，场景字节由宿主的资源表提供
    /// （`rustlua_infra::vfs` 的 provider）。这不是"另一条解析实现"——
    /// 两条路最后都落在同一个 `from_text`，所以桌面能读的场景，宿主也读得一模一样。
    pub fn from_packed_bytes(path: &Path, bytes: &[u8]) -> Result<Self, SceneError> {
        // 支持发布包的压缩/加密场景文件；明文原样返回。
        let decoded = rustlua_infra::pack::decode(bytes).map_err(|e| SceneError::Io {
            path: path.display().to_string(),
            reason: e.to_string(),
        })?;
        let text = String::from_utf8_lossy(&decoded).into_owned();
        Self::from_text(&text).map_err(|e| e.with_path(path))
    }
    pub fn to_text(&self) -> String {
        // P3-④：逐字段直接写入输出缓冲（转义内联），不再每行 `format!` 造临时 String。
        let mut out = String::new();
        let _ = write!(out, "scene_version={}\nname=", self.version);
        push_escaped(&mut out, &self.name);
        out.push('\n');
        for (k, v) in &self.metadata {
            out.push_str("meta\t");
            push_escaped(&mut out, k);
            out.push('\t');
            push_escaped(&mut out, v);
            out.push('\n');
        }
        for e in self.entities.values() {
            let _ = write!(out, "entity\t{}\t", e.id.0);
            push_escaped(&mut out, &e.name);
            match e.parent {
                // 无父实体时不输出空尾字段，避免场景文件产生尾随空白。
                Some(parent) => {
                    let _ = writeln!(out, "\t{}", parent.0);
                }
                None => out.push('\n'),
            }
            for (k, v) in &e.components {
                let _ = write!(out, "component\t{}\t", e.id.0);
                push_escaped(&mut out, k);
                // 空载荷（标记组件，如 `Persistent`）不写尾随制表符：否则每一行都带尾随
                // 空白，`git diff --check` 这类门会在**作者没做错任何事**时判红。读取侧
                // 同时接受带尾随制表符的旧写法（见 `from_text`），所以既有文件不受影响。
                if v.is_empty() {
                    out.push('\n');
                } else {
                    out.push('\t');
                    push_escaped(&mut out, v);
                    out.push('\n');
                }
            }
            for (k, v) in &e.resources {
                let _ = write!(out, "resource\t{}\t", e.id.0);
                push_escaped(&mut out, k);
                out.push('\t');
                let _ = write!(out, "{v}");
                out.push('\n');
            }
            for (k, v) in &e.metadata {
                let _ = write!(out, "entity_meta\t{}\t", e.id.0);
                push_escaped(&mut out, k);
                if v.is_empty() {
                    out.push('\n');
                } else {
                    out.push('\t');
                    push_escaped(&mut out, v);
                    out.push('\n');
                }
            }
        }
        out
    }
    pub fn from_text(text: &str) -> Result<Self, SceneError> {
        let mut version = None;
        let mut name = None;
        let mut scene = Scene::new("");
        for (n, line) in text.lines().enumerate() {
            if line.trim().is_empty() || line.starts_with('#') {
                continue;
            }
            let (f, field_count) = split_record(line);
            if let Some(value) = line.strip_prefix("scene_version=") {
                version = Some(value.parse().map_err(|_| SceneError::Parse {
                    line: n + 1,
                    field: "scene_version".into(),
                    reason: "expected integer".into(),
                    path: None,
                })?);
                continue;
            }
            if let Some(value) = line.strip_prefix("name=") {
                name = Some(unescape(value, n + 1)?);
                continue;
            }
            if f[0] == "meta" {
                need(f[0], field_count, 3, n + 1)?;
                scene
                    .metadata
                    .insert(unescape(f[1], n + 1)?, unescape(f[2], n + 1)?);
                continue;
            }
            if f[0] == "entity" {
                // Parent is optional: an entity is either a root (3 fields) or
                // a child (4 fields).
                if field_count != 3 && field_count != 4 {
                    return Err(SceneError::Parse {
                        line: n + 1,
                        field: "entity".into(),
                        reason: "expected 3 or 4 fields".into(),
                        path: None,
                    });
                }
                let id = number(f[1], n + 1)?;
                let parent = if field_count == 4 && !f[3].is_empty() {
                    Some(SceneEntityId(number(f[3], n + 1)?))
                } else {
                    None
                };
                scene.add_entity(SceneEntityId(id), unescape(f[2], n + 1)?, parent)?;
                continue;
            }
            if f[0] == "component" || f[0] == "resource" || f[0] == "entity_meta" {
                // `resource` 必须带 UUID；`component`/`entity_meta` 允许只有三列——第三列之后
                // 省略就是空载荷（标记组件的规范写法，写侧也不会补尾随制表符）。
                if f[0] == "resource" {
                    need(f[0], field_count, 4, n + 1)?;
                } else if field_count != 3 && field_count != 4 {
                    return Err(SceneError::Parse {
                        line: n + 1,
                        field: f[0].into(),
                        reason: format!("expected 3 or 4 fields, got {field_count}"),
                        path: None,
                    });
                }
                let id = SceneEntityId(number(f[1], n + 1)?);
                let e = scene
                    .entities
                    .get_mut(&id)
                    .ok_or(SceneError::UnknownEntity {
                        line: n + 1,
                        id: id.0,
                    })?;
                let key = unescape(f[2], n + 1)?;
                if f[0] == "resource" {
                    e.resources.insert(
                        key,
                        AssetId::from_str(f[3]).map_err(|_| SceneError::Parse {
                            line: n + 1,
                            field: "resource".into(),
                            reason: "invalid asset UUID".into(),
                            path: None,
                        })?,
                    );
                } else {
                    let value = if field_count == 4 {
                        unescape(f[3], n + 1)?
                    } else {
                        String::new()
                    };
                    if f[0] == "component" {
                        e.components.insert(key, value);
                    } else {
                        e.metadata.insert(key, value);
                    }
                }
                continue;
            }
            return Err(SceneError::Parse {
                line: n + 1,
                field: f[0].into(),
                reason: "unknown record".into(),
                path: None,
            });
        }
        scene.version = version.ok_or(SceneError::MissingField("scene_version".into()))?;
        scene.name = name.ok_or(SceneError::MissingField("name".into()))?;
        if scene.version == 0 || scene.version > CURRENT_SCENE_VERSION {
            return Err(SceneError::UnsupportedVersion(scene.version));
        }
        scene.validate()?;
        Ok(scene)
    }

    pub fn validate(&self) -> Result<(), SceneError> {
        if self.version != CURRENT_SCENE_VERSION {
            return Err(SceneError::UnsupportedVersion(self.version));
        }
        for (eid, e) in &self.entities {
            if let Some(p) = e.parent {
                let pe = self.entities.get(&p).ok_or(SceneError::MissingParent(p))?;
                if !pe.children.contains(eid) {
                    return Err(SceneError::TreeMismatch(*eid));
                }
            }
        }
        Ok(())
    }
}
fn need(kind: &str, actual: usize, expected: usize, line: usize) -> Result<(), SceneError> {
    if actual != expected {
        Err(SceneError::Parse {
            line,
            field: kind.into(),
            reason: format!("expected {expected} fields, got {actual}"),
            path: None,
        })
    } else {
        Ok(())
    }
}
fn number(s: &str, line: usize) -> Result<u64, SceneError> {
    s.parse().map_err(|_| SceneError::Parse {
        line,
        field: "entity_id".into(),
        reason: "expected integer".into(),
        path: None,
    })
}
/// P3-④：单次遍历把转义结果直接写进输出缓冲（原来 3 次链式 `.replace()` 会产生 3 个临时 String）。
fn push_escaped(out: &mut String, s: &str) {
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            _ => out.push(c),
        }
    }
}

/// P3-④：把一行拆成**至多 4 个** Tab 分隔字段 + 精确总字段数（固定数组，无每行 Vec 分配）。
fn split_record(line: &str) -> ([&str; 4], usize) {
    let mut fields = [""; 4];
    let mut it = line.split('\t');
    let mut count = 0;
    for slot in fields.iter_mut() {
        match it.next() {
            Some(value) => {
                *slot = value;
                count += 1;
            }
            None => break,
        }
    }
    count += it.count();
    (fields, count)
}
fn unescape(s: &str, line: usize) -> Result<String, SceneError> {
    let mut o = String::new();
    let mut c = s.chars();
    while let Some(x) = c.next() {
        if x != '\\' {
            o.push(x)
        } else {
            match c.next() {
                Some('n') => o.push('\n'),
                Some('t') => o.push('\t'),
                Some('\\') => o.push('\\'),
                _ => {
                    return Err(SceneError::Parse {
                        line,
                        field: "escaped_value".into(),
                        reason: "invalid escape".into(),
                        path: None,
                    });
                }
            }
        }
    }
    Ok(o)
}

#[derive(Debug, thiserror::Error)]
pub enum SceneError {
    #[error("scene I/O failed for {path}: {reason}")]
    Io { path: String, reason: String },
    #[error(
        "scene parse error{} at line {line}, field {field}: {reason}",
        .path.as_ref().map(|p| format!(" in {}", p.display())).unwrap_or_default()
    )]
    Parse {
        line: usize,
        field: String,
        reason: String,
        path: Option<PathBuf>,
    },
    #[error("missing scene field: {0}")]
    MissingField(String),
    #[error("unsupported scene version: {0}")]
    UnsupportedVersion(u32),
    #[error("duplicate entity: {}", .0 .0)]
    DuplicateEntity(SceneEntityId),
    #[error("missing parent entity: {}", .0 .0)]
    MissingParent(SceneEntityId),
    #[error("unknown entity {id} at line {line}")]
    UnknownEntity { line: usize, id: u64 },
    #[error("entity tree mismatch: {}", .0 .0)]
    TreeMismatch(SceneEntityId),
}
impl SceneError {
    fn with_path(mut self, path: &Path) -> Self {
        if let Self::Parse { path: slot, .. } = &mut self {
            *slot = Some(path.to_path_buf());
        }
        self
    }
}
impl From<std::io::Error> for SceneError {
    fn from(e: std::io::Error) -> Self {
        Self::Io {
            path: "<scene>".into(),
            reason: e.to_string(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn root(n: &str) -> PathBuf {
        std::env::temp_dir().join(format!("rustlua-scene-{n}-{}", std::process::id()))
    }
    #[test]
    fn round_trip() {
        let mut s = Scene::new("main");
        s.add_entity(SceneEntityId(1), "Root", None).unwrap();
        s.add_entity(SceneEntityId(2), "Player", Some(SceneEntityId(1)))
            .unwrap();
        s.entities
            .get_mut(&SceneEntityId(2))
            .unwrap()
            .components
            .insert("Transform".into(), "x=1,y=2".into());
        s.metadata.insert("author".into(), "ai".into());
        let p = root("round").join("main.scene");
        s.save(&p).unwrap();
        assert_eq!(Scene::load(&p).unwrap(), s);
        let _ = fs::remove_dir_all(root("round"));
    }
    #[test]
    fn rejects_unknown_record_with_location() {
        let e = Scene::from_text("scene_version=1\nname=x\nbad\n").unwrap_err();
        assert!(e.to_string().contains("line 3"));
    }
    #[test]
    fn rejects_unsupported_version() {
        assert!(matches!(
            Scene::from_text("scene_version=0\nname=x\n"),
            Err(SceneError::UnsupportedVersion(0))
        ));
        assert!(matches!(
            Scene::from_text("scene_version=1\nname=x\n"),
            Err(SceneError::UnsupportedVersion(1))
        ));
        assert!(matches!(
            Scene::from_text("scene_version=3\nname=x\n"),
            Err(SceneError::UnsupportedVersion(3))
        ));
    }

    /// 转义/反转义必须严格对称：字段里含分隔符、反斜杠、换行、多字节字符时，
    /// `to_text` → `from_text` 之后每个字段都要原样回来。
    ///
    /// 这条门补的是一个**真实存在的缺口**：`atomic_write_scene` 写完临时文件会
    /// `Scene::load` 一遍再替换正式文件（见 `rustlua-editor-core` 的 `document.rs`），
    /// 但那条校验本身没有专门的测试——`invalid_scene_does_not_modify_original_or_clear_dirty`
    /// 走的 `version=999` 在更早的 `validate()` 就被拒了，到不了那里。
    /// 与其造一个人工失配去"测"那道防线，不如把它的**前提**钉死：
    /// 只要序列化是自洽的，回读就不会失败。
    #[test]
    fn escape_roundtrip_preserves_separators_and_multibyte_text() {
        // 每个都是"如果转义写错就会把一行拆坏"的字符：
        // Tab 是本格式的分隔符，换行是记录分隔符，反斜杠是转义前缀本身。
        let nasty = "a\tb\nc\\d\u{000}\\t中文😀";
        let mut s = Scene::new("main");
        s.add_entity(SceneEntityId(1), nasty, None).unwrap();
        s.entities
            .get_mut(&SceneEntityId(1))
            .unwrap()
            .components
            .insert(nasty.to_owned(), nasty.to_owned());
        s.metadata.insert(nasty.to_owned(), nasty.to_owned());

        let text = s.to_text();
        let back = Scene::from_text(&text).expect("自己写出的文本必须自己能读回");
        assert_eq!(back, s, "round-trip 后场景必须逐字段相等");

        // 顺带确认没把分隔符原样写进文本（否则记录结构早就坏了，
        // 上面的相等断言只是碰巧成立）。
        let entity_line = text
            .lines()
            .find(|line| line.starts_with("entity\t1\t"))
            .expect("实体行必须存在");
        assert!(
            !entity_line.contains('\t') || entity_line.matches('\t').count() == 2,
            "一行里 Tab 只能作为字段分隔符出现（entity\t<id>\t<name>），             载荷里的 Tab 必须被转义成 \\t：{entity_line:?}"
        );
    }

    #[test]
    fn current_scene_roundtrip_is_not_marked_migrated() {
        let fresh = Scene::from_text(&format!(
            "scene_version={CURRENT_SCENE_VERSION}\nname=fresh\n"
        ))
        .unwrap();
        assert!(!fresh.metadata.contains_key("migrated_from"));
    }

    #[test]
    fn hidden_flag_cascades_to_descendants() {
        let mut s = Scene::new("main");
        s.add_entity(SceneEntityId(1), "Root", None).unwrap();
        s.add_entity(SceneEntityId(2), "Parent", Some(SceneEntityId(1)))
            .unwrap();
        s.add_entity(SceneEntityId(3), "Child", Some(SceneEntityId(2)))
            .unwrap();
        let key = |id: u64| format!("editor.hidden.{id}");
        assert!(!s.is_entity_hidden_with_ancestors(SceneEntityId(3)));
        s.metadata.insert(key(2), "true".into());
        // 父级隐藏：子级级联隐藏，父级自身隐藏，祖父不受影响。
        assert!(!s.is_entity_hidden_with_ancestors(SceneEntityId(1)));
        assert!(s.is_entity_hidden_with_ancestors(SceneEntityId(2)));
        assert!(s.is_entity_hidden_with_ancestors(SceneEntityId(3)));
        s.metadata.insert(key(2), "false".into());
        s.metadata.insert(key(3), "true".into());
        // 子级单独隐藏不影响父级。
        assert!(!s.is_entity_hidden_with_ancestors(SceneEntityId(2)));
        assert!(s.is_entity_hidden_with_ancestors(SceneEntityId(3)));
        s.metadata.insert(key(1), "true".into());
        assert!(s.is_entity_hidden_with_ancestors(SceneEntityId(3)));
    }

    /// 空载荷（标记组件）必须**不带尾随制表符**地写出来；读侧同时接受旧写法。
    ///
    /// 起因：`to_text` 过去对空载荷也补 `name\t`，于是任何带 `Persistent` 的工程文件每行
    /// 都带尾随空白——`git diff --check` 这类门会在作者没做错任何事时判红。M92-01 给
    /// 示例工程补标记组件演示时撞到的就是这个。
    #[test]
    fn empty_component_payload_roundtrips_without_trailing_whitespace() {
        let mut scene = Scene::new("marker");
        scene.add_entity(SceneEntityId(1), "Hud", None).unwrap();
        {
            let entity = scene.entities.get_mut(&SceneEntityId(1)).unwrap();
            entity.components.insert("Persistent".into(), String::new());
            entity.metadata.insert("note".into(), String::new());
        }

        let text = scene.to_text();
        assert!(
            !text.lines().any(|line| line.ends_with('\t')),
            "空载荷不得写尾随制表符：\n{text}"
        );
        assert!(
            text.lines().any(|line| line.ends_with("\tPersistent")),
            "标记组件应以行尾形式出现：\n{text}"
        );

        let restored = Scene::from_text(&text).expect("空载荷可往返");
        let entity = &restored.entities[&SceneEntityId(1)];
        assert_eq!(entity.components["Persistent"], "");
        assert_eq!(entity.metadata["note"], "");
        assert_eq!(restored.to_text(), text, "第二次序列化必须逐字节相同");

        // 旧写法（空载荷 + 尾随制表符）仍然能读：读侧放宽，写侧收紧。
        let legacy = "scene_version=2\nname=legacy\nentity\t1\tHud\ncomponent\t1\tPersistent\t\n";
        let parsed = Scene::from_text(legacy).expect("旧写法必须继续可读");
        assert_eq!(
            parsed.entities[&SceneEntityId(1)].components["Persistent"],
            ""
        );
    }

    #[test]
    fn persistent_component_cascades_to_descendants() {
        let mut s = Scene::new("main");
        s.add_entity(SceneEntityId(1), "Root", None).unwrap();
        s.add_entity(SceneEntityId(2), "Parent", Some(SceneEntityId(1)))
            .unwrap();
        s.add_entity(SceneEntityId(3), "Child", Some(SceneEntityId(2)))
            .unwrap();
        assert!(!s.is_entity_persistent_with_ancestors(SceneEntityId(3)));
        s.entities
            .get_mut(&SceneEntityId(2))
            .unwrap()
            .components
            .insert(PERSISTENT_COMPONENT.into(), String::new());
        // 父级挂组件：父级与整棵子树都是持久实体，祖父不受影响。
        assert!(!s.is_entity_persistent_with_ancestors(SceneEntityId(1)));
        assert!(s.is_entity_persistent_with_ancestors(SceneEntityId(2)));
        assert!(s.is_entity_persistent_with_ancestors(SceneEntityId(3)));
        // 子级单独挂组件不影响父级。
        s.entities
            .get_mut(&SceneEntityId(2))
            .unwrap()
            .components
            .remove(PERSISTENT_COMPONENT);
        s.entities
            .get_mut(&SceneEntityId(3))
            .unwrap()
            .components
            .insert(PERSISTENT_COMPONENT.into(), String::new());
        assert!(!s.is_entity_persistent_with_ancestors(SceneEntityId(2)));
        assert!(s.is_entity_persistent_with_ancestors(SceneEntityId(3)));
    }

    #[test]
    fn version_2_scene_roundtrips_with_3d_components() {
        let text = "scene_version=2\nname=3d\n\
             entity\t1\tCamera\t\n\
             component\t1\tTransform\tposition=0,0,5;rotation=0,0,0,1;scale=1,1,1\n\
             component\t1\tCamera\tprojection=perspective;position=0,0,5;target=0,0,0;fov=60;near=0.1;far=100\n\
             entity\t2\tMesh\t\n\
             component\t2\tMeshRenderer\tmesh=assets/models/cube.glb\n";
        let scene = Scene::from_text(text).unwrap();
        assert_eq!(scene.version, 2);
        assert_eq!(
            scene.entities[&SceneEntityId(1)].components["Transform"],
            "position=0,0,5;rotation=0,0,0,1;scale=1,1,1"
        );
        assert_eq!(
            scene.entities[&SceneEntityId(1)].components["Camera"],
            "projection=perspective;position=0,0,5;target=0,0,0;fov=60;near=0.1;far=100"
        );
        assert_eq!(
            scene.entities[&SceneEntityId(2)].components["MeshRenderer"],
            "mesh=assets/models/cube.glb"
        );
        let p = root("v2").join("3d.scene");
        scene.save(&p).unwrap();
        assert_eq!(Scene::load(&p).unwrap(), scene);
        let _ = fs::remove_dir_all(root("v2"));
    }
    #[test]
    fn resources_entry_is_explicit() {
        let mut s = Scene::new("x");
        s.add_entity(SceneEntityId(1), "x", None).unwrap();
        let id = AssetId::from_seed("a");
        s.entities
            .get_mut(&SceneEntityId(1))
            .unwrap()
            .resources
            .insert("texture".into(), id);
        let text = s.to_text();
        assert!(text.contains("resource\t1\ttexture\t"));
        assert_eq!(Scene::from_text(&text).unwrap(), s);
    }
}
