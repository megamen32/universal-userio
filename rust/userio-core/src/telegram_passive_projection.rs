//! Pure ordinary Telegram passive projection. All fields are
//! untrusted until the exact configured credential/account/room is rechecked
//! by the retained writer. Outgoing origin is a claim, never a send receipt.
use crate::{
    inbox_envelope::{self, DecodedInbox},
    inbox_envelope_metadata::{ConversationKind, Direction, TimestampOrigin},
    telegram_direct_frame::{self, Frame},
    telegram_event_date,
    telegram_native_event::{self, EventShape},
    telegram_replay_version::{
        self, OriginalNativeTime, SameRecordReplayFacts, VersionObservation,
    },
};
use serde_json::{json, Value};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PassiveOutgoingOrigin {
    Connector,
    Unattributed,
}
impl PassiveOutgoingOrigin {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Connector => "connector",
            Self::Unattributed => "unattributed",
        }
    }
}
/// Ordinary metadata-only direct Telegram attachment. No download locator,
/// access hash, transcript, routing record or remote retrieval authority.
pub struct PassiveTelegramAttachment {
    pub idx: i64,
    pub kind: String,
    pub content_type: String,
    pub filename: String,
    pub size: Option<i64>,
    pub provider_media_id: Option<String>,
}
/// Existing normalized Telegram contact search fields, not account identity
/// or route authority. Only the retained selected writer may consume them.
pub struct PassiveTelegramProfile {
    pub username: String,
    pub first_name: String,
    pub last_name: String,
    pub phone: String,
}
pub struct PassiveTelegramIncoming {
    pub account: String,
    pub message_id: String,
    pub legacy_suffix: String,
    pub peer: String,
    pub sender: String,
    pub body: String,
    pub received_at: f64,
    pub original_at: Option<f64>,
    pub edited_at: Option<f64>,
    pub provider_read: Option<bool>,
    pub reply_to: String,
    pub thread_id: String,
    pub kind: &'static str,
    pub cursor: Option<String>,
    pub outgoing_origin: Option<PassiveOutgoingOrigin>,
    pub attachments: Vec<PassiveTelegramAttachment>,
    /// Existing private retry payload; never part of a public DTO.
    pub voice_retry_payload: Option<Value>,
    pub profile: Option<PassiveTelegramProfile>,
    pub sender_name: String,
}
fn scalar(v: &Value) -> Result<String, ()> {
    match v {
        Value::String(s) => Ok(s.clone()),
        Value::Number(n) if n.is_i64() || n.is_u64() => Ok(n.to_string()),
        _ => Err(()),
    }
}
fn native_number(value: Option<&Value>) -> Option<f64> {
    let v = value?;
    if let Some(i) = v.as_i64() {
        let f = i as f64;
        return ((f as i128) == i as i128 && f > 0.0).then_some(f);
    }
    if let Some(i) = v.as_u64() {
        let f = i as f64;
        return ((f as i128) == i as i128 && f > 0.0).then_some(f);
    }
    v.as_f64().filter(|v| v.is_finite() && *v > 0.0)
}
fn positive_id(raw: &str) -> bool {
    raw.parse::<i32>()
        .is_ok_and(|v| v > 0 && v.to_string() == raw)
}
fn passive_attachments(message: &DecodedInbox<'_>) -> Result<Vec<PassiveTelegramAttachment>, ()> {
    let mut result = Vec::new();
    for descriptor in &message.attachments {
        let field = |key| {
            descriptor
                .fields
                .iter()
                .find(|(name, _)| *name == key)
                .map(|(_, value)| *value)
        };
        let text = |key| -> Result<Option<&str>, ()> {
            field(key).map(|value| value.as_str().ok_or(())).transpose()
        };
        // Unsupported locator/enrichment fields cannot be silently omitted.
        if descriptor.fields.iter().any(|(key, _)| {
            !matches!(
                *key,
                "kind" | "content_type" | "filename" | "provider_media_id"
            )
        }) {
            return Err(());
        }
        let kind = text("kind")?.filter(|v| !v.is_empty()).unwrap_or("doc");
        if !matches!(
            kind,
            "photo" | "doc" | "document" | "voice" | "video" | "telegram_media"
        ) {
            return Err(());
        }
        let idx = i64::try_from(descriptor.idx).map_err(|_| ())?;
        let size = descriptor
            .size_decimal
            .as_deref()
            .map(|value| value.parse::<i64>().map_err(|_| ()))
            .transpose()?;
        if size.is_some_and(|v| v < 0) {
            return Err(());
        }
        let provider_media_id = text("provider_media_id")?
            .map(|value| {
                let (prefix, numeric) = value.split_once(':').ok_or(())?;
                if !matches!(
                    (kind, prefix),
                    ("photo", "photo") | ("doc" | "document" | "voice" | "video", "document")
                ) || !numeric
                    .parse::<i64>()
                    .is_ok_and(|v| v != 0 && v.to_string() == numeric)
                {
                    return Err(());
                }
                Ok(value.to_owned())
            })
            .transpose()?;
        result.push(PassiveTelegramAttachment {
            idx,
            kind: kind.into(),
            content_type: text("content_type")?
                .filter(|v| !v.is_empty())
                .unwrap_or("application/octet-stream")
                .into(),
            filename: text("filename")?
                .filter(|v| !v.is_empty())
                .map(str::to_owned)
                .unwrap_or_else(|| format!("attachment-{idx}")),
            size,
            provider_media_id,
        });
    }
    Ok(result)
}
fn finish(
    account: &str,
    message: &DecodedInbox<'_>,
    original_at: Option<f64>,
    cursor: Option<String>,
    outgoing_origin: Option<PassiveOutgoingOrigin>,
) -> Result<PassiveTelegramIncoming, ()> {
    let m = &message.metadata;
    let peer = m
        .peer_id
        .parse::<i64>()
        .ok()
        .filter(|v| *v != 0 && v.to_string() == m.peer_id)
        .ok_or(())?;
    let direction = if outgoing_origin.is_some() {
        Direction::Outgoing
    } else {
        Direction::Incoming
    };
    let suffix = telegram_direct_frame::lexical_suffix_start(m, account, direction).ok_or(())?;
    let id = m.message_id[suffix..].rsplit_once(':').ok_or(())?.1;
    if !positive_id(id)
        || m.reconciliation != outgoing_origin.is_some()
        || m.sender_is_bot
        || (outgoing_origin.is_some() && !message.attachments.is_empty())
        || (outgoing_origin.is_some()
            && (message.peer_profile.is_some() || !m.sender_name.is_empty()))
        || !message.conversation_title.is_empty()
        || !message.outbox_receipt.is_empty()
        || (!message.provider_reply_to.is_empty() && !positive_id(&message.provider_reply_to))
        || (!message.provider_thread_id.is_empty() && !positive_id(&message.provider_thread_id))
    {
        return Err(());
    }
    let kind = match m.conversation_kind {
        ConversationKind::Unspecified => {
            if peer > 0 {
                "direct"
            } else {
                "unknown"
            }
        }
        ConversationKind::Direct => {
            if peer > 0 {
                "direct"
            } else {
                "unknown"
            }
        }
        ConversationKind::Group => "group",
        ConversationKind::Channel => "channel",
        ConversationKind::Unknown => "unknown",
        ConversationKind::TelegramBot => return Err(()),
    };
    Ok(PassiveTelegramIncoming {
        account: account.to_owned(),
        message_id: m.message_id.clone(),
        legacy_suffix: m.message_id[suffix..].to_owned(),
        peer: m.peer_id.clone(),
        sender: m.sender.clone(),
        body: message.body.clone(),
        received_at: m.received_at,
        original_at,
        edited_at: (m.edited_at != 0.0).then_some(m.edited_at),
        provider_read: m.provider_read,
        reply_to: message.provider_reply_to.clone(),
        thread_id: message.provider_thread_id.clone(),
        kind,
        cursor,
        outgoing_origin,
        attachments: passive_attachments(message)?,
        voice_retry_payload: None,
        profile: message.peer_profile.as_ref().map(|fields| {
            let get = |key| fields.get(key).cloned().unwrap_or_default();
            PassiveTelegramProfile {
                username: get("username"),
                first_name: get("first_name"),
                last_name: get("last_name"),
                phone: get("phone"),
            }
        }),
        sender_name: m.sender_name.clone(),
    })
}
pub fn project_passive_incoming(
    payload: &Value,
    arrival: f64,
) -> Result<PassiveTelegramIncoming, ()> {
    match telegram_direct_frame::decode(payload, arrival).map_err(|_| ())? {
        Frame::Direct(frame) => {
            if frame.claimed_route.as_str() != Some("telegram") {
                return Err(());
            }
            let original = if frame.message().metadata.timestamp_origin == TimestampOrigin::Supplied
            {
                native_number(payload.get("message").and_then(|v| v.get("received_at")))
            } else {
                None
            };
            finish(frame.claimed_account, frame.message(), original, None, None)
        }
        Frame::EventRequiresSeparateHandler => {
            let event = telegram_native_event::decode(payload).map_err(|_| ())?;
            let EventShape::NewMessage {
                outgoing,
                outgoing_origin_claim,
                peer_id,
                id,
                body,
                raw_date,
                sender_id,
                reply_to_msg_id,
                ..
            } = event.kind
            else {
                return Err(());
            };
            let peer = scalar(peer_id)?;
            let id = scalar(id)?;
            let sender = if outgoing {
                peer.clone()
            } else {
                match sender_id {
                    None | Some(Value::Null) => peer.clone(),
                    Some(Value::String(s)) if s.is_empty() => peer.clone(),
                    Some(Value::Number(n)) if n.as_i64() == Some(0) => peer.clone(),
                    Some(v) => scalar(v)?,
                }
            };
            let outgoing_origin = if outgoing {
                Some(match outgoing_origin_claim.and_then(Value::as_str) {
                    Some("connector") => PassiveOutgoingOrigin::Connector,
                    Some("unattributed") => PassiveOutgoingOrigin::Unattributed,
                    _ => return Err(()),
                })
            } else {
                None
            };
            let received = telegram_event_date::timestamp(raw_date).map_err(|_| ())?;
            let envelope = json!({"schema":"universal.inbox.message.v1","source":"telegram",
                "message_id":format!("{}|{peer}:{id}",event.claimed_account),
                "sender":sender,"peer_id":peer,"body":body.as_str().ok_or(())?,"direction":if outgoing {"outgoing"} else {"incoming"},
                "received_at":received,"provider_reply_to":reply_to_msg_id,"reconciliation":outgoing});
            let decoded = inbox_envelope::decode(&envelope, arrival).map_err(|_| ())?;
            let mut projected = finish(
                event.claimed_account,
                &decoded,
                Some(received),
                Some(event.cursor.to_owned()),
                outgoing_origin,
            )?;
            if !outgoing {
                let raw = &payload["event"]["message"];
                if raw["media"]["kind"].as_str() == Some("voice") {
                    let media = &raw["media"];
                    // The existing session-host accepts its opaque handle only
                    // as a nonempty string of at most 512 bytes. Keep it private.
                    let handle = media["media_handle"].as_str().filter(|v| {
                        !v.is_empty() && v.len() <= 512 && !v.chars().any(char::is_control)
                    }).ok_or(())?;
                    let mime = ["mime_type", "content_type"].into_iter()
                        .find_map(|name| media.get(name).filter(|v| !v.is_null() && v.as_str() != Some("")))
                        .map(|v| v.as_str().ok_or(())).transpose()?.unwrap_or("audio/ogg");
                    if mime.len() > 128 || !mime.starts_with("audio/") || !mime.is_ascii()
                        || mime.chars().any(char::is_control) { return Err(()); }
                    projected.body = "[Voice message]".into();
                    projected.attachments.push(PassiveTelegramAttachment {
                        idx: 0, kind: "voice".into(), content_type: mime.into(),
                        filename: "attachment-0".into(), size: None, provider_media_id: None,
                    });
                    // Retain only the exact existing legacy private retry contract,
                    // not arbitrary event enrichment or connector credentials.
                    projected.voice_retry_payload = Some(json!({
                        "route_id":"telegram", "account_id":event.claimed_account,
                        "event":{"event_type":"new_message","cursor":event.cursor,
                            "message":{"id":raw["id"],"peer_id":raw["peer_id"],
                                "message":raw["message"],"date":raw["date"],"outgoing":false,
                                "sender_id":raw["sender_id"],"reply_to_msg_id":raw["reply_to_msg_id"],
                                "media":{"kind":"voice","media_handle":handle,"mime_type":mime}}}
                    }));
                }
            }
            Ok(projected)
        }
    }
}
/// An observation only; the storage caller must already prove exact same
/// account/source/room/record and immutable incoming direction.
pub fn newer_edit_observed(
    prior_at: f64,
    prior_edit: Option<f64>,
    original: Option<f64>,
    incoming_edit: Option<f64>,
) -> bool {
    telegram_replay_version::observe(&SameRecordReplayFacts {
        prior_received_at: prior_at,
        prior_direction: telegram_replay_version::Direction::Incoming,
        prior_edited_at: prior_edit,
        incoming_direction: telegram_replay_version::Direction::Incoming,
        original_native_at: original
            .map_or(OriginalNativeTime::Unavailable, OriginalNativeTime::Float),
        incoming_edited_at: incoming_edit,
    }) == VersionObservation::NewerEditObserved
}
/// Control events from the exact existing passive connector envelope. The
/// provider cursor is still an untrusted echo, not a local ACK or permission.
pub enum PassiveTelegramControl {
    OutboxRead {
        account: String,
        cursor: String,
        peer: String,
        maximum: Option<i64>,
    },
    GapDetected {
        account: String,
        cursor: String,
    },
}
pub fn project_passive_control(payload: &Value) -> Result<Option<PassiveTelegramControl>, ()> {
    if payload.get("event").is_none() {
        return Ok(None);
    }
    let event = telegram_native_event::decode(payload).map_err(|_| ())?;
    match event.kind {
        EventShape::OutboxRead { peer_id, max_id } => {
            let peer = scalar(peer_id)?;
            if !event.claimed_account.starts_with("telegram:")
                || !peer
                    .parse::<i64>()
                    .is_ok_and(|v| v != 0 && v.to_string() == peer)
            {
                return Err(());
            }
            let maximum = if max_id.is_null() {
                None
            } else {
                Some(max_id.as_i64().filter(|v| *v >= 0).ok_or(())?)
            };
            Ok(Some(PassiveTelegramControl::OutboxRead {
                account: event.claimed_account.into(),
                cursor: event.cursor.into(),
                peer,
                maximum,
            }))
        }
        EventShape::GapDetected => Ok(Some(PassiveTelegramControl::GapDetected {
            account: event.claimed_account.into(),
            cursor: event.cursor.into(),
        })),
        EventShape::NewMessage { .. } => Ok(None),
    }
}

#[cfg(test)]
#[path = "telegram_passive_projection_tests.rs"]
mod tests;
