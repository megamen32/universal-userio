//! Pure completion evidence for an already-correlated registered group receipt.
use crate::command::keys;
use serde_json::{json, Value};
use std::collections::BTreeSet;

fn positive(value: &str) -> bool {
    value.parse::<i64>().is_ok_and(|id| id > 0 && id.to_string() == value)
}

fn ids<'a>(values: impl IntoIterator<Item = &'a Value>) -> Option<BTreeSet<&'a str>> {
    let mut result = BTreeSet::new();
    for value in values {
        let id = value.as_str().filter(|v| positive(v))?;
        if !result.insert(id) {
            return None;
        }
    }
    Some(result)
}

fn verified(title: &str, prepared: &Value, result: &Value) -> Option<bool> {
    let actor = prepared["actor_id"].as_str().filter(|v| positive(v))?;
    if title.is_empty()
        || prepared["operation"] != "group_create"
        || prepared["conversation_kind"] != "group"
        || result["actor_id"].as_str() != Some(actor)
        || result["readback_verified"].as_bool() != Some(true)
        || result["title"].as_str() != Some(title)
        || result["conversation_kind"] != "group"
    {
        return Some(false);
    }
    if !result["peer_id"].as_str().and_then(|peer| peer.strip_prefix('-')).is_some_and(positive) {
        return Some(false);
    }
    let status = result["status"].as_str()?;
    if !matches!(status, "complete" | "partial") {
        return Some(false);
    }
    let participants = prepared["participants"].as_array()?;
    if !(1..=50).contains(&participants.len()) {
        return Some(false);
    }
    let expected = ids(participants.iter().map(|row| &row["id"]))?;
    let actual = ids(result["participant_ids"].as_array()?)?;
    let missing = ids(result["missing_invitees"].as_array()?)?;
    Some(!expected.contains(actor) && actual == expected && missing.is_subset(&expected)
        && (status == "complete") == missing.is_empty())
}

pub(crate) fn evaluate(input: &Value) -> Option<Value> {
    if !keys(input, &["title", "prepared", "result"]) {
        return None;
    }
    let valid = input["title"].as_str()
        .and_then(|title| verified(title, &input["prepared"], &input["result"]))
        .unwrap_or(false);
    Some(json!({"valid":valid}))
}
