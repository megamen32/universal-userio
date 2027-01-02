//! Text-only proposed branch of SQLiteUserIOStore.add_draft, used by the
//! ordinary generated/plain draft path. Same one-hop owner alias and INSERT,
//! without attachment binding, source-bound reply, model or provider effects.
use crate::AdmittedOwner;
use rusqlite::{params, Connection, OptionalExtension, Result};

/// Existing caller selects writable connection, admitted owner, validated
/// conversation and draft ID/text. This does not invent an idempotency
/// policy: a duplicate owner/draft ID still errors at the same unique key.
/// Plain generated/manual draft status is proposed and media_ids is [].
/// Media/source-bound operations remain separate. No active public route.
pub(crate) fn add_text_draft(
    connection: &mut Connection,
    owner: &AdmittedOwner<'_>,
    draft_id: &str,
    conversation_id: &str,
    body: &str,
    now: f64,
) -> Result<()> {
    let tx = connection.transaction()?;
    // Legacy resolve_conversation_id does exactly one lookup; no recursive
    // resolution, trimming or new conversation policy in this store method.
    let alias: Option<String> = tx
        .query_row(
            include_str!("draft_add_text_alias.sql"),
            params![owner.user_id(), conversation_id],
            |r| r.get(0),
        )
        .optional()?;
    tx.execute(
        include_str!("draft_add_text_insert.sql"),
        params![
            owner.user_id(),
            draft_id,
            alias.as_deref().unwrap_or(conversation_id),
            body,
            now
        ],
    )?;
    tx.commit()
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture() -> Connection {
        let connection = Connection::open_in_memory().unwrap();
        connection
            .execute_batch(include_str!("../tests/fixtures/draft_add_text.sql"))
            .unwrap();
        connection
    }
    fn stored(
        connection: &Connection,
        owner: &str,
        id: &str,
    ) -> Option<(String, String, String, f64, String, Option<String>)> {
        connection
            .query_row(
                "SELECT conversation_id,body,status,created_at,media_ids,outbox_receipt
             FROM drafts WHERE user_id=?1 AND id=?2",
                params![owner, id],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                    ))
                },
            )
            .optional()
            .unwrap()
    }
    #[test]
    fn exact_one_alias_owner_text_clock_duplicate() {
        let mut db = fixture();
        let owner = AdmittedOwner::from_admission("owner-a").unwrap();
        let other = AdmittedOwner::from_admission("owner-b").unwrap();
        add_text_draft(&mut db, &owner, "same", "old", "  fictional text\n", 12.5).unwrap();
        add_text_draft(&mut db, &owner, "chain", "chain", "другой текст", 13.0).unwrap();
        add_text_draft(
            &mut db,
            &owner,
            "normal",
            "unalias",
            "fictional text 2",
            14.0,
        )
        .unwrap();
        add_text_draft(&mut db, &other, "second", "old", "fictional second", 15.0).unwrap();
        assert_eq!(
            stored(&db, "owner-a", "same"),
            Some((
                "canonical".into(),
                "  fictional text\n".into(),
                "proposed".into(),
                12.5,
                "[]".into(),
                None
            ))
        );
        assert_eq!(stored(&db, "owner-a", "chain").unwrap().0, "old");
        assert_eq!(stored(&db, "owner-a", "normal").unwrap().0, "unalias");
        assert_eq!(
            stored(&db, "owner-b", "second").unwrap().0,
            "foreign-canonical"
        );
        let before = stored(&db, "owner-a", "same");
        assert!(
            add_text_draft(&mut db, &owner, "same", "old", "must not overwrite", 44.0).is_err()
        );
        assert_eq!(stored(&db, "owner-a", "same"), before);
        assert_eq!(
            stored(&db, "owner-b", "same").unwrap().1,
            "fictional foreign"
        );
    }

    #[test]
    fn insertion_failure_rolls_back() {
        let mut db = fixture();
        db.execute_batch(
            "CREATE TRIGGER fixture_fail AFTER INSERT ON drafts
                  WHEN NEW.user_id='owner-a' BEGIN SELECT RAISE(FAIL,'fictional rollback'); END;",
        )
        .unwrap();
        let owner = AdmittedOwner::from_admission("owner-a").unwrap();
        assert!(add_text_draft(&mut db, &owner, "same", "old", "fictional", 10.0).is_err());
        assert!(stored(&db, "owner-a", "same").is_none());
        assert!(stored(&db, "owner-b", "same").is_some());
    }
}
