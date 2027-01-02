//! Candidate-only legacy conversation summary invalidation, not maintenance
//! or deletion. All inputs are already observed scoped metadata.
use crate::AdmittedOwner;
use std::collections::HashSet;

const INVALIDATE_MESSAGE_SUMMARY: &str =
    "DELETE FROM conversation_summaries WHERE user_id=? AND EXISTS (
    SELECT 1 FROM messages m WHERE m.user_id=? AND m.source=? AND m.message_id=?
    AND m.conversation_id=conversation_summaries.conversation_id
)";
const INVALIDATE_LATE_INSERT: &str = "DELETE FROM conversation_summaries
    WHERE user_id=? AND conversation_id=? AND EXISTS (
        SELECT 1 FROM messages m WHERE m.user_id=? AND m.conversation_id=?
        AND m.rowid<=conversation_summaries.through_message_rowid AND m.received_at>=?)";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct SummaryMessageScope<'a> {
    pub(crate) owner: &'a str,
    pub(crate) source: &'a str,
    pub(crate) message_id: &'a str,
    pub(crate) conversation_id: &'a str,
    pub(crate) account_ref: &'a str,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct MessageChangeObservation<'a> {
    pub(crate) scope: SummaryMessageScope<'a>,
    pub(crate) exact_current_row_verified: bool,
    pub(crate) change_observed: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ObservedSummary<'a> {
    Absent {
        owner: &'a str,
        conversation_id: &'a str,
    },
    Present {
        owner: &'a str,
        conversation_id: &'a str,
        through_rowid: i64,
    },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct InsertedMessageObservation<'a> {
    pub(crate) scope: SummaryMessageScope<'a>,
    pub(crate) exact_insert_observed: bool,
    pub(crate) rowid: i64,
    pub(crate) received_at: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct TimedFrontierRow<'a> {
    pub(crate) owner: &'a str,
    pub(crate) conversation_id: &'a str,
    pub(crate) rowid: i64,
    pub(crate) received_at: f64,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct CompleteFrontierObservation<'a> {
    pub(crate) owner: &'a str,
    pub(crate) conversation_id: &'a str,
    pub(crate) through_rowid: i64,
    pub(crate) complete: bool,
    // Complete bounded snapshot of every row <= through, including any
    // source/deleted state; those were not filtered by legacy SQL.
    pub(crate) rows: &'a [TimedFrontierRow<'a>],
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) enum SummaryInvalidationCandidate {
    NoCandidate,
    MessageChanged,
    LateInsertOverlap,
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) enum SummaryInvalidationError {
    MissingObservation,
    IncoherentObservation,
}

fn validate_scope(
    owner: &AdmittedOwner<'_>,
    scope: SummaryMessageScope<'_>,
) -> Result<(), SummaryInvalidationError> {
    if scope.owner != owner.user_id()
        || scope.source.is_empty()
        || scope.message_id.is_empty()
        || scope.conversation_id.is_empty()
    {
        return Err(SummaryInvalidationError::IncoherentObservation);
    }
    Ok(())
}

fn observed_through(
    scope: SummaryMessageScope<'_>,
    summary: Option<ObservedSummary<'_>>,
) -> Result<Option<i64>, SummaryInvalidationError> {
    let s = summary.ok_or(SummaryInvalidationError::MissingObservation)?;
    match s {
        ObservedSummary::Absent {
            owner,
            conversation_id,
        } if owner == scope.owner && conversation_id == scope.conversation_id => Ok(None),
        ObservedSummary::Present {
            owner,
            conversation_id,
            through_rowid,
        } if owner == scope.owner && conversation_id == scope.conversation_id => {
            Ok(Some(through_rowid))
        }
        _ => Err(SummaryInvalidationError::IncoherentObservation),
    }
}

/// A verified change to this exact currently stored message can invalidate
/// its same-conversation summary regardless of the summary's anchor. An
/// unrelated message key or unverified row cannot select another summary.
pub(crate) fn propose_changed_message_invalidation(
    owner: &AdmittedOwner<'_>,
    scope: SummaryMessageScope<'_>,
    observed: Option<MessageChangeObservation<'_>>,
    summary: Option<ObservedSummary<'_>>,
) -> Result<SummaryInvalidationCandidate, SummaryInvalidationError> {
    use SummaryInvalidationError::*;
    validate_scope(owner, scope)?;
    let observed = observed.ok_or(MissingObservation)?;
    if observed.scope != scope || !observed.exact_current_row_verified {
        return Err(IncoherentObservation);
    }
    if !observed.change_observed {
        return Ok(SummaryInvalidationCandidate::NoCandidate);
    }
    Ok(if observed_through(scope, summary)?.is_some() {
        SummaryInvalidationCandidate::MessageChanged
    } else {
        SummaryInvalidationCandidate::NoCandidate
    })
}

/// Exact late-insert temporal criterion: any message in this owner/chat
/// with rowid <= summary.through and received_at >= inserted.received_at.
/// This is a candidate only, never actual deletion or successful ingest.
pub(crate) fn propose_late_insert_invalidation(
    owner: &AdmittedOwner<'_>,
    scope: SummaryMessageScope<'_>,
    inserted: Option<InsertedMessageObservation<'_>>,
    summary: Option<ObservedSummary<'_>>,
    frontier: Option<CompleteFrontierObservation<'_>>,
) -> Result<SummaryInvalidationCandidate, SummaryInvalidationError> {
    use SummaryInvalidationError::*;
    validate_scope(owner, scope)?;
    let inserted = inserted.ok_or(MissingObservation)?;
    if inserted.scope != scope
        || !inserted.exact_insert_observed
        || !inserted.received_at.is_finite()
    {
        return Err(IncoherentObservation);
    }
    let Some(through) = observed_through(scope, summary)? else {
        return Ok(SummaryInvalidationCandidate::NoCandidate);
    };
    let frontier = frontier.ok_or(MissingObservation)?;
    if frontier.owner != scope.owner
        || frontier.conversation_id != scope.conversation_id
        || frontier.through_rowid != through
        || !frontier.complete
    {
        return Err(IncoherentObservation);
    }
    let mut keys = HashSet::new();
    let mut overlap = false;
    let mut inserted_in_frontier = false;
    for row in frontier.rows {
        if row.owner != scope.owner
            || row.conversation_id != scope.conversation_id
            || row.rowid > through
            || !row.received_at.is_finite()
            || !keys.insert(row.rowid)
        {
            return Err(IncoherentObservation);
        }
        if row.rowid == inserted.rowid {
            if row.received_at != inserted.received_at {
                return Err(IncoherentObservation);
            }
            inserted_in_frontier = true;
        }
        overlap |= row.received_at >= inserted.received_at;
    }
    if inserted.rowid <= through && !inserted_in_frontier {
        return Err(IncoherentObservation);
    }
    Ok(if overlap {
        SummaryInvalidationCandidate::LateInsertOverlap
    } else {
        SummaryInvalidationCandidate::NoCandidate
    })
}

#[cfg(test)]
#[path = "summary_invalidation_candidates_tests.rs"]
mod tests;
