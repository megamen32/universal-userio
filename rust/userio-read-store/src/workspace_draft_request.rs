//! Typed request normalization for two existing private service operations.
//! No request can obtain an owner or perform an effect by parsing alone.
use crate::{
    owner_read_router::OwnerGetReply, private_read_target::parse_read_target,
    read_contract::decimal,
};
use serde_json::{json, Value};

pub(crate) fn reply_error(status: u16, error: &str) -> OwnerGetReply {
    OwnerGetReply::Handled {
        status,
        body: json!({"error":error}),
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct WorkspaceQuery {
    pub(crate) after: i64,
    pub(crate) limit: i64,
}

fn nonnegative_int(raw: &str) -> Option<i64> {
    let text = raw.trim();
    let (negative, body) = if let Some(rest) = text.strip_prefix('-') {
        (true, rest)
    } else {
        (false, text.strip_prefix('+').unwrap_or(text))
    };
    let (mut value, mut count, mut after_digit) = (0_i64, 0_usize, false);
    for c in body.chars() {
        if let Some(digit) = decimal(c) {
            count += 1;
            if count > 4300 {
                return None;
            }
            value = value.checked_mul(10)?.checked_add(i64::from(digit))?;
            after_digit = true;
        } else if c == '_' && after_digit {
            after_digit = false;
        } else {
            return None;
        }
    }
    (count != 0 && after_digit && (!negative || value == 0)).then_some(value)
}

pub(crate) fn workspace_query(pairs: &[(&str, &str)]) -> Result<WorkspaceQuery, OwnerGetReply> {
    let mut after = None;
    let mut limit = None;
    // Python parse_qs ignores empty values, even duplicate empty occurrences.
    for &(key, value) in pairs {
        if value.is_empty() {
            continue;
        }
        let target = match key {
            "after" => &mut after,
            "limit" => &mut limit,
            _ => return Err(reply_error(400, "invalid workspace event query")),
        };
        if target.replace(value).is_some() {
            return Err(reply_error(400, "invalid workspace event query"));
        }
    }
    let invalid = || reply_error(400, "invalid workspace event cursor or limit");
    let after = nonnegative_int(after.unwrap_or("0")).ok_or_else(invalid)?;
    let limit = nonnegative_int(limit.unwrap_or("50")).ok_or_else(invalid)?;
    if !(1..=100).contains(&limit) {
        return Err(invalid());
    }
    Ok(WorkspaceQuery { after, limit })
}

fn truth(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(v) => *v,
        Value::Number(v) => v.as_f64() != Some(0.0),
        Value::String(v) => !v.is_empty(),
        Value::Array(v) => !v.is_empty(),
        Value::Object(v) => !v.is_empty(),
    }
}

/// Existing POST body conversion. Exact strings, null, booleans and integral
/// JSON numbers are supported; unproven Python float or container repr
/// stringification is explicitly unavailable rather than misidentifying drafts.
pub(crate) fn draft_marker_ids(payload: &Value) -> Result<Vec<String>, OwnerGetReply> {
    let fields = payload
        .as_object()
        .ok_or_else(|| reply_error(400, "JSON object required"))?;
    let Some(value) = fields.get("draft_ids").filter(|v| truth(v)) else {
        return Ok(Vec::new());
    };
    let values = value
        .as_array()
        .ok_or_else(|| reply_error(400, "draft_ids must be an array"))?;
    values
        .iter()
        .map(|value| {
            let id = match value {
                Value::String(v) => v.clone(),
                Value::Null => "None".into(),
                Value::Bool(true) => "True".into(),
                Value::Bool(false) => "False".into(),
                Value::Number(n) if n.is_i64() || n.is_u64() => n.to_string(),
                _ => {
                    return Err(reply_error(
                        503,
                        "browser marker request conversion unavailable",
                    ))
                }
            };
            Ok(id)
        })
        .collect()
}

// Bound path parsing is shared with the existing private read target parser.
pub(crate) fn exact_path(target: &str, expected: &str) -> Result<(), OwnerGetReply> {
    let parsed =
        parse_read_target(target).map_err(|_| reply_error(400, "invalid request target"))?;
    if parsed.path != expected {
        return Err(reply_error(404, "not found"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn legacy_route_fixture_matches_native_normalization() {
        let fixture: Value = serde_json::from_str(include_str!(
            "../tests/fixtures/workspace_draft_requests.json"
        ))
        .unwrap();
        for case in fixture["workspace"].as_array().unwrap() {
            let parsed = parse_read_target(case["target"].as_str().unwrap()).unwrap();
            let result = workspace_query(&parsed.query_pairs());
            if case["status"] == 200 {
                let query = result.unwrap();
                assert_eq!(json!(query.after), case["after"]);
                assert_eq!(json!(query.limit), case["limit"]);
            } else {
                assert!(
                    matches!(result,Err(OwnerGetReply::Handled {status:400,body})
                    if body["error"]==case["error"])
                );
            }
        }
        for case in fixture["draft"].as_array().unwrap() {
            let result = draft_marker_ids(&case["payload"]);
            if case.get("ids").is_some() {
                assert_eq!(json!(result.unwrap()), case["ids"]);
            } else if case.get("error").is_some() {
                assert!(
                    matches!(result,Err(OwnerGetReply::Handled {status:400,body})
                    if body["error"]==case["error"])
                );
            } else {
                assert!(matches!(
                    result,
                    Err(OwnerGetReply::Handled { status: 503, .. })
                ));
            }
        }
    }
}
