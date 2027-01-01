//! Test-only exact Telegram task-reply association projection. The legacy
//! durable receipt reader supports MAX only; never construct a Telegram
//! receipt, link a task, or interpret task metadata as authority.
use super::super::message_field::{FieldError, VerifiedMessageRead};
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};

const SCOPE_EXISTS: &str = r#"
SELECT COUNT(*), COUNT(CASE WHEN typeof(o.mandate_version)='integer' THEN 1 END)
FROM task_mandate_draft_claims c
JOIN task_mandates m ON m.user_id=c.user_id AND m.id=c.mandate_id
JOIN task_mandate_operations o ON o.user_id=c.user_id AND o.mandate_id=c.mandate_id AND o.operation_id=c.operation_id
JOIN task_contact_qualifications q ON q.user_id=c.user_id AND q.id=c.qualification_id
JOIN drafts d ON d.user_id=c.user_id AND d.id=c.draft_id
WHERE c.user_id=? AND d.conversation_id=?
 AND m.account_ref=? AND lower(m.channel)=lower(?)
 AND c.operation_hash=o.operation_hash AND c.binding_hash=q.binding_hash
 AND m.version=o.mandate_version
 AND q.account_ref=m.account_ref AND lower(q.provider)=lower(m.channel)
 AND q.conversation_id=d.conversation_id
"#;

fn storage(e: rusqlite::Error) -> FieldError {
    FieldError::Storage(super::super::PollStoreError::Storage(e))
}
pub(super) fn association(
    tx: &Connection,
    fact: &VerifiedMessageRead<'_>,
    message: &Value,
) -> Result<Option<Value>, FieldError> {
    let s = fact.binding.scope;
    if s.channel != "telegram" {
        return Err(FieldError::Refused);
    }
    let current: Option<(String, String, f64)> = tx
        .query_row(
            "SELECT m.direction,m.provider_reply_to,m.received_at FROM messages m
         JOIN conversations c ON c.user_id=m.user_id AND c.id=m.conversation_id
         WHERE m.user_id=? AND m.source=? AND m.message_id=? AND m.conversation_id=?
         AND c.source=? AND c.account_ref=? AND c.peer_id=? AND m.deleted_at IS NULL",
            params![
                s.user_id,
                s.channel,
                s.message_id,
                s.conversation_id,
                s.channel,
                s.account_ref,
                s.peer_id
            ],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()
        .map_err(storage)?;
    let Some((direction, reply, at)) = current else {
        return Err(FieldError::Refused);
    };
    if at != fact.message_at
        || message["direction"].as_str() != Some(direction.as_str())
        || message["provider_reply_to"].as_str() != Some(reply.as_str())
    {
        return Err(FieldError::Refused);
    }
    if direction != "incoming"
        || reply
            .trim_matches(|c: char| c.is_whitespace() || matches!(c, '\u{001c}'..='\u{001f}'))
            .is_empty()
    {
        return Ok(None);
    }
    if [s.account_ref, s.conversation_id, s.message_id]
        .iter()
        .any(|v| {
            v.trim_matches(|c: char| c.is_whitespace() || matches!(c, '\u{001c}'..='\u{001f}'))
                .is_empty()
        })
    {
        return Err(FieldError::Refused);
    }
    // Same predicates as read_task_scopes. Only existence is consumed,
    // because Telegram has no supported durable provider receipt mapping.
    let (all, typed): (i64, i64) = tx
        .query_row(
            SCOPE_EXISTS,
            params![s.user_id, s.conversation_id, s.account_ref, s.channel],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .map_err(storage)?;
    if all != typed {
        return Err(FieldError::Refused);
    }
    Ok(Some(if all == 0 {
        json!({"status":"denied","reason":"orphan_reply_target"})
    } else {
        json!({"status":"unresolved","reason":"no_exact_replied_to_operation"})
    }))
}
