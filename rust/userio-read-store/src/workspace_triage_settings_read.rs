//! Actual existing owner-scoped workspace.triage.get metadata read.
//! Existing verified read fact checked before any DB access. No triage
//! decision, worker, feedback, mutation, model or public route.
use crate::{
    workspace_chat_policy::ReadCapabilityFact,
    workspace_chat_policy_reader::{require_verified_read, WorkspacePolicyReadError},
    AdmittedOwner, ReadStore,
};
use rusqlite::OptionalExtension;
use serde_json::{json, Value};

impl ReadStore {
    pub(crate) fn owner_workspace_triage_settings(
        &self,
        owner: &AdmittedOwner<'_>,
        read: ReadCapabilityFact,
    ) -> Result<Value, WorkspacePolicyReadError> {
        require_verified_read(read)?;
        let snapshot = self.connection.unchecked_transaction()?;
        let result = (|| {
            let row = snapshot
                .query_row(
                    include_str!("workspace_triage_settings_read.sql"),
                    [owner.user_id()],
                    |r| {
                        Ok((
                            r.get::<_, i64>(0)?,
                            r.get::<_, f64>(1)?,
                            r.get::<_, f64>(2)?,
                            r.get::<_, i64>(3)?,
                            r.get::<_, f64>(4)?,
                        ))
                    },
                )
                .optional()?;
            let Some((enabled, threshold, min_confidence, revision, updated_at)) = row else {
                // Absent row has no observed update timestamp. Preserve
                // the literal legacy display defaults, never write them.
                return Ok(
                    json!({"enabled":true,"threshold":0.75,"min_confidence":0.65,
                    "revision":1,"policy_version":"workspace-triage-v1:r1"}),
                );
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
            Ok(
                json!({"enabled":enabled!=0,"threshold":threshold,"min_confidence":min_confidence,
                "revision":revision,"updated_at":updated_at,"policy_version":format!("workspace-triage-v1:r{revision}")}),
            )
        })();
        snapshot.rollback()?;
        result
    }
}
#[cfg(test)]
#[path = "workspace_triage_settings_read_tests.rs"]
mod tests;

#[path = "workspace_triage_setting_proposal.rs"]
pub(crate) mod proposal;

#[path = "workspace_triage_feedback_proposal.rs"]
pub(crate) mod feedback;
