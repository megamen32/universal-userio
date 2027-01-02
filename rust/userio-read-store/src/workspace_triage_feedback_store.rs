//! Actual admitted feedback storage fragment, not a complete MCP response.
//! The caller retains the authenticated principal's actor, exact operation
//! admission and selected writable store. The read-only runtime never issues
//! such an admission or a writer. No draft expiry/body or policy mutation.
use super::{propose, ObservedFeedback, PendingContinuation, ProposalError, FEEDBACK_UPDATE};
use crate::{owner_read_router::project_capability_status, AdmittedOwner};
use rusqlite::{params, Connection, OptionalExtension, Transaction, TransactionBehavior};
use serde_json::Value;

#[derive(Debug)]
pub(crate) enum FeedbackStoreError {
    Proposal(ProposalError),
    SendDisabled,
    RecordChanged,
    UnexpectedReadback,
    Storage(rusqlite::Error),
}

impl From<rusqlite::Error> for FeedbackStoreError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error)
    }
}
impl From<ProposalError> for FeedbackStoreError {
    fn from(error: ProposalError) -> Self {
        Self::Proposal(error)
    }
}

#[derive(Debug, PartialEq)]
struct FeedbackRow {
    owner: String,
    event_seq: i64,
    request_id: String,
    status: String,
    label: Option<String>,
    actor: Option<String>,
    feedback_at: Option<f64>,
    updated_at: f64,
}

fn observe(
    connection: &Connection,
    owner: &str,
    event_seq: i64,
    request_id: &str,
) -> Result<Option<FeedbackRow>, FeedbackStoreError> {
    let mut statement =
        connection.prepare(include_str!("workspace_triage_feedback_observe.sql"))?;
    let mut rows = statement.query(params![owner, event_seq, request_id])?;
    let Some(row) = rows.next()? else {
        return Ok(None);
    };
    let result = FeedbackRow {
        owner: row.get(0)?,
        event_seq: row.get(1)?,
        request_id: row.get(2)?,
        status: row.get(3)?,
        label: row.get(4)?,
        actor: row.get(5)?,
        feedback_at: row.get(6)?,
        updated_at: row.get(7)?,
    };
    if rows.next()?.is_some() {
        return Err(FeedbackStoreError::UnexpectedReadback);
    }
    Ok(Some(result))
}

/// A committed feedback metadata fragment only. Even after exact metadata
/// readback the legacy full triage projection and any event/chat-rule
/// continuation stay outstanding; this is not an API success result.
#[derive(Debug)]
pub(crate) struct StoredFeedbackMetadata {
    owner_id: String,
    event_seq: i64,
    request_id: String,
    label: String,
    actor: String,
    pub(crate) feedback_at: f64,
    updated_at: f64,
    pub(crate) pending: PendingContinuation,
}

/// Legacy fixed completed-record UPDATE. Preserve its principal-derived actor
/// and exact operation scope, recheck current DB send gate, and verify all
/// changed metadata inside one immediate transaction before committing.
/// Do not infer a grant from the stored capability or accept actor from args.
pub(crate) fn store_feedback(
    connection: &mut Connection,
    owner: &AdmittedOwner<'_>,
    admitted: &ObservedFeedback<'_>,
    args: &Value,
    now: f64,
    updated_at: f64,
) -> Result<StoredFeedbackMetadata, FeedbackStoreError> {
    let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let stored = stage_feedback(&tx, owner, admitted, args, now, updated_at)?;
    tx.commit()?;
    Ok(stored)
}

// Same fixed effect inside the full feedback operation's owned transaction.
// A staged result alone must never be treated as a committed API response.
fn stage_feedback(
    tx: &Transaction<'_>,
    owner: &AdmittedOwner<'_>,
    admitted: &ObservedFeedback<'_>,
    args: &Value,
    now: f64,
    updated_at: f64,
) -> Result<StoredFeedbackMetadata, FeedbackStoreError> {
    use FeedbackStoreError::*;
    let plan = propose(owner, admitted, args, now, updated_at)?;
    let send: Option<String> = tx
        .query_row(
            include_str!("owner_send_preference_value.sql"),
            params![owner.user_id()],
            |r| r.get(0),
        )
        .optional()?;
    if !project_capability_status(send.as_deref()) {
        return Err(SendDisabled);
    }
    let Some(mut expected) = observe(&tx, &plan.owner_id, plan.event_seq, &plan.request_id)? else {
        return Err(RecordChanged);
    };
    if expected.owner != plan.owner_id
        || expected.event_seq != plan.event_seq
        || expected.request_id != plan.request_id
        || expected.status != "completed"
    {
        return Err(RecordChanged);
    }
    let changed = tx.execute(
        FEEDBACK_UPDATE,
        params![
            plan.label,
            plan.actor,
            plan.feedback_at,
            plan.updated_at,
            plan.owner_id,
            plan.event_seq,
            plan.request_id
        ],
    )?;
    expected.label = Some(plan.label.clone());
    expected.actor = Some(plan.actor.clone());
    expected.feedback_at = Some(plan.feedback_at);
    expected.updated_at = plan.updated_at;
    if changed != 1
        || observe(&tx, &plan.owner_id, plan.event_seq, &plan.request_id)? != Some(expected)
    {
        return Err(UnexpectedReadback);
    }
    Ok(StoredFeedbackMetadata {
        owner_id: plan.owner_id,
        event_seq: plan.event_seq,
        request_id: plan.request_id,
        label: plan.label,
        actor: plan.actor,
        feedback_at: plan.feedback_at,
        updated_at: plan.updated_at,
        pending: plan.pending,
    })
}

#[path = "workspace_triage_feedback_complete.rs"]
pub(crate) mod complete;

#[cfg(test)]
#[path = "workspace_triage_feedback_store_tests.rs"]
mod tests;
