//! Pure structural compaction, based on the existing Python MCP compact display.
//! No owner, selection, authorization, transport serialization or routing.
//! Only already-typed JSON values are supported; no parsing/coercion of
//! arbitrary Python objects, nonfinite numbers or out-of-range integers.
//! Object key insertion order and byte-for-byte wire rendering are not claimed.

use serde_json::{Map, Number, Value};

const HOIST_ROWS: usize = 3;
const ROW_IDS: [&str; 4] = ["id", "conversation_id", "message_id", "chat_id"];

fn has_value(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::String(text) => !text.is_empty(),
        Value::Array(items) => !items.is_empty(),
        Value::Object(object) => !object.is_empty(),
        _ => true,
    }
}

fn shorten_row(value: &Value) -> Value {
    match value {
        Value::Object(object) => Value::Object(
            object
                .iter()
                .filter_map(|(key, item)| {
                    let short = shorten_row(item);
                    has_value(&short).then(|| (key.clone(), short))
                })
                .collect(),
        ),
        // Python does not shorten dictionaries nested inside row arrays.
        _ => value.clone(),
    }
}

fn number_same(left: &Number, right: &Number) -> bool {
    match (left.is_f64(), right.is_f64()) {
        (true, true) => left
            .as_f64()
            .zip(right.as_f64())
            .is_some_and(|(a, b)| a.to_bits() == b.to_bits()),
        (false, false) => left == right,
        _ => false,
    }
}

// Python common-field comparison uses sorted JSON, not Python ==. Distinct
// integer/float/boolean representations and signed floating zero stay apart.
fn same(left: &Value, right: &Value) -> bool {
    match (left, right) {
        (Value::Number(a), Value::Number(b)) => number_same(a, b),
        (Value::Array(a), Value::Array(b)) => {
            a.len() == b.len() && a.iter().zip(b).all(|(x, y)| same(x, y))
        }
        (Value::Object(a), Value::Object(b)) => {
            a.len() == b.len()
                && a.iter()
                    .all(|(key, value)| b.get(key).is_some_and(|other| same(value, other)))
        }
        _ => left == right,
    }
}

#[derive(Clone, Copy)]
enum PythonNumeric {
    Integer(i128),
    Float(f64),
}

fn python_numeric(value: &Value) -> Option<PythonNumeric> {
    match value {
        Value::Bool(value) => Some(PythonNumeric::Integer(if *value { 1 } else { 0 })),
        Value::Number(number) if number.is_f64() => number.as_f64().map(PythonNumeric::Float),
        Value::Number(number) => number
            .as_i64()
            .map(i128::from)
            .or_else(|| number.as_u64().map(i128::from))
            .map(PythonNumeric::Integer),
        _ => None,
    }
}

// The repeat rule, unlike the common rule, uses Python ==. Compare integral
// floats as exact integers, never by rounding an integer to f64. Typed JSON
// integer magnitudes fit i128; a saturating out-of-i128 float cannot equal one.
fn python_equal(left: &Value, right: &Value) -> bool {
    use PythonNumeric::{Float, Integer};
    match (python_numeric(left), python_numeric(right)) {
        (Some(Integer(a)), Some(Integer(b))) => return a == b,
        (Some(Float(a)), Some(Float(b))) => return a == b,
        (Some(Integer(a)), Some(Float(b))) | (Some(Float(b)), Some(Integer(a))) => {
            return b.is_finite() && b.fract() == 0.0 && b as i128 == a
        }
        _ => (),
    }
    match (left, right) {
        (Value::Array(a), Value::Array(b)) => {
            a.len() == b.len() && a.iter().zip(b).all(|(x, y)| python_equal(x, y))
        }
        (Value::Object(a), Value::Object(b)) => {
            a.len() == b.len()
                && a.iter()
                    .all(|(key, value)| b.get(key).is_some_and(|other| python_equal(value, other)))
        }
        _ => left == right,
    }
}

fn without_repeats(mut row: Map<String, Value>) -> Map<String, Value> {
    if row
        .get("match_body")
        .zip(row.get("preview"))
        .is_some_and(|(field, source)| python_equal(field, source))
    {
        row.remove("match_body");
    }
    for field in ["excerpt", "snippet"] {
        let body = row.get("body").and_then(Value::as_str);
        if body.is_some() && row.get(field).and_then(Value::as_str) == body {
            row.remove(field);
        }
    }
    row
}

fn common_fields(rows: &[Map<String, Value>]) -> Map<String, Value> {
    if rows.len() < HOIST_ROWS {
        return Map::new();
    }
    let (first, others) = rows.split_first().expect("three or more rows");
    first
        .iter()
        .filter(|(key, value)| {
            !ROW_IDS.contains(&key.as_str())
                && others
                    .iter()
                    .all(|row| row.get(*key).is_some_and(|other| same(value, other)))
        })
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect()
}

fn shorten_lists(payload: &Map<String, Value>, depth: u8) -> Map<String, Value> {
    let mut result = Map::new();
    for (key, value) in payload {
        match value {
            Value::Object(object) if depth > 0 => {
                result.insert(key.clone(), Value::Object(shorten_lists(object, depth - 1)));
            }
            Value::Array(items) if !items.is_empty() && items.iter().all(Value::is_object) => {
                let mut rows: Vec<_> = items
                    .iter()
                    .map(|row| {
                        let Value::Object(short) = shorten_row(row) else {
                            unreachable!("row shape checked")
                        };
                        without_repeats(short)
                    })
                    .collect();
                let name = format!("{key}_common");
                let common = if payload.contains_key(&name) {
                    Map::new()
                } else {
                    common_fields(&rows)
                };
                for row in &mut rows {
                    row.retain(|field, _| !common.contains_key(field));
                }
                result.insert(
                    key.clone(),
                    Value::Array(rows.into_iter().map(Value::Object).collect()),
                );
                if !common.is_empty() {
                    result.insert(name, Value::Object(common));
                }
            }
            _ => {
                result.insert(key.clone(), value.clone());
            }
        }
    }
    result
}

/// Already-selected tool name (or missing) and already-typed JSON result.
/// Non-object payloads are unsupported, never fabricated as an empty result.
/// No raw parser, type coercion, wire formatting or tool activation here.
pub fn compact_tool_result(tool: Option<&str>, payload: &Value) -> Option<Value> {
    let object = payload.as_object()?;
    if matches!(object.get("ok"), Some(Value::Bool(false)))
        || object.contains_key("schema")
        || matches!(tool, Some("search" | "fetch"))
    {
        return Some(payload.clone());
    }
    Some(Value::Object(shorten_lists(object, 1)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn actual_python_compact_structural_fixture() {
        let cases: Value =
            serde_json::from_str(include_str!("../tests/fixtures/mcp_compaction_v1.json")).unwrap();
        for case in cases.as_array().unwrap() {
            let before = case["payload"].clone();
            let actual = compact_tool_result(case["tool"].as_str(), &case["payload"]).unwrap();
            assert!(same(&actual, &case["expected"]), "{}", case["name"]);
            assert!(same(&case["payload"], &before));
        }
    }

    #[test]
    fn removes_only_excerpts_and_snippets_that_repeat_body_text() {
        let payload = serde_json::json!({"ok": true, "results": [
            {"id": "a", "body": "full 🐈", "excerpt": "full 🐈", "snippet": "full 🐈"},
            {"id": "b", "body": "long text", "excerpt": "long", "snippet": "long text", "seen": false},
            {"id": "c", "body": 0, "snippet": 0, "excerpt": "0"},
            {"id": "d", "snippet": "no body"}
        ]});
        let expected = serde_json::json!({"ok": true, "results": [
            {"id": "a", "body": "full 🐈"},
            {"id": "b", "body": "long text", "excerpt": "long", "seen": false},
            {"id": "c", "body": 0, "snippet": 0, "excerpt": "0"},
            {"id": "d", "snippet": "no body"}
        ]});
        assert_eq!(
            compact_tool_result(Some("userio.fixture"), &payload),
            Some(expected)
        );
        assert_eq!(compact_tool_result(Some("search"), &payload), Some(payload));
    }

    #[test]
    fn unsupported_nonobject_has_no_compact_result() {
        for value in [
            Value::Null,
            Value::Bool(false),
            Value::Array(vec![]),
            Value::String("x".into()),
        ] {
            assert!(compact_tool_result(Some("fixture"), &value).is_none());
        }
    }
}
