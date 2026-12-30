//! Ordinary text-only idempotent draft storage. The existing caller owns
//! the admitted owner, already resolved canonical chat, account/channel,
//! validated request-derived ID and normalized text. This module neither
//! exposes a route nor chooses identity, notification, provider or delivery.
use crate::AdmittedOwner;
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde_json::Value;

#[derive(Debug)]
pub(crate) enum PrepareTextError {
    BindingChanged,
    MediaConflict,
    RequestConflict,
    InFlight,
    Changed,
    InvalidMedia(serde_json::Error),
    Storage(rusqlite::Error),
}

impl From<rusqlite::Error> for PrepareTextError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error)
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct PreparedTextDraft {
    pub(crate) status: String,
    pub(crate) receipt: String,
    pub(crate) created: bool,
}

struct StoredDraft {
    owner: String,
    id: String,
    conversation: String,
    body: String,
    status: String,
    receipt: Option<String>,
    media: String,
}

fn read_existing(
    connection: &Connection,
    owner: &AdmittedOwner<'_>,
    draft_id: &str,
) -> Result<Option<StoredDraft>, PrepareTextError> {
    Ok(connection
        .query_row(
            include_str!("draft_prepare_store_select.sql"),
            params![owner.user_id(), draft_id],
            |r| {
                Ok(StoredDraft {
                    owner: r.get(0)?,
                    id: r.get(1)?,
                    conversation: r.get(2)?,
                    body: r.get(3)?,
                    status: r.get(4)?,
                    receipt: r.get(5)?,
                    media: r.get(6)?,
                })
            },
        )
        .optional()?)
}

/// Store side only for the ordinary, unanchored, no-upload text path.
/// A retry neither updates the row nor overwrites an existing receipt.
/// Rechecking the same admitted conversation binding and immediate
/// transaction preserves serialized read/create/compare for this path.
pub(crate) fn prepare_text_draft(
    connection: &mut Connection,
    owner: &AdmittedOwner<'_>,
    draft_id: &str,
    conversation_id: &str,
    account_ref: &str,
    channel: &str,
    text: &str,
    now: f64,
) -> Result<PreparedTextDraft, PrepareTextError> {
    let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let binding: Option<(String, String)> = tx
        .query_row(
            include_str!("draft_prepare_store_binding.sql"),
            params![owner.user_id(), conversation_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    if binding.as_ref().map(|(a, s)| (a.as_str(), s.as_str())) != Some((account_ref, channel)) {
        return Err(PrepareTextError::BindingChanged);
    }
    let previous = read_existing(&tx, owner, draft_id)?;
    let created = previous.is_none();
    let row = if let Some(previous) = previous {
        previous
    } else {
        if tx.execute(
            include_str!("draft_add_text_insert.sql"),
            params![owner.user_id(), draft_id, conversation_id, text, now],
        )? != 1
        {
            return Err(PrepareTextError::Changed);
        }
        read_existing(&tx, owner, draft_id)?.ok_or(PrepareTextError::Changed)?
    };
    if row.owner != owner.user_id() || row.id != draft_id {
        return Err(PrepareTextError::Changed);
    }
    // Same first conflict as legacy prepare_manual_message: media then body/chat.
    if serde_json::from_str::<Value>(&row.media).map_err(PrepareTextError::InvalidMedia)?
        != serde_json::json!([])
    {
        return Err(PrepareTextError::MediaConflict);
    }
    if row.conversation != conversation_id || row.body != text {
        return Err(PrepareTextError::RequestConflict);
    }
    if row.status == "sending" {
        return Err(PrepareTextError::InFlight);
    }
    let receipt = row.receipt.unwrap_or_default();
    if created && (row.status != "proposed" || !receipt.is_empty()) {
        return Err(PrepareTextError::Changed);
    }
    let prepared = PreparedTextDraft {
        status: row.status,
        receipt,
        created,
    };
    tx.commit()?;
    Ok(prepared)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture() -> Connection {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(include_str!("../tests/fixtures/draft_prepare_storage.sql"))
            .unwrap();
        db
    }
    fn prepare(db: &mut Connection) -> Result<PreparedTextDraft, PrepareTextError> {
        let owner = AdmittedOwner::from_admission("fictional-owner").unwrap();
        prepare_text_draft(
            db,
            &owner,
            "fixture-draft",
            "fixture-chat",
            "fixture-account",
            "fixture",
            "fictional text",
            123.0,
        )
    }

    #[test]
    fn exact_insert_retry_and_receipt_without_foreign_mutation() {
        let mut db = fixture();
        db.execute("INSERT INTO drafts(user_id,id,conversation_id,body,status,created_at) VALUES ('foreign','fixture-draft','other','foreign body','approved',1)", []).unwrap();
        assert_eq!(
            prepare(&mut db).unwrap(),
            PreparedTextDraft {
                status: "proposed".into(),
                receipt: "".into(),
                created: true,
            }
        );
        assert!(!prepare(&mut db).unwrap().created);
        db.execute("UPDATE drafts SET status='approved',outbox_receipt='fixture-receipt' WHERE user_id='fictional-owner'", []).unwrap();
        assert_eq!(
            prepare(&mut db).unwrap(),
            PreparedTextDraft {
                status: "approved".into(),
                receipt: "fixture-receipt".into(),
                created: false,
            }
        );
        let (body, count): (String, i64) = (
            db.query_row("SELECT body FROM drafts WHERE user_id='foreign'", [], |r| {
                r.get(0)
            })
            .unwrap(),
            db.query_row("SELECT count(*) FROM drafts", [], |r| r.get(0))
                .unwrap(),
        );
        assert_eq!((body.as_str(), count), ("foreign body", 2));
    }

    #[test]
    fn media_body_and_inflight_conflicts_preserve_record() {
        let mut db = fixture();
        prepare(&mut db).unwrap();
        db.execute("UPDATE drafts SET media_ids='[1]',body='changed'", [])
            .unwrap();
        assert!(matches!(
            prepare(&mut db),
            Err(PrepareTextError::MediaConflict)
        ));
        db.execute("UPDATE drafts SET media_ids='[]'", []).unwrap();
        assert!(matches!(
            prepare(&mut db),
            Err(PrepareTextError::RequestConflict)
        ));
        db.execute(
            "UPDATE drafts SET body='fictional text',status='sending'",
            [],
        )
        .unwrap();
        assert!(matches!(prepare(&mut db), Err(PrepareTextError::InFlight)));
        let status: String = db
            .query_row("SELECT status FROM drafts", [], |r| r.get(0))
            .unwrap();
        assert_eq!(status, "sending");
        db.execute("UPDATE conversations SET account_ref='different'", [])
            .unwrap();
        assert!(matches!(
            prepare(&mut db),
            Err(PrepareTextError::BindingChanged)
        ));
    }

    #[test]
    fn commit_failure_rolls_back() {
        let mut db = fixture();
        db.execute_batch("CREATE TABLE parent(id INTEGER PRIMARY KEY); CREATE TABLE deferred(child INTEGER REFERENCES parent(id) DEFERRABLE INITIALLY DEFERRED); CREATE TRIGGER fail_commit AFTER INSERT ON drafts BEGIN INSERT INTO deferred VALUES (1); END;").unwrap();
        assert!(matches!(
            prepare(&mut db),
            Err(PrepareTextError::Storage(_))
        ));
        let count: i64 = db
            .query_row("SELECT count(*) FROM drafts", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 0);
    }
}
