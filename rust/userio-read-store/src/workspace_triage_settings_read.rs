//! Actual existing owner-scoped workspace.triage.get metadata read.
//! Existing verified read fact checked before any DB access. No triage
//! decision, worker, feedback, mutation, model or public route.
use crate::{
    workspace_chat_policy::ReadCapabilityFact,
    workspace_chat_policy_reader::{require_verified_read, WorkspacePolicyReadError},
    AdmittedOwner, ReadStore,
};
use serde_json::{json, Value};

impl ReadStore {
    pub(crate) fn owner_workspace_triage_settings(
        &self,
        owner: &AdmittedOwner<'_>,
        read: ReadCapabilityFact,
    ) -> Result<Value, WorkspacePolicyReadError> {
        require_verified_read(read)?;
        let snapshot = self.connection.unchecked_transaction()?;
        let result = self.owner_workspace_triage_settings_in_snapshot(owner, read, &snapshot);
        snapshot.rollback()?;
        result
    }
    /// Reuse the exact owner-scoped read under the caller's actual same
    /// connection snapshot; no nested transaction or substituted store.
    pub(crate) fn owner_workspace_triage_settings_in_snapshot(
        &self,
        owner: &AdmittedOwner<'_>,
        read: ReadCapabilityFact,
        snapshot: &rusqlite::Transaction<'_>,
    ) -> Result<Value, WorkspacePolicyReadError> {
        require_verified_read(read)?;
        if !std::ptr::eq(&self.connection, &**snapshot) || snapshot.is_autocommit() {
            return Err(WorkspacePolicyReadError::InvalidStoredFacts);
        }
        Ok(observe_triage_row(snapshot, owner)?.unwrap_or_else(|| {
            json!({"enabled":true,"threshold":0.75,"min_confidence":0.65,
                "revision":1,"policy_version":"workspace-triage-v1:r1"})
        }))
    }
}
/// The actual stored row, distinguishing absence from the read default.
/// Only called inside a caller-owned, already-admitted transaction.
pub(crate) fn observe_triage_row(
    snapshot: &rusqlite::Transaction<'_>,
    owner: &AdmittedOwner<'_>,
) -> Result<Option<Value>, WorkspacePolicyReadError> {
    let table: bool = snapshot.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_list('workspace_triage_settings') WHERE schema='main' AND type='table' AND name='workspace_triage_settings' COLLATE BINARY)",
            [],
            |row| row.get(0),
        )?;
    if !table {
        return Err(WorkspacePolicyReadError::InvalidStoredFacts);
    }
    let mut statement = snapshot.prepare(include_str!("workspace_triage_settings_read.sql"))?;
    let mut rows = statement.query([owner.user_id()])?;
    let row = match rows.next()? {
        Some(row) => Some((
            row.get::<_, i64>(0)?,
            row.get::<_, f64>(1)?,
            row.get::<_, f64>(2)?,
            row.get::<_, i64>(3)?,
            row.get::<_, f64>(4)?,
        )),
        None => None,
    };
    // Require unique owner settings; a malformed duplicate or non-table
    // is not evidence that the first visible row belongs to this user.
    if rows.next()?.is_some() {
        return Err(WorkspacePolicyReadError::InvalidStoredFacts);
    }
    let Some((enabled, threshold, min_confidence, revision, updated_at)) = row else {
        // Absent row has no observed update timestamp. Preserve
        // the literal legacy display defaults, never write them.
        return Ok(None);
    };
    // Legacy writer only accepts bounded probabilities and positive
    // revision. Invalid persisted metadata is unavailable, not a
    // fabricated default, decision or enabled status.
    if !(0.0..=1.0).contains(&threshold)
        || !(0.0..=1.0).contains(&min_confidence)
        || revision < 1
        || !updated_at.is_finite()
    {
        return Err(WorkspacePolicyReadError::InvalidStoredFacts);
    }
    Ok(Some(
        json!({"enabled":enabled!=0,"threshold":threshold,"min_confidence":min_confidence,
            "revision":revision,"updated_at":updated_at,"policy_version":format!("workspace-triage-v1:r{revision}")}),
    ))
}

#[cfg(test)]
#[path = "workspace_triage_settings_read_tests.rs"]
mod tests;

#[path = "workspace_triage_setting_proposal.rs"]
pub(crate) mod proposal;

#[path = "workspace_triage_feedback_proposal.rs"]
pub(crate) mod feedback;
