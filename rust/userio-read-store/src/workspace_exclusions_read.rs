//! Existing private owner-scoped workspace.exclusions.list metadata read.
//! Exclusions are durable denial records, including orphaned chat IDs; no
//! policy change, event body, route activation or new permission.
use super::{require_verified_read, WorkspacePolicyReadError};
use crate::{workspace_chat_policy::ReadCapabilityFact, AdmittedOwner, ReadStore};
use serde_json::{json, Value};

struct ExclusionRow {
    conversation_id: String,
    source: String,
    chat_name: Option<String>,
    reason: String,
    created_at: f64,
    updated_at: f64,
}

impl ReadStore {
    /// Already-admitted owner and read fact only; no default owner. Exact
    /// legacy LEFT JOIN preserves a missing chat_name as JSON null, and
    /// the exclusion stays visible even if its own chat row vanished.
    pub(crate) fn workspace_exclusions_list(
        &self,
        owner: &AdmittedOwner<'_>,
        read: ReadCapabilityFact,
    ) -> Result<Value, WorkspacePolicyReadError> {
        require_verified_read(read)?;
        let snapshot = self.connection.unchecked_transaction()?;
        let body = Self::workspace_exclusions_list_in_snapshot(owner, read, &snapshot)?;
        snapshot.commit()?;
        Ok(body)
    }

    /// The caller retains the actual read admission and same-store snapshot.
    pub(crate) fn workspace_exclusions_list_in_snapshot(
        owner: &AdmittedOwner<'_>,
        read: ReadCapabilityFact,
        snapshot: &rusqlite::Transaction<'_>,
    ) -> Result<Value, WorkspacePolicyReadError> {
        require_verified_read(read)?;
        let rows: Vec<ExclusionRow> = {
            let mut statement = snapshot.prepare(include_str!("workspace_exclusions_read.sql"))?;
            let rows = statement.query_map([owner.user_id()], |r| {
                Ok(ExclusionRow {
                    conversation_id: r.get(0)?,
                    source: r.get(1)?,
                    chat_name: r.get(2)?,
                    reason: r.get(3)?,
                    created_at: r.get(4)?,
                    updated_at: r.get(5)?,
                })
            })?;
            rows.collect::<rusqlite::Result<_>>()?
        };
        let mut exclusions = Vec::with_capacity(rows.len());
        for row in rows {
            // Refuse malformed nonfinite metadata instead of silently
            // serializing it as a different null date.
            if !row.created_at.is_finite() || !row.updated_at.is_finite() {
                return Err(WorkspacePolicyReadError::InvalidStoredFacts);
            }
            exclusions.push(json!({"conversation_id":row.conversation_id,"source":row.source,
                "chat_name":row.chat_name,"reason":row.reason,"created_at":row.created_at,"updated_at":row.updated_at}));
        }
        Ok(json!({"ok":true,"exclusions":exclusions}))
    }
}

#[cfg(test)]
#[path = "workspace_exclusions_read_tests.rs"]
mod tests;

#[path = "workspace_exclusion_setting_proposal.rs"]
pub(crate) mod proposal;
