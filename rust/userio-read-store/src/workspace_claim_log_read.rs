//! Existing private display-only workspace.claim_log(event_seq) response.
//! Only the exact legacy visible claim/attempt columns are read; this is
//! not a lease receipt, worker claim action, dispatch or privilege grant.
use super::{require_verified_read, WorkspacePolicyReadError};
use crate::{workspace_chat_policy::ReadCapabilityFact, AdmittedOwner, ReadStore};
use rusqlite::{params, OptionalExtension};
use serde_json::{json, Value};

#[derive(Debug)]
pub(crate) enum ClaimLogReadError {
    Read(WorkspacePolicyReadError),
    Storage(rusqlite::Error),
    InvalidEvent,
    ClaimNotFound,
    InvalidStoredFacts,
}
impl From<WorkspacePolicyReadError> for ClaimLogReadError {
    fn from(error: WorkspacePolicyReadError) -> Self {
        Self::Read(error)
    }
}
impl From<rusqlite::Error> for ClaimLogReadError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error)
    }
}

struct ClaimRow {
    event_seq: i64,
    worker_id: String,
    status: String,
    lease_expires_at: f64,
    attempts: i64,
    claimed_at: f64,
    updated_at: f64,
    completed_at: Option<f64>,
    last_error: Option<String>,
}
struct AttemptRow {
    id: i64,
    event_seq: i64,
    worker_id: String,
    action: String,
    at: f64,
    detail: Option<String>,
}

impl ClaimRow {
    fn project(self, event_seq: i64) -> Result<Value, ClaimLogReadError> {
        if self.event_seq != event_seq
            || ![self.lease_expires_at, self.claimed_at, self.updated_at]
                .into_iter()
                .all(f64::is_finite)
            || self.completed_at.is_some_and(|at| !at.is_finite())
        {
            return Err(ClaimLogReadError::InvalidStoredFacts);
        }
        Ok(
            json!({"event_seq":self.event_seq,"worker_id":self.worker_id,"status":self.status,
            "lease_expires_at":self.lease_expires_at,"attempts":self.attempts,"claimed_at":self.claimed_at,
            "updated_at":self.updated_at,"completed_at":self.completed_at,"last_error":self.last_error}),
        )
    }
}
impl AttemptRow {
    fn project(self, event_seq: i64) -> Result<Value, ClaimLogReadError> {
        if self.event_seq != event_seq || !self.at.is_finite() {
            return Err(ClaimLogReadError::InvalidStoredFacts);
        }
        Ok(
            json!({"id":self.id,"event_seq":self.event_seq,"worker_id":self.worker_id,
            "action":self.action,"at":self.at,"detail":self.detail}),
        )
    }
}

impl ReadStore {
    /// Retained owner/read fact and the exact positive SQLite integer event
    /// selection; no claim token, worker authority or response on a missing
    /// claim, even when an orphan attempt row remains. Both SELECTs use one
    /// owner-scoped read snapshot, native order by log ID remains unchanged.
    pub(crate) fn workspace_claim_log_read(
        &self,
        owner: &AdmittedOwner<'_>,
        event_seq: i64,
        read: ReadCapabilityFact,
    ) -> Result<Value, ClaimLogReadError> {
        require_verified_read(read)?;
        if event_seq <= 0 {
            return Err(ClaimLogReadError::InvalidEvent);
        }
        let snapshot = self.connection.unchecked_transaction()?;
        let body = Self::workspace_claim_log_read_in_snapshot(owner, event_seq, read, &snapshot)?;
        snapshot.commit()?;
        Ok(body)
    }

    /// The caller retains the actual same-store read admission and snapshot.
    pub(crate) fn workspace_claim_log_read_in_snapshot(
        owner: &AdmittedOwner<'_>,
        event_seq: i64,
        read: ReadCapabilityFact,
        snapshot: &rusqlite::Transaction<'_>,
    ) -> Result<Value, ClaimLogReadError> {
        require_verified_read(read)?;
        if event_seq <= 0 {
            return Err(ClaimLogReadError::InvalidEvent);
        }
        let claim = snapshot
            .query_row(
                include_str!("workspace_claim_log_claim_read.sql"),
                params![owner.user_id(), event_seq],
                |r| {
                    Ok(ClaimRow {
                        event_seq: r.get(0)?,
                        worker_id: r.get(1)?,
                        status: r.get(2)?,
                        lease_expires_at: r.get(3)?,
                        attempts: r.get(4)?,
                        claimed_at: r.get(5)?,
                        updated_at: r.get(6)?,
                        completed_at: r.get(7)?,
                        last_error: r.get(8)?,
                    })
                },
            )
            .optional()?
            .ok_or(ClaimLogReadError::ClaimNotFound)?
            .project(event_seq)?;
        let log = {
            let mut statement =
                snapshot.prepare(include_str!("workspace_claim_log_attempt_read.sql"))?;
            let rows = statement.query_map(params![owner.user_id(), event_seq], |r| {
                Ok(AttemptRow {
                    id: r.get(0)?,
                    event_seq: r.get(1)?,
                    worker_id: r.get(2)?,
                    action: r.get(3)?,
                    at: r.get(4)?,
                    detail: r.get(5)?,
                })
            })?;
            rows.map(|row| row?.project(event_seq))
                .collect::<Result<Vec<_>, ClaimLogReadError>>()?
        };
        Ok(json!({"ok":true,"claim":claim,"log":log}))
    }
}

#[cfg(test)]
#[path = "workspace_claim_log_read_tests.rs"]
mod tests;
