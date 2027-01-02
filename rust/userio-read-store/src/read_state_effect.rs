//! Candidate local-only read marker effect. ReadStore remains read-only.
//! No production constructor, provider acknowledgement, route or default owner.
//! The existing service admission/read capability/stealth checks must precede
//! a future composition. Telegram requires provider ACK and is excluded here.

use crate::{local_read_through_candidate::MARK_READ_THROUGH, AdmittedOwner};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};

#[derive(Debug)]
pub(crate) enum LocalReadError {
    InvalidScope,
    InvalidCursor,
    InvalidClock,
    UnexpectedReadback,
    Storage(rusqlite::Error),
}

impl From<rusqlite::Error> for LocalReadError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error)
    }
}

#[path = "local_read_range_receipt.rs"]
mod range_receipt;

/// Exact operation already admitted by the real service, not a local policy
/// implementation. In this unactivated module only tests construct it.
/// An explicit blank account may denote a local unbound conversation, but
/// matching remains exact (never a wildcard or fallback).
pub(crate) struct AdmittedLocalRead<'a> {
    owner: &'a AdmittedOwner<'a>,
    conversation_id: &'a str,
    source: &'a str,
    account_ref: &'a str,
    message_id: &'a str,
}

/// Separate writable effect boundary; it cannot be obtained from ReadStore.
/// The private connection and lack of a production constructor are intentional.
pub(crate) struct LocalReadEffect<'a> {
    connection: &'a mut Connection,
}

impl LocalReadEffect<'_> {
    /// Local store portion of mark_read_through, not read_conversation.
    /// One immediate transaction binds canonical identity, exact incoming
    /// cursor, and monotonic UPDATE. Any error rolls all changes back.
    pub(crate) fn apply(
        &mut self,
        admitted: &AdmittedLocalRead<'_>,
        seen_at: f64,
    ) -> Result<usize, LocalReadError> {
        if !seen_at.is_finite() {
            return Err(LocalReadError::InvalidClock);
        }
        if admitted.source.is_empty() || admitted.source == "telegram" {
            return Err(LocalReadError::InvalidScope);
        }
        let owner = admitted.owner.user_id();
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let alias: Option<String> = tx.query_row(
            "SELECT canonical_id FROM phone_conversation_aliases WHERE user_id=?1 AND old_id=?2",
            params![owner, admitted.conversation_id], |r| r.get(0),
        ).optional()?;
        let canonical = alias.as_deref().unwrap_or(admitted.conversation_id);
        // The Python store's nested cursor lookup can resolve a second alias
        // while updating the first conversation. Refuse malformed chains
        // instead of using a cursor from a different conversation.
        let chained = tx
            .query_row(
                "SELECT 1 FROM phone_conversation_aliases WHERE user_id=?1 AND old_id=?2",
                params![owner, canonical],
                |r| r.get::<_, i64>(0),
            )
            .optional()?
            .is_some();
        let scope = tx.query_row(
            "SELECT 1 FROM conversations WHERE user_id=?1 AND id=?2 AND source=?3 AND account_ref=?4",
            params![owner, canonical, admitted.source, admitted.account_ref], |r| r.get::<_, i64>(0),
        ).optional()?.is_some();
        if chained || !scope {
            return Err(LocalReadError::InvalidScope);
        }
        let (rowid, received_at, direction, cursor_source): (i64, f64, String, String) = {
            let mut cursor = tx.prepare(
                "SELECT rowid,received_at,direction,source FROM messages
                 WHERE user_id=?1 AND conversation_id=?2 AND message_id=?3 AND deleted_at IS NULL LIMIT 2",
            )?;
            let mut rows = cursor.query(params![owner, canonical, admitted.message_id])?;
            let first = rows.next()?.ok_or(LocalReadError::InvalidCursor)?;
            let result = (first.get(0)?, first.get(1)?, first.get(2)?, first.get(3)?);
            if rows.next()?.is_some() {
                return Err(LocalReadError::InvalidCursor);
            }
            result
        };
        if direction == "outgoing" || cursor_source == "telegram" || !received_at.is_finite() {
            return Err(LocalReadError::InvalidCursor);
        }
        // A retained pre-update metadata snapshot establishes the expected
        // changed rows; the same exact range is verified before commit. This
        // does not change provider flags or infer a provider acknowledgement.
        let receipt =
            range_receipt::RangeReceipt::capture(&tx, owner, canonical, received_at, rowid)?;
        let changed = tx.execute(
            MARK_READ_THROUGH,
            params![seen_at, owner, canonical, received_at, received_at, rowid],
        )?;
        receipt.verify(&tx, owner, canonical, received_at, rowid, seen_at, changed)?;
        tx.commit()?;
        Ok(changed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> Connection {
        let connection = Connection::open_in_memory().unwrap();
        connection
            .execute_batch(include_str!("../tests/fixtures/local_read_effect.sql"))
            .unwrap();
        connection
    }

    fn state(connection: &Connection) -> Vec<(i64, Option<f64>)> {
        let mut stmt = connection
            .prepare("SELECT rowid,seen_at FROM messages ORDER BY rowid")
            .unwrap();
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
        rows.collect::<rusqlite::Result<_>>().unwrap()
    }

    fn apply(
        connection: &mut Connection,
        owner: &AdmittedOwner<'_>,
        chat: &str,
        source: &str,
        account: &str,
        message: &str,
        stamp: f64,
    ) -> Result<usize, LocalReadError> {
        let request = AdmittedLocalRead {
            owner,
            conversation_id: chat,
            source,
            account_ref: account,
            message_id: message,
        };
        LocalReadEffect { connection }.apply(&request, stamp)
    }

    #[test]
    fn exact_cursor_monotonic_and_existing_timestamp_is_preserved() {
        let mut db = fixture();
        let owner = AdmittedOwner::from_admission("owner-a").unwrap();
        assert_eq!(
            apply(&mut db, &owner, "old", "sms", "sms:account-a", "m2", 10.0).unwrap(),
            2
        );
        assert_eq!(
            state(&db),
            vec![
                (1, Some(10.0)),
                (2, Some(10.0)),
                (3, None),
                (4, None),
                (5, None),
                (6, Some(5.0)),
                (7, None),
                (8, None),
                (9, None),
                (11, None)
            ]
        );
        assert_eq!(
            apply(
                &mut db,
                &owner,
                "canonical",
                "sms",
                "sms:account-a",
                "m1",
                20.0
            )
            .unwrap(),
            0
        );
        assert_eq!(
            apply(
                &mut db,
                &owner,
                "canonical",
                "sms",
                "sms:account-a",
                "m2",
                21.0
            )
            .unwrap(),
            0
        );
        assert_eq!(
            apply(
                &mut db,
                &owner,
                "canonical",
                "sms",
                "sms:account-a",
                "m3",
                30.0
            )
            .unwrap(),
            1
        );
        assert_eq!(
            apply(
                &mut db,
                &owner,
                "canonical",
                "sms",
                "sms:account-a",
                "later",
                40.0
            )
            .unwrap(),
            1
        );
        assert_eq!(
            state(&db),
            vec![
                (1, Some(10.0)),
                (2, Some(10.0)),
                (3, Some(30.0)),
                (4, None),
                (5, None),
                (6, Some(5.0)),
                (7, Some(40.0)),
                (8, None),
                (9, None),
                (11, None)
            ]
        );
    }

    #[test]
    fn invalid_scope_cursor_clock_and_telegram_leave_state_unchanged() {
        let mut db = fixture();
        let owner = AdmittedOwner::from_admission("owner-a").unwrap();
        let absent = AdmittedOwner::from_admission("absent").unwrap();
        let before = state(&db);
        for (chat, source, account, msg) in [
            ("canonical", "sms", "sms:account-b", "m2"),
            ("canonical", "sms", "", "m2"),
            ("chain", "sms", "sms:account-a", "m2"),
            (
                "telegram-chat",
                "telegram",
                "telegram:account-a",
                "telegram-msg",
            ),
            ("canonical", "sms", "sms:account-a", "other-only"),
            ("canonical", "sms", "sms:account-a", "outgoing"),
            ("canonical", "sms", "sms:account-a", "deleted"),
            ("canonical", "sms", "sms:account-a", "missing"),
        ] {
            assert!(apply(&mut db, &owner, chat, source, account, msg, 10.0).is_err());
            assert_eq!(state(&db), before);
        }
        assert!(apply(
            &mut db,
            &absent,
            "canonical",
            "sms",
            "sms:account-a",
            "m2",
            10.0
        )
        .is_err());
        assert!(matches!(
            apply(
                &mut db,
                &owner,
                "canonical",
                "sms",
                "sms:account-a",
                "m2",
                f64::NAN
            ),
            Err(LocalReadError::InvalidClock)
        ));
        assert_eq!(state(&db), before);
        db.execute_batch("INSERT INTO messages(user_id,source,message_id,conversation_id,direction,received_at,seen_at,deleted_at) VALUES ('owner-a','telegram','malformed','canonical','incoming',1,NULL,NULL);").unwrap();
        let mixed_before = state(&db);
        assert!(matches!(
            apply(
                &mut db,
                &owner,
                "canonical",
                "sms",
                "sms:account-a",
                "m2",
                10.0
            ),
            Err(LocalReadError::InvalidScope)
        ));
        assert_eq!(state(&db), mixed_before);
    }

    #[test]
    fn readback_refuses_reverted_local_stamp_and_changed_provider_flag() {
        let mut db = fixture();
        let owner = AdmittedOwner::from_admission("owner-a").unwrap();
        let before = state(&db);
        // The conventional changed count is two even though the row is restored.
        db.execute_batch(
            "CREATE TRIGGER revert_seen AFTER UPDATE OF seen_at ON messages WHEN NEW.message_id='m2'
             BEGIN UPDATE messages SET seen_at=NULL WHERE rowid=NEW.rowid; END;",
        ).unwrap();
        assert!(apply(
            &mut db,
            &owner,
            "canonical",
            "sms",
            "sms:account-a",
            "m2",
            10.0
        )
        .is_err());
        assert_eq!(state(&db), before);
        db.execute_batch(
            "DROP TRIGGER revert_seen;
             CREATE TRIGGER change_provider AFTER UPDATE OF seen_at ON messages WHEN NEW.message_id='m2'
             BEGIN UPDATE messages SET provider_read=1 WHERE rowid=NEW.rowid; END;",
        ).unwrap();
        assert!(apply(
            &mut db,
            &owner,
            "canonical",
            "sms",
            "sms:account-a",
            "m2",
            10.0
        )
        .is_err());
        assert_eq!(state(&db), before);
        assert_eq!(
            db.query_row(
                "SELECT provider_read FROM messages WHERE rowid=2",
                [],
                |row| row.get::<_, Option<i64>>(0)
            )
            .unwrap(),
            Some(0)
        );
        db.execute_batch("DROP TRIGGER change_provider").unwrap();
        assert_eq!(
            apply(
                &mut db,
                &owner,
                "canonical",
                "sms",
                "sms:account-a",
                "m2",
                10.0
            )
            .unwrap(),
            2
        );
        assert_eq!(
            db.query_row(
                "SELECT provider_read FROM messages WHERE rowid=2",
                [],
                |row| row.get::<_, Option<i64>>(0)
            )
            .unwrap(),
            Some(0)
        );
    }

    #[test]
    fn statement_failure_rolls_back_even_after_a_row_was_updated() {
        let mut db = fixture();
        let owner = AdmittedOwner::from_admission("owner-a").unwrap();
        let before = state(&db);
        // FAIL after mutation leaves earlier changes within the transaction;
        // the transaction drop must roll them back, not merely report failure.
        db.execute_batch(
            "CREATE TRIGGER fixture_fail AFTER UPDATE ON messages WHEN NEW.message_id='m2'
                          BEGIN SELECT RAISE(FAIL, 'synthetic rollback fixture'); END;",
        )
        .unwrap();
        assert!(matches!(
            apply(
                &mut db,
                &owner,
                "canonical",
                "sms",
                "sms:account-a",
                "m2",
                10.0
            ),
            Err(LocalReadError::Storage(_))
        ));
        assert_eq!(state(&db), before);
        db.execute_batch("DROP TRIGGER fixture_fail;").unwrap();
        assert_eq!(
            apply(
                &mut db,
                &owner,
                "canonical",
                "sms",
                "sms:account-a",
                "m2",
                10.0
            )
            .unwrap(),
            2
        );
    }
}
