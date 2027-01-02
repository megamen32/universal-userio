//! Read-side draft notification selection. The legacy notifier reads the
//! draft and browser acknowledgement separately; this candidate selects both
//! facts in one SQLite statement. No notification, acknowledgement, expiry,
//! owner admission or external effects are performed here.
use crate::{AdmittedOwner, ReadStore};
use rusqlite::{params, OptionalExtension, Result};

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct DraftNotificationCandidate {
    pub(crate) id: String,
    pub(crate) conversation_id: String,
    pub(crate) body: String,
    pub(crate) status: String,
    pub(crate) receipt: String,
}

impl ReadStore {
    /// Match SQLiteUserIOStore.draft_browser_notified: any non-NULL timestamp
    /// counts, including zero, independent of draft status. Missing draft is
    /// false; storage errors are not mistaken for an absent acknowledgement.
    pub(crate) fn draft_browser_notified(
        &self,
        owner: &AdmittedOwner<'_>,
        draft_id: &str,
    ) -> Result<bool> {
        self.connection
            .query_row(
                include_str!("draft_browser_notified.sql"),
                params![owner.user_id(), draft_id],
                |row| row.get::<_, bool>(0),
            )
            .optional()
            .map(|value| value.unwrap_or(false))
    }

    /// The selection part of UserIOService._notify_drafts_if_still_proposed.
    /// Caller supplies the exact already-admitted owner and draft ID. This is
    /// only an observation: it is not permission or a durable send claim;
    /// the future notifier still owns conversation lookup and effect policy.
    pub(crate) fn draft_notification_candidate(
        &self,
        owner: &AdmittedOwner<'_>,
        draft_id: &str,
    ) -> Result<Option<DraftNotificationCandidate>> {
        self.connection
            .query_row(
                include_str!("draft_notification_candidate.sql"),
                params![owner.user_id(), draft_id],
                |row| {
                    Ok(DraftNotificationCandidate {
                        id: row.get(0)?,
                        conversation_id: row.get(1)?,
                        body: row.get(2)?,
                        status: row.get(3)?,
                        receipt: row.get(4)?,
                    })
                },
            )
            .optional()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;

    #[test]
    fn exact_owner_draft_status_and_browser_marker() {
        let connection = Connection::open_in_memory().unwrap();
        connection
            .execute_batch(include_str!(
                "../tests/fixtures/draft_notification_read.sql"
            ))
            .unwrap();
        connection.execute_batch("PRAGMA query_only=ON").unwrap();
        let store = ReadStore { connection };
        for (owner, id, notified, expected) in [
            (
                "owner-a",
                "same",
                false,
                Some(("chat-a", "fictional A", "")),
            ),
            ("owner-a", "seen", true, None),
            ("owner-a", "approved", false, None),
            ("owner-a", "rejected", false, None),
            (
                "owner-a",
                "pending-receipt",
                false,
                Some(("chat-a", "fictional E", "fixture-receipt")),
            ),
            ("owner-a", "foreign-only", false, None),
            ("owner-b", "same", true, None),
            (
                "owner-b",
                "foreign-only",
                false,
                Some(("chat-b", "fictional foreign", "")),
            ),
            ("missing", "same", false, None),
            ("owner-a", "missing", false, None),
        ] {
            let owner = AdmittedOwner::from_admission(owner).unwrap();
            assert_eq!(store.draft_browser_notified(&owner, id).unwrap(), notified);
            assert_eq!(
                store.draft_notification_candidate(&owner, id).unwrap(),
                expected.map(
                    |(conversation_id, body, receipt)| DraftNotificationCandidate {
                        id: id.into(),
                        conversation_id: conversation_id.into(),
                        body: body.into(),
                        status: "proposed".into(),
                        receipt: receipt.into(),
                    }
                )
            );
        }
    }

    #[test]
    fn absent_schema_is_storage_error_not_candidate_or_unnotified() {
        let store = ReadStore {
            connection: Connection::open_in_memory().unwrap(),
        };
        let owner = AdmittedOwner::from_admission("owner-a").unwrap();
        assert!(store.draft_browser_notified(&owner, "same").is_err());
        assert!(store.draft_notification_candidate(&owner, "same").is_err());
    }
}
