//! Private post-expiry pending draft SELECT and response projection.
//! Existing GET /v1/drafts/pending performs owner-wide expiry writes before
//! this SELECT. Do not mount that GET as a read-only route, infer expiry from
//! timestamps, or construct an owner/read grant or an expiry proof here.
//! The caller owns the actual verified admission and just-completed expiry.

use crate::{workspace_chat_policy::ReadCapabilityFact, AdmittedOwner, ReadStore};
use rusqlite::params;
use serde_json::{json, Value};

#[derive(Debug)]
enum PendingDraftListError {
    ReadCapabilityDisabled,
    ReadCapabilityUnverified,
    MissingVerifiedExpiry,
    ExpiryScopeMismatch,
    InvalidStoredFacts,
    Storage(rusqlite::Error),
}

impl From<rusqlite::Error> for PendingDraftListError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error)
    }
}

/// Existing exact owner/read admission for this list; not a new identity
/// decision. Private fields; no public construction or activation.
struct AdmittedPendingDraftList<'a> {
    owner: &'a AdmittedOwner<'a>,
    read: ReadCapabilityFact,
}

/// Verified fact to be provided by the actual owner-wide expiry and read
/// composition. It binds that completed step to this exact owner instance and
/// selected read store. This candidate has no production constructor and
/// does not make the legacy two separate steps globally atomic.
pub(crate) struct CompletedPendingDraftExpiry<'a> {
    owner: &'a AdmittedOwner<'a>,
    store: &'a ReadStore,
}

impl<'a> CompletedPendingDraftExpiry<'a> {
    /// Share the existing exact owner-wide expiry receipt with another
    /// private read composition. No successful production constructor.
    pub(crate) fn matches(&self, owner: &AdmittedOwner<'_>, store: &ReadStore) -> bool {
        std::ptr::eq(self.owner, owner) && std::ptr::eq(self.store, store)
    }

    #[cfg(test)]
    pub(crate) fn for_synthetic_fixture(
        owner: &'a AdmittedOwner<'a>,
        store: &'a ReadStore,
    ) -> Self {
        Self { owner, store }
    }
}

struct PendingDraftRow {
    id: String,
    conversation_id: String,
    body: String,
    status: String,
    created_at: f64,
    source: String,
    sender: String,
    identity_id: Option<String>,
    display_name: String,
}

fn project_row(row: PendingDraftRow) -> Result<Value, PendingDraftListError> {
    if row.status != "proposed" || !row.created_at.is_finite() {
        return Err(PendingDraftListError::InvalidStoredFacts);
    }
    // Existing pending list omits the receipt entirely. Never select or
    // manufacture it, and do not normalize the unsent body or display name.
    Ok(json!({
        "id": row.id, "conversation_id": row.conversation_id,
        "body": row.body, "status": row.status, "created_at": row.created_at,
        "source": row.source, "sender": row.sender,
        "identity_id": row.identity_id, "display_name": row.display_name,
    }))
}

impl ReadStore {
    /// Caller supplies the already parsed legacy HTTP limit; repeat the
    /// existing store's integer clamp. Read permission is checked before any
    /// expiry proof or SELECT, and proof must match the exact owner and store.
    fn pending_drafts_after_expiry(
        &self,
        admitted: &AdmittedPendingDraftList<'_>,
        expiry: Option<&CompletedPendingDraftExpiry<'_>>,
        selected_limit: i64,
    ) -> Result<Value, PendingDraftListError> {
        match admitted.read {
            ReadCapabilityFact::Enabled => {}
            ReadCapabilityFact::Disabled => {
                return Err(PendingDraftListError::ReadCapabilityDisabled)
            }
            ReadCapabilityFact::Unverified => {
                return Err(PendingDraftListError::ReadCapabilityUnverified)
            }
        }
        let expiry = expiry.ok_or(PendingDraftListError::MissingVerifiedExpiry)?;
        if !expiry.matches(admitted.owner, self) {
            return Err(PendingDraftListError::ExpiryScopeMismatch);
        }
        read_pending_rows(&self.connection, admitted.owner, selected_limit)
    }
}
fn read_pending_rows(
    connection: &rusqlite::Connection,
    owner: &AdmittedOwner<'_>,
    selected_limit: i64,
) -> Result<Value, PendingDraftListError> {
    let limit = selected_limit.clamp(1, 200);
    // Preserve the actual legacy SQL, including unspecified tie order
    // for equal created_at, exact conversation JOIN (no alias inference)
    // and the chat-key naming rules. Only the admitted owner is selected.
    let mut statement = connection.prepare(
            "SELECT d.id,d.conversation_id,d.body,d.status,d.created_at,
                    c.source,c.sender,c.identity_id,
                    COALESCE((SELECT name FROM contact_names n
                              WHERE n.user_id=c.user_id AND n.source=c.source AND n.sender=
                                CASE WHEN c.source IN ('max','phone','vk','yandex') AND c.account_ref!='' AND c.peer_id!='' THEN 'chat:'||c.account_ref||':'||c.peer_id ELSE c.sender END), '') AS display_name
             FROM drafts d JOIN conversations c
               ON c.user_id=d.user_id AND c.id=d.conversation_id
             WHERE d.user_id=?1 AND d.status='proposed'
             ORDER BY d.created_at DESC LIMIT ?2",
        )?;
    let rows = statement.query_map(params![owner.user_id(), limit], |r| {
        Ok(PendingDraftRow {
            id: r.get(0)?,
            conversation_id: r.get(1)?,
            body: r.get(2)?,
            status: r.get(3)?,
            created_at: r.get(4)?,
            source: r.get(5)?,
            sender: r.get(6)?,
            identity_id: r.get(7)?,
            display_name: r.get(8)?,
        })
    })?;
    let mut result = Vec::new();
    for row in rows {
        result.push(project_row(row?)?);
    }
    Ok(json!({"drafts": result}))
}

/// Called only by the actual retained direct GET composition after its
/// authenticated owner-wide expiry. Reuse exactly the prior stored projection.
pub(crate) fn direct_http_pending_projection(
    store: &ReadStore,
    owner: &AdmittedOwner<'_>,
    raw: &str,
) -> Result<Value, ()> {
    let parsed = crate::private_read_target::parse_read_target(raw).map_err(|_| ())?;
    if parsed.path != "/v1/drafts/pending" {
        return Err(());
    }
    let limit = get::selected_limit(&parsed.query_pairs());
    let snapshot = store.connection.unchecked_transaction().map_err(|_| ())?;
    if !snapshot.is_readonly("main").map_err(|_| ())?
        || !snapshot
            .query_row("PRAGMA query_only", [], |r| r.get::<_, bool>(0))
            .map_err(|_| ())?
    {
        return Err(());
    }
    let result = read_pending_rows(&snapshot, owner, limit).map_err(|_| ())?;
    if !crate::primary_write_transaction::operation_capability_enabled(
        &snapshot,
        owner.user_id(),
        crate::primary_write_transaction::PrimaryWriteOperation::ConversationGet,
    )
    .map_err(|_| ())?
    {
        return Err(());
    }
    snapshot.commit().map_err(|_| ())?;
    Ok(result)
}

// Only the internal post-expiry GET composer uses these private types. A
// trusted boundary must bind method, exact received target and decoded query;
// a request string cannot construct an admitted owner or completed expiry.
#[path = "pending_draft_get.rs"]
mod get;

#[cfg(test)]
#[path = "pending_draft_list_tests.rs"]
mod tests;
