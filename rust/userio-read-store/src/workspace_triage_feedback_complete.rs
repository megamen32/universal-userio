//! Full fixed feedback storage composition for an already admitted MCP
//! operation and separately admitted owner-wide expiry. The actual runtime
//! has no constructor for that production expiry token yet; no route or
//! authority is issued here.
//!
//! Deliberate atomicity correction: legacy commits feedback, then expires
//! drafts/reads triage and optionally commits ignore policy. All existing
//! SQLite effects now share one immediate transaction: successful state
//! matches legacy, any refusal rolls back the complete operation.
use super::super::{ObservedFeedback, PendingContinuation};
use super::{observe, stage_feedback, FeedbackStoreError, StoredFeedbackMetadata};
use crate::{
    draft_expiry_effect::{stage_owner_expiry, AdmittedDraftExpiry, DraftExpiryError},
    AdmittedOwner,
};
use rusqlite::{params, Connection, OptionalExtension, Transaction, TransactionBehavior};
use serde_json::{json, Value};

#[path = "workspace_feedback_ignore.rs"]
mod ignore;

#[derive(Debug)]
pub(crate) enum CompleteFeedbackError {
    MissingExpiryAdmission,
    Admission(crate::primary_write_transaction::PrimaryWriteError),
    InvalidRequest,
    Feedback(FeedbackStoreError),
    Expiry(DraftExpiryError),
    Projection,
    PolicyConflict,
    Storage(rusqlite::Error),
}

impl From<crate::primary_write_transaction::PrimaryWriteError> for CompleteFeedbackError {
    fn from(error: crate::primary_write_transaction::PrimaryWriteError) -> Self {
        Self::Admission(error)
    }
}
impl From<FeedbackStoreError> for CompleteFeedbackError {
    fn from(error: FeedbackStoreError) -> Self {
        Self::Feedback(error)
    }
}
impl From<DraftExpiryError> for CompleteFeedbackError {
    fn from(error: DraftExpiryError) -> Self {
        Self::Expiry(error)
    }
}
impl From<rusqlite::Error> for CompleteFeedbackError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error)
    }
}

pub(crate) struct FeedbackTimes {
    pub(crate) feedback_at: f64,
    pub(crate) updated_at: f64,
    pub(crate) expiry_now: f64,
    pub(crate) rule_now: f64,
    pub(crate) revision_now: f64,
}

// The service returns only recorded feedback, but legacy triage projection
// first parses result metadata and resolves every owner draft after expiry.
// Run the same owned draft lookup and required conversions; the service
// response never exposes a draft body or any unrelated triage result.
fn verify_projection(
    tx: &Transaction<'_>,
    stored: &StoredFeedbackMetadata,
) -> Result<(), CompleteFeedbackError> {
    use CompleteFeedbackError::*;
    let row =
        observe(tx, &stored.owner_id, stored.event_seq, &stored.request_id)?.ok_or(Projection)?;
    if row.owner != stored.owner_id
        || row.event_seq != stored.event_seq
        || row.request_id != stored.request_id
        || row.status != "completed"
        || row.label.as_deref() != Some(stored.label.as_str())
        || row.actor.as_deref() != Some(stored.actor.as_str())
        || row.feedback_at != Some(stored.feedback_at)
        || row.updated_at != stored.updated_at
    {
        return Err(Projection);
    }
    let (result_json,draft_ids,_attempts,_send_state,_last_error,_selected_draft,_send_receipt):
        (Option<String>,String,i64,String,Option<String>,Option<String>,Option<String>)=tx.query_row(
        "SELECT result_json,draft_ids_json,attempts,send_state,last_error,selected_draft_id,send_receipt
         FROM main.workspace_triage WHERE user_id=?1 AND event_seq=?2 AND request_id=?3",
        params![stored.owner_id,stored.event_seq,stored.request_id],
        |r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?,r.get(5)?,r.get(6)?)),
    )?;
    if let Some(raw) = result_json.as_deref().filter(|s| !s.is_empty()) {
        serde_json::from_str::<Value>(raw).map_err(|_| Projection)?;
    }
    let draft_ids: Vec<String> = serde_json::from_str(if draft_ids.is_empty() {
        "[]"
    } else {
        &draft_ids
    })
    .map_err(|_| Projection)?;
    for id in draft_ids {
        let draft:Option<(String,String,String,String,Option<String>)>=tx.query_row(
            "SELECT id,conversation_id,body,status,outbox_receipt FROM main.drafts WHERE user_id=?1 AND id=?2",
            params![stored.owner_id,id],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?))).optional()?;
        if draft.as_ref().map(|row| row.0.as_str()) != Some(id.as_str()) {
            return Err(Projection);
        }
    }
    Ok(())
}

/// Only a whole committed operation produces the existing MCP feedback
/// response. Existing immutable owner-wide expiry token and the authenticated
/// feedback observation must come from the already admitted actual caller;
/// no read-only session can construct them here.
pub(crate) fn complete_feedback(
    connection: &mut Connection,
    owner: &AdmittedOwner<'_>,
    admitted: &ObservedFeedback<'_>,
    expiry: Option<&AdmittedDraftExpiry<'_>>,
    args: &Value,
    times: FeedbackTimes,
) -> Result<Value, CompleteFeedbackError> {
    use CompleteFeedbackError::*;
    let expiry = expiry
        .filter(|token| token.matches_owner(owner))
        .ok_or(MissingExpiryAdmission)?;
    let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let result = complete_feedback_in_transaction(&tx, owner, admitted, expiry, args, times)?;
    tx.commit()?;
    Ok(result)
}
fn complete_feedback_in_transaction(
    tx: &Transaction<'_>,
    owner: &AdmittedOwner<'_>,
    admitted: &ObservedFeedback<'_>,
    expiry: &AdmittedDraftExpiry<'_>,
    args: &Value,
    times: FeedbackTimes,
) -> Result<Value, CompleteFeedbackError> {
    if !expiry.matches_owner(owner) {
        return Err(CompleteFeedbackError::MissingExpiryAdmission);
    }
    let stored = stage_feedback(
        tx,
        owner,
        admitted,
        args,
        times.feedback_at,
        times.updated_at,
    )?;
    stage_owner_expiry(tx, expiry, owner, times.expiry_now)?;
    verify_projection(tx, &stored)?;
    if stored.pending == PendingContinuation::FeedbackThenEventAndChatRule {
        ignore::apply_ignore(tx, &stored, times.rule_now, times.revision_now)?;
        // Do not assume policy effects left feedback unaltered.
        verify_projection(tx, &stored)?;
    }
    let response = json!({"ok":true,"event_seq":stored.event_seq,"request_id":stored.request_id,
        "feedback":{"label":stored.label,"actor":stored.actor,"at":stored.feedback_at}});
    Ok(response)
}

pub(crate) fn parse_feedback(args: &Value) -> Result<(i64, &str), CompleteFeedbackError> {
    let fields = args
        .as_object()
        .ok_or(CompleteFeedbackError::InvalidRequest)?;
    if fields.len() != 3 {
        return Err(CompleteFeedbackError::InvalidRequest);
    }
    let event = fields
        .get("event_seq")
        .and_then(Value::as_i64)
        .filter(|n| *n > 0)
        .ok_or(CompleteFeedbackError::InvalidRequest)?;
    let required = |field: &str| {
        fields
            .get(field)
            .and_then(Value::as_str)
            .map(|s| {
                s.trim_matches(|c: char| {
                    c.is_whitespace() || ('\u{001c}'..='\u{001f}').contains(&c)
                })
            })
            .ok_or(CompleteFeedbackError::InvalidRequest)
    };
    let req = required("request_id")?;
    if !(1..=128).contains(&req.len())
        || !req
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.:-".contains(&b))
    {
        return Err(CompleteFeedbackError::InvalidRequest);
    }
    if !matches!(
        required("label")?,
        "important" | "not_important" | "ignore_chat"
    ) {
        return Err(CompleteFeedbackError::InvalidRequest);
    }
    Ok((event, req))
}
/// Exact selected feedback operation. Expiry receipt is only constructed by
/// the shared retained principal write admission; actor comes from that
/// principal's matched identity, never from request arguments.
pub(crate) fn apply_primary_feedback_in_transaction(
    tx: &Transaction<'_>,
    owner: &AdmittedOwner<'_>,
    expiry: &AdmittedDraftExpiry<'_>,
    actor: &str,
    args: &Value,
    now: f64,
) -> Result<Value, CompleteFeedbackError> {
    let (event, req) = parse_feedback(args)?;
    let row = observe(tx, owner.user_id(), event, req)?.ok_or(CompleteFeedbackError::Projection)?;
    let admitted = ObservedFeedback {
        owner_id: owner.user_id(),
        send_gate: Some(true),
        event_seq: event,
        request_id: req,
        status: Some(row.status.as_str()),
        actor: Some(actor),
    };
    complete_feedback_in_transaction(
        tx,
        owner,
        &admitted,
        expiry,
        args,
        FeedbackTimes {
            feedback_at: now,
            updated_at: now,
            expiry_now: now,
            rule_now: now,
            revision_now: now,
        },
    )
}

#[cfg(test)]
#[path = "workspace_triage_feedback_complete_tests.rs"]
mod tests;
