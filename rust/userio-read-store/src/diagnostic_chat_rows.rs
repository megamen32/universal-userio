//! Stored virtual diagnostic chat metadata and the bounded chronological tail.
//! No schema writes, provider, identity inference, or external effects.
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};

const LIMIT: usize = 200;

#[derive(Debug)]
pub(crate) struct VirtualDiagnosticRows {
    pub(crate) title: String,
    pub(crate) actor_ref: String,
    pub(crate) messages: Vec<Value>,
    pub(crate) truncated: bool,
}

fn timestamp(value: Option<f64>) -> rusqlite::Result<Option<f64>> {
    if value.is_some_and(|v| !v.is_finite()) {
        return Err(rusqlite::Error::InvalidQuery);
    }
    Ok(value)
}

/// Normal SQLite rows selected from the exact virtual chat only. Legacy
/// diagnostic GET returned raw message column names; validate that the schema
/// remains the known set before selecting a static, explicit projection.
fn check_message_columns(db: &Connection) -> rusqlite::Result<()> {
    let mut statement = db.prepare("PRAGMA main.table_info(messages)")?;
    let mut found = statement
        .query_map([], |r| r.get::<_, String>(1))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut expected = [
        "user_id",
        "source",
        "message_id",
        "conversation_id",
        "sender",
        "body",
        "direction",
        "received_at",
        "seen_at",
        "sender_is_bot",
        "edited_at",
        "provider_reply_to",
        "provider_thread_id",
        "provider_read",
        "deleted_at",
        "outbox_receipt",
    ];
    found.sort_unstable();
    expected.sort_unstable();
    if found.iter().map(String::as_str).ne(expected) {
        return Err(rusqlite::Error::InvalidQuery);
    }
    Ok(())
}

pub(crate) fn read_virtual_chat(
    db: &Connection,
    owner_id: &str,
    conversation_id: &str,
) -> rusqlite::Result<Option<VirtualDiagnosticRows>> {
    if db.is_autocommit() || owner_id.is_empty() {
        return Err(rusqlite::Error::InvalidQuery);
    }
    // A genuinely absent table means no virtual chats yet. Never initialize
    // storage during GET, and never trust a view in place of the real table.
    let kind: Option<String> = db
        .query_row(
            "SELECT type FROM main.sqlite_schema WHERE name='diagnostic_chats' COLLATE BINARY",
            [],
            |r| r.get(0),
        )
        .optional()?;
    match kind.as_deref() {
        None => return Ok(None),
        Some("table") => (),
        _ => return Err(rusqlite::Error::InvalidQuery),
    }
    let mut statement = db.prepare(
        "SELECT d.title,d.actor_ref FROM main.diagnostic_chats d
         JOIN main.conversations c ON c.user_id=d.user_id COLLATE BINARY
              AND c.id=d.conversation_id COLLATE BINARY
         WHERE d.user_id=?1 COLLATE BINARY AND d.conversation_id=?2 COLLATE BINARY
              AND c.source='diagnostic' COLLATE BINARY AND c.account_ref='diagnostic' COLLATE BINARY
              AND c.peer_id=c.id COLLATE BINARY LIMIT 2",
    )?;
    let mut matches = statement.query(params![owner_id, conversation_id])?;
    let Some(row) = matches.next()? else {
        return Ok(None);
    };
    let (title, actor_ref): (String, String) = (row.get(0)?, row.get(1)?);
    if matches.next()?.is_some()
        || title.trim().is_empty()
        || title.chars().count() > 160
        || actor_ref.chars().count() > 160
    {
        return Err(rusqlite::Error::InvalidQuery);
    }
    drop(matches);
    drop(statement);
    check_message_columns(db)?;
    let mut statement = db.prepare(
        "SELECT source,message_id,sender,body,direction,received_at,seen_at,sender_is_bot,
                edited_at,provider_reply_to,provider_thread_id,provider_read,deleted_at,outbox_receipt
         FROM main.messages WHERE user_id=?1 COLLATE BINARY AND conversation_id=?2 COLLATE BINARY
         AND deleted_at IS NULL ORDER BY received_at DESC,rowid DESC LIMIT 201",
    )?;
    let rows = statement.query_map(params![owner_id, conversation_id], |r| {
        let source: String = r.get(0)?;
        let direction: String = r.get(4)?;
        let received: f64 = r.get(5)?;
        let outbox: String = r.get(13)?;
        if source != "diagnostic" || !matches!(direction.as_str(),"incoming"|"outgoing")
            || !received.is_finite() || !outbox.is_empty() {
            return Err(rusqlite::Error::InvalidQuery);
        }
        Ok(json!({
            "user_id":owner_id,"source":source,"message_id":r.get::<_,String>(1)?,
            "conversation_id":conversation_id,"sender":r.get::<_,String>(2)?,"body":r.get::<_,String>(3)?,
            "direction":direction,"received_at":received,"seen_at":timestamp(r.get(6)?)?,
            "sender_is_bot":r.get::<_,i64>(7)?,"edited_at":timestamp(r.get(8)?)?,
            "provider_reply_to":r.get::<_,String>(9)?,"provider_thread_id":r.get::<_,String>(10)?,
            "provider_read":r.get::<_,Option<i64>>(11)?,"deleted_at":timestamp(r.get(12)?)?,"outbox_receipt":outbox,
        }))
    })?;
    let mut messages = rows.collect::<rusqlite::Result<Vec<_>>>()?;
    let truncated = messages.len() > LIMIT;
    messages.truncate(LIMIT);
    messages.reverse();
    Ok(Some(VirtualDiagnosticRows {
        title,
        actor_ref,
        messages,
        truncated,
    }))
}

#[cfg(test)]
#[path = "diagnostic_chat_rows_tests.rs"]
mod tests;
