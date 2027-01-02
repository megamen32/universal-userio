//! Read cursor metadata from the existing local mirror (no read receipts,
//! authorization decision, mutation or provider call).

use crate::{AdmittedOwner, ReadStore};
use rusqlite::{params, OptionalExtension, Result};

#[derive(Debug, Clone, PartialEq)]
pub struct ReadCursor {
    pub rowid: i64,
    pub received_at: f64,
    pub direction: String,
}

impl ReadStore {
    /// Mirrors SQLiteUserIOStore.read_cursor. Resolve at most one same-owner
    /// historical alias, then select precisely the nondeleted local message.
    /// Unlike conversation_identity, the existing method does not consult the
    /// conversations table; callers must retain their normal admission checks.
    /// Both lookups use one read snapshot to avoid mixing alias generations.
    pub fn read_cursor(
        &self,
        owner: &AdmittedOwner<'_>,
        conversation_id: &str,
        message_id: &str,
    ) -> Result<Option<ReadCursor>> {
        self.connection
            .query_row(
                "SELECT rowid,received_at,direction FROM messages \
                 WHERE user_id=?1 AND conversation_id=COALESCE(\
                     (SELECT canonical_id FROM phone_conversation_aliases \
                      WHERE user_id=?1 AND old_id=?2), ?2) \
                 AND message_id=?3 AND deleted_at IS NULL",
                params![owner.user_id(), conversation_id, message_id],
                |row| {
                    Ok(ReadCursor {
                        rowid: row.get(0)?,
                        received_at: row.get(1)?,
                        direction: row.get(2)?,
                    })
                },
            )
            .optional()
    }
}

// Source synchronization cursor metadata; the configured route consumes its exact receipt.
#[allow(dead_code)]
#[path = "source_cursor_read.rs"]
mod source_cursor_read;
pub(crate) use source_cursor_read::ConfiguredCursorReadError;
#[cfg(all(target_os = "linux", feature = "gmail-mailbox-config"))]
pub(crate) use source_cursor_read::SourceCursorSnapshot;

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;

    #[test]
    fn exact_owner_alias_hop_message_and_deleted_scope() {
        let connection = Connection::open_in_memory().unwrap();
        connection
            .execute_batch(include_str!("../tests/fixtures/read_cursor.sql"))
            .unwrap();
        let store = ReadStore { connection };
        // Same physical fixture and expectations as the actual Python method.
        let cases = [
            (
                "owner-a",
                "canonical",
                "target",
                Some((11, 12.5, "incoming")),
            ),
            ("owner-a", "old", "target", Some((11, 12.5, "incoming"))),
            ("owner-a", "old", "stale", None),
            ("owner-a", "chain", "target", None),
            ("owner-a", "chain", "stale", Some((12, 13.5, "outgoing"))),
            ("owner-a", "canonical", "deleted", None),
            ("owner-a", "canonical", "different", None),
            ("owner-a", "canonical", "foreign-only", None),
            ("owner-a", "foreign-alias", "target", None),
            ("owner-a", "canonical", "none", None),
            ("owner-b", "old", "target", Some((21, 99.0, "outgoing"))),
            ("owner-b", "canonical", "target", None),
            ("missing", "canonical", "target", None),
        ];
        for (owner, conversation, id, result) in cases {
            let owner = AdmittedOwner::from_admission(owner).unwrap();
            let expected = result.map(|(rowid, received_at, direction)| ReadCursor {
                rowid,
                received_at,
                direction: direction.into(),
            });
            assert_eq!(
                store.read_cursor(&owner, conversation, id).unwrap(),
                expected
            );
        }
    }

    #[test]
    fn database_error_is_not_absent_metadata() {
        let store = ReadStore {
            connection: Connection::open_in_memory().unwrap(),
        };
        let owner = AdmittedOwner::from_admission("owner-a").unwrap();
        assert!(store.read_cursor(&owner, "canonical", "target").is_err());
    }
}
