# 新插件检查清单

- [ ] 插件 id 以 `community.` 开头，manifest 的 `version`/`revision`/`api_version` 与
      `plugins/registry/catalog.json` 一致。
- [ ] 只读插件只声明 `ProjectRead`；写项目只提交 `FileProposal`（`ProjectSuggest` 或
      `ProjectWrite`），并且 `PathScope` 尽可能窄。
- [ ] 回调里没有 `std::fs` 直写、没有 `&mut EditorApp`、没有网络调用（除非显式声明
      `Network` 并在文档里说明）。
- [ ] 面板/命令/检查器/诊断窗口的回调都挂了声明（未声明的回调会在加载期被拒绝）。
- [ ] 插件 id/命令 id/扩展点名/锁资源不与已加载插件冲突。
- [ ] `cargo test -p rustlua-plugin-community --tests` 通过。
- [ ] `node scripts/verify/check-plugin-registry.mjs --bless` 后
      `node scripts/verify/check-plugin-registry.mjs` 通过。
- [ ] README 写明用途、许可证、素材来源与权限理由。
- [ ] 若插件有废弃计划，用 `Deprecation { message, remove_after_engine }` 声明窗口。
