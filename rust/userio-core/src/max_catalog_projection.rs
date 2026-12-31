//! MAX catalog presentation from already fetched, normalized contact/chat fields.
//! No provider lookup, account authority, credentials or message effects.
use crate::command::keys;
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;

pub(crate) fn evaluate(input: &Value) -> Result<Value, &'static str> {
    if !keys(input, &["own", "users", "chats"]) {
        return Err("invalid_input");
    }
    let (Some(own), Some(users), Some(chats)) = (
        input["own"].as_str(), input["users"].as_array(), input["chats"].as_array(),
    ) else {
        return Err("invalid_input");
    };
    let mut names = BTreeMap::new();
    for user in users {
        if !keys(user, &["id", "name"]) {
            return Err("invalid_input");
        }
        let (Some(id), Some(name)) = (user["id"].as_str(), user["name"].as_str()) else {
            return Err("invalid_input");
        };
        names.insert(id, name);
    }
    let mut titles = Map::new();
    for chat in chats {
        if !keys(chat, &["id", "title", "participants"]) {
            return Err("invalid_input");
        }
        let (Some(id), Some(title), Some(participants)) = (
            chat["id"].as_str(), chat["title"].as_str(), chat["participants"].as_array(),
        ) else {
            return Err("invalid_input");
        };
        let mut other = None;
        for candidate in participants {
            let Some(candidate) = candidate.as_str() else {
                return Err("invalid_input");
            };
            if other.is_none() && candidate != own {
                other = Some(candidate);
            }
        }
        let title = if !title.is_empty() {
            title
        } else if id == "0" {
            "Избранное"
        } else {
            // Legacy first non-owner participant, even if a later one is known.
            names.get(other.unwrap_or("")).copied().filter(|name| !name.is_empty()).unwrap_or(id)
        };
        titles.insert(id.to_owned(), json!(title));
    }
    Ok(json!({"titles": titles}))
}

/// Plan only the existing bound MAX group's contact read batches. The
/// provider client, account, original rows and monotonic clock remain with
/// the caller. No body, cache contents, credentials or lookup are admitted.
pub(crate) fn group_sender_lookup(input: &Value) -> Result<Value, &'static str> {
    if !keys(input, &["now", "senders"]) {
        return Err("invalid_input");
    }
    let now = input["now"]
        .as_f64()
        .filter(|n| n.is_finite() && *n >= 0.0)
        .ok_or("invalid_input")?;
    let senders = input["senders"]
        .as_array()
        .filter(|rows| rows.len() <= 2048)
        .ok_or("invalid_input")?;
    let mut observed = BTreeMap::new();
    for row in senders {
        if !keys(row, &["sender_id", "cached", "retry_at"]) {
            return Err("invalid_input");
        }
        let id = row["sender_id"]
            .as_str()
            .filter(|id| {
                !id.is_empty()
                    && id.len() <= 20
                    && id.bytes().all(|b| b.is_ascii_digit())
                    && id.parse::<u64>().is_ok()
            })
            .ok_or("invalid_input")?;
        let cached = row["cached"].as_bool().ok_or("invalid_input")?;
        let retry = row["retry_at"]
            .as_f64()
            .filter(|n| n.is_finite() && *n >= 0.0)
            .ok_or("invalid_input")?;
        if let Some(previous) = observed.insert(id, (cached, retry)) {
            if previous != (cached, retry) {
                return Err("invalid_input");
            }
        }
    }
    // Preserve the legacy sorted string IDs (not numeric sorting), collapse
    // duplicates and retain the fixed provider contact batch size of 100.
    let ids: Vec<_> = observed
        .into_iter()
        .filter_map(|(id, (cached, retry))| (!cached && retry <= now).then_some(id))
        .collect();
    Ok(json!({"batches": ids.chunks(100).collect::<Vec<_>>()}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_title_precedence_and_last_duplicate_win() {
        let input = json!({"own":"7", "users":[
            {"id":"42","name":"Alice"},{"id":"99","name":"Old"},
            {"id":"99","name":"Latest"}], "chats":[
            {"id":"0","title":"","participants":["7","42"]},
            {"id":"10","title":"","participants":["7","42","99"]},
            {"id":"11","title":"","participants":["77","42"]},
            {"id":"12","title":"Explicit","participants":["99"]},
            {"id":"13","title":"","participants":["99"]},
            {"id":"10","title":"Replacement","participants":["42"]},
            {"id":"None","title":"","participants":[]}]});
        assert_eq!(evaluate(&input), Ok(json!({"titles":{
            "0":"Избранное","10":"Replacement","11":"11","12":"Explicit",
            "13":"Latest","None":"None"}})));
    }

    #[test]
    fn malformed_fields_are_rejected() {
        assert_eq!(evaluate(&json!({"own":"7","users":[],"chats":[
            {"id":"1","title":"","participants":[8]}]})), Err("invalid_input"));
    }
}

// MAX's ordinary attachment display plan. Only normalized kind and field
// presence are admitted: provider IDs, URL/token/opaque values remain with the
// existing Python carrier. Presence, not truthiness, selects the last alias.
pub(crate) fn attachment_display(input: &Value) -> Result<Value, &'static str> {
    if !keys(input, &["kind", "present"]) {
        return Err("invalid_input");
    }
    let kind = input["kind"].as_str().ok_or("invalid_input")?;
    let present = input["present"].as_array().ok_or("invalid_input")?;
    let mut keys = std::collections::BTreeSet::new();
    for field in present {
        let field = field.as_str().ok_or("invalid_input")?;
        if !matches!(field, "name" | "fileName" | "mimeType" | "size") || !keys.insert(field) {
            return Err("invalid_input");
        }
    }
    let mut fields = Map::new();
    if let Some(filename) = ["fileName", "name"].into_iter().find(|f| keys.contains(f)) {
        fields.insert("filename".into(), json!(filename));
    }
    for (field, destination) in [("mimeType", "content_type"), ("size", "size")] {
        if keys.contains(field) {
            fields.insert(destination.into(), json!(field));
        }
    }
    Ok(json!({"kind":if kind.is_empty() {"unknown"} else {kind},"fields":fields}))
}

#[cfg(test)]
mod attachment_display_tests {
    use super::*;
    #[test]
    fn exact_alias_precedence_uses_presence_even_for_opaque_null_values() {
        assert_eq!(attachment_display(&json!({"kind":"photo","present":["name","fileName","mimeType","size"]})),
            Ok(json!({"kind":"photo","fields":{"filename":"fileName","content_type":"mimeType","size":"size"}})));
        assert_eq!(attachment_display(&json!({"kind":"","present":["name"]})),
            Ok(json!({"kind":"unknown","fields":{"filename":"name"}})));
        assert_eq!(attachment_display(&json!({"kind":"file","present":[]})),
            Ok(json!({"kind":"file","fields":{}})));
    }
    #[test]
    fn never_admit_opaque_provider_fields_or_duplicate_presence() {
        for input in [
            json!({"kind":"file","present":["fileId"]}),
            json!({"kind":"file","present":["name","name"]}),
            json!({"kind":"file","present":[null]}),
            json!({"kind":"file","present":[],"url":"fixture"}),
        ] {
            assert_eq!(attachment_display(&input), Err("invalid_input"));
        }
    }
}
