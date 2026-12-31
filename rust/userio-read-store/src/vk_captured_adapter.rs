//! Native VK captured-read adapter and pure refresh-page contract.
//! No connector lookup, provider dispatch, account admission, cookies,
//! credentials, sends, provider acknowledgements or storage writes.
//! The caller owns the authorized snapshot, exact account/conversation
//! binding and cursor identity; this module is unactivated migration source.
#[path = "vk_captured_projection.rs"]
mod projection;

pub(super) use projection::{CapturedRead, HistoryRefreshTarget};
use projection::{CapturedResult, CapturedRow};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};

#[derive(Debug, PartialEq, Eq)]
pub(super) enum VkProjectionError {
    MalformedCapturedRow,
    UnsupportedLexeme,
    InvalidHistoryTarget,
    InconsistentHistoryPage,
}

fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(v) => *v,
        Value::Number(v) => v.as_f64().is_some_and(|n| n != 0.0),
        Value::String(v) => !v.is_empty(),
        Value::Array(v) => !v.is_empty(),
        Value::Object(v) => !v.is_empty(),
    }
}

/// Preserve the ordinary Python lexical conversions. Reject compound or
/// floating-point coercions rather than approximating Python repr/str.
fn ordinary_lexeme(value: &Value) -> Result<String, VkProjectionError> {
    match value {
        Value::String(v) => Ok(v.clone()),
        Value::Number(n) if n.is_i64() || n.is_u64() => Ok(n.to_string()),
        Value::Bool(v) => Ok(if *v { "True" } else { "False" }.to_owned()),
        _ => Err(VkProjectionError::UnsupportedLexeme),
    }
}

fn first_text(row: &Map<String, Value>, keys: &[&str]) -> Result<String, VkProjectionError> {
    match keys
        .iter()
        .find_map(|key| row.get(*key).filter(|v| truthy(v)))
    {
        Some(value) => ordinary_lexeme(value),
        None => Ok(String::new()),
    }
}

fn optional_text(value: Option<&Value>) -> Result<Value, VkProjectionError> {
    match value {
        None | Some(Value::Null) => Ok(Value::Null),
        Some(Value::String(v)) => Ok(Value::String(v.clone())),
        _ => Err(VkProjectionError::MalformedCapturedRow),
    }
}

fn first_attachment(row: &Map<String, Value>) -> Result<(Value, Value), VkProjectionError> {
    let Some(attachments) = row.get("attachments").filter(|v| truthy(v)) else {
        return Ok((Value::Null, Value::Null));
    };
    let first = attachments
        .as_array()
        .and_then(|v| v.first())
        .ok_or(VkProjectionError::MalformedCapturedRow)?;
    if !truthy(first) {
        return Ok((Value::Null, Value::Null));
    }
    let first = first
        .as_object()
        .ok_or(VkProjectionError::MalformedCapturedRow)?;
    Ok((
        optional_text(first.get("content_type"))?,
        optional_text(first.get("filename"))?,
    ))
}

fn decode_row(value: &Value) -> Result<CapturedRow<Value>, VkProjectionError> {
    let row = value
        .as_object()
        .ok_or(VkProjectionError::MalformedCapturedRow)?;
    let sender = first_text(row, &["sender", "from"])?;
    let title = first_text(row, &["sender_name"])?;
    let date = row.get("date").cloned().unwrap_or(Value::Null);
    // Dates cross this JSON boundary as an ordinary scalar transport value.
    // Python datetime decoding and provider timestamp routing stay separate.
    if date.is_array() || date.is_object() {
        return Err(VkProjectionError::MalformedCapturedRow);
    }
    let (media_type, filename) = first_attachment(row)?;
    Ok(CapturedRow {
        message_id: first_text(row, &["message_id", "id"])?,
        title: if title.is_empty() {
            sender.clone()
        } else {
            title
        },
        sender,
        text: first_text(row, &["body", "text"])?,
        date,
        media_type,
        filename,
        out: row.get("out").is_some_and(truthy),
    })
}

/// The SDK's stable_ref_id is the first 12 hex digits of SHA-256(UTF-8),
/// exactly six bytes interpreted big-endian. Reuse the pinned existing crate.
fn stable_ref_id(message_id: &str) -> u64 {
    let hash = Sha256::digest(message_id.as_bytes());
    hash[..6]
        .iter()
        .fold(0u64, |value, byte| (value << 8) | u64::from(*byte))
}

fn message(row: &CapturedRow<Value>) -> Value {
    // All default fields are explicit, matching the SDK ChatMessage. Do not
    // manufacture provider_message_id/reply/attachment metadata not exported
    // by this legacy captured adapter.
    json!({
        "chat_id": row.sender,
        "id": stable_ref_id(&row.message_id),
        "text": row.text,
        "sender_id": row.sender,
        "date": row.date,
        "media_type": row.media_type,
        "filename": row.filename,
        "caption": null,
        "buttons": [],
        "out": row.out,
        "reply_to_msg_id": null,
        "provider_message_id": null,
        "provider_reply_to_message_id": null,
    })
}

/// Apply one pure request to rows already admitted and loaded by the caller.
/// This is not a new account visibility policy or connector dispatcher.
pub(super) fn project_captured(
    authorized_snapshot: &Value,
    request: CapturedRead<'_>,
) -> Result<Value, VkProjectionError> {
    let rows = authorized_snapshot
        .as_array()
        .ok_or(VkProjectionError::MalformedCapturedRow)?
        .iter()
        .map(decode_row)
        .collect::<Result<Vec<_>, _>>()?;
    Ok(match projection::project(&rows, request, stable_ref_id) {
        CapturedResult::Chats(chats) => json!(chats.iter().map(|chat| {
            json!({"id": chat.id, "title": chat.title, "username": null, "kind": "dm", "unread_count": 0})
        }).collect::<Vec<_>>()),
        CapturedResult::Messages(rows) => json!(rows.into_iter().map(message).collect::<Vec<_>>()),
        CapturedResult::Message(row) => row.map(message).unwrap_or(Value::Null),
    })
}

/// Exact input shape used by VKHistoryConnector.execute. Account binding,
/// request envelope verification and cursor scope stay with the existing
/// caller; this typed target cannot trigger provider effects.
pub(super) fn history_target(input: &Value) -> Result<HistoryRefreshTarget<'_>, VkProjectionError> {
    let target = input
        .as_object()
        .ok_or(VkProjectionError::InvalidHistoryTarget)?;
    if target.len() != 3 {
        return Err(VkProjectionError::InvalidHistoryTarget);
    }
    let conversation_id = target
        .get("conversation_id")
        .and_then(Value::as_str)
        .ok_or(VkProjectionError::InvalidHistoryTarget)?;
    let limit = target
        .get("limit")
        .and_then(Value::as_u64)
        .ok_or(VkProjectionError::InvalidHistoryTarget)?;
    let cursor = target
        .get("cursor")
        .and_then(Value::as_str)
        .ok_or(VkProjectionError::InvalidHistoryTarget)?;
    HistoryRefreshTarget::from_shape(conversation_id, limit, cursor)
        .ok_or(VkProjectionError::InvalidHistoryTarget)
}

/// Emit the existing provider page shape from already-selected and already-
/// projected messages in window order. Authorization, raw row projection and
/// next opaque cursor construction are still caller-owned. Never assert live
/// freshness, provider acknowledgement, import or delivery.
pub(super) fn finish_history_page(
    target: &HistoryRefreshTarget<'_>,
    observed_row_count: usize,
    selected_projected_items: &[Value],
    next_cursor: &str,
) -> Result<Value, VkProjectionError> {
    let window = target.window(observed_row_count);
    if selected_projected_items.len() != window.selected_indices.len()
        || !selected_projected_items.iter().all(Value::is_object)
        || (next_cursor.is_empty() == window.has_more)
    {
        return Err(VkProjectionError::InconsistentHistoryPage);
    }
    Ok(json!({
        "messages": selected_projected_items,
        "next_cursor": next_cursor,
        "partial": true,
        "more_stored": false,
        "page_limit": window.page_limit,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows() -> Value {
        json!([
            {"message_id":"vk-1","sender":"p","sender_name":"First","body":"",
             "text":"fallback","date":123,"out":1,"attachments":[
                {"content_type":"image/webp","filename":"a.webp"},
                {"content_type":"ignored","filename":"ignored"}]},
            {"id":27,"from":"p","sender_name":"Second","text":"second"},
            {"message_id":"vk-other","sender":777,"body":"other"},
            {"message_id":"vk-empty","body":"empty sender"}
        ])
    }

    #[test]
    fn exact_legacy_sdk_hash_vectors() {
        for (text, expected) in [
            ("vk-1", 264687067607448),
            ("27", 113277376763712),
            ("", 250348346448124),
            ("сообщение-λ", 217359243701718),
        ] {
            assert_eq!(stable_ref_id(text), expected);
        }
    }

    #[test]
    fn captured_messages_and_chat_list_match_legacy_fields() {
        let chats = project_captured(&rows(), CapturedRead::ListChats).unwrap();
        assert_eq!(
            chats,
            json!([
                {"id":"p","title":"First","username":null,"kind":"dm","unread_count":0},
                {"id":"777","title":"777","username":null,"kind":"dm","unread_count":0}
            ])
        );
        let result = project_captured(
            &rows(),
            CapturedRead::ReadChat {
                peer: "p",
                limit: Some(0),
            },
        )
        .unwrap();
        assert_eq!(
            result[0],
            json!({
                "chat_id":"p","id":264687067607448u64,"text":"fallback","sender_id":"p","date":123,
                "media_type":"image/webp","filename":"a.webp","caption":null,"buttons":[],"out":true,
                "reply_to_msg_id":null,"provider_message_id":null,"provider_reply_to_message_id":null
            })
        );
        assert_eq!(result[1]["id"], json!(113277376763712u64));
        assert_eq!(
            project_captured(
                &rows(),
                CapturedRead::ReadMessage {
                    peer: "777",
                    stable_id: stable_ref_id("vk-1")
                }
            )
            .unwrap(),
            Value::Null
        );
        assert_eq!(
            project_captured(
                &rows(),
                CapturedRead::ReadChat {
                    peer: "p",
                    limit: Some(-1)
                }
            )
            .unwrap()
            .as_array()
            .unwrap()
            .len(),
            1
        );
    }

    #[test]
    fn ordinary_fallbacks_and_unsupported_rows_are_not_fabricated() {
        let rows = json!([{"sender":false,"from":7,"message_id":0,"id":27,
            "body":false,"text":true,"out":[],"attachments":[{}]}]);
        let m = project_captured(
            &rows,
            CapturedRead::ReadMessage {
                peer: "7",
                stable_id: stable_ref_id("27"),
            },
        )
        .unwrap();
        assert_eq!(m["text"], "True");
        assert_eq!(m["out"], false);
        assert!(m["filename"].is_null());
        for malformed in [
            json!([{"sender":["not","lexical"]}]),
            json!([{"attachments":[42]}]),
        ] {
            assert!(project_captured(&malformed, CapturedRead::ListChats).is_err());
        }
    }

    #[test]
    fn exact_refresh_shape_and_page_result_never_claim_extra_effects() {
        let target_json = json!({"conversation_id":"fictional","limit":2,"cursor":"opaque"});
        let target = history_target(&target_json).unwrap();
        assert_eq!(target.cursor, "opaque");
        assert_eq!(target.window(3).selected_indices, vec![1, 0]);
        let page = finish_history_page(
            &target,
            3,
            &[json!({"text":"old"}), json!({"text":"new"})],
            "next",
        )
        .unwrap();
        assert_eq!(
            page,
            json!({"messages":[{"text":"old"},{"text":"new"}],
            "next_cursor":"next","partial":true,"more_stored":false,"page_limit":2})
        );
        assert!(finish_history_page(&target, 3, &[], "next").is_err());
        assert!(finish_history_page(&target, 1, &[json!({})], "next").is_err());
        assert!(finish_history_page(&target, 3, &[json!({}), json!({})], "").is_err());
        for invalid in [
            json!({"conversation_id":"fictional","limit":true,"cursor":""}),
            json!({"conversation_id":"fictional","limit":1,"cursor":"","extra":0}),
        ] {
            assert!(history_target(&invalid).is_err());
        }
    }
}
