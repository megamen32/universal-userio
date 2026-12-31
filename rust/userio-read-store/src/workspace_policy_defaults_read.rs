//! Actual existing owner-scoped workspace.policy.get stored projection.
//! Existing read permission is required before SQLite. No mutation,
//! policy decision, grant, worker, content or public dispatch.
use super::{kind, policy_revision, preference, require_verified_read, WorkspacePolicyReadError};
use crate::{workspace_chat_policy::ReadCapabilityFact, AdmittedOwner, ReadStore};
use serde_json::{json, Map, Value};
use std::collections::HashSet;

impl ReadStore {
    /// Exact known defaults and revision from one immutable read snapshot.
    /// Returned values describe persisted preferences, not AI authorization.
    pub(crate) fn owner_workspace_policy_defaults(
        &self,
        owner: &AdmittedOwner<'_>,
        read: ReadCapabilityFact,
    ) -> Result<Value, WorkspacePolicyReadError> {
        require_verified_read(read)?;
        let snapshot = self.connection.unchecked_transaction()?;
        let result = Self::owner_workspace_policy_defaults_in_snapshot(owner, read, &snapshot);
        snapshot.rollback()?;
        result
    }

    /// The caller retains the actual same-store read admission and snapshot.
    pub(crate) fn owner_workspace_policy_defaults_in_snapshot(
        owner: &AdmittedOwner<'_>,
        read: ReadCapabilityFact,
        snapshot: &rusqlite::Transaction<'_>,
    ) -> Result<Value, WorkspacePolicyReadError> {
        require_verified_read(read)?;
        project_defaults(snapshot, owner)
    }
}
/// Transaction-owned stored projection for the existing read and admitted
/// policy-default write response. This helper constructs no admission.
fn project_defaults(
    connection: &rusqlite::Connection,
    owner: &AdmittedOwner<'_>,
) -> Result<Value, WorkspacePolicyReadError> {
    let mut defaults: Map<String, Value> = [
        ("direct", true),
        ("group", false),
        ("channel", false),
        ("unknown", false),
        ("telegram_bot", false),
    ]
    .into_iter()
    .map(|(key, value)| (key.to_owned(), Value::Bool(value)))
    .collect();
    let mut seen = HashSet::new();
    let mut statement = connection.prepare(include_str!("workspace_policy_defaults_read.sql"))?;
    let mut rows = statement.query([owner.user_id()])?;
    while let Some(row) = rows.next()? {
        let key: String = row.get(0)?;
        // Legacy writes only these five kinds. Refuse an unsupported
        // stored shape rather than emit a new dynamic policy key.
        kind(&key)?;
        if !seen.insert(key.clone()) {
            return Err(WorkspacePolicyReadError::InvalidStoredFacts);
        }
        let enabled = row.get::<_, i64>(1)? != 0;
        defaults.insert(key, Value::Bool(enabled));
    }
    let revision = policy_revision(
        preference(connection, owner.user_id(), "workspace_policy_revision")?.as_deref(),
    )?;
    Ok(json!({"defaults":defaults,"revision":revision}))
}

#[cfg(test)]
#[path = "workspace_policy_defaults_read_tests.rs"]
mod tests;

#[path = "workspace_default_setting_proposal.rs"]
pub(crate) mod proposal;
