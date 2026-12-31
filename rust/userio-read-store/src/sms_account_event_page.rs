//! Private stored SMS events selection, not an external route or admission.
//! Existing admitted owner and same SQLite transaction are mandatory.
//! No provider fetch, acknowledgement, write, or gateway credentials.
use crate::AdmittedOwner;
use rusqlite::{params, OptionalExtension, Transaction};
use serde_json::{json, Value};

#[derive(Debug)]
pub(super) enum SmsAccountEventError {
    Refused(&'static str),
    Unavailable,
    Storage(rusqlite::Error),
}

impl From<rusqlite::Error> for SmsAccountEventError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error)
    }
}

/// A selected live incoming row and exact original event coordinates. Scope
/// is selected from the database, never from a caller-selected message ID.
pub(super) struct SmsAccountEventRow {
    pub(super) seq: i64,
    pub(super) eligible: bool,
    pub(super) conversation_id: String,
    pub(super) rowid: i64,
    pub(super) source: String,
    pub(super) message_id: String,
    pub(super) sender: String,
    pub(super) body: String,
    pub(super) direction: String,
    pub(super) received_at: f64,
    pub(super) edited_at: Option<f64>,
    pub(super) reply: String,
    pub(super) thread: String,
}

fn select_sms_account(
    tx: &Transaction<'_>,
    owner: &AdmittedOwner<'_>,
    account: &str,
) -> Result<(), SmsAccountEventError> {
    use SmsAccountEventError::*;
    if owner.user_id().starts_with("link_") || tx.is_autocommit() {
        return Err(Unavailable);
    }
    let facts: Option<(String, i64, i64)> = tx
        .query_row(
            "SELECT provider,enabled,can_read FROM main.provider_accounts
         WHERE user_id=?1 COLLATE BINARY AND id=?2 COLLATE BINARY",
            params![owner.user_id(), account],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    let Some((provider, enabled, can_read)) = facts else {
        return Err(Refused("account_not_found"));
    };
    if enabled == 0 {
        return Err(Refused("account_disabled"));
    }
    if can_read == 0 {
        return Err(Refused("account_capability_disabled"));
    }
    if provider != "sms" {
        return Err(Unavailable);
    }
    Ok(())
}

/// Same account-scoped head and cursor envelope as legacy Messenger.events.
/// The caller separately checks current user-wide read capability and binding;
/// the projector reuses the already-selected stored canonical message mapper.
/// A new reader starts at head, not at zero. Filtering is BEFORE limit+1.
pub(super) fn sms_account_events(
    tx: &Transaction<'_>,
    owner: &AdmittedOwner<'_>,
    account: &str,
    after: Option<i64>,
    limit: usize,
    mut project: impl FnMut(&SmsAccountEventRow) -> Result<Value, SmsAccountEventError>,
) -> Result<Value, SmsAccountEventError> {
    use SmsAccountEventError::*;
    select_sms_account(tx, owner, account)?;
    if after.is_some_and(|after| after < 0) {
        return Err(Refused("invalid_event_cursor"));
    }
    if !(1..=100).contains(&limit) {
        return Err(Refused("limit_must_be_1_to_100"));
    }
    let head: i64 = tx.query_row(
        "SELECT COALESCE(MAX(e.seq),0) FROM main.workspace_events e
         JOIN main.conversations c ON c.user_id=e.user_id AND c.id=e.conversation_id
         WHERE e.user_id=?1 COLLATE BINARY AND c.account_ref=?2 COLLATE BINARY",
        params![owner.user_id(), account],
        |r| r.get(0),
    )?;
    if head < 0 {
        return Err(Unavailable);
    }
    let mut rows = Vec::new();
    if let Some(after) = after {
        let mut stmt=tx.prepare(
            "SELECT e.seq,e.eligible,e.conversation_id,m.rowid,m.source,m.message_id,
                m.sender,m.body,m.direction,m.received_at,m.edited_at,
                COALESCE(m.provider_reply_to,''),COALESCE(m.provider_thread_id,''),
                m.conversation_id,c.source
             FROM main.workspace_events e
             JOIN main.conversations c ON c.user_id=e.user_id AND c.id=e.conversation_id
             JOIN main.messages m ON m.user_id=e.user_id AND m.source=e.source AND m.message_id=e.message_id
             WHERE e.user_id=?1 COLLATE BINARY AND c.account_ref=?2 COLLATE BINARY
             AND e.seq>?3 AND e.seq<=?4 AND e.reconciled=0 AND m.direction='incoming' AND m.deleted_at IS NULL
             ORDER BY e.seq LIMIT ?5"
        )?;
        let selected = stmt.query_map(
            params![owner.user_id(), account, after, head, (limit + 1) as i64],
            |r| {
                Ok((
                    SmsAccountEventRow {
                        seq: r.get(0)?,
                        eligible: r.get::<_, i64>(1)? != 0,
                        conversation_id: r.get(2)?,
                        rowid: r.get(3)?,
                        source: r.get(4)?,
                        message_id: r.get(5)?,
                        sender: r.get(6)?,
                        body: r.get(7)?,
                        direction: r.get(8)?,
                        received_at: r.get(9)?,
                        edited_at: r.get(10)?,
                        reply: r.get(11)?,
                        thread: r.get(12)?,
                    },
                    r.get::<_, String>(13)?,
                    r.get::<_, String>(14)?,
                ))
            },
        )?;
        for entry in selected {
            rows.push(entry?);
        }
    }
    let more = rows.len() > limit;
    rows.truncate(limit);
    let next = if more {
        rows.last().ok_or(Unavailable)?.0.seq
    } else {
        head.max(after.unwrap_or(0))
    };
    let mut events = Vec::with_capacity(rows.len());
    for (row, actual_conversation, chat_source) in rows {
        // Legacy _conversation/_message reject inconsistent scope; do not
        // silently drop mismatched rows or publish foreign/provider metadata.
        if row.source != "sms"
            || chat_source != "sms"
            || row.conversation_id != actual_conversation
            || row.message_id.is_empty()
            || row.direction != "incoming"
            || !row.received_at.is_finite()
            || row.edited_at.is_some_and(|at| !at.is_finite())
        {
            return Err(Unavailable);
        }
        let message = project(&row)?;
        events.push(json!({"seq":row.seq,"analysis_eligible":row.eligible,"message":message}));
    }
    select_sms_account(tx, owner, account)?;
    Ok(json!({
        "schema":"userio.messenger.v1","account_ref":account,"events":events,
        "head":head,"next_cursor":next,"has_more":more,"initialized":after.is_none(),
        "provider_read_acknowledged":false
    }))
}

#[cfg(test)]
#[path = "sms_account_event_page_tests.rs"]
mod tests;
