//! One local versioned command envelope for shared pure domain operations.
//! No connector calls, listeners, credentials, or write authority.
use serde_json::{json, Value};

use crate::{context_budget, draft_formatting, delivery_command, delivery_presentation, peer_identity, read_contract, search_distance, source_projection_command};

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
        Some("peer.conversation_key") => {
            if !keys(
                input,
                &["source","account_ref","peer_id","sender","sender_folded",
                  "telegram_numeric_peer","native_sms"],
            ) {
                return error(id, "invalid_request");
            }
            let (Some(source),Some(account_ref),Some(peer_id),Some(sender),Some(sender_folded),
                Some(telegram_numeric_peer),Some(native_sms)) =
                (input["source"].as_str(),input["account_ref"].as_str(),
                 input["peer_id"].as_str(),input["sender"].as_str(),
                 input["sender_folded"].as_str(),input["telegram_numeric_peer"].as_bool(),
                 input["native_sms"].as_bool())
            else {
                return error(id, "invalid_request");
            };
            let key = peer_identity::conversation_key(peer_identity::PeerLexemes {
                source,account_ref,peer_id,sender,sender_folded,telegram_numeric_peer,native_sms,
            });
            json!({"conversation_key":key})
        }
        Some("message.project_author") => match source_projection_command::author(input) {
            Some(value) => value,
            None => return error(id, "invalid_request"),
        },
        Some("message.project_source") => match source_projection_command::source(input) {
            Some(value) => value,
            None => return error(id, "invalid_request"),
        },
        Some("delivery.present_receipt") => {
            if !keys(input, &["receipt"]) {
                return error(id, "invalid_request");
            }
            let Some(receipt) = input["receipt"].as_str() else {
                return error(id, "invalid_request");
            };
            delivery_presentation::fields(receipt)
        }
        Some("draft.normalize_spans") => {
            if !keys(input, &["text", "entities"]) {
                return error(id, "invalid_request");
            }
            let Some(text) = input["text"].as_str() else {
                return error(id, "invalid_request");
            };
            json!({"spans":draft_formatting::normalize(text, &input["entities"])})
        }
        Some("search.edit_distance") => {
            if !keys(input, &["a", "b", "maximum"]) {
                return error(id, "invalid_request");
            }
            let (Some(a), Some(b), Some(maximum)) =
                (input["a"].as_str(), input["b"].as_str(), input["maximum"].as_u64())
            else {
                return error(id, "invalid_request");
            };
            let maximum = usize::try_from(maximum).unwrap_or(usize::MAX);
            json!({"distance":search_distance::distance(a, b, maximum)})
        }
        Some("context.allocate_tokens") => {
            if !keys(input, &["needs", "available"]) {
                return error(id, "invalid_request");
            }
            let (Some(needs), Some(available)) =
                (input["needs"].as_array(), input["available"].as_u64())
            else {
                return error(id, "invalid_request");
            };
            let Some(needs): Option<Vec<usize>> = needs.iter()
                .map(|value| usize::try_from(value.as_u64()?).ok()).collect()
            else {
                return error(id, "invalid_request");
            };
            let Ok(available) = usize::try_from(available) else {
                return error(id, "invalid_request");
            };
            json!({"allocations":context_budget::allocate_tokens(&needs, available)})
        }
        Some("context.estimate_tokens") => {
            if !keys(input, &["text"]) {
                return error(id, "invalid_request");
            }
            let Some(text) = input["text"].as_str() else {
                return error(id, "invalid_request");
            };
            json!({"tokens":context_budget::estimated_tokens(text)})
        }
        Some("context.prefix_tokens") => {
            if !keys(input, &["text", "limit"]) {
                return error(id, "invalid_request");
            }
            let (Some(text), Some(limit)) = (input["text"].as_str(), input["limit"].as_u64()) else {
                return error(id, "invalid_request");
            };
            let limit = usize::try_from(limit).unwrap_or(usize::MAX);
            json!({"prefix":context_budget::prefix_for_tokens(text, limit)})
        }
        Some("delivery.record_reconciliation") => match delivery_command::evaluate(input) {
            Ok(value) => value,
            Err(code) => return error(id, code),
        },
        _ => return error(id, "unsupported_operation"),
    };
    json!({"version":1,"request_id":id,"ok":true,"result":result})
}
