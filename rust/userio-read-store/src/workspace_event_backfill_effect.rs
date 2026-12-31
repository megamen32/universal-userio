//! Exact legacy workspace event rows and marker in the existing isolated
//! pending constructor. Only a historical completed policy marker can
//! select this branch until the real policy migration is implemented.
//! No production authority, file-backed DB, commit or background effect.
use super::{
    require_isolated_transaction, workspace_queued_at_migration::QueuedAtMetadataStage,
    AdditiveFlagsError,
};
use rusqlite::{params, Transaction};
use std::collections::{BTreeMap, BTreeSet};

const POLICY_MARKER: &str = "workspace_conversation_kind_backfilled_v1";
const BACKFILL_MARKER: &str = "workspace_events_backfilled_v1";
const CANDIDATES: &str = include_str!("workspace_event_backfill_effect_candidates.sql");

#[derive(Debug)]
pub(crate) enum WorkspaceBackfillEffectError {
    Isolation(AdditiveFlagsError),
    Storage(rusqlite::Error),
    Changed,
    InvalidClock,
}
impl From<rusqlite::Error> for WorkspaceBackfillEffectError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum WorkspaceEventBackfillOutcome {
    DeferredByPolicy,
    ExistingMarker,
    Backfilled(usize),
}
impl WorkspaceEventBackfillOutcome {
    pub(crate) fn completed(self) -> bool {
        !matches!(self, Self::DeferredByPolicy)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum WorkspaceQueueTimeOutcome {
    Deferred,
    ExistingColumn,
    Assigned(usize),
}

type Key = (String, String, String);
#[derive(Clone, Debug, Eq, PartialEq)]
struct Candidate {
    key: Key,
    conversation: String,
    eligible: i64,
}
#[derive(Clone, Debug, Eq, PartialEq)]
struct Event {
    sequence: i64,
    candidate: Candidate,
    reconciled: i64,
    queued_at_bits: Option<u64>,
}

fn has_marker(tx: &Transaction<'_>, key: &str) -> Result<bool, rusqlite::Error> {
    tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM main.settings WHERE key=?1)",
        [key],
        |r| r.get(0),
    )
}
fn queued_at_exists(tx: &Transaction<'_>) -> Result<bool, rusqlite::Error> {
    tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('workspace_events','main') WHERE name='queued_at')",
        [],|r|r.get(0),
    )
}
fn events(tx: &Transaction<'_>) -> Result<Vec<Event>, rusqlite::Error> {
    let queued = queued_at_exists(tx)?;
    let sql = if queued {
        "SELECT seq,user_id,source,message_id,conversation_id,eligible,reconciled,queued_at FROM main.workspace_events ORDER BY seq"
    } else {
        "SELECT seq,user_id,source,message_id,conversation_id,eligible,reconciled FROM main.workspace_events ORDER BY seq"
    };
    let mut statement = tx.prepare(sql)?;
    let rows = statement.query_map([], |r| {
        Ok(Event {
            sequence: r.get(0)?,
            candidate: Candidate {
                key: (r.get(1)?, r.get(2)?, r.get(3)?),
                conversation: r.get(4)?,
                eligible: r.get(5)?,
            },
            reconciled: r.get(6)?,
            queued_at_bits: if queued {
                Some(r.get::<_, f64>(7)?.to_bits())
            } else {
                None
            },
        })
    })?;
    rows.collect()
}
fn candidates(tx: &Transaction<'_>) -> Result<Vec<Candidate>, rusqlite::Error> {
    let mut statement = tx.prepare(CANDIDATES)?;
    let rows = statement.query_map([], |r| {
        Ok(Candidate {
            key: (r.get(0)?, r.get(1)?, r.get(2)?),
            conversation: r.get(3)?,
            eligible: r.get(4)?,
        })
    })?;
    rows.collect()
}

/// Legacy _backfill_workspace_events, including INSERT OR IGNORE order and
/// the marker only after exact readback. The parent owns rollback of the
/// complete isolated constructor on any error. Preserve original rows,
/// compare new rows in sequence order and refuse ignored/replaced effects.
pub(crate) fn stage_isolated_workspace_event_backfill(
    tx: &Transaction<'_>,
) -> Result<WorkspaceEventBackfillOutcome, WorkspaceBackfillEffectError> {
    use WorkspaceBackfillEffectError::*;
    require_isolated_transaction(tx).map_err(Isolation)?;
    if !has_marker(tx, POLICY_MARKER)? {
        return Ok(WorkspaceEventBackfillOutcome::DeferredByPolicy);
    }
    if has_marker(tx, BACKFILL_MARKER)? {
        return Ok(WorkspaceEventBackfillOutcome::ExistingMarker);
    }
    let before = events(tx)?;
    let queued = queued_at_exists(tx)?;
    let original: BTreeMap<_, _> = before
        .iter()
        .map(|row| (row.candidate.key.clone(), row))
        .collect();
    let mut seen: BTreeSet<_> = original.keys().cloned().collect();
    let expected_new: Vec<_> = candidates(tx)?
        .into_iter()
        .filter(|row| seen.insert(row.key.clone()))
        .collect();
    // Keep the original SELECT including existing rows: OR IGNORE preserves
    // old events and SQLite's actual allocation order, just as legacy does.
    let insert=format!("INSERT OR IGNORE INTO main.workspace_events(user_id,source,message_id,conversation_id,eligible) {CANDIDATES}");
    if tx.execute(&insert, [])? != expected_new.len() {
        return Err(Changed);
    }
    let after = events(tx)?;
    let mut actual_new = Vec::new();
    let mut original_count = 0usize;
    for row in &after {
        if let Some(old) = original.get(&row.candidate.key) {
            if *old != row {
                return Err(Changed);
            }
            original_count += 1;
        } else {
            if row.reconciled != 0 || row.queued_at_bits != queued.then_some(0.0f64.to_bits()) {
                return Err(Changed);
            }
            actual_new.push(row.candidate.clone());
        }
    }
    if original_count != original.len() || actual_new != expected_new {
        return Err(Changed);
    }
    if tx.execute(
        "INSERT OR IGNORE INTO main.settings(key,value) VALUES (?1,'1')",
        [BACKFILL_MARKER],
    )? != 1
    {
        return Err(Changed);
    }
    let marker: String = tx.query_row(
        "SELECT value FROM main.settings WHERE key=?1",
        [BACKFILL_MARKER],
        |r| r.get(0),
    )?;
    if marker != "1" || events(tx)? != after || !has_marker(tx, POLICY_MARKER)? {
        return Err(Changed);
    }
    Ok(WorkspaceEventBackfillOutcome::Backfilled(
        expected_new.len(),
    ))
}

/// Legacy queued_at assignment only when the metadata column was created
/// on this transaction and the earlier event phase really completed (or
/// the historical marker made it a legacy no-op). No generic timestamp
/// input or marker receipt outside our existing isolated constructor.
pub(crate) fn stage_isolated_workspace_queue_time(
    tx: &Transaction<'_>,
    metadata: &QueuedAtMetadataStage,
    backfill: WorkspaceEventBackfillOutcome,
    sampled_at: Option<f64>,
) -> Result<WorkspaceQueueTimeOutcome, WorkspaceBackfillEffectError> {
    use WorkspaceBackfillEffectError::*;
    require_isolated_transaction(tx).map_err(Isolation)?;
    if !backfill.completed() {
        if sampled_at.is_some() {
            return Err(InvalidClock);
        }
        return Ok(WorkspaceQueueTimeOutcome::Deferred);
    }
    if !has_marker(tx, POLICY_MARKER)? || !has_marker(tx, BACKFILL_MARKER)? {
        return Err(Changed);
    }
    if !metadata.added() {
        if sampled_at.is_some() {
            return Err(InvalidClock);
        }
        return Ok(WorkspaceQueueTimeOutcome::ExistingColumn);
    }
    let sample = sampled_at
        .filter(|v| v.is_finite() && *v >= 0.0)
        .ok_or(InvalidClock)?;
    let mut expected = events(tx)?;
    for row in &mut expected {
        row.queued_at_bits = Some(sample.to_bits());
    }
    let changed = tx.execute(
        "UPDATE main.workspace_events SET queued_at=?1",
        params![sample],
    )?;
    if changed != expected.len()
        || events(tx)? != expected
        || !has_marker(tx, POLICY_MARKER)?
        || !has_marker(tx, BACKFILL_MARKER)?
    {
        return Err(Changed);
    }
    Ok(WorkspaceQueueTimeOutcome::Assigned(changed))
}

#[cfg(test)]
#[path = "workspace_event_backfill_effect_tests.rs"]
mod tests;
