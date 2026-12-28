//! One local versioned command envelope for shared pure domain operations.
//! No connector calls, listeners, credentials, or write authority.
use serde_json::{json, Value};

use crate::{delivery_command, read_contract};

fn error(id: &Value, code: &str) -> Value {
    json!({"version":1,"request_id":id,"ok":false,"error":{"code":code}})
}

pub(crate) fn keys(value: &Value, expected: &[&str]) -> bool {
    value.as_object().is_some_and(|object| {
        object.len() == expected.len() && expected.iter().all(|key| object.contains_key(*key))
    })
}

/// Typed v1 input, correlated result. The enclosing trusted runtime remains
/// responsible for policy and actual command/effect dispatch.
pub fn execute_pure(request: &Value) -> Value {
    let id = &request["request_id"];
    if !keys(request, &["version", "request_id", "operation", "input"])
        || request["version"].as_u64() != Some(1)
        || id.as_str().is_none_or(|s| s.is_empty() || s.chars().count() > 512)
    {
        return error(id, "invalid_request");
    }
    let input = &request["input"];
    let result = match request["operation"].as_str() {
        Some("read.validate_one") => {
            if !keys(input, &["target", "result"]) || !input["target"].is_object() {
                return error(id, "invalid_request");
            }
            json!({"valid":read_contract::read_one(&input["target"], &input["result"])})
        }
        Some("history.validate_stored") => {
            if !keys(input, &["account_ref", "target", "result"]) || !input["target"].is_object() {
                return error(id, "invalid_request");
            }
            let Some(account) = input["account_ref"].as_str() else {
                return error(id, "invalid_request");
            };
            json!({"valid":read_contract::stored_history(account, &input["target"], &input["result"])})
        }
        Some("delivery.record_reconciliation") => match delivery_command::evaluate(input) {
            Ok(value) => value,
            Err(code) => return error(id, code),
        },
        _ => return error(id, "unsupported_operation"),
    };
    json!({"version":1,"request_id":id,"ok":true,"result":result})
}
