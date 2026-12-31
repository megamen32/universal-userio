//! Actual ordinary personal MAX poll ingress projection from selected raw
//! Web v10 values. Existing metadata projection is reused; no owner grant,
//! write, cursor update, delivery receipt, SDK hash or provider call.
use crate::{
    ingress_metadata::{self, Direction, HistoryObservation, ReconciliationHint},
    max_session::{optional_field, timestamp, ObservedPersonalPeer},
    max_wire::WireValue as V,
    ReadError,
};
use serde_json::{Map, Value};
use std::collections::BTreeSet;
type Error = ReadError;
fn invalid(field: &'static str) -> Error {
    ReadError::InvalidField(field)
}
fn get<'a>(row: &'a V, name: &'static str) -> Result<Option<&'a V>, Error> {
    optional_field(row, name).map_err(|_| invalid(name))
}
fn uint(value: &V, allow_zero: bool, field: &'static str) -> Result<u64, Error> {
    let n = match value {
        V::Integer(n) => u64::try_from(*n).ok(),
        V::Text(s) => s.parse::<u64>().ok().filter(|n| n.to_string() == *s),
        _ => None,
    }
    .filter(|n| allow_zero || *n > 0)
    .ok_or_else(|| invalid(field))?;
    Ok(n)
}
fn signed_peer(value: &V) -> Result<i64, Error> {
    match value {
        V::Integer(n) => i64::try_from(*n).ok(),
        V::Text(s) => s.parse::<i64>().ok().filter(|n| n.to_string() == *s),
        _ => None,
    }
    .ok_or_else(|| invalid("peer"))
}
fn scalar_json(value: Option<&V>, field: &'static str) -> Result<Value, Error> {
    Ok(match value {
        None | Some(V::Nil) => Value::Null,
        Some(V::Bool(v)) => Value::Bool(*v),
        Some(V::Text(v)) => Value::String(v.clone()),
        Some(V::Integer(v)) => {
            if let Ok(n) = i64::try_from(*v) {
                Value::from(n)
            } else if let Ok(n) = u64::try_from(*v) {
                Value::from(n)
            } else {
                return Err(invalid(field));
            }
        }
        Some(V::Float(v)) => {
            Value::Number(serde_json::Number::from_f64(*v).ok_or_else(|| invalid(field))?)
        }
        _ => return Err(invalid(field)),
    })
}
fn optional_text(value: Option<&V>, field: &'static str) -> Result<String, Error> {
    match value {
        None | Some(V::Nil) => Ok(String::new()),
        Some(V::Text(s)) => Ok(s.clone()),
        _ => Err(invalid(field)),
    }
}
fn canonical_sender(value: &str) -> bool {
    value.parse::<i64>().is_ok_and(|n| n.to_string() == value)
        || value.parse::<u64>().is_ok_and(|n| n.to_string() == value)
}
fn link_json(value: Option<&V>) -> Result<Value, Error> {
    match value {
        None | Some(V::Nil) => Ok(Value::Null),
        Some(V::Map(_)) => {
            let link = value.unwrap();
            let mut selected = Map::new();
            for key in ["type", "messageId"] {
                selected.insert(key.into(), scalar_json(get(link, key)?, key)?);
            }
            if let Some(message) = get(link, "message")? {
                if let V::Map(_) = message {
                    let mut nested = Map::new();
                    nested.insert("id".into(), scalar_json(get(message, "id")?, "id")?);
                    selected.insert("message".into(), Value::Object(nested));
                } else if !matches!(message, V::Nil) {
                    return Err(invalid("link.message"));
                }
            }
            Ok(Value::Object(selected))
        }
        _ => Err(invalid("link")),
    }
}
/// Exact ordinary display metadata from the existing MAX inbox envelope.
/// No provider token, private content URL, transcript, or arbitrary ref.
pub struct ProjectedMaxAttachment {
    pub kind: String,
    pub content_type: Option<String>,
    pub filename: Option<String>,
    pub size: Option<i64>,
    pub src: Option<String>,
    pub attachment_id: Option<String>,
}
fn attachment_text(value: Option<&V>, field: &'static str) -> Result<Option<String>, Error> {
    match value {
        None | Some(V::Nil) => Ok(None),
        Some(V::Text(value)) if value.len() <= 4096 && !value.contains('\0') => {
            Ok((!value.is_empty()).then(|| value.clone()))
        }
        // Known typed display values only. Do not stringify unexpected
        // maps or opaque values into the ordinary persisted envelope.
        _ => Err(invalid(field)),
    }
}
fn attachment_id(value: Option<&V>) -> Result<Option<String>, Error> {
    match value {
        Some(V::Integer(value)) => Ok((*value != 0).then(|| value.to_string())),
        other => attachment_text(other, "attachment_id"),
    }
}
fn attachment_size(value: Option<&V>) -> Option<i64> {
    match value {
        Some(V::Integer(v)) => i64::try_from(*v).ok(),
        Some(V::Text(v)) => v.trim().parse::<i64>().ok(),
        Some(V::Bool(v)) => Some(i64::from(*v)),
        Some(V::Float(v)) if v.is_finite() && *v >= i64::MIN as f64 && *v < -(i64::MIN as f64) => {
            Some(*v as i64)
        }
        _ => None,
    }
}
/// The only supported public MAX attachment URL is the exact sticker host
/// and endpoint. More permissive URL syntax, fragments, duplicate or
/// unknown query keys and private signed/token URLs never cross this boundary.
fn public_sticker_src(value: &str) -> Option<String> {
    const PREFIX: &str = "https://i.oneme.ru/getSmile";
    if value.len() > 4096 || !value.is_ascii() {
        return None;
    }
    let rest = value.strip_prefix(PREFIX)?;
    if rest.is_empty() {
        return Some(value.to_owned());
    }
    let query = rest.strip_prefix('?')?;
    if query.is_empty() {
        return Some(value.to_owned());
    }
    let mut keys = BTreeSet::new();
    for field in query.split('&') {
        let (key, data) = field.split_once('=')?;
        if !matches!(key, "smileId" | "smileType")
            || !keys.insert(key)
            || data.is_empty()
            || !data
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~'))
        {
            return None;
        }
    }
    Some(value.to_owned())
}
fn project_attachments(value: Option<&V>) -> Result<Vec<ProjectedMaxAttachment>, Error> {
    let items = match value {
        None | Some(V::Nil) => return Ok(Vec::new()),
        Some(V::Array(items)) if items.len() <= 128 => items,
        _ => return Err(invalid("attaches")),
    };
    let mut attachments = Vec::new();
    for item in items {
        // Legacy normalized envelope discards non-dict items before
        // assigning contiguous attachment ordinals.
        if !matches!(item, V::Map(_)) {
            continue;
        }
        let kind = attachment_text(get(item, "_type")?, "_type")?
            .or(attachment_text(get(item, "type")?, "type")?)
            .unwrap_or_else(|| "unknown".into())
            .to_lowercase();
        let name = get(item, "name")?;
        let file_name = get(item, "fileName")?;
        // Presence (including null) of the last legacy field takes
        // precedence, never fall back to an earlier raw value.
        let filename = attachment_text(file_name.or(name), "filename")?;
        let content_type = attachment_text(get(item, "mimeType")?, "content_type")?;
        let size = attachment_size(get(item, "size")?);
        let mut id = None;
        for key in ["fileId", "photoId", "videoId", "audioId", "stickerId"] {
            if let Some(value) = get(item, key)? {
                id = Some(value);
            }
        }
        let attachment_id = attachment_id(id)?;
        let src = if kind == "sticker" {
            match get(item, "url")? {
                Some(V::Text(value)) => public_sticker_src(value),
                _ => None,
            }
        } else {
            None
        };
        attachments.push(ProjectedMaxAttachment {
            kind,
            content_type,
            filename,
            size,
            src,
            attachment_id,
        });
    }
    Ok(attachments)
}
pub struct ProjectedPersonalRow {
    pub message_id: String,
    pub native_message_id: u64,
    /// Opaque observed provider client CID, not the native message key or
    /// proof of any original draft submission. Never manufactures receipt.
    pub client_cid: Option<u64>,
    pub sender: String,
    pub body: String,
    pub timestamp_ms: i64,
    pub received_at: f64,
    pub edited_at: Option<f64>,
    pub direction: &'static str,
    pub provider_reply_to: String,
    /// Existing prior-cursor rule, before exact local stored-message fact.
    pub reconciliation_required: bool,
    pub attachments_present: bool,
    pub attachments: Vec<ProjectedMaxAttachment>,
}
pub struct ProjectedPersonalPage {
    pub account_ref: String,
    pub own_id: String,
    pub peer_id: i64,
    pub kind: &'static str,
    pub title: String,
    pub rows: Vec<ProjectedPersonalRow>,
    pub raw_count: usize,
    pub skipped: usize,
    pub prior_cursor: Option<String>,
    pub candidate_cursor: Option<i64>,
    pub reached: bool,
}
/// Projection remains untrusted data until the actual retained selected
/// account/provider source consumes it. Candidate covers the whole raw
/// page, including skipped rows; incomplete ingress must not advance it.
pub fn project_personal_ingress(
    observed: &ObservedPersonalPeer,
    account: &str,
    own: &str,
) -> Result<ProjectedPersonalPage, Error> {
    if own
        .parse::<u64>()
        .ok()
        .filter(|n| *n > 0 && n.to_string() == own)
        .is_none()
        || account != format!("max:{own}")
        || observed.raw_rows.len() > 800
    {
        return Err(invalid("scope"));
    }
    let peer = observed.peer_id.to_string();
    if signed_peer(get(&observed.raw_chat, "id")?.ok_or_else(|| invalid("chat.id"))?)?
        != observed.peer_id
    {
        return Err(invalid("peer"));
    }
    let chat_type = optional_text(get(&observed.raw_chat, "type")?, "type")?;
    let kind = if matches!(chat_type.as_str(), "CHAT" | "GROUP") {
        "group"
    } else {
        "direct"
    };
    let title = optional_text(get(&observed.raw_chat, "title")?, "title")?
        .chars()
        .take(256)
        .collect();
    let prior = match observed.prior_cursor.as_deref() {
        None | Some("") => 0,
        Some(s) => s
            .trim()
            .parse::<i64>()
            .map_err(|_| invalid("prior_cursor"))?,
    };
    let mut last_time = None;
    let mut skipped = 0;
    let mut seen = BTreeSet::new();
    let mut rows = Vec::new();
    for raw in &observed.raw_rows {
        let time = timestamp(raw).map_err(|_| invalid("time"))?;
        if last_time.is_some_and(|last| last > time) {
            return Err(invalid("order"));
        }
        last_time = Some(time);
        let id = get(raw, "id")?;
        if id.is_none() || matches!(id, Some(V::Nil)) {
            skipped += 1;
            continue;
        }
        let native_id = uint(id.unwrap(), false, "id")?;
        if !seen.insert(native_id) {
            return Err(invalid("duplicate id"));
        }
        let body = optional_text(get(raw, "text")?, "text")?;
        let attachments = project_attachments(get(raw, "attaches")?)?;
        let attachments_present = !attachments.is_empty();
        if body
            .trim_matches(|c: char| c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c))
            .is_empty()
            && !attachments_present
        {
            skipped += 1;
            continue;
        }
        let client_cid = match get(raw, "cid")? {
            None | Some(V::Nil) => None,
            Some(v) => Some(uint(v, true, "cid")?),
        };
        let mut selected = Map::new();
        for key in ["id", "sender", "time", "updateTime", "out"] {
            selected.insert(key.into(), scalar_json(get(raw, key)?, key)?);
        }
        selected.insert("link".into(), link_json(get(raw, "link")?)?);
        let history = if observed.prior_cursor.is_none() {
            HistoryObservation::Missing
        } else {
            HistoryObservation::Present {
                already_stored: false,
                strictly_before_cursor: time < prior,
            }
        };
        let metadata = ingress_metadata::project(
            account,
            &peer,
            own,
            Some(chat_type.as_str()),
            &Value::Object(selected),
            history,
        )?
        .ok_or_else(|| invalid("id"))?;
        if metadata.message_id != format!("{account}|{peer}:{native_id}")
            || metadata.kind != kind
            || !canonical_sender(&metadata.sender)
            || metadata.edited_at < 0.0
        {
            return Err(invalid("metadata"));
        }
        if !metadata.provider_reply_to.is_empty()
            && metadata
                .provider_reply_to
                .parse::<u64>()
                .ok()
                .filter(|n| *n > 0 && n.to_string() == metadata.provider_reply_to)
                .is_none()
        {
            return Err(invalid("reply"));
        }
        rows.push(ProjectedPersonalRow {
            message_id: metadata.message_id,
            native_message_id: native_id,
            client_cid,
            sender: metadata.sender,
            body,
            timestamp_ms: time,
            received_at: metadata.received_at,
            edited_at: (metadata.edited_at != 0.0).then_some(metadata.edited_at),
            direction: if metadata.direction == Direction::Outgoing {
                "outgoing"
            } else {
                "incoming"
            },
            provider_reply_to: metadata.provider_reply_to,
            reconciliation_required: metadata.reconciliation == ReconciliationHint::Required,
            attachments_present,
            attachments,
        });
    }
    let expected = if observed.reached {
        last_time.map(|t| t.max(prior))
    } else {
        None
    };
    if observed.candidate_cursor != expected || observed.prior_cursor.is_none() && !observed.reached
    {
        return Err(invalid("candidate_cursor"));
    }
    Ok(ProjectedPersonalPage {
        account_ref: account.to_owned(),
        own_id: own.to_owned(),
        peer_id: observed.peer_id,
        kind,
        title,
        rows,
        raw_count: observed.raw_rows.len(),
        skipped,
        prior_cursor: observed.prior_cursor.clone(),
        candidate_cursor: observed.candidate_cursor,
        reached: observed.reached,
    })
}
