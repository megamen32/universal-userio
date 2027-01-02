//! Exact owned conversation identity effect from
//! SQLiteUserIOStore.conversation_identity / resolve_conversation_id.
//! One same-owner alias hop and four stored fields; no provider inference.

use crate::{AdmittedOwner, ReadStore};
use rusqlite::{params, Connection, OptionalExtension};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConversationIdentity {
    pub id: String,
    pub source: String,
    pub account_ref: String,
    pub peer_id: String,
}

impl ReadStore {
    /// Called only after the existing service admission has resolved the owner.
    /// The one-statement snapshot preserves the existing one-hop alias-first
    /// precedence, while preventing an alias/read race between statements.
    /// Missing and different-owner rows are both None; SQL/schema failures
    /// propagate as errors rather than granting access or providing a fallback.
    pub fn conversation_identity(
        &self,
        owner: &AdmittedOwner<'_>,
        conversation_id: &str,
    ) -> rusqlite::Result<Option<ConversationIdentity>> {
        lookup_conversation_identity(&self.connection, owner, conversation_id)
    }
}

/// Same fixed query for the read store and the caller-owned write transaction.
/// No second alias hop, caller-supplied owner or broader lookup.
pub(crate) fn lookup_conversation_identity(
    connection: &Connection,
    owner: &AdmittedOwner<'_>,
    conversation_id: &str,
) -> rusqlite::Result<Option<ConversationIdentity>> {
    connection
        .query_row(
            include_str!("conversation_identity_lookup.sql"),
            params![owner.user_id(), conversation_id],
            |row| {
                Ok(ConversationIdentity {
                    id: row.get(0)?,
                    source: row.get(1)?,
                    account_ref: row.get(2)?,
                    peer_id: row.get(3)?,
                })
            },
        )
        .optional()
}

#[path = "conversation_account_pin.rs"]
#[allow(dead_code)] // Wait for the operation-admitted writable runtime.
pub(crate) mod account_pin;

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;
    use std::{
        fs,
        path::PathBuf,
        sync::atomic::{AtomicU64, Ordering},
    };
    static NEXT: AtomicU64 = AtomicU64::new(0);

    struct Fixture(PathBuf);
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_file(&self.0);
        }
    }

    fn fixture() -> (Fixture, ReadStore) {
        let path = std::env::temp_dir().join(format!(
            "userio-read-store-fixture-{}-{}.sqlite",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed),
        ));
        // Unique synthetic file; never overwrite or inspect an existing file.
        fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .unwrap();
        let fixture = Fixture(path);
        let db = Connection::open(&fixture.0).unwrap();
        db.execute_batch(
            "CREATE TABLE conversations (
                user_id TEXT NOT NULL,id TEXT NOT NULL,conversation_key TEXT NOT NULL,
                route_id TEXT NOT NULL,source TEXT NOT NULL,sender TEXT NOT NULL,
                identity_id TEXT,response_mode TEXT NOT NULL DEFAULT 'approve',
                updated_at REAL NOT NULL,account_ref TEXT NOT NULL DEFAULT '',
                conversation_kind TEXT NOT NULL DEFAULT 'unknown',peer_id TEXT NOT NULL DEFAULT '',
                PRIMARY KEY(user_id,id), UNIQUE(user_id,conversation_key)
             );
             CREATE TABLE phone_conversation_aliases (
                user_id TEXT NOT NULL,old_id TEXT NOT NULL,canonical_id TEXT NOT NULL,
                PRIMARY KEY(user_id,old_id)
             );",
        )
        .unwrap();
        db.execute_batch(include_str!("../fixtures/conversation_identity.sql"))
            .unwrap();
        drop(db);
        let reader = ReadStore::open_read_only(&fixture.0).unwrap();
        (fixture, reader)
    }

    fn expected(id: &str, source: &str, account_ref: &str, peer_id: &str) -> ConversationIdentity {
        ConversationIdentity {
            id: id.into(),
            source: source.into(),
            account_ref: account_ref.into(),
            peer_id: peer_id.into(),
        }
    }

    #[test]
    fn exact_owner_scope_and_one_hop_alias_precedence() {
        let (_fixture, store) = fixture();
        // The same cases are exercised against actual SQLiteUserIOStore by
        // tests/test_rust_conversation_identity_reference.py.
        for line in include_str!("../fixtures/conversation_identity.cases").lines() {
            let fields: Vec<&str> = line.split('|').collect();
            assert_eq!(fields.len(), 6);
            let owner = AdmittedOwner::from_admission(fields[0]).unwrap();
            let wanted = if fields[2] == "-" {
                None
            } else {
                Some(expected(fields[2], fields[3], fields[4], fields[5]))
            };
            assert_eq!(
                store.conversation_identity(&owner, fields[1]).unwrap(),
                wanted
            );
        }
        assert!(AdmittedOwner::from_admission("").is_none());
    }

    #[test]
    fn legacy_empty_coordinates_and_read_only_database() {
        let (_fixture, store) = fixture();
        let a = AdmittedOwner::from_admission("owner-a").unwrap();
        let busy_timeout: i64 = store
            .connection
            .query_row("PRAGMA busy_timeout", [], |row| row.get(0))
            .unwrap();
        assert_eq!(busy_timeout, 30_000);
        assert_eq!(
            store.conversation_identity(&a, "legacy").unwrap(),
            Some(expected("legacy", "telegram", "", ""))
        );
        let before: i64 = store
            .connection
            .query_row("SELECT COUNT(*) FROM conversations", [], |row| row.get(0))
            .unwrap();
        assert!(store
            .connection
            .execute("DELETE FROM conversations", [])
            .is_err());
        let after: i64 = store
            .connection
            .query_row("SELECT COUNT(*) FROM conversations", [], |row| row.get(0))
            .unwrap();
        assert_eq!(before, after);
    }

    #[test]
    fn missing_schema_is_error_not_missing_owned_row() {
        let store = ReadStore {
            connection: Connection::open_in_memory().unwrap(),
        };
        let a = AdmittedOwner::from_admission("owner-a").unwrap();
        assert!(store.conversation_identity(&a, "same").is_err());
    }
}
