//! Fixed legacy MCP `userio.conversation.delete_local` storage boundary.
//! The existing dispatcher must admit this exact operation and supply its
//! already-admitted principal and selected writable store. The read-only
//! runtime cannot call it. The confirmation is not authentication.
use crate::AdmittedOwner;
use rusqlite::{params, Connection, OptionalExtension, Transaction, TransactionBehavior};
use serde_json::{json, Value};

#[derive(Debug)]
pub(crate) enum DeleteLocalError {
    ConversationRequired,
    Admission(crate::primary_write_transaction::PrimaryWriteError),
    InvalidRequest,
    DeliveryInProgress,
    UnexpectedReadback,
    Storage(rusqlite::Error),
}

impl From<crate::primary_write_transaction::PrimaryWriteError> for DeleteLocalError {
    fn from(error: crate::primary_write_transaction::PrimaryWriteError) -> Self {
        Self::Admission(error)
    }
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
    if arguments.get("confirm").and_then(Value::as_bool) != Some(true) {
        return Ok(json!({"ok":false,"error":"exact_confirmation_required"}));
    }
    let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let result = delete_local_in_transaction(&tx, owner, arguments)?;
    tx.commit()?;
    Ok(result)
}
fn delete_local_in_transaction(
    tx: &Transaction<'_>,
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
    Ok(result(true))
}

pub(crate) fn validate_delete_local(args: &Value) -> Result<(), DeleteLocalError> {
    let fields = args.as_object().ok_or(DeleteLocalError::InvalidRequest)?;
    if fields.len() != 2
        || !fields.contains_key("confirm")
        || !fields.contains_key("conversation_id")
    {
        return Err(DeleteLocalError::InvalidRequest);
    }
    if fields.get("confirm").and_then(Value::as_bool) == Some(true)
        && !fields
            .get("conversation_id")
            .and_then(Value::as_str)
            .is_some_and(|s| {
                !s.trim_matches(|c: char| {
                    c.is_whitespace() || ('\u{001c}'..='\u{001f}').contains(&c)
                })
                .is_empty()
            })
    {
        return Err(DeleteLocalError::ConversationRequired);
    }
    Ok(())
}
pub(crate) fn apply_primary_stored_delete_local(
    connection: &mut Connection,
    bearer: &str,
    outer: &crate::private_stored_token::VerifiedStoredToken<'_>,
    inner: &crate::private_stored_token::VerifiedStoredToken<'_>,
    args: &Value,
    clock: impl FnMut() -> f64,
) -> Result<Value, DeleteLocalError> {
    validate_delete_local(args)?;
    crate::primary_write_transaction::execute_stored_write(
        connection,
        bearer,
        outer,
        inner,
        crate::primary_write_transaction::PrimaryWriteOperation::DeleteLocalConversation,
        clock,
        |tx, owner, _| delete_local_in_transaction(tx, owner, args),
    )
}
pub(crate) fn apply_primary_configured_delete_local(
    connection: &mut Connection,
    policy: &crate::auth_startup_config::SelectedAuthStartup,
    authorization: &str,
    store: &crate::ReadStore,
    outer: &crate::configured_owner_principal::VerifiedConfiguredOwner<'_>,
    inner: &crate::configured_owner_principal::VerifiedConfiguredOwner<'_>,
    args: &Value,
    clock: impl FnMut() -> f64,
) -> Result<Value, DeleteLocalError> {
    validate_delete_local(args)?;
    crate::primary_write_transaction::execute_configured_write(
        connection,
        policy,
        authorization,
        store,
        outer,
        inner,
        crate::primary_write_transaction::PrimaryWriteOperation::DeleteLocalConversation,
        clock,
        |tx, owner, _| delete_local_in_transaction(tx, owner, args),
    )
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
    fn actual_primary_local_delete_exact_confirmation_owner_and_read_capability() {
        let setup = || {
            let db = fixture();
            db.execute_batch("CREATE TABLE users(id TEXT PRIMARY KEY,username TEXT NOT NULL,role TEXT NOT NULL);
                INSERT INTO users VALUES('owner-a','fixture','owner'),('owner-b','foreign','user');
                CREATE TABLE user_preferences(user_id TEXT NOT NULL,key TEXT NOT NULL,value TEXT NOT NULL,updated_at REAL,PRIMARY KEY(user_id,key));
                INSERT INTO user_preferences VALUES('owner-a','capability:send','0',1),('owner-a','capability:read','1',1);
                CREATE TABLE api_tokens(id TEXT PRIMARY KEY,user_id TEXT NOT NULL,token_hash BLOB UNIQUE NOT NULL,revoked_at REAL,kind TEXT NOT NULL,token_type TEXT NOT NULL,expires_at REAL,scope TEXT,account_refs TEXT);
                INSERT INTO conversations VALUES('owner-b','foreign-only','phone','account','peer');").unwrap();
            for (id, bearer, owner, scope) in [
                ("full", "synthetic-full", "owner-a", "full_access"),
                ("ro", "synthetic-ro", "owner-a", "read_only"),
                ("foreign", "synthetic-foreign", "owner-b", "full_access"),
            ] {
                db.execute("INSERT INTO api_tokens(id,user_id,token_hash,kind,token_type,scope,expires_at) VALUES(?1,?2,?3,'personal','access',?4,50)",
                params![id,owner,crate::private_token_digest::credential_digest(bearer).as_slice(),scope]).unwrap();
            }
            db
        };
        let read = setup();
        let outer = crate::private_stored_token::match_stored_bearer(&read, "synthetic-full", 10.)
            .unwrap()
            .unwrap();
        let inner = crate::private_stored_token::match_stored_bearer(&read, "synthetic-full", 10.)
            .unwrap()
            .unwrap();
        let ro = crate::private_stored_token::match_stored_bearer(&read, "synthetic-ro", 10.)
            .unwrap()
            .unwrap();
        let mut writer = setup();
        let args = json!({"conversation_id":"alias","confirm":true});
        assert!(apply_primary_stored_delete_local(
            &mut writer,
            "synthetic-ro",
            &ro,
            &ro,
            &args,
            || 10.
        )
        .is_err());
        assert!(apply_primary_stored_delete_local(
            &mut writer,
            "synthetic-foreign",
            &outer,
            &inner,
            &args,
            || 10.
        )
        .is_err());
        assert_eq!(
            apply_primary_stored_delete_local(
                &mut writer,
                "synthetic-full",
                &outer,
                &inner,
                &json!({"conversation_id":"target","confirm":false}),
                || 10.
            )
            .unwrap(),
            json!({"ok":false,"error":"exact_confirmation_required"})
        );
        assert_eq!(
            apply_primary_stored_delete_local(
                &mut writer,
                "synthetic-full",
                &outer,
                &inner,
                &json!({"conversation_id":"target","confirm":1}),
                || 10.
            )
            .unwrap(),
            json!({"ok":false,"error":"exact_confirmation_required"})
        );
        assert!(apply_primary_stored_delete_local(
            &mut writer,
            "synthetic-full",
            &outer,
            &inner,
            &json!({"conversation_id":"target","confirm":true,"user_id":"owner-b"}),
            || 10.
        )
        .is_err());
        writer.execute_batch("UPDATE user_preferences SET value='0' WHERE user_id='owner-a' AND key='capability:read'").unwrap();
        assert!(apply_primary_stored_delete_local(
            &mut writer,
            "synthetic-full",
            &outer,
            &inner,
            &args,
            || 10.
        )
        .is_err());
        writer.execute_batch("UPDATE user_preferences SET value='1' WHERE user_id='owner-a' AND key='capability:read'").unwrap();
        for chat in ["protected", "unknown", "orphan"] {
            assert!(matches!(
                apply_primary_stored_delete_local(
                    &mut writer,
                    "synthetic-full",
                    &outer,
                    &inner,
                    &json!({"conversation_id":chat,"confirm":true}),
                    || 10.
                ),
                Err(DeleteLocalError::DeliveryInProgress)
            ));
        }
        assert_eq!(
            apply_primary_stored_delete_local(
                &mut writer,
                "synthetic-full",
                &outer,
                &inner,
                &json!({"conversation_id":"foreign-only","confirm":true}),
                || 10.
            )
            .unwrap(),
            result(false)
        );
        writer.execute_batch("CREATE TRIGGER sabotage AFTER DELETE ON conversations WHEN OLD.user_id='owner-a' BEGIN INSERT INTO messages VALUES(OLD.user_id,OLD.id); END;").unwrap();
        assert!(apply_primary_stored_delete_local(
            &mut writer,
            "synthetic-full",
            &outer,
            &inner,
            &args,
            || 10.
        )
        .is_err());
        assert_eq!(
            count(
                &writer,
                "SELECT count(*) FROM conversations WHERE user_id='owner-a' AND id='target'"
            ),
            1
        );
        assert_eq!(
            count(
                &writer,
                "SELECT count(*) FROM drafts WHERE user_id='owner-a' AND conversation_id='target'"
            ),
            1
        );
        writer.execute_batch("DROP TRIGGER sabotage").unwrap();
        assert_eq!(
            apply_primary_stored_delete_local(
                &mut writer,
                "synthetic-full",
                &outer,
                &inner,
                &args,
                || 10.
            )
            .unwrap(),
            result(true)
        );
        assert_eq!(
            apply_primary_stored_delete_local(
                &mut writer,
                "synthetic-full",
                &outer,
                &inner,
                &args,
                || 11.
            )
            .unwrap(),
            result(false)
        );
        assert_eq!(
            count(
                &writer,
                "SELECT count(*) FROM conversations WHERE user_id='owner-b'"
            ),
            5
        );
        assert_eq!(count(&writer,"SELECT count(*) FROM messages WHERE user_id='owner-a' AND conversation_id='target'"),0);
        assert_eq!(
            count(
                &writer,
                "SELECT count(*) FROM workspace_claims WHERE user_id='owner-a' AND event_seq=10"
            ),
            0
        );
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
