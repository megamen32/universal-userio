//! Candidate-only legacy local mark_read_through metadata and statement source.
//! No read mark, provider receipt, ACK, cursor write or route admission.
use crate::{cursor_reads::ReadCursor, AdmittedOwner};
use std::collections::BTreeSet;

pub(super) const MARK_READ_THROUGH: &str = "UPDATE messages SET seen_at=COALESCE(seen_at,?)
    WHERE user_id=? AND conversation_id=? AND deleted_at IS NULL AND direction!='outgoing'
    AND (received_at<? OR (received_at=? AND rowid<=?))
    AND seen_at IS NULL";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct ReadThroughRequest<'a> {
    pub(crate) raw_conversation_id: &'a str,
    pub(crate) message_id: &'a str,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct FirstAliasObservation<'a> {
    pub(crate) owner: &'a str,
    pub(crate) raw_conversation_id: &'a str,
    pub(crate) resolved_conversation_id: &'a str,
}

#[derive(Debug)]
pub(crate) struct CursorObservation<'a> {
    pub(crate) owner: &'a str,
    pub(crate) selected_message_id: &'a str,
    // Actual resolved conversation from the existing read_cursor query.
    pub(crate) queried_conversation_id: &'a str,
    pub(crate) cursor: Option<&'a ReadCursor>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ReadThroughRow<'a> {
    pub(crate) owner: &'a str,
    pub(crate) conversation_id: &'a str,
    pub(crate) rowid: i64,
    pub(crate) received_at: f64,
    pub(crate) direction: &'a str,
    pub(crate) deleted: bool,
    pub(crate) seen: bool,
    // Exact match to the selected nondeleted cursor key, observed by the
    // retained producer, not an arbitrary message id from this helper.
    pub(crate) cursor_key_matches: bool,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct CompleteReadThroughObservation<'a> {
    pub(crate) owner: &'a str,
    pub(crate) conversation_id: &'a str,
    pub(crate) complete: bool,
    pub(crate) rows: &'a [ReadThroughRow<'a>],
}

#[derive(Debug, PartialEq)]
pub(crate) struct LocalReadThroughCandidate<'a> {
    pub(crate) conversation_id: &'a str,
    pub(crate) cursor_rowid: i64,
    pub(crate) cursor_received_at: f64,
    pub(crate) observed_now: f64,
    // Set of selected rowids, sorted only for deterministic diagnostics; no
    // execution order or successful affected-row count is asserted.
    pub(crate) candidate_rowids: Vec<i64>,
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) enum ReadThroughFactsError {
    MissingObservation,
    MissingCursor,
    IncoherentObservation,
}

/// Exact local read predicate from complete retained same-owner metadata.
/// Legacy resolves the conversation once, then read_cursor resolves again.
/// Do not import a second-hop cursor boundary into a different update chat.
/// No source/provider_read predicate: those are distinct provider effects.
pub(crate) fn propose_local_read_through<'a>(
    owner: &AdmittedOwner<'_>,
    request: ReadThroughRequest<'_>,
    alias: Option<FirstAliasObservation<'a>>,
    cursor: Option<CursorObservation<'_>>,
    snapshot: Option<CompleteReadThroughObservation<'_>>,
    observed_now: f64,
) -> Result<LocalReadThroughCandidate<'a>, ReadThroughFactsError> {
    use ReadThroughFactsError::*;
    let alias = alias.ok_or(MissingObservation)?;
    let observed = cursor.ok_or(MissingObservation)?;
    let snapshot = snapshot.ok_or(MissingObservation)?;
    if request.raw_conversation_id.is_empty()
        || request.message_id.is_empty()
        || alias.owner != owner.user_id()
        || alias.raw_conversation_id != request.raw_conversation_id
        || alias.resolved_conversation_id.is_empty()
        || observed.owner != owner.user_id()
        || observed.selected_message_id != request.message_id
        || observed.queried_conversation_id != alias.resolved_conversation_id
        || snapshot.owner != owner.user_id()
        || snapshot.conversation_id != alias.resolved_conversation_id
        || !snapshot.complete
        || !observed_now.is_finite()
    {
        return Err(IncoherentObservation);
    }
    let cursor = observed.cursor.ok_or(MissingCursor)?;
    if !cursor.received_at.is_finite() {
        return Err(IncoherentObservation);
    }
    let mut keys = BTreeSet::new();
    let mut candidates = BTreeSet::new();
    let mut observed_cursor = false;
    for row in snapshot.rows {
        if row.owner != owner.user_id()
            || row.conversation_id != alias.resolved_conversation_id
            || !row.received_at.is_finite()
            || !keys.insert(row.rowid)
        {
            return Err(IncoherentObservation);
        }
        if row.rowid == cursor.rowid || row.cursor_key_matches {
            if row.rowid != cursor.rowid
                || !row.cursor_key_matches
                || row.deleted
                || row.received_at != cursor.received_at
                || row.direction != cursor.direction
            {
                return Err(IncoherentObservation);
            }
            observed_cursor = true;
        }
        if !row.deleted
            && row.direction != "outgoing"
            && !row.seen
            && (row.received_at < cursor.received_at
                || (row.received_at == cursor.received_at && row.rowid <= cursor.rowid))
        {
            candidates.insert(row.rowid);
        }
    }
    if !observed_cursor {
        return Err(IncoherentObservation);
    }
    Ok(LocalReadThroughCandidate {
        conversation_id: alias.resolved_conversation_id,
        cursor_rowid: cursor.rowid,
        cursor_received_at: cursor.received_at,
        observed_now,
        candidate_rowids: candidates.into_iter().collect(),
    })
}

#[cfg(test)]
#[path = "local_read_through_candidate_tests.rs"]
mod tests;
