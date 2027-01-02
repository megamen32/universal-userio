//! Internal v1 adapter DTO conversion for admitted Matrix/Yandex projections.
//! No connector registry, credential, provider, storage or permission effects.
//! The existing command dispatcher can register these pure operations only
//! with a matched adapter caller using the same decoded contract.
use crate::{matrix_adapter_core as matrix, yandex_messenger_adapter_core as yandex};
use serde_json::{json, Value};

const INVALID: &str = "invalid_request";

fn exact(value: &Value, fields: &[&str]) -> Result<(), &'static str> {
    if value.as_object().is_some_and(|row| row.len() == fields.len()
        && fields.iter().all(|field| row.contains_key(*field))) {
        Ok(())
    } else {
        Err(INVALID)
    }
}
fn text(value: &Value) -> Result<&str, &'static str> { value.as_str().ok_or(INVALID) }
fn optional_text(value: &Value) -> Result<Option<&str>, &'static str> {
    if value.is_null() { Ok(None) } else { text(value).map(Some) }
}
fn flag(value: &Value) -> Result<bool, &'static str> { value.as_bool().ok_or(INVALID) }
fn number(value: &Value) -> Result<f64, &'static str> {
    value.as_f64().filter(|v| v.is_finite()).ok_or(INVALID)
}
fn optional_number(value: &Value) -> Result<Option<f64>, &'static str> {
    if value.is_null() { Ok(None) } else { number(value).map(Some) }
}

/// Decode only the existing page-count/end DTO before the typed gap decision.
pub(crate) fn evaluate_gap_page(
    input: &Value,
) -> Result<Value, &'static str> {
    exact(input, &["limit", "received_count", "chunk_count", "end_kind"])
        .map_err(|_| "invalid_input")?;
    let count = |key: &str| {
        input[key]
            .as_u64()
            .and_then(|n| usize::try_from(n).ok())
            .ok_or("invalid_input")
    };
    let end = match input["end_kind"].as_str() {
        Some("missing") => matrix::GapEnd::MissingOrEmpty,
        Some("stop") => matrix::GapEnd::ExactStop,
        Some("next") => matrix::GapEnd::Next,
        _ => return Err("invalid_input"),
    };
    match matrix::gap_page_complete(
        count("limit")?,
        count("received_count")?,
        count("chunk_count")?,
        end,
    ) {
        Ok(complete) => Ok(serde_json::json!({"complete": complete})),
        Err(matrix::GapError::HistoryBatchLimit) => Ok(serde_json::json!({"error": "history_batch_limit"})),
        Err(_) => Err("invalid_input"),
    }
}

fn matrix_event(value: &Value) -> Result<matrix::Event<'_>, &'static str> {
    use matrix::{Event, EventKind, MessageBody, Timestamp};
    exact(value, &["event_id","sender","timestamp_ms","timestamp_invalid","kind","body","original"])?;
    let timestamp = match (flag(&value["timestamp_invalid"])?, optional_number(&value["timestamp_ms"])?) {
        (true, None) => Timestamp::Invalid,
        (false, None) => Timestamp::Missing,
        (false, Some(ms)) => Timestamp::Milliseconds(ms),
        _ => return Err(INVALID),
    };
    let body = optional_text(&value["body"])?;
    let original = optional_text(&value["original"])?;
    let kind = match text(&value["kind"])? {
        "other_event" if body.is_none() && original.is_none() => EventKind::Other,
        "other_message" if body.is_none() && original.is_none() => EventKind::RoomMessage(MessageBody::Other),
        "invalid_message" if body.is_none() && original.is_none() => EventKind::RoomMessage(MessageBody::Invalid),
        "text" if original.is_none() => EventKind::RoomMessage(MessageBody::Text(body)),
        "replacement" => EventKind::RoomMessage(MessageBody::Replacement { original, body }),
        _ => return Err(INVALID),
    };
    Ok(Event { event_id: optional_text(&value["event_id"])?, sender: optional_text(&value["sender"])?,
        timestamp, kind })
}

/// One room only: the provider effect caller retains existing ordering and
/// deducts consumed before preparing the next room's bounded gap request.
pub(crate) fn matrix_project_room(input: &Value) -> Result<Value, &'static str> {
    exact(input, &["room_id","events","own_sender","include_own","limit"])?;
    let events = input["events"].as_array().ok_or(INVALID)?.iter().map(matrix_event)
        .collect::<Result<Vec<_>, _>>()?;
    let limit = input["limit"].as_u64().and_then(|v| usize::try_from(v).ok()).ok_or(INVALID)?;
    let room = matrix::RoomTimeline { room_id: text(&input["room_id"])?, events: &events };
    let projection = match matrix::project_poll("", false, &[room], text(&input["own_sender"])?,
        flag(&input["include_own"])?, limit) {
        Ok(projection) => projection,
        Err(matrix::ProjectionError::BatchLimit) => return Ok(json!({"error":"batch_limit"})),
        Err(matrix::ProjectionError::InvalidTimestamp) => return Ok(json!({"error":"invalid_timestamp"})),
        Err(matrix::ProjectionError::InvalidContent) => return Ok(json!({"error":"invalid_content"})),
    };
    let messages: Vec<_> = projection.messages.iter().map(|message| json!({
        "room_id":message.room_id, "event_id":message.event_id, "sender":message.sender,
        "body":message.body, "received_at":message.received_at,
        "direction":match message.direction {
            matrix::Direction::Incoming => "incoming", matrix::Direction::Outgoing => "outgoing"
        },
    })).collect();
    let mut result = json!({"messages":messages,"consumed":projection.consumed});
    if projection.duplicate_events != 0 {
        result["duplicate_events"] = json!(projection.duplicate_events);
    }
    Ok(result)
}

fn yandex_message(value: &Value) -> Result<yandex::NativeMessage<'_>, &'static str> {
    exact(value, &["timestamp","last_edit_timestamp","author_guid","author_display",
        "author_is_robot","text_kind","body","attachments"])?;
    let timestamp = if value["timestamp"].is_null() { None } else {
        Some(value["timestamp"].as_i64().ok_or(INVALID)?)
    };
    let body = optional_text(&value["body"])?;
    let decoded_text = match text(&value["text_kind"])? {
        "absent" if body.is_none() => yandex::Text::Absent,
        "direct" => yandex::Text::Direct(body.ok_or(INVALID)?),
        "nested" => yandex::Text::Nested(body),
        _ => return Err(INVALID),
    };
    let attachments = &value["attachments"];
    exact(attachments, &["image","misc_file","voice"])?;
    Ok(yandex::NativeMessage {
        timestamp, last_edit_timestamp: optional_number(&value["last_edit_timestamp"])?,
        author_guid: optional_text(&value["author_guid"])?, author_display: optional_text(&value["author_display"])?,
        author_is_robot: flag(&value["author_is_robot"])?, text: decoded_text,
        attachments: yandex::Attachments {
            image: optional_text(&attachments["image"])?, misc_file: optional_text(&attachments["misc_file"])?,
            voice: optional_text(&attachments["voice"])?,
        },
    })
}

pub(crate) fn yandex_project_chat(input: &Value) -> Result<Value, &'static str> {
    exact(input, &["peer","partner_present","partner_display","chat_name","messages",
        "account_ref","own_guid","reconciliation"])?;
    let native = input["messages"].as_array().ok_or(INVALID)?.iter().map(yandex_message)
        .collect::<Result<Vec<_>, _>>()?;
    let chat = yandex::Chat {
        peer:text(&input["peer"])?, partner_present:flag(&input["partner_present"])?,
        partner_display:optional_text(&input["partner_display"])?, chat_name:optional_text(&input["chat_name"])?,
        messages:&native,
    };
    let projected = yandex::project(&chat, text(&input["account_ref"])?, text(&input["own_guid"])?,
        flag(&input["reconciliation"])?).map_err(|_| INVALID)?;
    let messages: Vec<_> = projected.iter().map(|message| {
        let attachments: Vec<_> = message.attachments.iter().map(|a| json!({
            "kind":match a.kind { yandex::AttachmentKind::Image => "image",
                yandex::AttachmentKind::File => "file", yandex::AttachmentKind::Voice => "voice" },
            "provider_ref":a.provider_ref, "idx":a.idx,
        })).collect();
        json!({
            "source":message.source, "message_id":message.message_id, "sender":message.sender,
            "sender_name":message.sender_name, "body":message.body, "attachments":attachments,
            "received_at":message.received_at, "edited_at":message.edited_at,
            "direction":match message.direction { yandex::Direction::Incoming => "incoming", yandex::Direction::Outgoing => "outgoing" },
            "peer_id":message.peer_id, "conversation_title":message.conversation_title,
            "conversation_kind":match message.conversation_kind { yandex::ConversationKind::Direct => "direct",
                yandex::ConversationKind::Channel => "channel", yandex::ConversationKind::Group => "group" },
            "sender_is_bot":message.sender_is_bot, "reconciliation":message.reconciliation,
        })
    }).collect();
    Ok(json!({"messages":messages}))
}
