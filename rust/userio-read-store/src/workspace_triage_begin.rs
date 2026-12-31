//! Existing service begin_workspace_triage storage boundary.
//! The caller already owns read admission, the exact triage operation, any
//! automatic batch timing/eligibility and the selected writable store. Never
//! activate a route, claim model/provider authority or open a database here.
//! Preserve the legacy 120-second running fence and terminal record reuse.
use crate::{
    owner_read_router::{project_capability_status, validate_preference_schema},
    workspace_chat_policy::ReadCapabilityFact,
    AdmittedOwner,
};
use rusqlite::{params, Connection, OptionalExtension, Transaction, TransactionBehavior};
use serde_json::{json, Value};

#[derive(Debug)]
pub(crate) enum BeginError {
    ReadDenied,
    InvalidInput,
    EventNotFound,
    RequestConflict,
    Projection,
    UnexpectedReadback,
    Storage(rusqlite::Error),
}

impl From<rusqlite::Error> for BeginError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error)
    }
}

/// Actual internal service result; should_run is the existing storage
/// duplicate-suppression outcome, not authority to execute a model.
pub(crate) struct BeginReceipt {
    pub(crate) record: Value,
    pub(crate) should_run: bool,
}

#[derive(PartialEq)]
struct Row {
    owner: String,
    event_seq: i64,
    request_id: String,
    status: String,
    result_json: Option<String>,
    draft_ids_json: String,
    attempts: i64,
    last_error: Option<String>,
    send_state: String,
    selected_draft_id: Option<String>,
    send_actor: Option<String>,
    send_receipt: Option<String>,
    deep_actor: Option<String>,
    deep_requested_at: Option<f64>,
    feedback_label: Option<String>,
    feedback_actor: Option<String>,
    feedback_at: Option<f64>,
    created_at: f64,
    updated_at: f64,
}

impl Row {
    fn fresh(owner: &str, event_seq: i64, request_id: &str, now: f64) -> Self {
        Self {
            owner: owner.into(),
            event_seq,
            request_id: request_id.into(),
            status: "running".into(),
            result_json: None,
            draft_ids_json: "[]".into(),
            attempts: 1,
            last_error: None,
            send_state: "none".into(),
            selected_draft_id: None,
            send_actor: None,
            send_receipt: None,
            deep_actor: None,
            deep_requested_at: None,
            feedback_label: None,
            feedback_actor: None,
            feedback_at: None,
            created_at: now,
            updated_at: now,
        }
    }

    fn should_reuse(&self, retry_failed: bool, now: f64) -> bool {
        self.status == "completed"
            || (self.status == "review"
                && !(retry_failed && self.last_error.as_ref().is_some_and(|s| !s.is_empty())))
            || (self.status == "running" && now - self.updated_at < 120.)
    }

    fn retry(&mut self, now: f64) -> Result<(), BeginError> {
        self.attempts = self
            .attempts
            .checked_add(1)
            .ok_or(BeginError::UnexpectedReadback)?;
        self.status = "running".into();
        self.last_error = None;
        self.updated_at = now;
        Ok(())
    }
}

fn selected(tx: &Transaction<'_>, owner: &str, event_seq: i64) -> Result<Option<Row>, BeginError> {
    let mut statement=tx.prepare(
        "SELECT user_id,event_seq,request_id,status,result_json,draft_ids_json,attempts,last_error,send_state,
         selected_draft_id,send_actor,send_receipt,deep_actor,deep_requested_at,feedback_label,feedback_actor,
         feedback_at,created_at,updated_at FROM main.workspace_triage
         WHERE user_id=?1 COLLATE BINARY AND event_seq=?2"
    )?;
    let mut rows = statement.query(params![owner, event_seq])?;
    let Some(row) = rows.next()? else {
        return Ok(None);
    };
    let result = Row {
        owner: row.get(0)?,
        event_seq: row.get(1)?,
        request_id: row.get(2)?,
        status: row.get(3)?,
        result_json: row.get(4)?,
        draft_ids_json: row.get(5)?,
        attempts: row.get(6)?,
        last_error: row.get(7)?,
        send_state: row.get(8)?,
        selected_draft_id: row.get(9)?,
        send_actor: row.get(10)?,
        send_receipt: row.get(11)?,
        deep_actor: row.get(12)?,
        deep_requested_at: row.get(13)?,
        feedback_label: row.get(14)?,
        feedback_actor: row.get(15)?,
        feedback_at: row.get(16)?,
        created_at: row.get(17)?,
        updated_at: row.get(18)?,
    };
    if rows.next()?.is_some()
        || result.owner != owner
        || result.event_seq != event_seq
        || !result.created_at.is_finite()
        || !result.updated_at.is_finite()
        || result.deep_requested_at.is_some_and(|t| !t.is_finite())
        || result.feedback_at.is_some_and(|t| !t.is_finite())
    {
        return Err(BeginError::UnexpectedReadback);
    }
    Ok(Some(result))
}

// Exactly the existing _workspace_triage_record display. The owned draft
// lookup uses the same snapshot and does not perform owner-wide expiry;
// legacy begin itself calls draft(), not workspace_triage().
fn project(tx: &Transaction<'_>, row: &Row) -> Result<Value, BeginError> {
    use BeginError::*;
    let mut result = json!({"event_seq":row.event_seq,"request_id":row.request_id,"status":row.status,
        "attempts":row.attempts,"drafts":[],"retryable":row.status=="pending","send_state":row.send_state});
    if let Some(raw) = row.result_json.as_deref().filter(|s| !s.is_empty()) {
        result["triage"] = serde_json::from_str::<Value>(raw).map_err(|_| Projection)?;
    }
    let ids: Vec<String> = serde_json::from_str(if row.draft_ids_json.is_empty() {
        "[]"
    } else {
        &row.draft_ids_json
    })
    .map_err(|_| Projection)?;
    let mut drafts = Vec::with_capacity(ids.len());
    for id in ids {
        let own:Option<(String,String,String,Option<String>)>=tx.query_row(
            "SELECT id,body,status,outbox_receipt FROM main.drafts WHERE user_id=?1 COLLATE BINARY AND id=?2 COLLATE BINARY",
            params![row.owner,id],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))
        ).optional()?;
        let (actual, body, status, receipt) = own.ok_or(Projection)?;
        if actual != id {
            return Err(Projection);
        }
        let mut draft = json!({"id":actual,"body":body,"status":status});
        if let Some(value) = receipt.filter(|s| !s.is_empty()) {
            draft["receipt"] = json!(value);
        }
        drafts.push(draft);
    }
    result["drafts"] = json!(drafts);
    for (field, raw) in [
        ("last_error", &row.last_error),
        ("selected_draft_id", &row.selected_draft_id),
        ("receipt", &row.send_receipt),
    ] {
        if let Some(value) = raw.as_ref().filter(|s| !s.is_empty()) {
            result[field] = json!(value);
        }
    }
    if let Some(label) = row.feedback_label.as_ref().filter(|s| !s.is_empty()) {
        result["feedback"] = json!({"label":label,"actor":row.feedback_actor.as_deref().unwrap_or(""),
            "at":row.feedback_at.ok_or(Projection)?});
    }
    Ok(result)
}

fn current_read_gate(tx: &Transaction<'_>, owner: &str) -> Result<(), BeginError> {
    validate_preference_schema(tx).map_err(|_| BeginError::ReadDenied)?;
    let value:Option<String>=tx.query_row(
        "SELECT value FROM main.user_preferences WHERE user_id=?1 COLLATE BINARY AND key='capability:read' COLLATE BINARY",
        [owner],|r|r.get(0)).optional()?;
    if !project_capability_status(value.as_deref()) {
        return Err(BeginError::ReadDenied);
    }
    Ok(())
}

pub(crate) fn begin_workspace_triage(
    connection: &mut Connection,
    owner: &AdmittedOwner<'_>,
    read: ReadCapabilityFact,
    event_seq: i64,
    request_id: &str,
    retry_failed: bool,
    now: f64,
) -> Result<BeginReceipt, BeginError> {
    use BeginError::*;
    if read != ReadCapabilityFact::Enabled {
        return Err(ReadDenied);
    }
    let request_id =
        request_id.trim_matches(|c: char| c.is_whitespace() || matches!(c, '\u{1c}'..='\u{1f}'));
    if event_seq <= 0
        || !now.is_finite()
        || !(1..=128).contains(&request_id.len())
        || !request_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.:-".contains(&b))
    {
        return Err(InvalidInput);
    }
    let owner = owner.user_id();
    let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    current_read_gate(&tx, owner)?;
    // Existing workspace_event's exact owner, source/message and chat joins.
    // No message body is needed to admit this storage operation.
    let event_count:i64=tx.query_row(
        "SELECT count(*) FROM main.workspace_events e
         JOIN main.messages m ON m.user_id=e.user_id COLLATE BINARY AND m.source=e.source COLLATE BINARY AND m.message_id=e.message_id COLLATE BINARY
         JOIN main.conversations c ON c.user_id=e.user_id COLLATE BINARY AND c.id=e.conversation_id COLLATE BINARY
         WHERE e.user_id=?1 COLLATE BINARY AND e.seq=?2",
        params![owner,event_seq],|r|r.get(0)
    )?;
    if event_count != 1 {
        return Err(EventNotFound);
    }
    let request_event:Option<i64>=tx.query_row(
        "SELECT event_seq FROM main.workspace_triage WHERE user_id=?1 COLLATE BINARY AND request_id=?2 COLLATE BINARY",
        params![owner,request_id],|r|r.get(0)
    ).optional()?;
    if request_event.is_some_and(|event| event != event_seq) {
        return Err(RequestConflict);
    }
    let (expected, should_run) = match selected(&tx, owner, event_seq)? {
        None => {
            if tx.execute(
                include_str!("workspace_triage_begin_insert.sql"),
                params![owner, event_seq, request_id, now],
            )? != 1
            {
                return Err(UnexpectedReadback);
            }
            (Row::fresh(owner, event_seq, request_id, now), true)
        }
        Some(mut row) => {
            if row.request_id != request_id {
                return Err(RequestConflict);
            }
            if row.should_reuse(retry_failed, now) {
                (row, false)
            } else {
                row.retry(now)?;
                if tx.execute(
                    include_str!("workspace_triage_begin_retry.sql"),
                    params![now, owner, event_seq, request_id],
                )? != 1
                {
                    return Err(UnexpectedReadback);
                }
                (row, true)
            }
        }
    };
    let observed = selected(&tx, owner, event_seq)?.ok_or(UnexpectedReadback)?;
    if observed != expected {
        return Err(UnexpectedReadback);
    }
    // Unlike returning before a usable response can be projected, commit
    // only after exact observation and draft lookup. A malformed record
    // cannot leave a hidden new running attempt without a receipt.
    let record = project(&tx, &observed)?;
    tx.commit()?;
    Ok(BeginReceipt { record, should_run })
}

#[cfg(test)]
#[path = "workspace_triage_begin_tests.rs"]
mod tests;
