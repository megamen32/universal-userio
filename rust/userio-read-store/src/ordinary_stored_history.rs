//! Stored latest-200 message selection within the legacy conversation detail.
//! This is not the HTTP response: draft expiry and receipt, attachment, author,
//! edit-capability and audio enrichment are not migrated here. No cursor is
//! invented for ordinary GET, which always selects the latest 200 rows.
use crate::{AdmittedOwner, ReadStore};
use rusqlite::{params, Connection, OptionalExtension};

#[derive(Debug, PartialEq)]
pub(crate) struct OrdinaryStoredMessage {
    pub(crate) source: String,
    pub(crate) message_id: String,
    pub(crate) sender: String,
    pub(crate) body: String,
    pub(crate) direction: String,
    pub(crate) received_at: f64,
    pub(crate) seen_at: Option<f64>,
    pub(crate) edited_at: Option<f64>,
    pub(crate) provider_read: Option<i64>,
}

#[derive(Debug, PartialEq)]
pub(crate) enum OrdinaryStoredHistory {
    Missing,
    UnsupportedPhone,
    Stored {
        conversation_id: String,
        messages: Vec<OrdinaryStoredMessage>,
    },
}

impl ReadStore {
    /// Caller already owns admission for this exact legacy raw conversation
    /// path tail; no percent decoding, trimming, default owner or route
    /// admission is performed. Same-owner alias selection is one hop only.
    /// No raw outbox receipt or enrichment is exposed by this effect.
    pub(crate) fn ordinary_stored_history(
        &self,
        owner: &AdmittedOwner<'_>,
        raw_conversation_id: &str,
    ) -> rusqlite::Result<OrdinaryStoredHistory> {
        let snapshot = self.connection.unchecked_transaction()?;
        let result = ordinary_stored_history_in_snapshot(&snapshot, owner, raw_conversation_id)?;
        snapshot.commit()?;
        Ok(result)
    }
}

/// Reuse exactly the original same-owner alias and latest-200 selection in
/// the caller's single SQLite snapshot. No authority or route is inferred.
fn ordinary_stored_history_in_snapshot(
    connection: &Connection,
    owner: &AdmittedOwner<'_>,
    raw_conversation_id: &str,
) -> rusqlite::Result<OrdinaryStoredHistory> {
    stored_history_in_snapshot(connection, owner, raw_conversation_id, false)
}
// The actual MCP conversation detail includes phone's distinct stored
// tie-break. Keep the existing ordinary HTTP helper's boundary unchanged.
fn stored_history_in_snapshot(
    connection: &Connection,
    owner: &AdmittedOwner<'_>,
    raw_conversation_id: &str,
    include_phone: bool,
) -> rusqlite::Result<OrdinaryStoredHistory> {
    let selected: Option<(String, String)> = connection
        .query_row(
            "SELECT id,source FROM conversations WHERE user_id=?1 AND id=COALESCE(
            (SELECT canonical_id FROM phone_conversation_aliases
             WHERE user_id=?1 AND old_id=?2),?2)",
            params![owner.user_id(), raw_conversation_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let result = match selected {
        None => OrdinaryStoredHistory::Missing,
        Some((_, source)) if source == "phone" && !include_phone => {
            OrdinaryStoredHistory::UnsupportedPhone
        }
        Some((conversation_id, source)) => {
            let messages = {
                let sql = if source == "phone" {
                    "SELECT * FROM (
                        SELECT source,message_id,sender,body,direction,received_at,seen_at,edited_at,provider_read
                        FROM messages WHERE user_id=?1 AND conversation_id=?2 AND deleted_at IS NULL
                        ORDER BY received_at DESC,message_id DESC LIMIT 200
                    ) ORDER BY received_at,message_id"
                } else {
                    "SELECT * FROM (
                        SELECT source,message_id,sender,body,direction,received_at,seen_at,edited_at,provider_read
                        FROM messages WHERE user_id=?1 AND conversation_id=?2 AND deleted_at IS NULL
                        ORDER BY received_at DESC,rowid DESC LIMIT 200
                    ) ORDER BY received_at,message_id"
                };
                let mut stmt = connection.prepare(sql)?;
                let rows = stmt.query_map(params![owner.user_id(), &conversation_id], |r| {
                    Ok(OrdinaryStoredMessage {
                        source: r.get(0)?,
                        message_id: r.get(1)?,
                        sender: r.get(2)?,
                        body: r.get(3)?,
                        direction: r.get(4)?,
                        received_at: r.get(5)?,
                        seen_at: r.get(6)?,
                        edited_at: r.get(7)?,
                        provider_read: r.get(8)?,
                    })
                })?;
                rows.collect::<rusqlite::Result<Vec<_>>>()?
            };
            OrdinaryStoredHistory::Stored {
                conversation_id,
                messages,
            }
        }
    };
    Ok(result)
}

#[path = "ordinary_history_enrichment.rs"]
pub(crate) mod enrichment;

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;

    fn fixture() -> ReadStore {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE conversations(user_id TEXT,id TEXT,conversation_key TEXT,route_id TEXT,
               source TEXT,sender TEXT,updated_at REAL,PRIMARY KEY(user_id,id));
             CREATE TABLE phone_conversation_aliases(user_id TEXT,old_id TEXT,canonical_id TEXT,
               PRIMARY KEY(user_id,old_id));
             CREATE TABLE messages(user_id TEXT,source TEXT,message_id TEXT,conversation_id TEXT,
               sender TEXT,body TEXT,direction TEXT DEFAULT 'incoming',received_at REAL,seen_at REAL,
               edited_at REAL,provider_read INTEGER,deleted_at REAL,
               PRIMARY KEY(user_id,source,message_id));",
        ).unwrap();
        db.execute_batch(include_str!(
            "../tests/fixtures/ordinary_stored_history.sql"
        ))
        .unwrap();
        db.execute_batch("PRAGMA query_only=ON;").unwrap();
        ReadStore { connection: db }
    }

    #[test]
    fn exact_boundary_owner_alias_and_display_order() {
        let store = fixture();
        let owner = AdmittedOwner::from_admission("owner-a").unwrap();
        let OrdinaryStoredHistory::Stored {
            conversation_id,
            messages,
        } = store.ordinary_stored_history(&owner, "alias").unwrap()
        else {
            panic!("expected stored history")
        };
        assert_eq!(conversation_id, "raw%2Fid");
        assert_eq!(messages.len(), 200);
        let ids = (1..=200).map(|i| format!("m{i:03}")).collect::<Vec<_>>();
        assert_eq!(
            messages
                .iter()
                .map(|m| m.message_id.clone())
                .collect::<Vec<_>>(),
            ids
        );
        let last = &messages[199];
        assert_eq!(
            (&*last.source, &*last.sender, &*last.body, &*last.direction),
            ("telegram", "fixture", "m200", "outgoing")
        );
        assert_eq!(
            (
                last.received_at,
                last.seen_at,
                last.edited_at,
                last.provider_read
            ),
            (10.0, Some(11.0), Some(12.0), Some(0))
        );
        assert_eq!(messages[0].provider_read, None);
        let other = AdmittedOwner::from_admission("owner-b").unwrap();
        let OrdinaryStoredHistory::Stored { messages, .. } =
            store.ordinary_stored_history(&other, "raw%2Fid").unwrap()
        else {
            panic!("expected other owner's own page")
        };
        assert_eq!(
            messages.iter().map(|m| m.body.as_str()).collect::<Vec<_>>(),
            ["other"]
        );
        for id in ["raw/id", "foreign", "other-only", "chain"] {
            assert!(matches!(
                store.ordinary_stored_history(&owner, id).unwrap(),
                OrdinaryStoredHistory::Missing
            ));
        }
        assert!(matches!(
            store.ordinary_stored_history(&owner, "phone").unwrap(),
            OrdinaryStoredHistory::UnsupportedPhone
        ));
        assert!(
            matches!(store.ordinary_stored_history(&owner,"empty").unwrap(),
            OrdinaryStoredHistory::Stored { messages, .. } if messages.is_empty())
        );
    }

    #[test]
    fn storage_failure_is_not_missing() {
        let store = ReadStore {
            connection: Connection::open_in_memory().unwrap(),
        };
        let owner = AdmittedOwner::from_admission("owner-a").unwrap();
        assert!(store.ordinary_stored_history(&owner, "raw%2Fid").is_err());
    }
}
