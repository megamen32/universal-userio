//! Exact retained draft details from the already admitted, post-expiry
//! ordinary history snapshot. No expiry/write, send, or authority operation.
use super::OrdinaryEnrichmentError;
use crate::AdmittedOwner;
use rusqlite::{params, Connection, Row};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

type Error = OrdinaryEnrichmentError;
const INVALID: Error = Error::InvalidStoredFacts;

fn parsed(value: &str) -> Result<Value, Error> {
    serde_json::from_str(if value.is_empty() { "{}" } else { value }).map_err(|_| INVALID)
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

fn finite_timestamp(value: Option<f64>) -> Result<Value, Error> {
    match value {
        None => Ok(Value::Null),
        Some(value) if value.is_finite() => Ok(json!(value)),
        Some(_) => Err(INVALID),
    }
}

fn reconciliation(db: &Connection, user: &str, draft: &str) -> Result<Vec<Value>, Error> {
    let mut statement = db.prepare(
        "SELECT checked_at,automatic,previous_status,previous_delivery_state,new_status,
                new_delivery_state,resolution,reason,evidence_json
         FROM draft_delivery_reconciliation_events WHERE user_id=?1 AND draft_id=?2
         ORDER BY event_id DESC LIMIT 20",
    )?;
    let mut rows = statement.query(params![user, draft])?;
    let mut events = Vec::new();
    while let Some(r) = rows.next()? {
        events.push(json!({
            "checked_at": finite_timestamp(r.get(0)?)?,
            "automatic": r.get::<_, i64>(1)? != 0,
            "previous_status": r.get::<_, String>(2)?,
            "previous_delivery_state": r.get::<_, String>(3)?,
            "new_status": r.get::<_, String>(4)?,
            "new_delivery_state": r.get::<_, String>(5)?,
            "resolution": r.get::<_, String>(6)?,
            "reason": r.get::<_, String>(7)?,
            "evidence": parsed(&r.get::<_, String>(8)?)?,
        }));
    }
    Ok(events)
}

// Python uses its float repr in the SHA256 input. Restrict this proof to
// exactly representable quarter-second values in the ordinary fixed-point
// range; never claim stale solely because Rust may serialize another float
// differently. Unsupported fingerprint frames leave completion unavailable.
fn fingerprint_time(value: Option<f64>) -> Result<Option<Value>, Error> {
    match value {
        None => Ok(Some(Value::Null)),
        Some(v) if v.is_finite() && v.abs() < 1e12 && (v * 4.0).fract() == 0.0 => {
            Ok(Some(json!(v)))
        }
        Some(v) if !v.is_finite() => Err(INVALID),
        Some(_) => Ok(None),
    }
}

fn fingerprint_message(r: &Row<'_>, anchor: bool) -> Result<Option<Value>, Error> {
    let Some(received) = fingerprint_time(r.get(4)?)? else {
        return Ok(None);
    };
    let Some(edited) = fingerprint_time(r.get(5)?)? else {
        return Ok(None);
    };
    // These are Python sort_keys=True keys; serde_json's default map ordering
    // also sorts keys. Explicit order here protects the contract if the
    // preserve_order feature is ever enabled by another dependency.
    let mut value = serde_json::Map::new();
    value.insert("body".into(), json!(r.get::<_, String>(2)?));
    if anchor {
        value.insert("deleted_at".into(), Value::Null);
    }
    value.insert("direction".into(), json!(r.get::<_, String>(3)?));
    value.insert("edited_at".into(), edited);
    value.insert("message_id".into(), json!(r.get::<_, String>(1)?));
    value.insert("received_at".into(), received);
    value.insert("source".into(), json!(r.get::<_, String>(0)?));
    Ok(Some(Value::Object(value)))
}

fn context_status(
    db: &Connection,
    user: &str,
    canonical: &str,
    saved: &Value,
) -> Result<Option<&'static str>, Error> {
    let source = saved["source"].as_str().ok_or(INVALID)?;
    let message = saved["message_id"].as_str().ok_or(INVALID)?;
    // Legacy reply_context_snapshot resolves the canonical input once more.
    // Preserve this single lookup (not recursive alias chasing).
    let conversation: String = db.query_row(
        "SELECT COALESCE((SELECT canonical_id FROM phone_conversation_aliases
          WHERE user_id=?1 AND old_id=?2),?2)",
        params![user, canonical],
        |r| r.get(0),
    )?;
    let mut statement = db.prepare(
        "SELECT source,message_id,body,direction,received_at,edited_at,deleted_at
         FROM messages WHERE user_id=?1 AND conversation_id=?2 AND source=?3 AND message_id=?4",
    )?;
    let mut rows = statement.query(params![user, conversation, source, message])?;
    let Some(anchor) = rows.next()? else {
        return Ok(Some("stale"));
    };
    if anchor.get::<_, Option<f64>>(6)?.is_some() {
        return Ok(Some("stale"));
    }
    let Some(anchor) = fingerprint_message(anchor, true)? else {
        return Ok(None);
    };
    let mut statement = db.prepare(
        "SELECT source,message_id,body,direction,received_at,edited_at FROM messages
         WHERE user_id=?1 AND conversation_id=?2 AND deleted_at IS NULL
         ORDER BY received_at DESC,rowid DESC LIMIT 1",
    )?;
    let mut rows = statement.query(params![user, conversation])?;
    let latest = match rows.next()? {
        None => Value::Null,
        Some(r) => {
            let Some(v) = fingerprint_message(r, false)? else {
                return Ok(None);
            };
            v
        }
    };
    let canonical_json = serde_json::to_string(&json!([anchor, latest])).map_err(|_| INVALID)?;
    let fingerprint: String = Sha256::digest(canonical_json.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let saved_fingerprint = saved.get("fingerprint").ok_or(INVALID)?;
    Ok(Some(
        if saved_fingerprint.as_str() == Some(fingerprint.as_str()) {
            "current"
        } else {
            "stale"
        },
    ))
}

/// None means exact draft context status was not provable, not an empty
/// collection. Called only after the parent verifies the bound expiry fact.
pub(super) fn read_all(
    db: &Connection,
    owner: &AdmittedOwner<'_>,
    canonical: &str,
) -> Result<Option<Vec<Value>>, Error> {
    let user = owner.user_id();
    let mut stmt = db.prepare(
        "SELECT id,body,status,outbox_receipt,created_at,sending_at,delivery_state,
                delivery_attempts,delivery_next_check_at,delivery_last_checked_at,
                delivery_reason,delivery_evidence_json FROM drafts
         WHERE user_id=?1 AND conversation_id=?2 ORDER BY created_at",
    )?;
    let mut rows = stmt.query(params![user, canonical])?;
    // Legacy reads this owner/conversation's saved contexts even for an
    // empty draft collection. A missing table is not proof of no context.
    let mut context_stmt = db.prepare(
        "SELECT draft_id,context_json FROM draft_context_snapshots
         WHERE user_id=?1 AND conversation_id=?2",
    )?;
    let contexts: BTreeMap<String, String> = context_stmt
        .query_map(params![user, canonical], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let mut drafts = Vec::new();
    while let Some(r) = rows.next()? {
        let id: String = r.get(0)?;
        let status: String = r.get(2)?;
        let state: Option<String> = r.get(6)?;
        let sent = status == "approved" && state.as_deref() != Some("scheduled");
        let mut reply = Value::Null;
        let mut context = "unknown";
        if let Some(saved) = contexts.get(&id) {
            let saved: Value = serde_json::from_str(saved).map_err(|_| INVALID)?;
            if truthy(&saved) {
                reply = json!({
                    "source": saved.get("source").ok_or(INVALID)?,
                    "message_id": saved.get("message_id").ok_or(INVALID)?,
                    "body": saved.get("body").ok_or(INVALID)?,
                    "received_at": saved.get("received_at").ok_or(INVALID)?,
                });
                let Some(observed) = context_status(db, user, canonical, &saved)? else {
                    return Ok(None);
                };
                context = observed;
            }
        }
        drafts.push(json!({
            "id": id,
            "body": r.get::<_, String>(1)?,
            "status": status,
            "outbox_receipt": r.get::<_, Option<String>>(3)?.unwrap_or_default(),
            "created_at": finite_timestamp(r.get(4)?)?,
            "sending_at": finite_timestamp(r.get(5)?)?,
            "delivery_state": state.unwrap_or_default(),
            "delivery_attempts": r.get::<_, i64>(7)?,
            "delivery_next_check_at": finite_timestamp(r.get(8)?)?,
            "delivery_last_checked_at": finite_timestamp(r.get(9)?)?,
            "delivery_reason": r.get::<_, String>(10)?,
            "delivery_evidence": parsed(&r.get::<_, String>(11)?)?,
            "delivery_history": reconciliation(db, user, &id)?,
            "reply_to": reply,
            "context_status": context,
            "sent": sent,
        }));
    }
    Ok(Some(drafts))
}
