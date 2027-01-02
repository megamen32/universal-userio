//! Existing approved Telegram draft replay, never a new claim or provider
//! send. Exact stored journal, confirmed reviewed body/chat/empty attachment
//! snapshot and generation are required inside the same admitted transaction.
use crate::{
    auth_startup_config::SelectedAuthStartup,
    configured_owner_principal::VerifiedConfiguredOwner,
    conversation_identity::lookup_conversation_identity,
    draft_prepare_store::{read_existing, PrepareTextError},
    primary_draft_status::read_upload_ids,
    primary_write_transaction::{
        execute_configured_write, execute_stored_write, PrimaryWriteOperation,
    },
    private_stored_token::VerifiedStoredToken,
    AdmittedOwner, ReadStore,
};
use rusqlite::{params, Connection, OptionalExtension, Transaction};
use serde_json::{json, Value};

pub(crate) struct ApprovedReplayRequest<'a> {
    pub(crate) draft_id: &'a str,
    pub(crate) body: &'a str,
    pub(crate) chat: &'a str,
}

fn python_space(c: char) -> bool {
    c.is_whitespace() || ('\u{001c}'..='\u{001f}').contains(&c)
}

pub(crate) fn parse_approved_replay(
    args: &Value,
) -> Result<ApprovedReplayRequest<'_>, PrepareTextError> {
    let fields = args.as_object().ok_or(PrepareTextError::InvalidRequest)?;
    if fields.len() != 5
        || fields.keys().any(|key| {
            !matches!(
                key.as_str(),
                "draft_id"
                    | "confirm"
                    | "expected_text"
                    | "expected_chat_id"
                    | "expected_attachments"
            )
        })
    {
        return Err(PrepareTextError::InvalidRequest);
    }
    if fields.get("confirm").and_then(Value::as_bool) != Some(true) {
        return Err(PrepareTextError::InvalidRequest);
    }
    let attachments = fields
        .get("expected_attachments")
        .and_then(Value::as_array)
        .ok_or(PrepareTextError::InvalidRequest)?;
    if !attachments.is_empty() {
        return Err(PrepareTextError::Unsupported);
    }
    let draft_id = fields
        .get("draft_id")
        .and_then(Value::as_str)
        .map(|s| s.trim_matches(python_space))
        .filter(|s| !s.is_empty())
        .ok_or(PrepareTextError::InvalidRequest)?;
    let body = fields
        .get("expected_text")
        .and_then(Value::as_str)
        .ok_or(PrepareTextError::InvalidRequest)?;
    let chat = fields
        .get("expected_chat_id")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or(PrepareTextError::InvalidRequest)?;
    Ok(ApprovedReplayRequest {
        draft_id,
        body,
        chat,
    })
}

fn replay_existing_approved(
    tx: &Transaction<'_>,
    owner: &AdmittedOwner<'_>,
    request: &ApprovedReplayRequest<'_>,
) -> Result<Value, PrepareTextError> {
    let draft = read_existing(tx, owner, request.draft_id)?.ok_or(PrepareTextError::Changed)?;
    if draft.owner != owner.user_id()
        || draft.id != request.draft_id
        || draft.conversation != request.chat
        || draft.body != request.body
    {
        return Err(PrepareTextError::RequestConflict);
    }
    if draft.status != "approved" {
        return Err(PrepareTextError::Unsupported);
    }
    let chat = lookup_conversation_identity(tx, owner, request.chat)?
        .ok_or(PrepareTextError::BindingChanged)?;
    if chat.id != request.chat
        || chat.source != "telegram"
        || chat.account_ref.is_empty()
        || chat.peer_id.is_empty()
    {
        return Err(PrepareTextError::Unsupported);
    }
    if !read_upload_ids(tx, owner, &draft)?.is_empty() {
        return Err(PrepareTextError::Unsupported);
    }
    // The historical branch returns only a previously committed terminal
    // approved row with a real receipt. It cannot change a claim, lease or
    // schedule, and proposed/unknown rows never produce replay success.
    let journal: Option<(String, f64, i64)> = tx
        .query_row(
            include_str!("primary_approved_replay_journal.sql"),
            params![
                owner.user_id(),
                request.draft_id,
                request.chat,
                request.body,
                chat.source,
                chat.account_ref,
                chat.peer_id
            ],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    let Some((receipt, approved_at, generation)) = journal else {
        return Err(PrepareTextError::Changed);
    };
    if !approved_at.is_finite()
        || generation < 1
        || receipt.trim_matches(python_space).is_empty()
        || receipt.trim_matches(python_space).starts_with("scheduled:")
        || receipt.trim_matches(python_space).starts_with("himalaya:")
        || draft.receipt.as_deref() != Some(receipt.as_str())
    {
        return Err(PrepareTextError::Changed);
    }
    let delivery = userio_core::command::execute_pure(
        &json!({"version":1,"request_id":"replay","operation":"delivery.present_receipt","input":{"receipt":receipt}}),
    );
    if delivery["ok"] != true || delivery["result"]["delivery_status"] != "delivered" {
        return Err(PrepareTextError::Changed);
    }
    let mut result = json!({"ok":true,"draft":{"id":draft.id,"conversation_id":draft.conversation,"body":draft.body,"status":draft.status,"sent":true,"receipt":receipt},
       "retry_allowed":false,"receipt":receipt,"channel":"telegram","delivery_note":"Sent through the Telegram account.","replay":true});
    result
        .as_object_mut()
        .ok_or(PrepareTextError::Changed)?
        .extend(
            delivery["result"]
                .as_object()
                .ok_or(PrepareTextError::Changed)?
                .clone(),
        );
    Ok(result)
}

pub(crate) fn apply_primary_stored_approved_replay(
    connection: &mut Connection,
    bearer: &str,
    read_outer: &VerifiedStoredToken<'_>,
    read_inner: &VerifiedStoredToken<'_>,
    args: &Value,
    clock: impl FnMut() -> f64,
) -> Result<Value, PrepareTextError> {
    let request = parse_approved_replay(args)?;
    execute_stored_write(
        connection,
        bearer,
        read_outer,
        read_inner,
        PrimaryWriteOperation::MessagesApprovedReplay,
        clock,
        |tx, owner, _| replay_existing_approved(tx, owner, &request),
    )
}

pub(crate) fn apply_primary_configured_approved_replay(
    connection: &mut Connection,
    policy: &SelectedAuthStartup,
    authorization: &str,
    read_store: &ReadStore,
    read_outer: &VerifiedConfiguredOwner<'_>,
    read_inner: &VerifiedConfiguredOwner<'_>,
    args: &Value,
    clock: impl FnMut() -> f64,
) -> Result<Value, PrepareTextError> {
    let request = parse_approved_replay(args)?;
    execute_configured_write(
        connection,
        policy,
        authorization,
        read_store,
        read_outer,
        read_inner,
        PrimaryWriteOperation::MessagesApprovedReplay,
        clock,
        |tx, owner, _| replay_existing_approved(tx, owner, &request),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture() -> Connection {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(include_str!("../tests/fixtures/draft_approved_replay.sql"))
            .unwrap();
        db.execute_batch("ALTER TABLE drafts ADD COLUMN created_at REAL NOT NULL DEFAULT 1;
          CREATE TABLE user_preferences(user_id TEXT NOT NULL,key TEXT NOT NULL,value TEXT NOT NULL,updated_at REAL,PRIMARY KEY(user_id,key));
          INSERT INTO user_preferences VALUES('fictional-owner','capability:send','1',1),('foreign-owner','capability:send','1',1);
          CREATE TABLE users(id TEXT PRIMARY KEY,username TEXT NOT NULL,role TEXT NOT NULL);
          INSERT INTO users VALUES('fictional-owner','fixture','owner'),('foreign-owner','foreign','user');
          CREATE TABLE settings(key TEXT PRIMARY KEY,value TEXT NOT NULL);
          INSERT INTO settings VALUES('service_owner_user_id','fictional-owner');
          CREATE TABLE api_tokens(id TEXT PRIMARY KEY,user_id TEXT NOT NULL,token_hash BLOB UNIQUE NOT NULL,revoked_at REAL,kind TEXT NOT NULL,token_type TEXT NOT NULL,expires_at REAL,scope TEXT,account_refs TEXT);
          CREATE TABLE workspace_triage(user_id TEXT,event_seq INTEGER,draft_ids_json TEXT,selected_draft_id TEXT,send_state TEXT,PRIMARY KEY(user_id,event_seq));
          CREATE TABLE draft_context_snapshots(user_id TEXT,draft_id TEXT,PRIMARY KEY(user_id,draft_id));
          CREATE TABLE draft_reply_origins(user_id TEXT,draft_id TEXT,PRIMARY KEY(user_id,draft_id));
          CREATE TABLE phone_conversation_aliases(user_id TEXT,old_id TEXT,canonical_id TEXT,PRIMARY KEY(user_id,old_id));").unwrap();
        for (id, bearer, owner, scope) in [
            (
                "id-full",
                "synthetic-full",
                "fictional-owner",
                "full_access",
            ),
            ("id-ro", "synthetic-ro", "fictional-owner", "read_only"),
            (
                "id-other",
                "synthetic-other",
                "foreign-owner",
                "full_access",
            ),
        ] {
            db.execute("INSERT INTO api_tokens(id,user_id,token_hash,kind,token_type,scope,expires_at) VALUES(?1,?2,?3,'personal','access',?4,50)",
                params![id,owner,crate::private_token_digest::credential_digest(bearer).as_slice(),scope]).unwrap();
        }
        db
    }
    fn args() -> Value {
        json!({"draft_id":"fixture-draft","confirm":true,"expected_text":"reviewed","expected_chat_id":"fixture-chat","expected_attachments":[]})
    }
    fn journal(db: &Connection) -> (String, String, i64, Option<String>) {
        db.query_row("SELECT status,delivery_state,delivery_attempt_generation,outbox_receipt FROM drafts WHERE user_id='fictional-owner' AND id='fixture-draft'",[],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).unwrap()
    }
    #[test]
    fn actual_stored_approved_replay_is_exact_and_never_changes_journal() {
        let read = fixture();
        let outer = crate::private_stored_token::match_stored_bearer(&read, "synthetic-full", 10.)
            .unwrap()
            .unwrap();
        let inner = crate::private_stored_token::match_stored_bearer(&read, "synthetic-full", 10.)
            .unwrap()
            .unwrap();
        let ro = crate::private_stored_token::match_stored_bearer(&read, "synthetic-ro", 10.)
            .unwrap()
            .unwrap();
        let other = crate::private_stored_token::match_stored_bearer(&read, "synthetic-other", 10.)
            .unwrap()
            .unwrap();
        let mut writer = fixture();
        let before = journal(&writer);
        let first = apply_primary_stored_approved_replay(
            &mut writer,
            "synthetic-full",
            &outer,
            &inner,
            &args(),
            || 10.,
        )
        .unwrap();
        assert_eq!(first["ok"], true);
        assert_eq!(first["receipt"], "fixture-receipt");
        assert_eq!(
            first["draft"],
            json!({"id":"fixture-draft","conversation_id":"fixture-chat","body":"reviewed","status":"approved","sent":true,"receipt":"fixture-receipt"})
        );
        assert_eq!(first["retry_allowed"], false);
        assert_eq!(first["replay"], true);
        assert_eq!(first["channel"], "telegram");
        assert_eq!(first["delivery_note"], "Sent through the Telegram account.");
        assert_eq!(
            apply_primary_stored_approved_replay(
                &mut writer,
                "synthetic-full",
                &outer,
                &inner,
                &args(),
                || 11.
            )
            .unwrap(),
            first
        );
        assert!(apply_primary_stored_approved_replay(
            &mut writer,
            "synthetic-ro",
            &ro,
            &ro,
            &args(),
            || 10.
        )
        .is_err());
        assert!(apply_primary_stored_approved_replay(
            &mut writer,
            "synthetic-other",
            &other,
            &other,
            &args(),
            || 10.
        )
        .is_err());
        for (key, value) in [
            ("expected_text", json!("changed")),
            ("expected_chat_id", json!("other-chat")),
            ("confirm", json!(false)),
            ("expected_attachments", json!(["upload"])),
        ] {
            let mut changed = args();
            changed[key] = value;
            assert!(apply_primary_stored_approved_replay(
                &mut writer,
                "synthetic-full",
                &outer,
                &inner,
                &changed,
                || 10.
            )
            .is_err());
        }
        assert_eq!(journal(&writer), before);
    }
    #[test]
    fn actual_configured_replay_refuses_pending_unknown_scheduled_and_attachment() {
        let read_db = fixture();
        read_db.execute_batch("PRAGMA query_only=ON").unwrap();
        let read = crate::ReadStore {
            connection: read_db,
        };
        let policy =
            crate::auth_startup_config::fictional_auth_startup("synthetic-service", "").unwrap();
        let raw = "Bearer synthetic-service";
        let outer = read
            .observe_configured_owner(policy.match_service(raw).unwrap().unwrap())
            .unwrap();
        let inner = read
            .observe_configured_owner(policy.match_service(raw).unwrap().unwrap())
            .unwrap();
        for mutation in [
            "UPDATE drafts SET status='proposed' WHERE user_id='fictional-owner' AND id='fixture-draft'",
            "UPDATE drafts SET status='delivery_unknown',delivery_state='unknown' WHERE user_id='fictional-owner' AND id='fixture-draft'",
            "UPDATE drafts SET schedule_date='later' WHERE user_id='fictional-owner' AND id='fixture-draft'",
            "UPDATE drafts SET outbox_receipt=NULL WHERE user_id='fictional-owner' AND id='fixture-draft'",
            "INSERT INTO max_web_files VALUES('fictional-owner','fixture-draft','upload')",
            "UPDATE user_preferences SET value='0' WHERE user_id='fictional-owner'",
        ]{
            let mut writer=fixture(); writer.execute_batch(mutation).unwrap();
            let before=journal(&writer);
            assert!(apply_primary_configured_approved_replay(&mut writer,&policy,raw,&read,&outer,&inner,&args(),||10.).is_err());
            assert_eq!(journal(&writer),before);
        }
        let mut writer = fixture();
        assert_eq!(
            apply_primary_configured_approved_replay(
                &mut writer,
                &policy,
                raw,
                &read,
                &outer,
                &inner,
                &args(),
                || 10.
            )
            .unwrap()["replay"],
            true
        );
    }
}

pub(crate) fn normalize_reconcile_args(args: &Value) -> Result<Value, PrepareTextError> {
    let mut fields = args
        .as_object()
        .ok_or(PrepareTextError::InvalidRequest)?
        .clone();
    if let Some(history) = fields.remove("provider_history") {
        if history != json!(false) {
            return Err(PrepareTextError::Unsupported);
        }
    }
    if let Some(since) = fields.remove("connector_available_since") {
        if since.as_f64() != Some(0.) {
            return Err(PrepareTextError::Unsupported);
        }
    }
    let normalized = Value::Object(fields);
    crate::primary_approved_replay::parse_approved_replay(&normalized)?;
    Ok(normalized)
}
