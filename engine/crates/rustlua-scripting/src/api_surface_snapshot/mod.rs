//! Lua API 面的**快照门**（WP11 阶段 0）。
//!
//! 事实源是运行期：探针 `crate::script::LUA_API_PROBE` 遍历 `_G` 导出「模块表 → 函数名」，
//! 与提交进仓库的基线 `lua_api_surface.json` 逐项比对。
//!
//! 它钉住的漂移是 `register_api` 的固有风险——同名函数注册两次、后者静默覆盖，或搬运时漏掉一整个
//! 模块表。这类问题**画面与样例都可能照跑**（docs/37 记录过 `input.action` 被注册两次、
//! 旧的那份成为死代码且语义变更无迁移，直到 M22 批 1 才修）。人眼 diff 12k 行抓不住，
//! 只能靠快照。
//!
//! 基线由 `cargo run -p engine --example dump_lua_api -- --write` 重生成。
//! 拆分 WP11 期间这条门必须始终绿；**只有有意增删 Lua API 时**才更新基线（等价于一次 API review）。

use std::collections::BTreeMap;

use crate::script::LUA_API_PROBE;

/// 基线随源码提交（不放 `baselines/`——那个目录整体被 `.gitignore` 排除，
/// CI 拿不到文件，门就不成其为门）。
///
/// M81：基线按**本次构建的维度**选择——全量构建（默认 `3d`）对全量面，
/// `--no-default-features` 的 2D 构建对 2D 面。两份基线都由 `dump_lua_api` 在对应
/// 维度下 `--write` 生成，写回路径同样按构建维度选择，因此"基线与构建维度错位"
/// 在工具链上不可表达。
#[cfg(feature = "3d")]
const BASELINE: &str = include_str!("lua_api_surface.json");
#[cfg(not(feature = "3d"))]
const BASELINE: &str = include_str!("lua_api_surface_2d.json");

/// 探针输出 → `模块名 → 排序后的函数名列表`。
fn surface_tables(value: &serde_json::Value) -> BTreeMap<String, Vec<String>> {
    let mut tables = BTreeMap::new();
    for table in value["tables"].as_array().expect("tables 应为数组") {
        let name = table["name"].as_str().expect("模块名").to_owned();
        let mut funcs: Vec<String> = table["funcs"]
            .as_array()
            .expect("funcs 应为数组")
            .iter()
            .map(|func| func.as_str().expect("函数名").to_owned())
            .collect();
        funcs.sort();
        tables.insert(name, funcs);
    }
    tables
}

#[test]
fn lua_api_surface_matches_baseline() {
    // 相机那批表由组合根装（`engine::host::script_packs`）；本 crate 的测试用等价的
    // `tests::runtime_with_camera` 接线。基线里含 `camera`/`camera2d`/`camera3d`，
    // 少接一处，这里就会报"整块消失"——这正是这条门该拦住的那种漏装。
    let runtime = crate::script::tests::runtime_with_camera().0;
    let current = surface_tables(
        &runtime
            .eval_json(LUA_API_PROBE)
            .expect("导出运行时 API 面失败"),
    );
    let baseline = surface_tables(
        &serde_json::from_str::<serde_json::Value>(BASELINE).expect("基线 JSON 解析失败"),
    );

    let mut issues: Vec<String> = Vec::new();
    for (name, funcs) in &baseline {
        match current.get(name) {
            None => issues.push(format!(
                "模块表 `{name}` 整块消失（基线 {count} 个函数）",
                count = funcs.len()
            )),
            Some(now) => {
                for func in funcs.iter().filter(|func| !now.contains(func)) {
                    issues.push(format!("`{name}.{func}` 不再注册"));
                }
                for func in now.iter().filter(|func| !funcs.contains(func)) {
                    issues.push(format!("`{name}.{func}` 是基线里没有的新增"));
                }
            }
        }
    }
    for name in current.keys().filter(|name| !baseline.contains_key(*name)) {
        issues.push(format!("多出模块表 `{name}`"));
    }

    let current_total: usize = current.values().map(Vec::len).sum();
    let baseline_total: usize = baseline.values().map(Vec::len).sum();
    assert!(
        issues.is_empty(),
        "Lua API 面与基线不一致（基线 {baseline_total} 个函数 / 当前 {current_total} 个）：\n  - {}\n\
         拆分与搬运不得改变 API 面；确属有意增删时跑\ncargo run -p engine --example dump_lua_api -- --write\
         （2D 基线：同命令加 --no-default-features）并说明理由",
        issues.join("\n  - ")
    );
    assert_eq!(
        current.len(),
        baseline.len(),
        "模块表数量变了（基线 {}，当前 {}）",
        baseline.len(),
        current.len()
    );
}

/// L3 行为契约的**桌面侧**基线（与 `crates/engine/examples/run_lua_contract.rs` 同一份 Lua）。
const CONTRACT: &str = include_str!("lua_api_contract.lua");
const CONTRACT_TRANSCRIPT: &str = include_str!("lua_api_contract_transcript.txt");

/// 契约在活体桌面上跑出来的 transcript 必须等于提交进仓库的那份。
///
/// 为什么名字门不够：`lua_api_surface_matches_baseline` 只保证**注册层**两边同名同形，
/// 而 web 的 57 个补丁覆盖点改的是**行为**（`clock.now()` 少三个字段就是实测的一例），
/// 名字对拍一个字都抓不到。这份 transcript 把"两侧理应相同"的语义钉成文本，
/// web 侧（`node scripts/verify/wechat-minigame-harness.js <发布目录> --check-api-contract`）
/// 对的是**同一份基线**，所以 PC↔Web 的等价是传递性的，不需要另写一套"web 期望值"。
#[test]
fn lua_api_contract_matches_transcript() {
    // 相机那批表由组合根装（`engine::host::script_packs`）；本 crate 的测试用等价的
    // `tests::runtime_with_camera` 接线。基线里含 `camera`/`camera2d`/`camera3d`，
    // 少接一处，这里就会报"整块消失"——这正是这条门该拦住的那种漏装。
    let runtime = crate::script::tests::runtime_with_camera().0;
    runtime
        .lua()
        .load(CONTRACT)
        .set_name("lua_api_contract.lua")
        .exec()
        .expect("契约用例加载失败");
    let value = runtime.eval_json("__contract_run()").expect("契约执行失败");
    let current = value.as_str().expect("契约应返回字符串").trim_end();
    let baseline = CONTRACT_TRANSCRIPT.trim_end();
    if current == baseline {
        return;
    }
    // 逐行报差异：一行一条用例，行号即用例位置，改完能直接定位是哪条语义变了。
    let mut issues = Vec::new();
    let mut current_lines = current.lines();
    let mut baseline_lines = baseline.lines();
    for index in 1.. {
        match (current_lines.next(), baseline_lines.next()) {
            (None, None) => break,
            (lhs, rhs) => {
                if lhs != rhs {
                    issues.push(format!(
                        "L{index} 基线 {:?} / 当前 {:?}",
                        rhs.unwrap_or("<行数少>"),
                        lhs.unwrap_or("<行数多>")
                    ));
                }
            }
        }
    }
    panic!(
        "L3 行为契约与基线 transcript 不一致（重生成：cargo test -p rustlua-scripting 之后跑 \
         cargo run -q -p engine --example run_lua_contract -- --write）：\n{}",
        issues.join("\n")
    );
}
/// M92-03 阶段 1：每条 API 都必须有稳定性分级，且分级标注与快照**同名同集合**。
///
/// 口径：
/// - `modules` 必须覆盖当前维度基线里的每个模块表（函数级缺省继承模块）；
/// - `functions` 只能写与模块不同的例外，键必须是运行期真实存在的 `模块.函数`；
/// - `deprecated` 必须给 `remove_in`（`0.2` 这种版本形态），并且
///   `replacement` 与 `no_replacement_reason` 至少有一个（"为什么没有替代"也要写清）。
///
/// 2D 构建的基线是子集，所以这里只要求"覆盖当前基线"，不禁止多出来的模块声明
/// （分级表是跨维度的全集）。
#[test]
fn lua_api_meta_declares_a_status_for_every_api() {
    let meta: serde_json::Value =
        serde_json::from_str(include_str!("lua_api_meta.json")).expect("分级表 JSON 解析失败");
    let baseline = surface_tables(
        &serde_json::from_str::<serde_json::Value>(BASELINE).expect("基线 JSON 解析失败"),
    );
    let statuses = ["stable", "supported", "experimental", "deprecated"];
    let mut issues: Vec<String> = Vec::new();

    let modules = meta["modules"].as_object().expect("`modules` 应为对象");
    let classes = meta["classes"].as_object().cloned().unwrap_or_default();
    let lua_types = [
        "any", "boolean", "integer", "number", "string", "table", "fun(...)",
    ];
    let referenced_classes: std::collections::BTreeSet<String> = meta["functions"]
        .as_object()
        .map(|functions| {
            functions
                .values()
                .filter_map(|entry| entry["returns"].as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default();
    for name in baseline.keys() {
        if !modules.contains_key(name) {
            issues.push(format!("模块 `{name}` 没有稳定性声明"));
        }
    }
    let is_version = |text: &str| {
        let parts: Vec<&str> = text.split('.').collect();
        parts.len() >= 2
            && parts
                .iter()
                .all(|part| !part.is_empty() && part.chars().all(|ch| ch.is_ascii_digit()))
    };
    let check_entry = |where_: &str, entry: &serde_json::Value, issues: &mut Vec<String>| {
        // 函数级条目可以只写 `returns`（status 缺省继承模块）；写了就必须合法。
        let status = entry["status"].as_str().unwrap_or("");
        if entry["status"].is_string() && !statuses.contains(&status) {
            issues.push(format!(
                "{where_}：status={status:?} 不是 {statuses:?} 之一"
            ));
        }
        if status == "deprecated" {
            let remove_in = entry["remove_in"].as_str().unwrap_or("");
            if !is_version(remove_in) {
                issues.push(format!(
                    "{where_}：deprecated 的 remove_in={remove_in:?} 不是 `0.2` 这种版本形态"
                ));
            }
            let has_replacement = entry["replacement"]
                .as_str()
                .is_some_and(|text| !text.trim().is_empty());
            let has_reason = entry["no_replacement_reason"]
                .as_str()
                .is_some_and(|text| !text.trim().is_empty());
            if !has_replacement && !has_reason {
                issues.push(format!(
                    "{where_}：deprecated 必须给 replacement 或 no_replacement_reason"
                ));
            }
        }
    };
    for (name, entry) in modules {
        // 2D 维度下多出来的模块声明是合法的（分级表跨维度），只校验形状。
        check_entry(&format!("模块 {name}"), entry, &mut issues);
    }
    for (key, entry) in meta["functions"]
        .as_object()
        .map(|map| map.iter().collect::<Vec<_>>())
        .unwrap_or_default()
    {
        let (module, func) = key
            .split_once('.')
            .map_or((key.as_str(), ""), |(module, func)| (module, func));
        match baseline.get(module) {
            None => issues.push(format!("函数级例外 `{key}` 指向不存在的模块 `{module}`")),
            Some(funcs) if !funcs.iter().any(|candidate| candidate == func) => {
                issues.push(format!("函数级例外 `{key}` 指向不存在的函数"));
            }
            _ => {}
        }
        if let Some(returns) = entry["returns"].as_str()
            && !classes.contains_key(returns)
        {
            issues.push(format!(
                "函数级例外 `{key}` 的 returns=`{returns}` 没有对应的 classes 定义"
            ));
        }
        check_entry(&format!("函数 {key}"), entry, &mut issues);
    }
    for (name, entry) in classes {
        let fields = entry["fields"].as_object();
        match fields {
            Some(fields) if !fields.is_empty() => {
                for (field, ty) in fields {
                    let ty = ty.as_str().unwrap_or("");
                    if !lua_types.contains(&ty) {
                        issues.push(format!(
                            "class {name}.{field}：类型 {ty:?} 不在 {lua_types:?} 里"
                        ));
                    }
                }
            }
            _ => issues.push(format!("class `{name}` 的 fields 必须是非空对象")),
        }
        if !referenced_classes.contains(name.as_str()) {
            issues.push(format!(
                "class `{name}` 没有被任何函数的 returns 引用（死类型）"
            ));
        }
    }

    assert!(
        issues.is_empty(),
        "Lua API 稳定性分级与快照不一致：\n  - {}",
        issues.join("\n  - ")
    );
}
