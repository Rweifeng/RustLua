//! M92-08：社区插件包的契约门。
//!
//! 这些测试只用**公开契约**（`rustlua-editor-api`）与仓库里的 `plugins/registry` 文件：
//! 第三方插件能不能加载、只读工具能不能跑、目录摘要/签名与源码是否一致，都在这里判。

use std::path::{Path, PathBuf};

use rustlua_editor_api::{
    Digest, EditorPlugin, FileProposal, HostSnapshot, Permission, PluginAction, PluginHost,
    PluginManifest, PluginRegistry, PluginSignature, ProposalKind, TrustPolicy, TrustRequest,
    TrustStore, Version, digest_package, read_scope_file, validate_proposal,
};

fn package_root() -> &'static Path {
    rustlua_plugin_community::package_root()
}

fn registry_dir() -> PathBuf {
    package_root()
        .parent()
        .expect("plugins/community 的父目录是 plugins/")
        .join("registry")
}

fn trust_store() -> TrustStore {
    let mut store = TrustStore::empty();
    for name in ["trust.json", "blacklist.json"] {
        let path = registry_dir().join(name);
        let text = std::fs::read_to_string(&path)
            .unwrap_or_else(|error| panic!("读不到 {}: {error}", path.display()));
        let parsed = TrustStore::from_json(&text)
            .unwrap_or_else(|error| panic!("{} 不是合法信任库: {error}", path.display()));
        store.merge(parsed);
    }
    store
}

fn package_digest() -> Digest {
    digest_package(package_root()).expect("插件包目录可读")
}

fn temp_project(tag: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "rustlua-community-plugin-{tag}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("data")).unwrap();
    root
}

struct DemoHost {
    snapshot: HostSnapshot,
    actions: Vec<PluginAction>,
    manifest: PluginManifest,
    root: PathBuf,
}

impl DemoHost {
    fn new(manifest: PluginManifest, root: PathBuf) -> Self {
        Self {
            snapshot: HostSnapshot::default(),
            actions: Vec::new(),
            manifest,
            root,
        }
    }
}

impl PluginHost for DemoHost {
    fn snapshot(&self) -> &HostSnapshot {
        &self.snapshot
    }

    fn submit(&mut self, action: PluginAction) {
        self.actions.push(action);
    }

    fn read_project_file(&self, path: &str) -> Result<String, String> {
        read_scope_file(&self.root, &self.manifest, path).map_err(|error| error.to_string())
    }
}

fn trusted_registry() -> PluginRegistry {
    PluginRegistry::default()
        .with_trust_store(trust_store())
        .with_trust_policy(TrustPolicy::RequireTrusted)
}

#[test]
fn community_plugins_load_as_external_packages_and_the_readonly_tool_runs() {
    let root = temp_project("run");
    std::fs::write(root.join("data/items.lua"), "return {}\n").unwrap();
    let digest = package_digest();

    let mut registry = trusted_registry();
    for plugin in rustlua_plugin_community::plugins() {
        registry
            .register_external(plugin, digest)
            .expect("社区插件通过信任库");
    }
    registry
        .load("community.readonly_tool")
        .expect("只读工具加载");
    registry
        .load("community.importer_demo")
        .expect("导入器声明加载");

    assert_eq!(registry.tools().len(), 1);
    assert_eq!(registry.tools()[0].0, "community.readonly_tool");
    assert_eq!(registry.panels().len(), 1);
    assert_eq!(registry.diagnostics_windows().len(), 1);
    assert_eq!(
        registry.asset_importers()[0].1.extensions,
        ["rldemo".to_owned()]
    );

    let manifest = registry
        .manifest_of("community.readonly_tool")
        .expect("manifest")
        .clone();
    let mut host = DemoHost::new(manifest, root.clone());
    registry
        .run_command("community.readonly_tool.inspect", &mut host)
        .expect("只读命令执行");
    let status = host
        .actions
        .iter()
        .find_map(|action| match action {
            PluginAction::SetStatus(status) => Some(status.clone()),
            _ => None,
        })
        .expect("命令应写状态栏");
    assert!(status.contains("读取 data/items.lua 成功"), "{status}");
    assert!(status.contains("10 字节"), "{status}");

    let snapshot = registry.capability_snapshot();
    let entry = snapshot.plugin("community.readonly_tool").unwrap();
    assert_eq!(entry.origin, "external");
    assert_eq!(entry.permissions, ["project-read"]);
    assert_eq!(entry.file_scopes, ["data/**"]);
    assert_eq!(entry.tools, ["community.readonly_tool.inspect"]);

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn catalog_digests_and_signatures_match_the_checked_in_sources() {
    let catalog_text = std::fs::read_to_string(registry_dir().join("catalog.json"))
        .expect("catalog.json 必须存在（用 check-plugin-registry.mjs --bless 生成）");
    let catalog: serde_json::Value = serde_json::from_str(&catalog_text).unwrap();
    let entries = catalog["plugins"].as_array().expect("plugins 数组");
    assert_eq!(entries.len(), rustlua_plugin_community::PLUGIN_IDS.len());

    let trust = trust_store();
    let digest = package_digest();
    let plugins = rustlua_plugin_community::plugins();
    let mut ids = Vec::new();
    for entry in entries {
        let id = entry["id"].as_str().unwrap();
        ids.push(id.to_owned());
        let manifest = plugins
            .iter()
            .map(|plugin| plugin.manifest())
            .find(|manifest| manifest.id == id)
            .unwrap_or_else(|| panic!("catalog 里的 {id} 没有对应插件实现"));
        let version = Version::parse(entry["version"].as_str().unwrap()).unwrap();
        let abi_version = u32::try_from(entry["abi_version"].as_u64().unwrap()).unwrap();
        let revision = u32::try_from(entry["revision"].as_u64().unwrap()).unwrap();
        assert_eq!(
            manifest.version,
            version.to_string(),
            "{id}: catalog 版本过期"
        );
        assert_eq!(manifest.revision, revision, "{id}: catalog 修订号过期");
        assert_eq!(manifest.api_version, abi_version, "{id}: catalog ABI 过期");
        let recorded: Digest = entry["digest"].as_str().unwrap().parse().unwrap();
        assert_eq!(
            recorded, digest,
            "catalog 摘要与当前插件源码不一致：改动插件后跑 `node scripts/verify/check-plugin-registry.mjs --bless`"
        );
        let signature_value = entry["signature"]["value"].as_str().unwrap();
        let signature = PluginSignature {
            key_id: entry["signature"]["key_id"].as_str().unwrap().to_owned(),
            value: signature_value.to_owned(),
        };
        let request = TrustRequest {
            id,
            version,
            abi_version,
            revision,
            digest: Some(recorded),
            signature: Some(&signature),
        };
        let verdict = trust
            .verify(&request, TrustPolicy::RequireTrusted)
            .unwrap_or_else(|error| panic!("插件 {id} 的 catalog 签名不通过: {error}"));
        assert!(verdict.signed && verdict.trusted, "插件 {id} 未被信任");
        assert_eq!(entry["license"], "MIT OR Apache-2.0");
    }
    ids.sort();
    let mut expected = rustlua_plugin_community::PLUGIN_IDS.to_vec();
    expected.sort();
    assert_eq!(ids, expected);
}

#[test]
fn a_tampered_package_digest_is_refused() {
    let mut registry = trusted_registry();
    let error = registry
        .register_external(
            Box::new(rustlua_plugin_community::ReadOnlyToolPlugin),
            Digest::of(b"tampered-package"),
        )
        .expect_err("白名单里没有这个摘要");
    assert!(
        matches!(error, rustlua_editor_api::PluginError::Trust { .. }),
        "{error}"
    );
}

#[test]
fn the_readonly_example_cannot_propose_writes() {
    let manifest = rustlua_plugin_community::ReadOnlyToolPlugin.manifest();
    assert!(!manifest.permissions.contains(&Permission::ProjectWrite));
    let error = validate_proposal(
        &manifest,
        &FileProposal::new(
            ProposalKind::Create,
            "data/generated.lua",
            "return 1\n",
            "示例",
        ),
    )
    .expect_err("没有写权限");
    assert!(
        matches!(
            error,
            rustlua_editor_api::ProposalError::PermissionDenied { .. }
        ),
        "{error}"
    );
}

#[test]
fn every_community_plugin_uses_the_current_abi() {
    for plugin in rustlua_plugin_community::plugins() {
        let manifest = plugin.manifest();
        assert!(
            manifest.id.starts_with("community."),
            "社区插件 id 应有 community. 前缀：{}",
            manifest.id
        );
        assert_eq!(manifest.api_version, rustlua_editor_api::PLUGIN_ABI_VERSION);
        assert!(!manifest.version.is_empty());
    }
}
