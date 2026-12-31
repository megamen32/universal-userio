//! Ordinary MAX read adapter over an already-established transport.
//! No session setup, account selection, network client, sends, or storage.
//! The JSON DTO mirrors the legacy adapter SDK, including UTC ISO date
//! strings and opaque message IDs hashed into the existing 48-bit ID domain.
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::convert::Infallible;
use time::OffsetDateTime;

pub mod bound_history;
pub mod max_wire;
pub mod max_session;
pub mod max_web_socket;
mod catchup_state;
pub mod bound_catalog;
mod ingress_metadata;
mod max_sticker_metadata;
pub mod personal_ingress;

#[derive(Debug, PartialEq, Eq)]
pub enum ReadError<E = Infallible> {
    Transport(E),
    InvalidField(&'static str),
}

/// The legacy adapter's ordinary history boundary. A caller supplies the
/// already-authorized peer and established client; nothing here opens it.
pub trait ReadTransport {
    type Error;
    fn history(&mut self, peer: &str, backward: i64) -> Result<Vec<Value>, Self::Error>;
}

pub fn stable_ref_id(message_id: &str) -> u64 {
    let digest = Sha256::digest(message_id.as_bytes());
    u64::from_be_bytes([
        0, 0, digest[0], digest[1], digest[2], digest[3], digest[4], digest[5],
    ])
}

fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(v) => *v,
        Value::Number(v) => v.as_f64().is_some_and(|v| v != 0.0),
        Value::String(v) => !v.is_empty(),
        Value::Array(v) => !v.is_empty(),
        Value::Object(v) => !v.is_empty(),
    }
}

fn scalar<E>(value: &Value, field: &'static str) -> Result<String, ReadError<E>> {
    match value {
        Value::String(v) => Ok(v.clone()),
        Value::Bool(true) => Ok("True".into()),
        Value::Bool(false) => Ok("False".into()),
        Value::Null => Ok("None".into()),
        Value::Number(v) if v.is_i64() || v.is_u64() => Ok(v.to_string()),
        // Ordinary provider text/identity fields are scalar strings or
        // integers. Do not silently invent Python repr for malformed shapes.
        _ => Err(ReadError::InvalidField(field)),
    }
}

fn scalar_or<E>(
    value: &Value,
    fallback: &str,
    field: &'static str,
) -> Result<String, ReadError<E>> {
    if truthy(value) {
        scalar(value, field)
    } else {
        Ok(fallback.into())
    }
}

fn whitespace(c: char) -> bool {
    c.is_whitespace() || ('\u{001c}'..='\u{001f}').contains(&c)
}

fn integer_string(s: &str) -> Option<i64> {
    let s = s.trim_matches(whitespace);
    let digits = s.strip_prefix(['+', '-']).unwrap_or(s);
    if digits.is_empty()
        || digits
            .split('_')
            .any(|p| p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit()))
    {
        return None;
    }
    s.replace('_', "").parse().ok()
}

fn integer(value: &Value) -> Option<i64> {
    match value {
        Value::Bool(v) => Some(i64::from(*v)),
        Value::String(s) => integer_string(s),
        Value::Number(n) => {
            if let Some(v) = n.as_i64() {
                return Some(v);
            }
            if let Some(v) = n.as_u64() {
                return i64::try_from(v).ok();
            }
            let v = n.as_f64()?.trunc();
            (v >= i64::MIN as f64 && v < -(i64::MIN as f64)).then_some(v as i64)
        }
        _ => None,
    }
}

fn date<E>(value: &Value) -> Result<Option<String>, ReadError<E>> {
    if !truthy(value) {
        return Ok(None);
    }
    let ms = integer(value).ok_or(ReadError::InvalidField("time"))?;
    // datetime.fromtimestamp(int(ms) / 1000, tz=UTC) receives an f64;
    // split before rounding to microsecond precision, including negatives.
    let seconds = ms as f64 / 1000.0;
    let floor = seconds.floor();
    let micros = ((seconds - floor) * 1_000_000.0).round_ties_even() as i128;
    let nanos = (floor as i128 * 1_000_000 + micros) * 1000;
    let dt = OffsetDateTime::from_unix_timestamp_nanos(nanos)
        .map_err(|_| ReadError::InvalidField("time"))?;
    if dt.year() < 1 {
        return Err(ReadError::InvalidField("time"));
    }
    let mut stamp = format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}",
        dt.year(),
        u8::from(dt.month()),
        dt.day(),
        dt.hour(),
        dt.minute(),
        dt.second()
    );
    if dt.microsecond() != 0 {
        stamp.push_str(&format!(".{:06}", dt.microsecond()));
    }
    stamp.push_str("+00:00");
    Ok(Some(stamp))
}

fn message_id<E>(row: &Value) -> Result<u64, ReadError<E>> {
    let row = row.as_object().ok_or(ReadError::InvalidField("row"))?;
    let id = row.get("id").unwrap_or(&Value::Null);
    Ok(stable_ref_id(&scalar_or::<E>(id, "", "id")?))
}

fn project_message<E>(peer: &str, row: &Value, own_sender: &str) -> Result<Value, ReadError<E>> {
    let id = message_id::<E>(row)?;
    let sender = if row["sender"].is_null() {
        String::new()
    } else {
        scalar(&row["sender"], "sender")?
    };
    Ok(json!({
        "chat_id":peer,"id":id,"text":scalar_or::<E>(&row["text"], "", "text")?,
        "sender_id":sender,"date":date::<E>(&row["time"])?,
        "out":truthy(&row["out"]) || (!row["sender"].is_null() && sender == own_sender),
        "media_type":null,"filename":null,"caption":null,"buttons":[],
        "reply_to_msg_id":null,"provider_message_id":null,"provider_reply_to_message_id":null
    }))
}

/// Legacy uses limit or 100, projects all returned rows before slicing,
/// preserves provider ordering and never retries a failed transport.
pub fn read_chat<T: ReadTransport>(
    transport: &mut T,
    peer: &str,
    limit: Option<i64>,
    own_sender: &str,
) -> Result<Vec<Value>, ReadError<T::Error>> {
    let limit = limit.filter(|v| *v != 0).unwrap_or(100);
    let rows = transport
        .history(peer, limit)
        .map_err(ReadError::Transport)?;
    let mut output = rows
        .iter()
        .map(|row| project_message(peer, row, own_sender))
        .collect::<Result<Vec<_>, _>>()?;
    let keep = if limit < 0 {
        output
            .len()
            .saturating_sub(usize::try_from(limit.unsigned_abs()).unwrap_or(usize::MAX))
    } else {
        usize::try_from(limit).unwrap_or(usize::MAX)
    };
    output.truncate(keep);
    Ok(output)
}

/// Exact existing reference lookup reads at most the ordinary history
/// request, returning the first matching ID; other message content is not
/// projected, even if a nonmatching row would fail normalization.
pub fn read_message<T: ReadTransport>(
    transport: &mut T,
    peer: &str,
    id: u64,
    own_sender: &str,
) -> Result<Option<Value>, ReadError<T::Error>> {
    let rows = transport.history(peer, 100).map_err(ReadError::Transport)?;
    for row in &rows {
        if message_id(row)? == id {
            return project_message(peer, row, own_sender).map(Some);
        }
    }
    Ok(None)
}

/// Projection of ordinary catalog rows and already-resolved display titles.
/// Catalog discovery/contact lookup remains outside this adapter module.
pub fn project_catalog(
    rows: &[Value],
    titles: &BTreeMap<String, String>,
) -> Result<Vec<Value>, ReadError> {
    let mut projected = Vec::new();
    for row in rows {
        if !row.is_object() {
            return Err(ReadError::InvalidField("row"));
        }
        let id = scalar_or(&row["id"], "", "id")?;
        if id.is_empty() {
            continue;
        }
        let title = match titles.get(&id).filter(|v| !v.is_empty()) {
            Some(t) => t.clone(),
            None => scalar_or(&row["title"], &id, "title")?,
        };
        let raw_kind = scalar_or(&row["type"], "", "type")?.to_uppercase();
        let kind = if raw_kind.starts_with("GROUP") || raw_kind == "CHAT" {
            "group"
        } else if raw_kind.starts_with("CHANNEL") {
            "channel"
        } else {
            "dm"
        };
        let unread = if truthy(&row["newMessages"]) {
            integer(&row["newMessages"]).ok_or(ReadError::InvalidField("newMessages"))?
        } else {
            0
        };
        projected.push(
            json!({"id":id,"title":title,"kind":kind,"username":null,"unread_count":unread.max(0)}),
        );
    }
    Ok(projected)
}
