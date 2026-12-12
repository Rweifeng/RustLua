//! Lua API 文档示例的**可执行性交叉门**（M92-03 阶段 5）。
//!
//! 两件事，缺一不可：
//! 1. 每个 `- 示例：` 下的 Lua 代码块必须能被 Lua 5.4 解析（示例先得是合法代码）；
//! 2. 示例里对**运行期模块表**的调用（`camera.get(...)` 这种）必须真的存在于快照基线里
//!    ——文档写了一个已经删掉/改名的函数，语法门抓不到，这里会红。
//!
//! 只检查文档里的示例，不执行它们：示例会依赖场景/实体，执行属于演示工程的门。

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

const SURFACE: &str =
    include_str!("../../rustlua-scripting/src/api_surface_snapshot/lua_api_surface.json");

fn surface_modules() -> BTreeMap<String, BTreeSet<String>> {
    let value: serde_json::Value = serde_json::from_str(SURFACE).expect("API 面基线 JSON 解析失败");
    let mut modules = BTreeMap::new();
    for table in value["tables"].as_array().expect("tables 应为数组") {
        let name = table["name"].as_str().expect("模块名");
        let funcs = table["funcs"]
            .as_array()
            .expect("funcs 应为数组")
            .iter()
            .filter_map(|func| func.as_str().map(str::to_owned))
            .collect();
        modules.insert(name.to_owned(), funcs);
    }
    modules
}

/// 收集一份文档里的示例代码块（`- 示例：` 之后、下一个 `- 字段：` 或下一节之前）。
fn examples_in(markdown: &str) -> Vec<String> {
    let mut snippets = Vec::new();
    let mut in_example = false;
    let mut in_fence = false;
    let mut buffer = String::new();
    for line in markdown.lines() {
        if line.starts_with("## ") {
            in_example = false;
            in_fence = false;
            buffer.clear();
            continue;
        }
        if line.trim_start().starts_with("- 示例：") {
            // 两种写法都要收：同一行的行内代码（`animation.pause(hero)`），以及下一行的围栏块。
            let rest = line.trim_start().trim_start_matches("- 示例：").trim();
            let mut cursor = 0;
            while let Some(open) = rest[cursor..].find('`') {
                let start = cursor + open + 1;
                let Some(close) = rest[start..].find('`') else {
                    break;
                };
                let snippet = rest[start..start + close].trim();
                if !snippet.is_empty() {
                    snippets.push(snippet.to_owned());
                }
                cursor = start + close + 1;
            }
            in_example = true;
            continue;
        }
        if !in_example {
            continue;
        }
        if line.trim_start().starts_with("```") {
            if in_fence {
                if !buffer.trim().is_empty() {
                    snippets.push(buffer.clone());
                }
                buffer.clear();
                in_fence = false;
            } else {
                in_fence = true;
            }
            continue;
        }
        if in_fence {
            buffer.push_str(line);
            buffer.push('\n');
        } else if line.trim_start().starts_with("- ") {
            // 下一个字段（参数/返回/失败/绑定）——示例到此结束。
            in_example = false;
        }
    }
    snippets
}

fn is_ident_start(byte: u8) -> bool {
    byte.is_ascii_alphabetic() || byte == b'_'
}

fn is_ident(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

/// 找出 `模块.函数(` 形状的调用，返回 `模块.函数` 文本（只认快照里的模块名）。
fn api_calls(code: &str, modules: &BTreeMap<String, BTreeSet<String>>) -> Vec<String> {
    let bytes = code.as_bytes();
    let mut calls = Vec::new();
    let mut index = 0;
    while index < bytes.len() {
        if !is_ident_start(bytes[index]) {
            index += 1;
            continue;
        }
        let start = index;
        while index < bytes.len() && is_ident(bytes[index]) {
            index += 1;
        }
        let module = &code[start..index];
        if !modules.contains_key(module) {
            continue;
        }
        let mut cursor = index;
        while cursor < bytes.len() && bytes[cursor].is_ascii_whitespace() {
            cursor += 1;
        }
        if cursor >= bytes.len() || bytes[cursor] != b'.' {
            continue;
        }
        cursor += 1;
        while cursor < bytes.len() && bytes[cursor].is_ascii_whitespace() {
            cursor += 1;
        }
        if cursor >= bytes.len() || !is_ident_start(bytes[cursor]) {
            continue;
        }
        let func_start = cursor;
        while cursor < bytes.len() && is_ident(bytes[cursor]) {
            cursor += 1;
        }
        let func = &code[func_start..cursor];
        // 只有真正调用（后面跟 `(`）才算；`transform.x` 这类字段访问不在此列。
        let mut after = cursor;
        while after < bytes.len() && bytes[after].is_ascii_whitespace() {
            after += 1;
        }
        if after < bytes.len() && bytes[after] == b'(' {
            calls.push(format!("{module}.{func}"));
        }
    }
    calls
}

fn doc_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("src/lua_api/doc")
}

/// 示例块必须能解析，且只调用快照里真实存在的 API。
#[test]
fn documented_examples_parse_and_only_call_real_apis() {
    let modules = surface_modules();
    let lua = mlua::Lua::new();
    let mut snippets = 0;
    let mut issues = Vec::new();
    let mut files: Vec<PathBuf> = std::fs::read_dir(doc_dir())
        .expect("读 doc 目录")
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "md"))
        .collect();
    files.sort();

    for path in files {
        let name = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .to_string();
        let markdown = std::fs::read_to_string(&path).expect("读文档");
        for snippet in examples_in(&markdown) {
            snippets += 1;
            // 行内反引号里也可能只是**参数写法**（`x=12, y=3`）：没有调用括号、只是赋值/枚举，
            // 不算可执行示例，跳过语法检查（调用名仍会扫）。
            if !snippet.contains('(')
                && snippet.contains('=')
                && !snippet.contains("local")
                && !snippet.contains("if")
                && !snippet.contains("return")
            {
                continue;
            }
            // `then ... end` 这类**伪代码片段**（省略号占位）不做语法解析，但仍检查调用名；
            // 真正可执行的行内示例/围栏块必须能过 Lua 5.4 解析。
            if snippet.contains("...") {
                for call in api_calls(&snippet, &modules) {
                    let (module, func) = call.split_once('.').expect("模块.函数");
                    if !modules
                        .get(module)
                        .is_some_and(|funcs| funcs.contains(func))
                    {
                        issues.push(format!("{name}: 示例调用了不存在的 API `{call}`"));
                    }
                }
                continue;
            }
            if let Err(error) = lua.load(&snippet).into_function() {
                issues.push(format!("{name}: 示例不是合法 Lua：{error}"));
                continue;
            }
            for call in api_calls(&snippet, &modules) {
                let (module, func) = call.split_once('.').expect("模块.函数");
                if !modules
                    .get(module)
                    .is_some_and(|funcs| funcs.contains(func))
                {
                    issues.push(format!("{name}: 示例调用了不存在的 API `{call}`"));
                }
            }
        }
    }

    assert!(
        snippets >= 100,
        "文档示例只剩 {snippets} 段（行内 + 围栏）？生成器/人工说明被清空了？"
    );
    assert!(
        issues.is_empty(),
        "示例与 API 面不一致（{} 条）：\n  - {}",
        issues.len(),
        issues.join("\n  - ")
    );
}

/// 反向自检：扫描器必须真能认出 `模块.函数(`，且不把字段访问当调用。
#[test]
fn api_call_scanner_distinguishes_calls_from_field_access() {
    let modules = BTreeMap::from([("camera".to_owned(), BTreeSet::from(["get".to_owned()]))]);
    assert_eq!(api_calls("camera.get(1)", &modules), vec!["camera.get"]);
    assert_eq!(
        api_calls("local t = camera.get(1).x", &modules),
        vec!["camera.get"]
    );
    assert!(
        api_calls("local t = camera.x", &modules).is_empty(),
        "字段访问不是调用"
    );
    assert!(
        api_calls("local camera = { get = 1 }", &modules).is_empty(),
        "局部变量遮蔽不该被当成 API 调用"
    );
}
