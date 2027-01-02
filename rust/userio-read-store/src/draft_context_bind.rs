//! SQLiteUserIOStore.bind_draft_context, existing local snapshot persistence.
//! Same owner/draft/conversation lookup and first-write-only insertion.
//! No generation, model, source discovery, send or owner admission.
use crate::AdmittedOwner;
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::Value;

#[derive(Debug)]
pub(crate) enum DraftContextBindError {
    DraftNotFoundInConversation,
    Json(serde_json::Error),
    Storage(rusqlite::Error),
}

impl From<rusqlite::Error> for DraftContextBindError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error)
    }
}
impl From<serde_json::Error> for DraftContextBindError {
    fn from(error: serde_json::Error) -> Self {
        Self::Json(error)
    }
}
impl DraftContextBindError {
    pub(crate) fn message(&self) -> &'static str {
        match self {
            Self::DraftNotFoundInConversation => "draft not found in this conversation",
            Self::Json(_) => "invalid draft context JSON",
            Self::Storage(_) => "draft context storage unavailable",
        }
    }
}

/// Direct existing store operation on the selected writable connection and
/// already admitted owner. The supplied snapshot is the existing caller's
/// captured JSON object; no new source proof is computed here. Legacy reads
/// json.loads(context_json), so compact JSON preserves the same stored value,
/// including its original fingerprint. Existing snapshots are not replaced.
pub(crate) fn bind_draft_context(
    connection: &mut Connection,
    owner: &AdmittedOwner<'_>,
    draft_id: &str,
    conversation_id: &str,
    snapshot: &Value,
) -> Result<(), DraftContextBindError> {
    let tx = connection.transaction()?;
    let draft: Option<String> = tx
        .query_row(
            include_str!("draft_context_bind_select.sql"),
            params![owner.user_id(), draft_id],
            |r| r.get(0),
        )
        .optional()?;
    if draft.as_deref() != Some(conversation_id) {
        return Err(DraftContextBindError::DraftNotFoundInConversation);
    }
    let body = serde_json::to_string(snapshot)?;
    tx.execute(
        include_str!("draft_context_bind_insert.sql"),
        params![owner.user_id(), draft_id, conversation_id, body],
    )?;
    tx.commit()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn fixture() -> Connection {
        let connection = Connection::open_in_memory().unwrap();
        connection
            .execute_batch(include_str!("../tests/fixtures/draft_context_bind.sql"))
            .unwrap();
        connection
    }
    fn stored(connection: &Connection, owner: &str, id: &str) -> Option<(String, Value)> {
        connection.query_row(
            "SELECT conversation_id,context_json FROM draft_context_snapshots WHERE user_id=?1 AND draft_id=?2",
            params![owner,id],
            |r| Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?)),
        ).optional().unwrap().map(|(chat,body)|(chat,serde_json::from_str(&body).unwrap()))
    }

    #[test]
    fn exact_owner_conversation_and_first_snapshot_unchanged() {
        let mut db = fixture();
        let owner = AdmittedOwner::from_admission("owner-a").unwrap();
        let other = AdmittedOwner::from_admission("owner-b").unwrap();
        let absent = AdmittedOwner::from_admission("missing").unwrap();
        let snapshot = json!({"source":"fictional","message_id":"fixture-id",
            "body":"тест\n\"","received_at":12.5,"fingerprint":"fixture-fingerprint",
            "nested":{"x":[1,false,null]}});
        bind_draft_context(&mut db, &owner, "same", "chat-a", &snapshot).unwrap();
        bind_draft_context(
            &mut db,
            &owner,
            "same",
            "chat-a",
            &json!({"body":"must not overwrite"}),
        )
        .unwrap();
        bind_draft_context(
            &mut db,
            &other,
            "same",
            "chat-b",
            &json!({"body":"must not overwrite foreign"}),
        )
        .unwrap();
        bind_draft_context(
            &mut db,
            &owner,
            "second",
            "chat-a",
            &json!({"body":"fictional second"}),
        )
        .unwrap();
        assert_eq!(
            stored(&db, "owner-a", "same"),
            Some(("chat-a".into(), snapshot.clone()))
        );
        assert_eq!(
            stored(&db, "owner-b", "same"),
            Some(("chat-b".into(), json!({"body":"fictional foreign"})))
        );
        for (owner, id, chat) in [
            (&owner, "same", "chat-b"),
            (&other, "second", "chat-a"),
            (&absent, "same", "chat-a"),
            (&owner, "missing", "chat-a"),
        ] {
            let error = bind_draft_context(&mut db, owner, id, chat, &snapshot).unwrap_err();
            assert!(matches!(
                error,
                DraftContextBindError::DraftNotFoundInConversation
            ));
            assert_eq!(error.message(), "draft not found in this conversation");
        }
        assert_eq!(
            stored(&db, "owner-a", "same"),
            Some(("chat-a".into(), snapshot))
        );
    }

    #[test]
    fn insert_trigger_failure_rolls_back() {
        let mut db = fixture();
        db.execute_batch(
            "CREATE TRIGGER fixture_fail AFTER INSERT ON draft_context_snapshots
            WHEN NEW.user_id='owner-a' BEGIN SELECT RAISE(FAIL,'fictional rollback'); END;",
        )
        .unwrap();
        let owner = AdmittedOwner::from_admission("owner-a").unwrap();
        assert!(matches!(
            bind_draft_context(&mut db, &owner, "same", "chat-a", &json!({"fictional":1})),
            Err(DraftContextBindError::Storage(_))
        ));
        assert_eq!(stored(&db, "owner-a", "same"), None);
        assert!(stored(&db, "owner-b", "same").is_some());
    }
}
