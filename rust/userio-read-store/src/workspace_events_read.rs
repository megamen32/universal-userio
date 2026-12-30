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
        let owner = fact.owner.user_id();
        let head: i64 =
            tx.query_row(include_str!("workspace_events_head.sql"), [owner], |row| {
                row.get(0)
            })?;
        let events: Vec<WorkspaceEvent> = {
            let mut stmt = tx.prepare(include_str!("workspace_events_page.sql"))?;
            let rows = stmt.query_map(params![owner, fact.after, fact.limit], |r| {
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
        let cursor = events.last().map(|e| e.seq).unwrap_or(fact.after);
        tx.commit()?;
        Ok(WorkspaceEventsPage {
            events,
            cursor,
            head,
        })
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
}
