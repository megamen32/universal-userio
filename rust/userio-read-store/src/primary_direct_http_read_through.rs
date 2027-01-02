//! Actual ordinary SPA read-through local effect with existing direct owner
//! read gate and exact incoming cursor. No provider ack is synthesized.
use super::*;
use crate::{read_local_read_credential, same_writer_local_read_credential, NativeReadReply};
use serde_json::{json, Value};

pub(crate) fn local_read_chat_id(raw: &str) -> Option<String> {
    let path = raw.split_once('?').map_or(raw, |(path, _)| path);
    let id = super::direct_http_conversation::ordinary_rest_conversation_id(path.strip_suffix("/read")?)?;
    let decoded = crate::private_read_target::decode_path(id);
    (!decoded.is_empty() && !decoded.chars().any(char::is_control)).then_some(decoded)
}
pub(crate) fn serve_direct_http_read_through(
    store: &ReadStore,
    writer: &mut Connection,
    policy: &SelectedAuthStartup,
    raw: &str,
    headers: &[(&str, &str)],
    read_body: impl FnOnce() -> Result<Vec<u8>, NativeReadReply>,
    mut clock: impl FnMut() -> f64,
) -> NativeReadReply {
    use crate::local_read_through_candidate::{
        stage_local_read_through, ReadThroughEffectError, ReadThroughRequest,
    };
    let refusal = |status, error: &str| NativeReadReply {
        status,
        body: json!({"error":error}),
    };
    let unavailable = || refusal(503, "conversation read writer unavailable");
    let run = || -> Result<NativeReadReply, NativeReadReply> {
        let id = local_read_chat_id(raw).ok_or_else(|| refusal(400, "conversation not found"))?;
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
        let started = clock();
        if !started.is_finite() {
            return Err(unavailable());
        }
        let expected = read_local_read_credential(store, policy, headers, path, started)?;
        if read_local_read_credential(store, policy, headers, path, started)? != expected {
            return Err(unavailable());
        }
        let owner = AdmittedOwner::from_admission(expected.user()).ok_or_else(unavailable)?;
        let read = |db: &Connection| {
            operation_capability_enabled(db, owner.user_id(), PrimaryWriteOperation::MarkSeen)
                .map_err(|_| unavailable())
                .and_then(|enabled| {
                    if enabled {
                        Ok(())
                    } else {
                        Err(refusal(409, "read_capability_disabled"))
                    }
                })
        };
        read(&store.connection)?;
        let payload: Value =
            serde_json::from_slice(&read_body()?).map_err(|_| refusal(400, "invalid JSON"))?;
        let fields = payload
            .as_object()
            .ok_or_else(|| refusal(400, "JSON object required"))?;
        let automatic = match fields.get("automatic") {
            None => true,
            Some(Value::Bool(v)) => *v,
            _ => return Err(refusal(400, "automatic must be a boolean")),
        };
        let message = fields
            .get("message_id")
            .and_then(Value::as_str)
            .filter(|v| !v.is_empty())
            .ok_or_else(|| refusal(400, "exact incoming read cursor required"))?;
        if fields
            .keys()
            .any(|key| !matches!(key.as_str(), "automatic" | "message_id"))
        {
            return Err(refusal(400, "invalid read request"));
        }
        // Legacy conversation() expires the owner's draft lifecycle before
        // selecting a cursor; unlike cursor errors this expiry is committed.
        let tx = writer
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| unavailable())?;
        let now = clock();
        if !now.is_finite() || now < started {
            return Err(unavailable());
        }
        same_writer_local_read_credential(&tx, policy, headers, path, now, &expected)?;
        read(&tx)?;
        stage_owner_expiry(&tx, &AdmittedDraftExpiry { owner: &owner }, &owner, now)
            .map_err(|_| unavailable())?;
        same_writer_local_read_credential(&tx, policy, headers, path, clock(), &expected)?;
        read(&tx)?;
        tx.commit().map_err(|_| unavailable())?;
        if read_local_read_credential(store, policy, headers, path, clock())? != expected {
            return Err(unavailable());
        }
        let tx = writer
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| unavailable())?;
        let now = clock();
        same_writer_local_read_credential(&tx, policy, headers, path, now, &expected)?;
        read(&tx)?;
        let receipt = stage_local_read_through(
            &tx,
            &owner,
            ReadThroughRequest {
                raw_conversation_id: &id,
                message_id: message,
            },
            automatic,
            now,
        )
        .map_err(|e| match e {
            ReadThroughEffectError::MissingConversation => refusal(400, "conversation not found"),
            ReadThroughEffectError::InvalidCursor => {
                refusal(400, "exact incoming read cursor required")
            }
            ReadThroughEffectError::ProviderUnavailable => {
                refusal(503, "account-bound read receipt unavailable")
            }
            _ => unavailable(),
        })?;
        same_writer_local_read_credential(&tx, policy, headers, path, clock(), &expected)?;
        read(&tx)?;
        tx.commit().map_err(|_| unavailable())?;
        if read_local_read_credential(store, policy, headers, path, clock())? != expected {
            return Err(unavailable());
        }
        read(&store.connection)?;
        receipt.verify(writer, &owner).map_err(|_| unavailable())?;
        receipt
            .verify(&store.connection, &owner)
            .map_err(|_| unavailable())?;
        Ok(NativeReadReply {
            status: 200,
            body: receipt.response(),
        })
    };
    run().unwrap_or_else(|r| r)
}
