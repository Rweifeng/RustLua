//! Lua ↔ Rust 的值桥：实体句柄编码、Lua ↔ JSON 互转、参数有限性校验。
//!
//! 这里不放任何**业务**逻辑，只放被绑定函数反复复用的表示层小工具。
//!
//! **P1 ⑤-14 之后的边界**：实体 id 的**解码**（Lua i64 → `EntityId`）与常用返回表构造已经跟着
//! 各自的绑定搬去领域 crate（`rustlua-ecs` / `rustlua-render` / `rustlua-physics` / …），因为它们
//! 和"报错文案要逐字一致"绑在一起。本文件只留**编码**一侧与 JSON 互转：
//!
//! - 编码（[`entity_lua_id`]）：宿主在生成脚本、注入参数、测试对拍时都要把实体交给 Lua，
//!   必须与各领域绑定用同一份位运算，所以它是公开的。
//! - 数值校验（[`finite_ui_rect`] / [`finite_color4`] 已随 UI 绑定搬走）：绑定层宁可**拒绝**
//!   NaN/Inf，也不静默当 0——NaN 会污染整帧布局或深度测试，事后无从定位。

use mlua::Value;

use crate::script::domain::ecs::entity::EntityId;

/// 字符串值在暂停现场里的最大长度：截断而不是把整段文本灌进面板。
const MAX_STRING_CHARS: usize = 80;
/// 表摘要里最多列几个键：再多用户也不会读，而且越界遍历会变慢。
const MAX_TABLE_ENTRIES: usize = 4;
/// 表摘要的递归深度：2 = 顶层表 + 一层子表；再深一律 `<table #=n>`。
const MAX_SUMMARY_DEPTH: usize = 2;

pub(super) fn format_lua_value(value: Value) -> String {
    summarize_lua_value(&value, MAX_SUMMARY_DEPTH, false)
}

/// 诊断展示：标量照原样，字符串截断，表做成**有界摘要**（`#=长度 {k=v, …}`）。
///
/// 表的展开只走 `raw_len`/`pairs`（不触发 `__index`/`__pairs`），深度与条目数都有上限，
/// 自引用表因此不会让调试器卡死；超出上限时明确写 `…`，不假装"表就这些内容"。
fn summarize_lua_value(value: &Value, depth: usize, nested: bool) -> String {
    match value {
        Value::Nil => "nil".to_owned(),
        Value::Boolean(value) => value.to_string(),
        Value::Integer(value) => value.to_string(),
        Value::Number(value) => value.to_string(),
        Value::String(value) => {
            let text = value.to_string_lossy();
            // 顶层字符串保持旧口径（原文、不裁剪、不加引号）：`format_lua_value` 也被若干
            // 诊断/测试当作"取 Lua 字符串值"的出口，改了会波及它们。只有**表里**的值才按
            // 面板口径截断并加引号（那里需要区分 `1` 与 `"1"`、也需要防止整段文本灌进面板）。
            if !nested {
                return text.to_string();
            }
            let mut chars = text.chars();
            let mut out: String = chars.by_ref().take(MAX_STRING_CHARS).collect();
            if chars.next().is_some() {
                out.push('…');
            }
            let escaped = out
                .replace('\\', "\\\\")
                .replace('"', "\\\"")
                .replace('\n', "\\n");
            format!("\"{escaped}\"")
        }
        Value::Table(table) => {
            let len = table.raw_len();
            if depth == 0 {
                return format!("<table #={len}>");
            }
            let mut entries = Vec::new();
            let mut truncated = false;
            let mut pairs = table.pairs();
            while entries.len() < MAX_TABLE_ENTRIES {
                match pairs.next() {
                    Some(Ok((key, value))) => entries.push(format!(
                        "{}={}",
                        summarize_key(&key),
                        summarize_lua_value(&value, depth - 1, true)
                    )),
                    Some(Err(_)) => {
                        entries.push("<error>".to_owned());
                        break;
                    }
                    None => break,
                }
            }
            if pairs.next().is_some() {
                truncated = true;
            }
            let mut out = format!("<table #={len}");
            if !entries.is_empty() {
                out.push_str(" {");
                out.push_str(&entries.join(", "));
                if truncated {
                    out.push_str(", …");
                }
                out.push('}');
            }
            out.push('>');
            out
        }
        Value::Function(_) => "<function>".to_owned(),
        Value::Thread(_) => "<thread>".to_owned(),
        Value::UserData(_) => "<userdata>".to_owned(),
        Value::LightUserData(_) => "<lightuserdata>".to_owned(),
        Value::Error(error) => error.to_string(),
        Value::Other(_) => "<other>".to_owned(),
    }
}

/// 表键的展示：字符串键加引号（避免 `a b` 这种看不出边界），其余按标量口径截断。
fn summarize_key(key: &Value) -> String {
    match key {
        Value::String(text) => {
            let text = text.to_string_lossy();
            let mut chars = text.chars();
            let short: String = chars.by_ref().take(24).collect();
            if chars.next().is_some() {
                format!("{short}…")
            } else {
                format!("\"{short}\"")
            }
        }
        other => summarize_lua_value(other, 0, true),
    }
}

/// Lua 侧实体 id 的编码（`index << 32 | generation`）。
///
/// 宿主在需要把一个实体交给 Lua（生成脚本、注入参数、测试对拍）时必须用同一份编码；
/// 这里公开它，避免调用方各写一遍位运算。反向解码在领域绑定的各 `entity_from_lua` 里
/// （P1 ⑤-14 后不再有脚本层那一个）。
#[must_use]
pub fn entity_lua_id(entity: EntityId) -> i64 {
    ((entity.index() as u64) << 32 | entity.generation() as u64) as i64
}

pub(super) fn entity_to_lua(entity: EntityId) -> i64 {
    entity_lua_id(entity)
}

// 存档 blob / 地图状态的 Lua ↔ JSON 转换已搬到契约层（`docs/62` P1 ⑤）：
// 绑定下沉到领域 crate 后仍要用它，而领域 crate 不能反向依赖脚本层。
// `json_to_lua_value` 的最后一个调用点随 ⑤-4c 的 `data.*` / `map.state` 绑定搬去了
// `rustlua-gameplay`，这里只再导出脚本层仍在用的那一个。
pub(super) use crate::script::domain::lua_api::values::lua_value_to_json;

#[cfg(test)]
mod tests {
    use super::*;
    use mlua::Lua;

    /// 编码与解码必须互为逆运算：宿主交给 Lua 的整数，绑定侧要能解回同一个句柄。
    #[test]
    fn entity_id_encodes_index_and_generation() {
        let entity = EntityId::from_raw(7, 3);
        assert_eq!(entity_lua_id(entity), (7_i64 << 32) | 3);
        let decoded = EntityId::from_lua_i64(entity_lua_id(entity)).expect("roundtrip");
        assert_eq!(decoded, entity);
    }

    /// 标量照原样；空的表给出长度、不展开。
    #[test]
    fn lua_values_are_formatted_for_diagnostics() {
        let lua = Lua::new();
        let table = lua.create_table().unwrap();
        assert_eq!(format_lua_value(Value::Nil), "nil");
        assert_eq!(format_lua_value(Value::Integer(3)), "3");
        assert_eq!(
            format_lua_value(Value::Table(table)),
            "<table #=0>",
            "空表不该退化成无信息的 <table>"
        );
    }

    /// 表摘要：有界深度/条目数，自引用表不死循环，字符串截断。
    #[test]
    fn table_summaries_are_bounded_and_safe() {
        let lua = Lua::new();
        let table = lua.create_table().unwrap();
        table.set("a", 1).unwrap();
        table.set("b", "two").unwrap();
        let summary = format_lua_value(Value::Table(table));
        assert!(summary.contains("\"a\"=1"), "{summary}");
        assert!(summary.contains("\"b\"=\"two\""), "{summary}");

        // 数组：raw_len 进摘要，元素按 1..n 展开。
        let array = lua.create_table().unwrap();
        for index in 1..=3 {
            array.set(index, index * 10).unwrap();
        }
        let summary = format_lua_value(Value::Table(array));
        assert!(summary.contains("#=3"), "{summary}");
        assert!(summary.contains("1=10"), "{summary}");

        // 自引用：深度上限让它停下来，不 panic/不挂死。
        let cyclic = lua.create_table().unwrap();
        cyclic.set("self", cyclic.clone()).unwrap();
        let summary = format_lua_value(Value::Table(cyclic));
        assert!(summary.contains("\"self\"=<table #=0"), "{summary}");
        assert!(
            summary.len() < 200,
            "自引用表必须在深度上限处停下（不展开整条环）：{summary}"
        );

        // 超过上限的条目要明确写省略号，不假装表就这些。
        let wide = lua.create_table().unwrap();
        for index in 1..=8 {
            wide.set(index, index).unwrap();
        }
        let summary = format_lua_value(Value::Table(wide));
        assert!(summary.contains('…'), "超限必须标省略号：{summary}");

        // 顶层字符串保持旧口径（原文、不裁剪）；**表里**的字符串才截断并加引号。
        let long = "x".repeat(200);
        let summary = format_lua_value(Value::String(lua.create_string(&long).unwrap()));
        assert_eq!(summary.chars().count(), 200, "顶层字符串不得被裁剪");
        let holder = lua.create_table().unwrap();
        holder.set("s", long.as_str()).unwrap();
        let summary = format_lua_value(Value::Table(holder));
        assert_eq!(
            summary.matches('x').count(),
            80,
            "表内字符串截断到 80 字符：{summary}"
        );
        assert!(
            summary.ends_with("…\"}>"),
            "截断后要标省略号并闭合：{summary}"
        );
    }
}
