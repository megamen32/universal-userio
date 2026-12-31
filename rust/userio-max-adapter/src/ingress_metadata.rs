//! Ordinary MAX worker ingress metadata from the existing selected raw
//! history row, BEFORE the SDK hashes its message ID. No body/attachment
//! access, provider lookup, account admission, route, cursor bytes or writes.
use super::{scalar, truthy, ReadError};
use serde_json::Value;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ReconciliationHint {
    Required,
    NotIndicated, // never means dispatch permission
}

/// Already trusted observations from the existing worker/store. No cursor
/// value or record is returned. Present includes the legacy empty cursor.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum HistoryObservation {
    Missing,
    Present {
        already_stored: bool,
        strictly_before_cursor: bool,
    },
}

impl HistoryObservation {
    pub(crate) fn reconciliation(self) -> ReconciliationHint {
        match self {
            Self::Missing
            | Self::Present {
                already_stored: true,
                ..
            }
            | Self::Present {
                strictly_before_cursor: true,
                ..
            } => ReconciliationHint::Required,
            Self::Present { .. } => ReconciliationHint::NotIndicated,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Direction {
    Incoming,
    Outgoing,
}

#[derive(Debug, PartialEq)]
pub(crate) struct IngressMetadata<'a> {
    pub message_id: String,
    pub sender: String,
    pub peer_id: &'a str,
    pub received_at: f64,
    pub edited_at: f64,
    pub direction: Direction,
    pub kind: &'static str,
    pub provider_reply_to: String,
    pub reconciliation: ReconciliationHint,
}

/// Legacy ingress divides numeric milliseconds directly, unlike the SDK's
/// integer date projection. Exact ordinary integer times (representable
/// without rounding before division) and finite floats are supported.
/// Unverified enormous integer lexemes refuse rather than approximate.
fn numeric_milliseconds(value: &Value, field: &'static str) -> Result<f64, ReadError> {
    let value = match value {
        Value::Bool(v) => {
            if *v {
                1.0
            } else {
                0.0
            }
        } // Python isinstance(bool,int)
        Value::Number(n) => {
            if n.as_i64().is_some_and(|v| v.unsigned_abs() > (1u64 << 53))
                || n.as_u64().is_some_and(|v| v > (1u64 << 53))
            {
                return Err(ReadError::InvalidField(field));
            }
            n.as_f64().ok_or(ReadError::InvalidField(field))?
        }
        _ => return Err(ReadError::InvalidField(field)),
    };
    if !value.is_finite() {
        return Err(ReadError::InvalidField(field));
    }
    Ok(value)
}

/// Metadata part of message_envelope + envelope_for + poll_personal_max.
/// Caller already owns selected raw account/peer/message and observation
/// facts. None only means missing native id; Some is NOT proof that a body
/// exists or the row may be imported. Never recover the native id from SDK hash.
pub(crate) fn project<'a>(
    trusted_account_ref: &str,
    trusted_peer: &'a str,
    trusted_own: &str,
    chat_type: Option<&str>,
    row: &Value,
    history: HistoryObservation,
) -> Result<Option<IngressMetadata<'a>>, ReadError> {
    if !row.is_object() {
        return Err(ReadError::InvalidField("row"));
    }
    let id = &row["id"];
    if id.is_null() {
        return Ok(None);
    }
    let id = scalar(id, "id")?;
    let timestamp = numeric_milliseconds(&row["time"], "time")?;
    if timestamp <= 0.0 {
        return Err(ReadError::InvalidField("time"));
    }
    let edited = if truthy(&row["updateTime"]) {
        numeric_milliseconds(&row["updateTime"], "updateTime")? / 1000.0
    } else {
        0.0
    };
    let sender = if row["sender"].is_null() {
        trusted_peer.to_owned()
    } else {
        scalar(&row["sender"], "sender")?
    };
    let direction = if truthy(&row["out"]) || sender == trusted_own {
        Direction::Outgoing
    } else {
        Direction::Incoming
    };
    let mut reply = String::new();
    if let Some(link) = row["link"].as_object() {
        if link.get("type").and_then(Value::as_str) == Some("REPLY") {
            let nested = link
                .get("message")
                .and_then(Value::as_object)
                .and_then(|item| item.get("id"));
            if let Some(value) = link
                .get("messageId")
                .filter(|v| truthy(v))
                .or_else(|| nested.filter(|v| truthy(v)))
            {
                reply = scalar(value, "reply_id")?;
            }
        }
    }
    let message_id = if trusted_account_ref == "max" {
        format!("max-{trusted_peer}-{id}")
    } else {
        format!("{trusted_account_ref}|{trusted_peer}:{id}")
    };
    Ok(Some(IngressMetadata {
        message_id,
        sender,
        peer_id: trusted_peer,
        received_at: timestamp / 1000.0,
        edited_at: edited,
        direction,
        kind: if matches!(chat_type, Some("CHAT" | "GROUP")) {
            "group"
        } else {
            "direct"
        },
        provider_reply_to: reply,
        reconciliation: history.reconciliation(),
    }))
}

#[cfg(test)]
#[path = "ingress_metadata_tests.rs"]
mod tests;
