//! Actual local HTTP ContactStarter known-chat plain compose. No send,
//! recipient resolution, media effect or notification.
use super::*;
use crate::{read_prepare_credential, same_writer_prepare_credential, NativeReadReply};
use serde_json::{json, Value};

pub(crate) fn serve_direct_http_messages_prepare(
    store: &ReadStore,
    writer: &mut Connection,
    policy: &SelectedAuthStartup,
    path: &str,
    headers: &[(&str, &str)],
    read_body: impl FnOnce() -> Result<Vec<u8>, NativeReadReply>,
) -> NativeReadReply {
    use crate::draft_prepare_store::{
        apply_admitted_prepare, direct_prepare_error, parse_known_text_prepare,
        verify_committed_plain_prepare, PrepareTextError,
    };
    let refusal = |status, error: &str| NativeReadReply {
        status,
        body: json!({"error":error}),
    };
    let unavailable = || refusal(503, "draft writer unavailable");
    let run = || -> Result<NativeReadReply, NativeReadReply> {
        if path != "/v1/messages/prepare" {
            return Err(refusal(404, "not found"));
        }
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
        let expected = read_prepare_credential(store, policy, headers, path, started)?;
        if read_prepare_credential(store, policy, headers, path, started)? != expected {
            return Err(unavailable());
        }
        let owner = AdmittedOwner::from_admission(expected.user()).ok_or_else(unavailable)?;
        let send = |db: &Connection| {
            operation_capability_enabled(
                db,
                owner.user_id(),
                PrimaryWriteOperation::MessagesPrepare,
            )
            .map_err(|_| unavailable())
            .and_then(|enabled| {
                if enabled {
                    Ok(())
                } else {
                    Err(refusal(403, "send_capability_disabled"))
                }
            })
        };
        send(&store.connection)?;
        let bytes = read_body()?;
        let body: Value =
            serde_json::from_slice(&bytes).map_err(|_| refusal(400, "invalid JSON"))?;
        let mut fields = body
            .as_object()
            .ok_or_else(|| refusal(400, "JSON object required"))?
            .clone();
        if fields.keys().any(|k| {
            !matches!(
                k.as_str(),
                "conversation_id"
                    | "account_ref"
                    | "identifier"
                    | "text"
                    | "reply_to"
                    | "request_id"
            )
        }) {
            return Err(refusal(400, "unknown_prepare_field"));
        }
        // Explicit empty identifier/anchor is legacy absence; keep every
        // actual requested recipient or reply anchor unsupported, not dropped.
        for key in ["identifier", "reply_to"] {
            if fields.get(key).is_some_and(|v| {
                v.is_null() || v.as_str() == Some("") || v.as_bool() == Some(false)
            }) {
                fields.remove(key);
            }
        }
        let args = Value::Object(fields);
        let request = parse_known_text_prepare(&args).map_err(|error| match error {
            PrepareTextError::Unsupported => refusal(400, "prepare_unsupported"),
            _ => refusal(400, "invalid_prepare_request"),
        })?;
        let tx = writer
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| unavailable())?;
        let now = clock()?;
        same_writer_prepare_credential(&tx, policy, headers, path, now, &expected)?;
        send(&tx)?;
        stage_owner_expiry(&tx, &AdmittedDraftExpiry { owner: &owner }, &owner, now)
            .map_err(|_| unavailable())?;
        let result =
            apply_admitted_prepare(&tx, &owner, &request, now).map_err(|error| match error {
                PrepareTextError::BindingChanged
                | PrepareTextError::AccountUnavailable
                | PrepareTextError::RequestConflict
                | PrepareTextError::MediaConflict
                | PrepareTextError::Unsupported
                | PrepareTextError::InvalidRequest => {
                    refusal(400, direct_prepare_error(&tx, &owner, &request, &error))
                }
                PrepareTextError::InFlight => {
                    refusal(409, direct_prepare_error(&tx, &owner, &request, &error))
                }
                _ => unavailable(),
            })?;
        same_writer_prepare_credential(&tx, policy, headers, path, clock()?, &expected)?;
        send(&tx)?;
        tx.commit().map_err(|_| unavailable())?;
        let snapshot = store
            .connection
            .unchecked_transaction()
            .map_err(|_| unavailable())?;
        if verify_committed_plain_prepare(&snapshot, &owner, &request, now)
            .map_err(|_| unavailable())?
            != result
        {
            return Err(unavailable());
        }
        send(&snapshot)?;
        snapshot.commit().map_err(|_| unavailable())?;
        if read_prepare_credential(store, policy, headers, path, clock()?)? != expected {
            return Err(unavailable());
        }
        send(&store.connection)?;
        Ok(NativeReadReply {
            status: 202,
            body: result,
        })
    };
    run().unwrap_or_else(|r| r)
}
