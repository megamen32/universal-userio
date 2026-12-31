//! Actual owner-scoped local mark_seen effect; no provider read state, message
//! body, dispatch, or authority issuance. Future caller owns verified write
//! operation admission and the selected writable connection.
use super::{
    propose_mark_seen, MarkSeenCandidate, MarkSeenFactsError, MarkSeenObservation,
    MarkSeenSelection, ObservedSeenRow, MARK_SEEN,
};
use crate::AdmittedOwner;
use rusqlite::{params, Connection, TransactionBehavior};

#[derive(Debug)]
pub(crate) enum MarkSeenStoreError {
    Facts(MarkSeenFactsError),
    UnexpectedRow,
    Storage(rusqlite::Error),
}

impl From<rusqlite::Error> for MarkSeenStoreError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error)
    }
}

impl From<MarkSeenFactsError> for MarkSeenStoreError {
    fn from(error: MarkSeenFactsError) -> Self {
        Self::Facts(error)
    }
}

#[derive(PartialEq)]
struct RowMetadata {
    owner: String,
    source: String,
    message_id: String,
    conversation_id: String,
    seen_at: Option<f64>,
}

// Read exact fixed metadata within the caller's immediate transaction. The
// extra row guard refuses an incompatible catalogue instead of choosing one.
fn observe(
    connection: &Connection,
    owner: &AdmittedOwner<'_>,
    selection: MarkSeenSelection<'_>,
) -> Result<Option<RowMetadata>, MarkSeenStoreError> {
    let mut statement = connection.prepare(include_str!("local_mark_seen_observe.sql"))?;
    let mut rows = statement.query(params![
        owner.user_id(),
        selection.source,
        selection.message_id
    ])?;
    let Some(row) = rows.next()? else {
        return Ok(None);
    };
    let observed = RowMetadata {
        owner: row.get(0)?,
        source: row.get(1)?,
        message_id: row.get(2)?,
        conversation_id: row.get(3)?,
        seen_at: row.get(4)?,
    };
    if rows.next()?.is_some() || observed.seen_at.is_some_and(|time| !time.is_finite()) {
        return Err(MarkSeenStoreError::UnexpectedRow);
    }
    Ok(Some(observed))
}

/// Exact legacy changed boolean. The optional retained conversation must
/// match the observed row if supplied; absence and repeat are harmless
/// false, invalid scope/readback or failed SQLite effects are errors. No
/// direction/deletion/provider_read filter is introduced.
pub(crate) fn mark_seen(
    connection: &mut Connection,
    owner: &AdmittedOwner<'_>,
    selection: MarkSeenSelection<'_>,
    now: f64,
) -> Result<bool, MarkSeenStoreError> {
    let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let prior = observe(&tx, owner, selection)?;
    let observed = match prior.as_ref() {
        Some(row) => MarkSeenObservation {
            owner: &row.owner,
            source: &row.source,
            message_id: &row.message_id,
            row: ObservedSeenRow::Present {
                conversation_id: &row.conversation_id,
                seen: row.seen_at.is_some(),
            },
        },
        None => MarkSeenObservation {
            owner: owner.user_id(),
            source: selection.source,
            message_id: selection.message_id,
            row: ObservedSeenRow::Absent,
        },
    };
    let candidate = propose_mark_seen(owner, selection, Some(observed), now)?;
    let MarkSeenCandidate::SetSeenCandidate { observed_now } = candidate else {
        return Ok(false);
    };
    let Some(mut expected) = prior else {
        return Err(MarkSeenStoreError::UnexpectedRow);
    };
    let affected = tx.execute(
        MARK_SEEN,
        params![
            observed_now,
            owner.user_id(),
            selection.source,
            selection.message_id
        ],
    )?;
    expected.seen_at = Some(observed_now);
    if affected != 1 || observe(&tx, owner, selection)? != Some(expected) {
        return Err(MarkSeenStoreError::UnexpectedRow);
    }
    tx.commit()?;
    Ok(true)
}

#[cfg(test)]
#[path = "local_mark_seen_store_tests.rs"]
mod tests;
