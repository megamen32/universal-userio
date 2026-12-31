//! Existing local draft counter-read, with exact send authority and owner
//! lifecycle prerequisite on the same held transaction. Never sends,
//! reconciles a provider or infers delivery from status/receipt.
use crate::{
    auth_startup_config::SelectedAuthStartup,
    configured_owner_principal::VerifiedConfiguredOwner,
    conversation_identity::lookup_conversation_identity,
    draft_prepare_store::{manual_draft_id, read_existing, PrepareTextError, StoredDraft},
    primary_write_transaction::{
        execute_configured_write, execute_stored_write, PrimaryWriteOperation,
    },
    private_stored_token::VerifiedStoredToken,
    AdmittedOwner, ReadStore,
};
use rusqlite::{params, Connection, OptionalExtension, Transaction};
use serde_json::{json, Value};

pub(crate) struct DraftStatusQuery<'a> {
    conversation_id: &'a str,
    draft: DraftKey<'a>,
}
#[derive(Clone, Copy)]
enum DraftKey<'a> {
    Id(&'a str),
    Request(&'a str),
}

pub(crate) fn parse_status_query(args: &Value) -> Result<DraftStatusQuery<'_>, PrepareTextError> {
    let fields = args.as_object().ok_or(PrepareTextError::InvalidRequest)?;
    if fields
        .keys()
        .any(|key| !matches!(key.as_str(), "conversation_id" | "draft_id" | "request_id"))
    {
        return Err(PrepareTextError::InvalidRequest);
    }
    let conversation_id = fields
        .get("conversation_id")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or(PrepareTextError::InvalidRequest)?;
    let id = fields.get("draft_id");
    let request = fields.get("request_id");
    let key = match (id, request) {
        (Some(Value::String(id)), None) if !id.is_empty() && id.chars().count() <= 256 => {
            DraftKey::Id(id)
        }
        (None, Some(Value::String(id)))
            if (16..=80).contains(&id.len())
                && id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-') =>
        {
            DraftKey::Request(id)
        }
        _ => return Err(PrepareTextError::InvalidRequest),
    };
    Ok(DraftStatusQuery {
        conversation_id,
        draft: key,
    })
}

fn read_status_after_expiry(
    tx: &Transaction<'_>,
    owner: &AdmittedOwner<'_>,
    request: &DraftStatusQuery<'_>,
) -> Result<Value, PrepareTextError> {
    let Some(conversation) = lookup_conversation_identity(tx, owner, request.conversation_id)?
    else {
        return Ok(json!({"ok":false,"error":"conversation_not_found"}));
    };
    let id = match request.draft {
        DraftKey::Id(id) => id.to_owned(),
        DraftKey::Request(id) => manual_draft_id(owner.user_id(), id),
    };
    let Some(draft) = read_existing(tx, owner, &id)? else {
        return Ok(json!({"ok":true,"draft":{"state":"absent"}}));
    };
    if draft.owner != owner.user_id() || draft.id != id {
        return Err(PrepareTextError::Changed);
    }
    if draft.conversation != conversation.id {
        return Ok(json!({"ok":false,"error":"draft_not_found"}));
    }
    let uploads = read_upload_ids(tx, owner, &draft)?;
    Ok(
        json!({"ok":true,"draft":{"state":"present","id":draft.id,"conversation_id":draft.conversation,
        "body":draft.body,"status":draft.status,"receipt":draft.receipt.filter(|v|!v.is_empty()),"attachment_upload_ids":uploads}}),
    )
}

pub(crate) fn read_upload_ids(
    tx: &Connection,
    owner: &AdmittedOwner<'_>,
    draft: &StoredDraft,
) -> Result<Vec<String>, PrepareTextError> {
    let mut uploads: Vec<String> =
        serde_json::from_str(&draft.media).map_err(PrepareTextError::InvalidMedia)?;
    for (table, sql) in [
        (
            "vk_web_files",
            "SELECT upload_id FROM main.vk_web_files WHERE user_id=?1 AND draft_id=?2",
        ),
        (
            "max_web_files",
            "SELECT upload_id FROM main.max_web_files WHERE user_id=?1 AND draft_id=?2",
        ),
    ] {
        let exists = tx
            .query_row(
                "SELECT 1 FROM main.sqlite_schema WHERE type='table' AND name=?1 COLLATE BINARY",
                [table],
                |_| Ok(()),
            )
            .optional()?
            .is_some();
        if exists {
            let mut statement = tx.prepare(sql)?;
            let rows = statement.query_map(params![owner.user_id(), draft.id], |row| {
                row.get::<_, String>(0)
            })?;
            uploads.extend(rows.collect::<rusqlite::Result<Vec<String>>>()?);
        }
    }
    Ok(uploads)
}

pub(crate) fn apply_primary_stored_status_request(
    connection: &mut Connection,
    bearer: &str,
    read_outer: &VerifiedStoredToken<'_>,
    read_inner: &VerifiedStoredToken<'_>,
    args: &Value,
    clock: impl FnMut() -> f64,
) -> Result<Value, PrepareTextError> {
    let query = parse_status_query(args)?;
    execute_stored_write(
        connection,
        bearer,
        read_outer,
        read_inner,
        PrimaryWriteOperation::DraftStatus,
        clock,
        |tx, owner, _| read_status_after_expiry(tx, owner, &query),
    )
}

pub(crate) fn apply_primary_configured_status_request(
    connection: &mut Connection,
    policy: &SelectedAuthStartup,
    authorization: &str,
    read_store: &ReadStore,
    read_outer: &VerifiedConfiguredOwner<'_>,
    read_inner: &VerifiedConfiguredOwner<'_>,
    args: &Value,
    clock: impl FnMut() -> f64,
) -> Result<Value, PrepareTextError> {
    let query = parse_status_query(args)?;
    execute_configured_write(
        connection,
        policy,
        authorization,
        read_store,
        read_outer,
        read_inner,
        PrimaryWriteOperation::DraftStatus,
        clock,
        |tx, owner, _| read_status_after_expiry(tx, owner, &query),
    )
}
