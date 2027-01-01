//! Read-only account/source freshness metadata; no credential columns or
//! message content are selected. Mirrors SQLiteUserIOStore.latest_message_at.

use crate::{AdmittedOwner, ReadStore};
use rusqlite::{params, Result};

impl ReadStore {
    /// Latest stored message time within the admitted owner and exact source.
    /// The caller explicitly supplies the account reference; an empty reference
    /// preserves the existing source-wide metadata query. This is not a
    /// capability or authorization decision, and does not change any state.
    pub fn latest_message_at(
        &self,
        owner: &AdmittedOwner<'_>,
        source: &str,
        account_ref: &str,
    ) -> Result<Option<f64>> {
        self.connection.query_row(
            "SELECT MAX(m.received_at) AS latest FROM messages m \
             JOIN conversations c ON c.user_id=m.user_id AND c.id=m.conversation_id \
             WHERE m.user_id=? AND m.source=? AND (?='' OR c.account_ref=?)",
            params![owner.user_id(), source, account_ref, account_ref],
            |row| row.get(0),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;

    fn fixture() -> ReadStore {
        let connection = Connection::open_in_memory().unwrap();
        connection
            .execute_batch(
                "CREATE TABLE conversations (
                user_id TEXT NOT NULL, id TEXT NOT NULL, account_ref TEXT NOT NULL,
                PRIMARY KEY(user_id,id)
             );
             CREATE TABLE messages (
                user_id TEXT NOT NULL, conversation_id TEXT NOT NULL,
                source TEXT NOT NULL, received_at REAL NOT NULL, deleted_at REAL
             );
             INSERT INTO conversations VALUES
                 ('owner-a','same-id','account-a'),
                 ('owner-a','second-id','account-b'),
                 ('owner-a','unbound-id',''),
                 ('owner-b','same-id','account-b'),
                 ('owner-b','foreign-id','account-a');
             INSERT INTO messages VALUES
                 ('owner-a','same-id','telegram',10.25,NULL),
                 ('owner-a','same-id','telegram',12.5,13.0),
                 ('owner-a','same-id','vk',100.0,NULL),
                 ('owner-a','second-id','telegram',22.0,NULL),
                 ('owner-a','unbound-id','telegram',25.0,NULL),
                 ('owner-a','foreign-id','telegram',9999.0,NULL),
                 ('owner-b','same-id','telegram',999.0,NULL),
                 ('owner-b','foreign-id','telegram',888.0,NULL);",
            )
            .unwrap();
        ReadStore { connection }
    }

    #[test]
    fn exact_owner_source_account_and_legacy_deleted_semantics() {
        let store = fixture();
        let a = AdmittedOwner::from_admission("owner-a").unwrap();
        let b = AdmittedOwner::from_admission("owner-b").unwrap();
        // Existing MAX includes tombstoned rows. Do not silently add an
        // active-only predicate or inject unrelated account/source metadata.
        assert_eq!(
            store
                .latest_message_at(&a, "telegram", "account-a")
                .unwrap(),
            Some(12.5)
        );
        assert_eq!(
            store
                .latest_message_at(&a, "telegram", "account-b")
                .unwrap(),
            Some(22.0)
        );
        assert_eq!(
            store.latest_message_at(&a, "vk", "account-a").unwrap(),
            Some(100.0)
        );
        assert_eq!(
            store
                .latest_message_at(&b, "telegram", "account-a")
                .unwrap(),
            Some(888.0)
        );
        assert_eq!(
            store
                .latest_message_at(&b, "telegram", "account-b")
                .unwrap(),
            Some(999.0)
        );
        // Explicit source-wide mode includes owner-local unbound conversations.
        // Foreign-only conversation ID must not join to another owner.
        assert_eq!(
            store.latest_message_at(&a, "telegram", "").unwrap(),
            Some(25.0)
        );
        assert_eq!(
            store.latest_message_at(&b, "telegram", "").unwrap(),
            Some(999.0)
        );
    }

    #[test]
    fn absent_metadata_is_none_and_database_errors_propagate() {
        let store = fixture();
        let a = AdmittedOwner::from_admission("owner-a").unwrap();
        let absent = AdmittedOwner::from_admission("absent-owner").unwrap();
        assert_eq!(
            store.latest_message_at(&a, "telegram", "missing").unwrap(),
            None
        );
        assert_eq!(
            store
                .latest_message_at(&a, "Telegram", "account-a")
                .unwrap(),
            None
        );
        assert_eq!(
            store.latest_message_at(&a, "missing-source", "").unwrap(),
            None
        );
        assert_eq!(
            store.latest_message_at(&absent, "telegram", "").unwrap(),
            None
        );

        // A missing schema is an error, never a successful absent result.
        let empty = ReadStore {
            connection: Connection::open_in_memory().unwrap(),
        };
        assert!(empty
            .latest_message_at(&a, "telegram", "account-a")
            .is_err());
    }
}
