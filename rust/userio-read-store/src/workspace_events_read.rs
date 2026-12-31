//! Existing owner-wide, read-only workspace sequence page. No route/claim,
//! event eligibility computation, new admission, seen marker or provider I/O.
use crate::{workspace_chat_policy::ReadCapabilityFact, AdmittedOwner, ReadStore};
use rusqlite::params;
use serde::Serialize;

#[derive(Debug)]
pub(crate) enum WorkspaceEventsError {
    AdmissionUnavailable,
    ReadCapabilityDisabled,
    InvalidCursorOrLimit,
    InvalidStoredFacts,
    Storage(rusqlite::Error),
}

impl From<rusqlite::Error> for WorkspaceEventsError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error)
    }
}

/// Existing outer owner-wide scope and verified read capability, same selected
/// store and decoded request. A conversation grant cannot supply this fact.
/// No successful constructor outside this module's fictional tests.
pub(crate) struct AdmittedWorkspaceEvents<'a> {
    owner: &'a AdmittedOwner<'a>,
    store: &'a ReadStore,
    read: ReadCapabilityFact,
    after: i64,
    limit: i64,
}

#[derive(Debug, Serialize)]
pub(crate) struct WorkspaceEvent {
    seq: i64,
    source: String,
    message_id: String,
    conversation_id: String,
    sender: String,
    body: String,
    received_at: f64,
    direction: String,
    sender_is_bot: i64,
    route_id: String,
    account_ref: String,
    peer_id: String,
    conversation_kind: String,
}

#[derive(Debug, Serialize)]
pub(crate) struct WorkspaceEventsPage {
    events: Vec<WorkspaceEvent>,
    cursor: i64,
    head: i64,
}

impl ReadStore {
    /// Match SQLiteUserIOStore.workspace_events: head covers *all* stored
    /// owner sequence entries, even if a policy/eligibility/join hides them
    /// from this page. Empty result retains the requested cursor. The head
    /// and page are selected from one SQLite snapshot, without seen writes.
    pub(crate) fn workspace_events(
        &self,
        fact: &AdmittedWorkspaceEvents<'_>,
    ) -> Result<WorkspaceEventsPage, WorkspaceEventsError> {
        if !std::ptr::eq(self, fact.store) {
            return Err(WorkspaceEventsError::AdmissionUnavailable);
        }
        match fact.read {
            ReadCapabilityFact::Enabled => {}
            ReadCapabilityFact::Disabled => {
                return Err(WorkspaceEventsError::ReadCapabilityDisabled);
            }
            ReadCapabilityFact::Unverified => {
                return Err(WorkspaceEventsError::AdmissionUnavailable);
            }
        }
        if fact.after < 0 || !(1..=100).contains(&fact.limit) {
            return Err(WorkspaceEventsError::InvalidCursorOrLimit);
        }
        let tx = self.connection.unchecked_transaction()?;
        let page =
            Self::workspace_events_in_snapshot(fact.owner, fact.read, fact.after, fact.limit, &tx)?;
        tx.commit()?;
        Ok(page)
    }

    fn workspace_events_in_snapshot(
        owner: &AdmittedOwner<'_>,
        read: ReadCapabilityFact,
        after: i64,
        limit: i64,
        tx: &rusqlite::Transaction<'_>,
    ) -> Result<WorkspaceEventsPage, WorkspaceEventsError> {
        match read {
            ReadCapabilityFact::Enabled => (),
            ReadCapabilityFact::Disabled => {
                return Err(WorkspaceEventsError::ReadCapabilityDisabled)
            }
            ReadCapabilityFact::Unverified => {
                return Err(WorkspaceEventsError::AdmissionUnavailable)
            }
        }
        if after < 0 || !(1..=100).contains(&limit) {
            return Err(WorkspaceEventsError::InvalidCursorOrLimit);
        }
        let owner = owner.user_id();
        let head: i64 =
            tx.query_row(include_str!("workspace_events_head.sql"), [owner], |row| {
                row.get(0)
            })?;
        let events: Vec<WorkspaceEvent> = {
            let mut stmt = tx.prepare(include_str!("workspace_events_page.sql"))?;
            let rows = stmt.query_map(params![owner, after, limit], |r| {
                Ok(WorkspaceEvent {
                    seq: r.get(0)?,
                    source: r.get(1)?,
                    message_id: r.get(2)?,
                    conversation_id: r.get(3)?,
                    sender: r.get(4)?,
                    body: r.get(5)?,
                    received_at: r.get(6)?,
                    direction: r.get(7)?,
                    sender_is_bot: r.get(8)?,
                    route_id: r.get(9)?,
                    account_ref: r.get(10)?,
                    peer_id: r.get(11)?,
                    conversation_kind: r.get(12)?,
                })
            })?;
            rows.collect::<rusqlite::Result<_>>()?
        };
        // Non-finite timestamps cannot be faithfully represented in JSON.
        // Fail closed rather than emitting null or fabricated metadata.
        if events.iter().any(|e| !e.received_at.is_finite()) {
            return Err(WorkspaceEventsError::InvalidStoredFacts);
        }
        let cursor = events.last().map(|e| e.seq).unwrap_or(after);
        Ok(WorkspaceEventsPage {
            events,
            cursor,
            head,
        })
    }

    /// Actual MCP projection differs from HTTP GET: legacy _workspace_event
    /// truncates only overlong bodies at exactly 4096 Unicode codepoints.
    pub(crate) fn workspace_events_mcp_in_snapshot(
        owner: &AdmittedOwner<'_>,
        read: ReadCapabilityFact,
        after: i64,
        limit: i64,
        tx: &rusqlite::Transaction<'_>,
    ) -> Result<serde_json::Value, WorkspaceEventsError> {
        use serde_json::json;
        let page = Self::workspace_events_in_snapshot(owner, read, after, limit, tx)?;
        let mut events = Vec::with_capacity(page.events.len());
        for event in page.events {
            let mut projected = serde_json::to_value(&event)
                .map_err(|_| WorkspaceEventsError::InvalidStoredFacts)?;
            if event.body.chars().take(4097).count() > 4096 {
                projected["body"] = json!(event.body.chars().take(4096).collect::<String>());
                projected["body_truncated"] = json!(true);
            }
            events.push(projected);
        }
        Ok(
            json!({"ok":true,"schema":"universal.workspace-events.v1","events":events,"cursor":page.cursor,"head":page.head}),
        )
    }
}

/// Standalone private dispatch for the existing verified direct-owner GET.
/// The shared public listener/router is not activated here. The exact raw
/// target and decoded query are bound by the existing admission adapter.
pub(crate) fn serve_workspace_events(
    store: &ReadStore,
    method: &str,
    raw_target: &str,
    admission: Option<&crate::verified_read_admission::VerifiedReadAdmission<'_, '_>>,
) -> crate::owner_read_router::OwnerGetReply {
    use crate::{
        owner_read_router::OwnerGetReply,
        owner_read_service::OwnerReadError,
        private_read_target::parse_read_target,
        workspace_draft_request::{reply_error, workspace_query},
    };
    use serde_json::json;
    if method != "GET" {
        return reply_error(405, "method not allowed");
    }
    let Some(admission) = admission else {
        return reply_error(503, "read service unavailable");
    };
    let (owner, bound_query) = match admission.admit_workspace_events(raw_target) {
        Ok(facts) => facts,
        Err(OwnerReadError::ReadCapabilityDisabled) => {
            return reply_error(403, "read_capability_disabled");
        }
        Err(_) => return reply_error(403, "forbidden"),
    };
    let parsed = match parse_read_target(raw_target) {
        Ok(target) => target,
        Err(_) => return reply_error(400, "invalid request target"),
    };
    if parsed.path != "/v1/workspace/events" {
        return reply_error(404, "not found");
    }
    let pairs = parsed.query_pairs();
    if pairs != bound_query {
        return reply_error(403, "forbidden");
    }
    let query = match workspace_query(&pairs) {
        Ok(query) => query,
        Err(reply) => return reply,
    };
    let fact = AdmittedWorkspaceEvents {
        owner,
        store,
        read: ReadCapabilityFact::Enabled,
        after: query.after,
        limit: query.limit,
    };
    match store.workspace_events(&fact) {
        Ok(page) => OwnerGetReply::Handled {
            status: 200,
            body: json!({"schema":"universal.workspace-events.v1",
                        "events":page.events,"cursor":page.cursor,"head":page.head}),
        },
        Err(_) => reply_error(503, "read service unavailable"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;
    use serde_json::json;

    fn fixture() -> ReadStore {
        let connection = Connection::open_in_memory().unwrap();
        connection
            .execute_batch(include_str!("../tests/fixtures/workspace_events_read.sql"))
            .unwrap();
        connection.execute_batch("PRAGMA query_only=ON").unwrap();
        ReadStore { connection }
    }

    #[test]
    fn exact_owner_cursor_policy_eligibility_and_unfiltered_head() {
        let store = fixture();
        for (owner, after, limit, ids, head, cursor) in [
            ("owner-a", 0, 2, vec![1, 3], 9, 3),
            ("owner-a", 3, 100, vec![4], 9, 4),
            ("owner-a", 4, 100, vec![], 9, 4),
            ("owner-a", 99, 1, vec![], 9, 99),
            ("owner-b", 0, 100, vec![2], 10, 2),
            ("missing", 0, 100, vec![], 0, 0),
        ] {
            let owner = AdmittedOwner::from_admission(owner).unwrap();
            let fact = AdmittedWorkspaceEvents {
                owner: &owner,
                store: &store,
                read: ReadCapabilityFact::Enabled,
                after,
                limit,
            };
            let page = store.workspace_events(&fact).unwrap();
            assert_eq!(page.events.iter().map(|e| e.seq).collect::<Vec<_>>(), ids);
            assert_eq!(page.head, head);
            assert_eq!(page.cursor, cursor);
            if after == 0 && head == 9 {
                let wire = serde_json::to_value(page).unwrap();
                assert_eq!(
                    wire["events"][0],
                    json!({
                        "seq":1,"source":"fixture","message_id":"m1","conversation_id":"direct",
                        "sender":"fictional sender","body":"fictional body","received_at":1.25,
                        "direction":"incoming","sender_is_bot":1,
                        "route_id":"route","account_ref":"account","peer_id":"peer",
                        "conversation_kind":"direct"
                    })
                );
            }
        }
    }

    #[test]
    fn wrong_store_disabled_unverified_and_invalid_cursor_precede_sql() {
        let store = ReadStore {
            connection: Connection::open_in_memory().unwrap(),
        };
        let other = fixture();
        let owner = AdmittedOwner::from_admission("owner-a").unwrap();
        let mut fact = AdmittedWorkspaceEvents {
            owner: &owner,
            store: &other,
            read: ReadCapabilityFact::Enabled,
            after: 0,
            limit: 1,
        };
        assert!(matches!(
            store.workspace_events(&fact),
            Err(WorkspaceEventsError::AdmissionUnavailable)
        ));
        fact.store = &store;
        fact.read = ReadCapabilityFact::Disabled;
        assert!(matches!(
            store.workspace_events(&fact),
            Err(WorkspaceEventsError::ReadCapabilityDisabled)
        ));
        fact.read = ReadCapabilityFact::Unverified;
        assert!(matches!(
            store.workspace_events(&fact),
            Err(WorkspaceEventsError::AdmissionUnavailable)
        ));
        fact.read = ReadCapabilityFact::Enabled;
        fact.after = -1;
        assert!(matches!(
            store.workspace_events(&fact),
            Err(WorkspaceEventsError::InvalidCursorOrLimit)
        ));
        fact.after = 0;
        fact.limit = 101;
        assert!(matches!(
            store.workspace_events(&fact),
            Err(WorkspaceEventsError::InvalidCursorOrLimit)
        ));
        fact.limit = 1;
        assert!(matches!(
            store.workspace_events(&fact),
            Err(WorkspaceEventsError::Storage(_))
        ));
    }
    #[test]
    fn faithful_private_get_dispatch_and_bound_query() {
        use crate::{
            owner_read_router::OwnerGetReply,
            verified_read_admission::{
                VerifiedCapabilityMask, VerifiedOwnerTarget, VerifiedReadAdmission,
                VerifiedReadDecision,
            },
        };
        let store = fixture();
        let owner = AdmittedOwner::from_admission("owner-a").unwrap();
        let target = "/v1/workspace/events?limit=1";
        let pairs = [("limit", "1")];
        let admission = VerifiedReadAdmission::from_verified(VerifiedReadDecision::DirectOwner {
            owner: &owner,
            capabilities: VerifiedCapabilityMask {
                read: true,
                send: false,
                download: false,
            },
            target: VerifiedOwnerTarget::WorkspaceEvents {
                raw_target: target,
                query: &pairs,
            },
        })
        .unwrap();
        assert!(matches!(
            serve_workspace_events(&store, "GET", target, None),
            OwnerGetReply::Handled { status: 503, .. }
        ));
        assert!(matches!(
            serve_workspace_events(
                &store,
                "GET",
                "/v1/workspace/events?limit=2",
                Some(&admission)
            ),
            OwnerGetReply::Handled { status: 403, .. }
        ));
        let reply = serve_workspace_events(&store, "GET", target, Some(&admission));
        assert!(matches!(reply,OwnerGetReply::Handled {status:200,body}
            if body["schema"]=="universal.workspace-events.v1" && body["cursor"]==1 && body["head"]==9));
    }
}

#[allow(dead_code)]
#[path = "workspace_webhook_payload.rs"]
mod webhook_payload;

#[cfg(test)]
#[path = "workspace_webhook_payload_tests.rs"]
mod webhook_payload_tests;
