//! Exact ordinary MAX Messenger.history DTO from an already-admitted raw
//! bounded page. Reuses native ingress ID/time/direction/reply conversion.
//! No new read authority, provider call, reaction read, media download or
//! mutation. Only approved metadata fields are copied from provider rows.
use super::{ExistingHistoryScope, RawMaxRefreshPage};
use crate::{
    ingress_metadata::{self, Direction, HistoryObservation},
    max_sticker_metadata::public_sticker_src,
    scalar, truthy, whitespace, ReadError,
};
use serde_json::{json, Map, Value};

type Result<T> = std::result::Result<T, ReadError>;
fn bad(field: &'static str) -> ReadError {
    ReadError::InvalidField(field)
}

fn bounded_text(value: &Value, field: &'static str) -> Result<()> {
    match value {
        Value::Null => Ok(()),
        Value::String(s) if s.len() <= 4096 && !s.chars().any(char::is_control) => Ok(()),
        _ => Err(bad(field)),
    }
}

fn ordinary_id(value: &Value, field: &'static str) -> Result<String> {
    match value {
        Value::String(s)
            if !s.is_empty() && s.len() <= 4096 && !s.chars().any(char::is_control) =>
        {
            Ok(s.clone())
        }
        Value::Number(n) if n.is_i64() || n.is_u64() => Ok(n.to_string()),
        _ => Err(bad(field)),
    }
}

/// Preserve actual legacy presence and final-field precedence. Never copy
/// arbitrary provider fields, signed URLs, access tokens or native bytes.
fn media(
    row: &Value,
    scope: &ExistingHistoryScope,
    provider_id: &str,
    message_id: &str,
) -> Result<Vec<Value>> {
    let items = match &row["attaches"] {
        Value::Null => &[][..],
        Value::Array(items) if items.len() <= 128 => items.as_slice(),
        _ => return Err(bad("attaches")),
    };
    let mut result = Vec::new();
    for item in items {
        // Legacy drops non-dictionary attachments before assigning contiguous
        // attachment ordinals.
        let Some(item) = item.as_object() else {
            continue;
        };
        let kind = item
            .get("_type")
            .filter(|v| truthy(v))
            .or_else(|| item.get("type").filter(|v| truthy(v)))
            .map(|v| scalar(v, "attachment_kind"))
            .transpose()?
            .unwrap_or_else(|| "unknown".to_owned())
            .to_lowercase();
        let kind_value = Value::String(kind.clone());
        bounded_text(&kind_value, "attachment_kind")?;
        let mut att = Map::new();
        att.insert("kind".into(), kind_value);
        att.insert(
            "provider_ref".into(),
            json!({"chat_id":scope.peer,"message_id":provider_id}),
        );
        // Last present native identifier field wins, even null; the
        // Messenger projection then applies str(value or "").
        let mut id = None;
        for key in ["fileId", "photoId", "videoId", "audioId", "stickerId"] {
            if let Some(value) = item.get(key) {
                id = Some(value);
            }
        }
        let id = match id.filter(|v| truthy(v)) {
            Some(value) => ordinary_id(value, "attachment_id")?,
            None => String::new(),
        };
        att.insert("attachment_id".into(), Value::String(id));
        if let Some(value) = item.get("fileName").or_else(|| item.get("name")) {
            bounded_text(value, "filename")?;
            att.insert("filename".into(), value.clone());
        }
        if let Some(value) = item.get("mimeType") {
            bounded_text(value, "content_type")?;
            att.insert("content_type".into(), value.clone());
        }
        if let Some(value) = item.get("size") {
            match value {
                Value::Null => {}
                Value::Number(n) if n.as_u64().is_some() => {}
                Value::String(s) if s.len() <= 20 && s.parse::<u64>().is_ok() => {}
                _ => return Err(bad("size")),
            }
            att.insert("size".into(), value.clone());
        }
        if kind == "sticker" {
            if let Some(url) = item
                .get("url")
                .and_then(Value::as_str)
                .and_then(public_sticker_src)
            {
                att.insert("src".into(), Value::String(url));
            }
        }
        att.insert("message_id".into(), Value::String(message_id.to_owned()));
        att.insert("attachment_index".into(), json!(result.len()));
        result.push(Value::Object(att));
    }
    Ok(result)
}

fn project_row(scope: &ExistingHistoryScope, conversation: &str, row: &Value) -> Result<Value> {
    let provider_id = ordinary_id(&row["id"], "id")?;
    let data = ingress_metadata::project(
        &scope.account_ref,
        &scope.peer,
        &scope.own_sender,
        None,
        row,
        HistoryObservation::Missing,
    )?
    .ok_or_else(|| bad("id"))?;
    let text = if truthy(&row["text"]) {
        scalar(&row["text"], "text")?
    } else {
        String::new()
    };
    let attachments = media(row, scope, &provider_id, &data.message_id)?;
    if text.trim_matches(whitespace).is_empty() && attachments.is_empty() {
        return Err(bad("text"));
    }
    let (direction, role) = match data.direction {
        Direction::Outgoing => ("outgoing", "owner"),
        Direction::Incoming => ("incoming", "interlocutor"),
    };
    Ok(json!({
        "source":{"account_ref":scope.account_ref,"peer_id":scope.peer,"conversation_id":conversation,
            "message_id":data.message_id,"provider_message_id":provider_id,
            "channel":"max","direction":direction,
            // MaxMessengerProvider.history uses the existing unknown kind:
            // no extra chat lookup or inference from a row.
            "conversation_kind":"unknown","thread_id":"","reply_to_provider_message_id":data.provider_reply_to,
            "invocation":{"mention":false,"reply":false}},
        "author":{"id":data.sender,"name":"","username":"","role":role},
        "text":text,"at":data.received_at,"edited_at":data.edited_at,"media":attachments
    }))
}

pub(super) fn project_page(
    scope: &ExistingHistoryScope,
    conversation: &str,
    page: RawMaxRefreshPage,
) -> Result<Value> {
    // All selected raw rows must project successfully before a cursor can
    // be exposed in a successful response. No synthesized empty success.
    let messages = page
        .raw_rows
        .iter()
        .map(|row| project_row(scope, conversation, row))
        .collect::<Result<Vec<_>>>()?;
    Ok(
        json!({"messages":messages,"next_cursor":page.next_cursor,"partial":true,
        "more_stored":false,"page_limit":page.page_limit}),
    )
}
