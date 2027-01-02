//! Existing owner-scoped draft edit and delete. Exact primary shared send
//! authorization, legacy expiry only for update, actual body/absence
//! readback before commit. No provider, receipt mutation or external send.
use crate::{
    auth_startup_config::SelectedAuthStartup,
    configured_owner_principal::VerifiedConfiguredOwner,
    draft_delete_store::{delete_draft_in_transaction, DraftDeleteStoreError},
    draft_edit_store::{update_draft_in_transaction, DraftEditStoreError},
    draft_prepare_store::{read_existing, PrepareTextError},
    primary_write_transaction::{
        execute_configured_write, execute_stored_write, PrimaryWriteError, PrimaryWriteOperation,
    },
    private_stored_token::VerifiedStoredToken,
    AdmittedOwner, ReadStore,
};
use rusqlite::{params, Connection, OptionalExtension, Transaction};
use serde_json::{json, Value};
use userio_core::draft_edit_transition::{
    prepare_draft_edit_body, DraftEditError, PreparedDraftEditBody,
};

#[derive(Debug)]
pub(crate) enum DraftMutationError {
    InvalidRequest,
    Changed,
    Admission(PrimaryWriteError),
    Edit(DraftEditStoreError),
    Delete(DraftDeleteStoreError),
    Storage(rusqlite::Error),
    Stored(PrepareTextError),
}
impl From<PrimaryWriteError> for DraftMutationError {
    fn from(error: PrimaryWriteError) -> Self {
        Self::Admission(error)
    }
}
impl From<rusqlite::Error> for DraftMutationError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error)
    }
}
impl From<DraftEditStoreError> for DraftMutationError {
    fn from(error: DraftEditStoreError) -> Self {
        Self::Edit(error)
    }
}
impl From<DraftDeleteStoreError> for DraftMutationError {
    fn from(error: DraftDeleteStoreError) -> Self {
        Self::Delete(error)
    }
}
impl From<PrepareTextError> for DraftMutationError {
    fn from(error: PrepareTextError) -> Self {
        Self::Stored(error)
    }
}
impl From<DraftEditError> for DraftMutationError {
    fn from(error: DraftEditError) -> Self {
        Self::Edit(error.into())
    }
}

fn python_space(c: char) -> bool {
    c.is_whitespace() || ('\u{001c}'..='\u{001f}').contains(&c)
}
fn draft_id(fields: &serde_json::Map<String, Value>) -> Result<&str, DraftMutationError> {
    fields
        .get("draft_id")
        .and_then(Value::as_str)
        .map(|s| s.trim_matches(python_space))
        .filter(|s| !s.is_empty())
        .ok_or(DraftMutationError::InvalidRequest)
}
pub(crate) fn parse_update(
    args: &Value,
) -> Result<(&str, PreparedDraftEditBody), DraftMutationError> {
    let fields = args.as_object().ok_or(DraftMutationError::InvalidRequest)?;
    if fields.len() != 2 || !fields.contains_key("draft_id") || !fields.contains_key("body") {
        return Err(DraftMutationError::InvalidRequest);
    }
    let id = draft_id(fields)?;
    let body = fields
        .get("body")
        .and_then(Value::as_str)
        .ok_or(DraftMutationError::InvalidRequest)?;
    Ok((id, prepare_draft_edit_body(body)?))
}
pub(crate) fn parse_delete(args: &Value) -> Result<&str, DraftMutationError> {
    let fields = args.as_object().ok_or(DraftMutationError::InvalidRequest)?;
    if fields.len() != 1 || !fields.contains_key("draft_id") {
        return Err(DraftMutationError::InvalidRequest);
    }
    draft_id(fields)
}

pub(crate) fn update_effect(
    tx: &Transaction<'_>,
    owner: &AdmittedOwner<'_>,
    id: &str,
    body: PreparedDraftEditBody,
) -> Result<Value, DraftMutationError> {
    let before = read_existing(tx, owner, id)?.ok_or(DraftMutationError::Changed)?;
    let created: f64 = tx.query_row(
        "SELECT created_at FROM main.drafts WHERE user_id=?1 AND id=?2",
        params![owner.user_id(), id],
        |r| r.get(0),
    )?;
    let changed = update_draft_in_transaction(tx, owner, id, body)?;
    let after = read_existing(tx, owner, id)?.ok_or(DraftMutationError::Changed)?;
    let after_created: f64 = tx.query_row(
        "SELECT created_at FROM main.drafts WHERE user_id=?1 AND id=?2",
        params![owner.user_id(), id],
        |r| r.get(0),
    )?;
    if before.owner != owner.user_id()
        || after.owner != before.owner
        || after.id != before.id
        || after.conversation != before.conversation
        || after.status != before.status
        || after.receipt != before.receipt
        || after.media != before.media
        || after.body != changed.body
        || !created.is_finite()
        || created != after_created
    {
        return Err(DraftMutationError::Changed);
    }
    Ok(
        json!({"ok":true,"draft":{"id":changed.id,"conversation_id":changed.conversation_id,"body":changed.body,"status":changed.status,"sent":false}}),
    )
}
fn delete_effect(
    tx: &Transaction<'_>,
    owner: &AdmittedOwner<'_>,
    id: &str,
) -> Result<Value, DraftMutationError> {
    Ok(json!({"ok":true,"deleted":delete_draft_in_transaction(tx,owner,id)?}))
}

pub(crate) fn apply_primary_stored_draft_update(
    connection: &mut Connection,
    bearer: &str,
    read_outer: &VerifiedStoredToken<'_>,
    read_inner: &VerifiedStoredToken<'_>,
    args: &Value,
    clock: impl FnMut() -> f64,
) -> Result<Value, DraftMutationError> {
    let (id, body) = parse_update(args)?;
    execute_stored_write(
        connection,
        bearer,
        read_outer,
        read_inner,
        PrimaryWriteOperation::DraftUpdate,
        clock,
        |tx, owner, _| update_effect(tx, owner, id, body),
    )
}
pub(crate) fn apply_primary_configured_draft_update(
    connection: &mut Connection,
    policy: &SelectedAuthStartup,
    authorization: &str,
    read_store: &ReadStore,
    read_outer: &VerifiedConfiguredOwner<'_>,
    read_inner: &VerifiedConfiguredOwner<'_>,
    args: &Value,
    clock: impl FnMut() -> f64,
) -> Result<Value, DraftMutationError> {
    let (id, body) = parse_update(args)?;
    execute_configured_write(
        connection,
        policy,
        authorization,
        read_store,
        read_outer,
        read_inner,
        PrimaryWriteOperation::DraftUpdate,
        clock,
        |tx, owner, _| update_effect(tx, owner, id, body),
    )
}
pub(crate) fn apply_primary_stored_draft_delete(
    connection: &mut Connection,
    bearer: &str,
    read_outer: &VerifiedStoredToken<'_>,
    read_inner: &VerifiedStoredToken<'_>,
    args: &Value,
    clock: impl FnMut() -> f64,
) -> Result<Value, DraftMutationError> {
    let id = parse_delete(args)?;
    execute_stored_write(
        connection,
        bearer,
        read_outer,
        read_inner,
        PrimaryWriteOperation::DraftDelete,
        clock,
        |tx, owner, _| delete_effect(tx, owner, id),
    )
}
pub(crate) fn apply_primary_configured_draft_delete(
    connection: &mut Connection,
    policy: &SelectedAuthStartup,
    authorization: &str,
    read_store: &ReadStore,
    read_outer: &VerifiedConfiguredOwner<'_>,
    read_inner: &VerifiedConfiguredOwner<'_>,
    args: &Value,
    clock: impl FnMut() -> f64,
) -> Result<Value, DraftMutationError> {
    let id = parse_delete(args)?;
    execute_configured_write(
        connection,
        policy,
        authorization,
        read_store,
        read_outer,
        read_inner,
        PrimaryWriteOperation::DraftDelete,
        clock,
        |tx, owner, _| delete_effect(tx, owner, id),
    )
}

#[cfg(test)]
#[path = "primary_draft_mutation_tests.rs"]
mod tests;
