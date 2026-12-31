//! Actual local SPA draft edit. Preserve legacy separately committed expiry,
//! then fresh exact proposed-only body update; no send/provider.
use super::*;
use crate::{read_patch_draft_credential, same_writer_patch_draft_credential, NativeReadReply};
use serde_json::{json, Value};

pub(crate) fn serve_direct_http_patch_draft(
    store: &ReadStore,
    writer: &mut Connection,
    policy: &SelectedAuthStartup,
    raw: &str,
    headers: &[(&str, &str)],
    read_body: impl FnOnce() -> Result<Vec<u8>, NativeReadReply>,
) -> NativeReadReply {
    use crate::{draft_prepare_store::read_existing, primary_draft_mutation::update_effect};
    use userio_core::draft_edit_transition::prepare_draft_edit_body;
    let refusal = |status, error: &str| NativeReadReply {
        status,
        body: json!({"error":error}),
    };
    let unavailable = || refusal(503, "draft writer unavailable");
    let unconfirmed = || {
        refusal(
            502,
            "Не удалось подтвердить изменение. Обновите диалог перед повтором.",
        )
    };
    let run = || -> Result<NativeReadReply, NativeReadReply> {
        let id = super::direct_delete_draft_id(raw).ok_or_else(|| refusal(404, "not found"))?;
        let path = raw.split_once('?').map_or(raw, |(path, _)| path);
        let witness = policy
            .empty_inbound_registration_witness()
            .ok_or_else(unavailable)?;
        if !witness.proves_no_inbound_match_for(policy) {
            return Err(unavailable());
        }
        let origin = format!(
            "http://{}",
            headers
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case("host"))
                .map(|(_, v)| *v)
                .unwrap_or("")
        );
        if headers.iter().any(|(k, v)| {
            (k.eq_ignore_ascii_case("origin") && !v.is_empty() && *v != origin)
                || k.eq_ignore_ascii_case("Forwarded")
                || k.eq_ignore_ascii_case("X-Forwarded-Proto")
        }) {
            return Err(refusal(403, "forbidden"));
        }
        if !store
            .connection
            .is_readonly("main")
            .map_err(|_| unavailable())?
            || !writer.is_autocommit()
        {
            return Err(unavailable());
        }
        let clock = || {
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs_f64())
                .map_err(|_| unavailable())
        };
        let started = clock()?;
        let expected = read_patch_draft_credential(store, policy, headers, path, started)?;
        if read_patch_draft_credential(store, policy, headers, path, started)? != expected {
            return Err(unavailable());
        }
        // No body read until the actual direct credential and selected writer.
        let bytes = read_body()?;
        let body: Value =
            serde_json::from_slice(&bytes).map_err(|_| refusal(400, "invalid JSON"))?;
        let text = crate::draft_edit_store::direct_draft_patch_body_text(&body)
            .map_err(|reason| refusal(400, reason))?;
        if id.is_empty() {
            return Err(refusal(400, "draft id and body are required"));
        }
        let prepared = prepare_draft_edit_body(&text)
            .map_err(|_| refusal(400, "draft id and body are required"))?;
        let owner = AdmittedOwner::from_admission(expected.user()).ok_or_else(unavailable)?;
        let expiry = writer
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| unavailable())?;
        let now = clock()?;
        same_writer_patch_draft_credential(&expiry, policy, headers, path, now, &expected)?;
        stage_owner_expiry(&expiry, &AdmittedDraftExpiry { owner: &owner }, &owner, now)
            .map_err(|_| unavailable())?;
        same_writer_patch_draft_credential(&expiry, policy, headers, path, clock()?, &expected)?;
        expiry.commit().map_err(|_| unconfirmed())?;
        if read_patch_draft_credential(store, policy, headers, path, clock()?)? != expected {
            return Err(unavailable());
        }
        let tx = writer
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| unavailable())?;
        same_writer_patch_draft_credential(&tx, policy, headers, path, clock()?, &expected)?;
        let before = read_existing(&tx, &owner, id)
            .map_err(|_| unavailable())?
            .ok_or_else(|| refusal(404, "'draft not found'"))?;
        if before.status != "proposed" {
            return Err(refusal(400, "only proposed drafts can be edited"));
        }
        // Shared exact body mutation validates unchanged journal, owner,
        // conversation, attachment IDs, created_at and the written body.
        let result = update_effect(&tx, &owner, id, prepared).map_err(|_| unconfirmed())?;
        let observed = read_existing(&tx, &owner, id)
            .map_err(|_| unavailable())?
            .ok_or_else(unavailable)?;
        same_writer_patch_draft_credential(&tx, policy, headers, path, clock()?, &expected)?;
        tx.commit().map_err(|_| unconfirmed())?;
        for db in [&*writer, &store.connection] {
            let row = read_existing(db, &owner, id)
                .map_err(|_| unavailable())?
                .ok_or_else(unavailable)?;
            if row.owner != observed.owner
                || row.id != observed.id
                || row.conversation != observed.conversation
                || row.body != observed.body
                || row.status != observed.status
                || row.receipt != observed.receipt
                || row.media != observed.media
            {
                return Err(unconfirmed());
            }
        }
        if read_patch_draft_credential(store, policy, headers, path, clock()?)? != expected {
            return Err(unavailable());
        }
        Ok(NativeReadReply {
            status: 200,
            body: json!({"id":result["draft"]["id"],"status":result["draft"]["status"],"body":result["draft"]["body"]}),
        })
    };
    run().unwrap_or_else(|r| r)
}
