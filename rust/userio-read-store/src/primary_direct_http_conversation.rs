//! Actual direct HTTP ordinary conversation detail with owner expiry and readback.
use super::*;

/// Direct REST raw target is a single exact ordinary conversation segment.
pub(crate) fn ordinary_rest_conversation_id(raw: &str) -> Option<&str> {
    let path = raw.split_once('?').map_or(raw, |(path, _)| path);
    path.strip_prefix("/v1/conversations/").filter(|id| {
        !id.is_empty()
            && id.len() <= 512
            && id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_.:%".contains(&b))
            && !matches!(*id, "." | "..")
    })
}
pub(crate) fn expiring_owner_get_target(raw: &str) -> bool {
    raw.split_once('?').map_or(raw, |(path, _)| path) == "/v1/drafts/pending"
        || ordinary_rest_conversation_id(raw).is_some()
}
pub(crate) fn serve_direct_http_expiring_owner_get(
    store: &ReadStore,
    writer: &mut Connection,
    policy: &SelectedAuthStartup,
    raw: &str,
    headers: &[(&str, &str)],
) -> crate::NativeReadReply {
    use crate::{
        read_expiring_owner_get_credential, same_writer_expiring_owner_get_credential,
        NativeReadReply,
    };
    use serde_json::json;
    let refusal = |status, error: &str| NativeReadReply {
        status,
        body: json!({"error":error}),
    };
    let unavailable = || refusal(503, "conversation detail unavailable");
    let mut run = || -> Result<NativeReadReply, NativeReadReply> {
        if !expiring_owner_get_target(raw) {
            return Err(refusal(404, "not found"));
        }
        let id = ordinary_rest_conversation_id(raw);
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
        let expected = read_expiring_owner_get_credential(store, policy, headers, path, started)?;
        if read_expiring_owner_get_credential(store, policy, headers, path, started)? != expected {
            return Err(unavailable());
        }
        let owner = AdmittedOwner::from_admission(expected.user()).ok_or_else(unavailable)?;
        let read = |db: &Connection| {
            operation_capability_enabled(
                db,
                owner.user_id(),
                PrimaryWriteOperation::ConversationGet,
            )
            .map_err(|_| unavailable())
            .and_then(|enabled| {
                if enabled {
                    Ok(())
                } else {
                    Err(refusal(403, "read_capability_disabled"))
                }
            })
        };
        read(&store.connection)?;
        let tx = writer
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| unavailable())?;
        let now = clock()?;
        same_writer_expiring_owner_get_credential(&tx, policy, headers, path, now, &expected)?;
        read(&tx)?;
        // Actual direct GET owner-wide legacy expiry, on the same already
        // admitted transaction. No fabricated MCP credential or tool receipt.
        stage_owner_expiry(&tx, &AdmittedDraftExpiry { owner: &owner }, &owner, now)
            .map_err(|_| unavailable())?;
        same_writer_expiring_owner_get_credential(&tx, policy, headers, path, clock()?, &expected)?;
        read(&tx)?;
        tx.commit().map_err(|_| unavailable())?;
        if read_expiring_owner_get_credential(store, policy, headers, path, clock()?)? != expected {
            return Err(unavailable());
        }
        read(&store.connection)?;
        let body=match id{
            Some(id)=>crate::ordinary_stored_history::enrichment::completion::direct_http_ordinary_projection(store,&owner,id).map_err(|_|unavailable())?,
            None=>Some(crate::pending_draft_list::direct_http_pending_projection(store,&owner,raw).map_err(|_|unavailable())?),
        };
        if read_expiring_owner_get_credential(store, policy, headers, path, clock()?)? != expected {
            return Err(unavailable());
        }
        read(&store.connection)?;
        Ok(match body {
            Some(body) => NativeReadReply { status: 200, body },
            None => refusal(404, "conversation not found"),
        })
    };
    run().unwrap_or_else(|r| r)
}
