//! M92-01 阶段 2 的结构门：**运行帧不得解析组件字符串**。
//!
//! `docs/54 §4.4` 与 M92-01 的约定是"装载期把 `.scene` 编译成 typed 值，运行帧只消费
//! 已装配组件"。这条约定最容易被无声破坏——有人在提取路径里补一句
//! `SpriteComponent::from_component_str(...)` 就能跑，测试也照样绿（性能与语义都退化，
//! 但没有任何断言会红）。所以把它做成源码级门：`host/runtime_scene/**` 里
//! `from_component_str` 的出现次数必须为 0。
//!
//! 唯一豁免是 `environment.rs` 的**装载期**回退：宽容编译会把非法 `Environment` 从
//! typed 快照里丢掉，此时只有源串还留着作者原文，报告必须看得见"写错了"（行为回归见
//! `runtime_scene::environment::tests`）。豁免按"文件 + 次数上限"登记，新增豁免要在这里
//! 写明理由——这正是本门存在的意义。

use std::path::{Path, PathBuf};

/// 豁免表：`(相对 runtime_scene 的文件名, 允许出现次数, 理由)`。
const EXEMPTIONS: &[(&str, usize, &str)] = &[(
    "environment.rs",
    1,
    "装载期回退：宽容编译丢掉非法 Environment 后按源串给报告（不是逐帧路径）",
)];

fn runtime_scene_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("src")
        .join("host")
        .join("runtime_scene")
}

/// 统计一个文件里**非注释行**出现的 `from_component_str` 次数。
///
/// 注释行不算：文档里写"这里不解析字符串"不该把门顶红；反过来，把代码藏进注释也
/// 不算通过（注释不产生行为）。
fn parsing_sites(source: &str) -> usize {
    source
        .lines()
        .filter(|line| !line.trim_start().starts_with("//"))
        .filter(|line| line.contains("from_component_str"))
        .count()
}

fn collect_rust_files(directory: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(directory) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            // `tests/` 与被 `#[cfg(test)]` 引入的子模块不在运行帧里；测试要造坏载荷，
            // 本来就会调解析器。
            if path.file_name().is_some_and(|name| name == "tests") {
                continue;
            }
            collect_rust_files(&path, out);
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            out.push(path);
        }
    }
}

#[test]
fn frame_extraction_never_parses_component_strings() {
    let root = runtime_scene_root();
    assert!(root.is_dir(), "找不到 {:?}（本门按源码目录定位）", root);

    let mut files = Vec::new();
    collect_rust_files(&root, &mut files);
    assert!(
        files.len() >= 15,
        "只扫到 {} 个文件，目录结构可能变了；门的覆盖面必须先自证",
        files.len()
    );
    // 覆盖自证要落在真正跑帧的那个文件上：目录少扫几个模块时，这条会先红。
    assert!(
        files
            .iter()
            .any(|path| path.file_name().is_some_and(|name| name == "frame_data.rs")),
        "扫描面里没有 frame_data.rs：运行帧提取文件都没进门的射程"
    );

    let mut violations = Vec::new();
    for path in &files {
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or_default();
        let allowed = EXEMPTIONS
            .iter()
            .find(|(exempt, _, _)| *exempt == name)
            .map_or(0, |(_, limit, _)| *limit);
        let source = std::fs::read_to_string(path).expect("读取运行帧源码");
        let sites = parsing_sites(&source);
        if sites > allowed {
            violations.push(format!(
                "{name}: {sites} 处（允许 {allowed}）—— 运行帧不得解析组件字符串，\
                 应在装载边界编译成 typed 值"
            ));
        }
    }
    assert!(
        violations.is_empty(),
        "运行帧字符串解析门判红：\n{}\n\
         若确实是装载期的一次性解析，请在本文件的 EXEMPTIONS 里登记文件、次数与理由。",
        violations.join("\n")
    );
}

/// 门的反面对照：把豁免拿掉就会红——证明这条断言**测的是内容**，不是路径存在。
#[test]
fn the_gate_would_catch_a_planted_parse_site() {
    let planted = "fn extract() {\n    let value = SpriteComponent::from_component_str(raw);\n}\n";
    assert_eq!(parsing_sites(planted), 1);

    let commented = "// 这里不调用 SpriteComponent::from_component_str\nfn extract() {}\n";
    assert_eq!(parsing_sites(commented), 0, "注释不算解析点");

    // 现有豁免也确实被用掉了：`environment.rs` 恰好一处。
    let environment = std::fs::read_to_string(runtime_scene_root().join("environment.rs"))
        .expect("environment.rs");
    assert_eq!(
        parsing_sites(&environment),
        1,
        "豁免额度与实际不符：要么回退档被删了（应删豁免），要么多了一处解析（应扩门）"
    );
}
