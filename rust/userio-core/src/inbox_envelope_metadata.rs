//! Structural metadata portion of adapters.inbox_message_from_envelope.
//! No message body, attachments, profile, account identity or effects are
//! read here. Successful decoding is not route eligibility or admission.
//! Existing trusted ingress caller owns content and original raw timestamp
//! evidence; the projected REAL timestamp is not an edit replay proof.

use serde_json::Value;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Direction {
    Incoming,
    Outgoing,
    System,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ConversationKind {
    Unspecified,
    Direct,
    Group,
    Channel,
    Unknown,
    TelegramBot,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum TimestampOrigin {
    ArrivalFallback,
    Supplied,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Metadata {
    pub source: String,
    pub message_id: String,
    pub sender: String,
    pub sender_name: String,
    pub received_at: f64,
    pub timestamp_origin: TimestampOrigin,
    pub provider_read: Option<bool>,
    pub direction: Direction,
    pub conversation_kind: ConversationKind,
    pub peer_id: String,
    pub reconciliation: bool,
    pub sender_is_bot: bool,
    pub edited_at: f64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum DecodeError {
    UnsupportedSchema,
    UnsupportedSource,
    MissingIdentity,
    InvalidReceivedAt,
    InvalidProviderRead,
    InvalidDirection,
    InvalidKind,
    PeerTooLong,
    InvalidReconciliation,
    InvalidSenderIsBot,
    InvalidEditType,
    InvalidEditValue,
    UnsupportedMetadataValue,
}

impl DecodeError {
    pub(crate) fn legacy_message(self) -> &'static str {
        match self {
            Self::UnsupportedSchema => "unsupported inbox schema",
            Self::UnsupportedSource => "unsupported message source",
            Self::MissingIdentity => "inbox message requires message_id and sender",
            Self::InvalidReceivedAt => "received_at must be a positive finite unix timestamp",
            Self::InvalidProviderRead => "provider_read must be a boolean or null",
            Self::InvalidDirection => "unsupported message direction",
            Self::InvalidKind => "unsupported conversation_kind",
            Self::PeerTooLong => "peer_id must be at most 128 characters",
            Self::InvalidReconciliation => "reconciliation must be a boolean",
            Self::InvalidSenderIsBot => "sender_is_bot must be a boolean",
            Self::InvalidEditType => "edited_at must be a unix timestamp number",
            Self::InvalidEditValue => "edited_at must not be negative",
            Self::UnsupportedMetadataValue => "unsupported metadata value",
        }
    }
}

pub(crate) fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(v) => *v,
        Value::Number(v) => v.as_f64().is_some_and(|n| n != 0.0),
        Value::String(v) => !v.is_empty(),
        Value::Array(v) => !v.is_empty(),
        Value::Object(v) => !v.is_empty(),
    }
}

pub(crate) fn python_whitespace(c: char) -> bool {
    c.is_whitespace() || matches!(c, '\u{001c}'..='\u{001f}')
}

pub(crate) fn python_trim(value: &str) -> &str {
    value.trim_matches(python_whitespace)
}

/// Preserve ordinary Python str(value or default). Arbitrary object repr and
/// floating-point textual reference coercions are not typed provider IDs;
/// refuse unsupported forms rather than invent a different stable reference.
pub(crate) fn raw_scalar_text(value: Option<&Value>, default: &str) -> Result<String, DecodeError> {
    let Some(value) = value.filter(|v| truthy(v)) else {
        return Ok(default.to_owned());
    };
    scalar_text(value)
}

/// Direct Python str(value), used by the legacy filtered peer profile rather
/// than its usual str(value or default) envelope coercion.
pub(crate) fn scalar_text(value: &Value) -> Result<String, DecodeError> {
    match value {
        Value::String(v) => Ok(v.clone()),
        Value::Null => Ok("None".to_owned()),
        Value::Bool(v) => Ok(if *v { "True" } else { "False" }.to_owned()),
        Value::Number(v) if v.is_i64() || v.is_u64() => Ok(v.to_string()),
        _ => Err(DecodeError::UnsupportedMetadataValue),
    }
}

fn text(value: Option<&Value>, default: &str) -> Result<String, DecodeError> {
    Ok(python_trim(&raw_scalar_text(value, default)?).to_owned())
}

fn source_supported(source: &str) -> bool {
    matches!(
        source,
        "telegram"
            | "matrix"
            | "whatsapp"
            | "vk"
            | "phone"
            | "sms"
            | "email"
            | "gmail"
            | "chatgpt"
            | "max"
            | "yandex"
            | "dion"
    ) || ["gmail:", "email:", "matrix:", "chatgpt:"]
        .iter()
        .any(|prefix| source.starts_with(*prefix))
}

fn boolean(value: Option<&Value>, error: DecodeError) -> Result<bool, DecodeError> {
    match value {
        None => Ok(false),
        Some(Value::Bool(v)) => Ok(*v),
        _ => Err(error),
    }
}

/// Decode ordinary metadata in legacy validation order before attachment or
/// body processing. The arrival fallback comes from the existing caller.
pub(crate) fn decode(payload: &Value, arrival: f64) -> Result<Metadata, DecodeError> {
    if payload.get("schema").and_then(Value::as_str) != Some("universal.inbox.message.v1") {
        return Err(DecodeError::UnsupportedSchema);
    }
    let source = text(payload.get("source"), "")?.to_lowercase();
    let message_id = text(payload.get("message_id"), "")?;
    let sender = text(payload.get("sender"), "")?;
    if !source_supported(&source) {
        return Err(DecodeError::UnsupportedSource);
    }
    if message_id.is_empty() || sender.is_empty() {
        return Err(DecodeError::MissingIdentity);
    }
    let (received_at, timestamp_origin) = match payload.get("received_at") {
        Some(value) => (
            value
                .as_f64()
                .filter(|v| v.is_finite() && *v > 0.0)
                .ok_or(DecodeError::InvalidReceivedAt)?,
            TimestampOrigin::Supplied,
        ),
        None if arrival.is_finite() => (arrival, TimestampOrigin::ArrivalFallback),
        None => return Err(DecodeError::InvalidReceivedAt),
    };
    let provider_read = match payload.get("provider_read") {
        None | Some(Value::Null) => None,
        Some(Value::Bool(v)) => Some(*v),
        _ => return Err(DecodeError::InvalidProviderRead),
    };
    let sender_name = text(payload.get("sender_name"), "")?;
    let direction = match text(payload.get("direction"), "incoming")?
        .to_lowercase()
        .as_str()
    {
        "incoming" => Direction::Incoming,
        "outgoing" => Direction::Outgoing,
        "system" => Direction::System,
        _ => return Err(DecodeError::InvalidDirection),
    };
    let conversation_kind = match text(payload.get("conversation_kind"), "")?
        .to_lowercase()
        .as_str()
    {
        "" => ConversationKind::Unspecified,
        "direct" => ConversationKind::Direct,
        "group" => ConversationKind::Group,
        "channel" => ConversationKind::Channel,
        "unknown" => ConversationKind::Unknown,
        "telegram_bot" => ConversationKind::TelegramBot,
        _ => return Err(DecodeError::InvalidKind),
    };
    let peer_id = text(payload.get("peer_id"), "")?;
    if peer_id.chars().count() > 128 {
        return Err(DecodeError::PeerTooLong);
    }
    let reconciliation = boolean(
        payload.get("reconciliation"),
        DecodeError::InvalidReconciliation,
    )?;
    let sender_is_bot = boolean(
        payload.get("sender_is_bot"),
        DecodeError::InvalidSenderIsBot,
    )?;
    let edited_at = match payload.get("edited_at") {
        None | Some(Value::Null) => 0.0,
        Some(Value::String(v)) if v.is_empty() => 0.0,
        Some(value) => value.as_f64().ok_or(DecodeError::InvalidEditType)?,
    };
    if !edited_at.is_finite() || edited_at < 0.0 {
        return Err(DecodeError::InvalidEditValue);
    }
    Ok(Metadata {
        source,
        message_id,
        sender,
        sender_name,
        received_at,
        timestamp_origin,
        provider_read,
        direction,
        conversation_kind,
        peer_id,
        reconciliation,
        sender_is_bot,
        edited_at,
    })
}

#[cfg(test)]
#[path = "inbox_envelope_metadata_tests.rs"]
mod tests;
