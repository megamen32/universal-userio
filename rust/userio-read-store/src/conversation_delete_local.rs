//! Fixed legacy MCP `userio.conversation.delete_local` storage boundary.
//! The existing dispatcher must admit this exact operation and supply its
//! already-admitted principal and selected writable store. The read-only
//! runtime cannot call it. The confirmation is not authentication.
use crate::AdmittedOwner;
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde_json::{json, Value};

#[derive(Debug)]
pub(crate) enum DeleteLocalError {
    ConversationRequired,
    DeliveryInProgress,
    UnexpectedReadback,
    Storage(rusqlite::Error),
}

impl From<rusqlite::Error> for DeleteLocalError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error)
    }
}

fn result(deleted: bool) -> Value {
    json!({"ok":true, "deleted":deleted, "scope":"local_userio_only"})
}

/// Exact local-only deletion, preserving a single owner-scoped alias hop and
/// pending/unknown delivery protection, including legacy orphan drafts.
/// No provider, account deletion, remote delete, or extra receipt cleanup.
/// Unlike an unverified rowcount, complete affected graph absence is required
/// before returning the existing MCP success response.
pub(crate) fn delete_local(
    connection: &mut Connection,
    owner: &AdmittedOwner<'_>,
    arguments: &Value,
) -> Result<Value, DeleteLocalError> {
    use DeleteLocalError::*;
    if arguments.get("confirm").and_then(Value::as_bool) != Some(true) {
        return Ok(json!({"ok":false,"error":"exact_confirmation_required"}));
    }
    let raw = arguments
        .get("conversation_id")
        .and_then(Value::as_str)
        .map(|s| {
            s.trim_matches(|c: char| c.is_whitespace() || matches!(c, '\u{001c}'..='\u{001f}'))
        })
        .filter(|s| !s.is_empty())
        .ok_or(ConversationRequired)?;
    let owner = owner.user_id();
    let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let alias = {
        let mut stmt = tx.prepare(include_str!("conversation_delete_local_alias.sql"))?;
        let mut rows = stmt.query(params![owner, raw])?;
        let alias: Option<String> = rows.next()?.map(|r| r.get(0)).transpose()?;
        if rows.next()?.is_some() {
            return Err(UnexpectedReadback);
        }
        alias
    };
    let chat = alias.as_deref().unwrap_or(raw);
    let protected = tx
        .query_row(
            include_str!("conversation_delete_local_protected.sql"),
            params![owner, chat],
            |_| Ok(()),
        )
        .optional()?
        .is_some();
    if protected {
        return Err(DeliveryInProgress);
    }
    let exists = {
        let mut stmt = tx.prepare(include_str!("conversation_delete_local_exists.sql"))?;
        let mut rows = stmt.query(params![owner, chat])?;
        let exists = rows.next()?.is_some();
        if rows.next()?.is_some() {
            return Err(UnexpectedReadback);
        }
        exists
    };
    if !exists {
        tx.commit()?;
        return Ok(result(false));
    }
    let events: Vec<i64> = {
        let mut stmt = tx.prepare(include_str!("conversation_delete_local_events.sql"))?;
        let values = stmt
            .query_map(params![owner, chat], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        values
    };
    for sql in [
        include_str!("conversation_delete_local_conversation_secretary_jobs.sql"),
        include_str!("conversation_delete_local_workspace_triage.sql"),
        include_str!("conversation_delete_local_workspace_claim_log.sql"),
        include_str!("conversation_delete_local_workspace_claims.sql"),
    ] {
        for seq in &events {
            tx.execute(sql, params![owner, seq])?;
        }
    }
    for sql in [
        include_str!("conversation_delete_local_workspace_events.sql"),
        include_str!("conversation_delete_local_drafts.sql"),
        include_str!("conversation_delete_local_poll_observations_v1.sql"),
        include_str!("conversation_delete_local_messages.sql"),
        include_str!("conversation_delete_local_conversation_summaries.sql"),
        include_str!("conversation_delete_local_workspace_exclusions.sql"),
        include_str!("conversation_delete_local_workspace_chat_rules.sql"),
    ] {
        tx.execute(sql, params![owner, chat])?;
    }
    if tx.execute(
        include_str!("conversation_delete_local_conversations.sql"),
        params![owner, chat],
    )? != 1
    {
        return Err(UnexpectedReadback);
    }
    for seq in events {
        if tx
            .query_row(
                include_str!("conversation_delete_local_remaining_event.sql"),
                params![owner, seq],
                |_| Ok(()),
            )
            .optional()?
            .is_some()
        {
            return Err(UnexpectedReadback);
        }
    }
    if tx
        .query_row(
            include_str!("conversation_delete_local_remaining_chat.sql"),
            params![owner, chat],
            |_| Ok(()),
        )
        .optional()?
        .is_some()
    {
        return Err(UnexpectedReadback);
    }
    tx.commit()?;
    Ok(result(true))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture() -> Connection {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(include_str!("../fixtures/conversation_delete_local.sql"))
            .unwrap();
        db
    }
    fn count(db: &Connection, sql: &str) -> i64 {
        db.query_row(sql, [], |r| r.get(0)).unwrap()
    }
    #[test]
    fn exact_confirmation_alias_and_other_owner_preservation() {
        let mut db = fixture();
        let owner = AdmittedOwner::from_admission("owner-a").unwrap();
        assert_eq!(
            delete_local(
                &mut db,
                &owner,
                &json!({"confirm":1,"conversation_id":"target"})
            )
            .unwrap(),
            json!({"ok":false,"error":"exact_confirmation_required"})
        );
        assert_eq!(
            delete_local(
                &mut db,
                &owner,
                &json!({"confirm":true,"conversation_id":" alias "})
            )
            .unwrap(),
            result(true)
        );
        assert_eq!(
            count(
                &db,
                "SELECT count(*) FROM conversations WHERE user_id='owner-b'"
            ),
            4
        );
        assert_eq!(
            count(
                &db,
                "SELECT count(*) FROM workspace_claims WHERE user_id='owner-b'"
            ),
            4
        );
        assert_eq!(
            count(&db, "SELECT count(*) FROM messages WHERE user_id='owner-a'"),
            3
        );
        assert_eq!(
            count(&db, "SELECT count(*) FROM phone_conversation_aliases"),
            1
        );
        assert_eq!(
            delete_local(
                &mut db,
                &owner,
                &json!({"confirm":true,"conversation_id":"alias"})
            )
            .unwrap(),
            result(false)
        );
    }
    #[test]
    fn protected_and_orphan_draft_refuse() {
        let mut db = fixture();
        let owner = AdmittedOwner::from_admission("owner-a").unwrap();
        for chat in ["protected", "unknown", "orphan"] {
            assert!(matches!(
                delete_local(
                    &mut db,
                    &owner,
                    &json!({"confirm":true,"conversation_id":chat})
                ),
                Err(DeleteLocalError::DeliveryInProgress)
            ));
        }
        assert_eq!(count(&db, "SELECT count(*) FROM conversations"), 8);
        assert_eq!(count(&db, "SELECT count(*) FROM drafts"), 9);
        assert!(matches!(
            delete_local(
                &mut db,
                &owner,
                &json!({"confirm":true,"conversation_id":" "})
            ),
            Err(DeleteLocalError::ConversationRequired)
        ));
    }
    #[test]
    fn ignored_graph_delete_rolls_back() {
        let mut db = fixture();
        db.execute_batch("CREATE TRIGGER sabotage BEFORE DELETE ON messages WHEN OLD.user_id='owner-a' BEGIN SELECT RAISE(IGNORE); END").unwrap();
        let owner = AdmittedOwner::from_admission("owner-a").unwrap();
        assert!(matches!(
            delete_local(
                &mut db,
                &owner,
                &json!({"confirm":true,"conversation_id":"target"})
            ),
            Err(DeleteLocalError::UnexpectedReadback)
        ));
        assert_eq!(count(&db, "SELECT count(*) FROM conversations"), 8);
        assert_eq!(count(&db, "SELECT count(*) FROM workspace_claims"), 8);
        assert_eq!(count(&db, "SELECT count(*) FROM workspace_events"), 8);
    }
}
