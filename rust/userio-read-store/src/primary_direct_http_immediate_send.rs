//! Actual personal SPA immediate plain-text send. Existing selected original
//! WA/SMS claim and provider readback are the only successful delivery paths.
use super::*;
use crate::{read_personal_send_credential, same_writer_personal_send_credential, NativeReadReply};
use serde_json::{json, Value};

pub(crate) fn personal_send_chat_id(raw: &str) -> Option<String> {
    let parsed = crate::private_read_target::parse_read_target(raw).ok()?;
    let encoded = parsed
        .path
        .strip_prefix("/v1/conversations/")?
        .strip_suffix("/send")?
        .trim_matches('/');
    if encoded.is_empty()
        || encoded.len() > 512
        || !encoded
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.:%/".contains(&b))
    {
        return None;
    }
    let id = crate::private_read_target::decode_path(encoded);
    (!id.is_empty() && !id.chars().any(char::is_control)).then_some(id)
}
enum Plan {
    #[cfg(feature = "whatsapp-native-draft-send")]
    Whatsapp(crate::primary_whatsapp_send::DirectWhatsappPlan),
    #[cfg(feature = "sms-native-draft-send")]
    Sms(crate::primary_sms_send::DirectSmsPlan),
}
fn stage_plan(
    tx: &Transaction<'_>,
    owner: &AdmittedOwner<'_>,
    request: &crate::primary_approved_replay::ApprovedReplayRequest<'_>,
    policy: &SelectedAuthStartup,
    source: &str,
    now: f64,
) -> Result<Plan, crate::draft_prepare_store::PrepareTextError> {
    #[cfg(feature = "whatsapp-native-draft-send")]
    if source == "whatsapp" {
        return crate::primary_whatsapp_send::stage_direct_whatsapp_claim(
            tx, owner, request, policy, now,
        )
        .map(Plan::Whatsapp);
    }
    #[cfg(feature = "sms-native-draft-send")]
    if source == "sms" {
        return crate::primary_sms_send::stage_direct_sms_claim(tx, owner, request, policy, now)
            .map(Plan::Sms);
    }
    Err(crate::draft_prepare_store::PrepareTextError::Unsupported)
}
fn run_plan(
    writer: &mut Connection,
    policy: &SelectedAuthStartup,
    plan: Plan,
    clock: &mut impl FnMut() -> f64,
) -> Result<Value, crate::draft_prepare_store::PrepareTextError> {
    match plan {
        #[cfg(feature = "whatsapp-native-draft-send")]
        Plan::Whatsapp(plan) => {
            crate::primary_whatsapp_send::run_direct_whatsapp_claim(writer, policy, plan, clock)
        }
        #[cfg(feature = "sms-native-draft-send")]
        Plan::Sms(plan) => {
            crate::primary_sms_send::run_direct_sms_claim(writer, policy, plan, clock)
        }
    }
}
pub(crate) fn direct_immediate_send_with_clock(
    store: &ReadStore,
    writer: &mut Connection,
    policy: &SelectedAuthStartup,
    raw: &str,
    headers: &[(&str, &str)],
    read_body: impl FnOnce() -> Result<Vec<u8>, NativeReadReply>,
    mut clock: impl FnMut() -> f64,
) -> NativeReadReply {
    use crate::{
        conversation_identity::lookup_conversation_identity,
        draft_prepare_store::{
            apply_admitted_prepare, parse_known_text_prepare, read_existing, PrepareTextError,
        },
        primary_approved_replay::ApprovedReplayRequest,
    };
    let refusal = |status, error: &str| NativeReadReply {
        status,
        body: json!({"error":error}),
    };
    let unavailable = || refusal(503, "selected send unavailable");
    let uncertain = || NativeReadReply {
        status: 409,
        body: json!({"error":"delivery_outcome_unknown","code":"delivery_outcome_unknown","retry_allowed":false}),
    };
    let run = || -> Result<NativeReadReply, NativeReadReply> {
        let id =
            personal_send_chat_id(raw).ok_or_else(|| refusal(404, "conversation not found"))?;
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
        let expected = read_personal_send_credential(store, policy, headers, path, started)?;
        if !expected.is_personal() {
            return Err(refusal(
                403,
                "Используйте явное подтверждение черновика для автоматической отправки",
            ));
        }
        if read_personal_send_credential(store, policy, headers, path, started)? != expected {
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
        let raw_body = read_body()?;
        let payload: Value =
            serde_json::from_slice(&raw_body).map_err(|_| refusal(400, "invalid JSON"))?;
        let fields = payload
            .as_object()
            .ok_or_else(|| refusal(400, "JSON object required"))?;
        if fields.keys().any(|key| {
            !matches!(
                key.as_str(),
                "body" | "request_id" | "upload_id" | "source_message_id"
            )
        }) || fields
            .get("upload_id")
            .is_some_and(|v| !v.is_null() && v.as_str() != Some("") && v.as_bool() != Some(false))
        {
            return Err(refusal(409, "file_upload_not_supported"));
        }
        let text = fields
            .get("body")
            .and_then(Value::as_str)
            .ok_or_else(|| refusal(400, "Сообщение не может быть пустым"))?;
        let request_id = fields
            .get("request_id")
            .and_then(Value::as_str)
            .ok_or_else(|| refusal(400, "request_id is required"))?;
        let args = json!({"conversation_id":id,"text":text,"request_id":request_id});
        let request =
            parse_known_text_prepare(&args).map_err(|_| refusal(400, "invalid_prepare_request"))?;
        let tx = writer
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| unavailable())?;
        let now = clock();
        if !now.is_finite() || now < started {
            return Err(unavailable());
        }
        same_writer_personal_send_credential(&tx, policy, headers, path, now, &expected)?;
        send(&tx)?;
        let chat = lookup_conversation_identity(&tx, &owner, &id)
            .map_err(|_| unavailable())?
            .ok_or_else(|| refusal(400, "conversation not found"))?;
        if chat.id != id {
            return Err(refusal(400, "conversation binding changed"));
        }
        if chat.source == "diagnostic" {
            return Err(refusal(409, "diagnostic_chat_cannot_send"));
        }
        let mut selected = false;
        #[cfg(feature = "whatsapp-native-draft-send")]
        if chat.source == "whatsapp" {
            selected = policy
                .selected_whatsapp_bridge()
                .is_some_and(|bridge| bridge.accepts(owner.user_id(), &chat.account_ref));
        }
        #[cfg(feature = "sms-native-draft-send")]
        if chat.source == "sms" {
            selected = policy
                .selected_sms_gateway()
                .is_some_and(|gateway| gateway.accepts(owner.user_id(), &chat.account_ref));
        }
        if !selected {
            return Err(unavailable());
        }
        stage_owner_expiry(&tx, &AdmittedDraftExpiry { owner: &owner }, &owner, now)
            .map_err(|_| unavailable())?;
        let draft =
            apply_admitted_prepare(&tx, &owner, &request, now).map_err(|error| match error {
                PrepareTextError::RequestConflict | PrepareTextError::MediaConflict => {
                    refusal(400, "Этот запрос уже относится к другому сообщению")
                }
                PrepareTextError::InFlight => uncertain(),
                _ => unavailable(),
            })?;
        let draft_id = draft["draft_id"].as_str().ok_or_else(unavailable)?;
        let body = draft["body"].as_str().ok_or_else(unavailable)?;
        if draft["conversation_id"] != chat.id || draft["expected_attachments"] != json!([]) {
            return Err(unavailable());
        }
        // The existing personal immediate send is the explicit send action;
        // reviewed snapshot comes from the actual prepared draft, not request
        // invented claim state or a fabricated MCP confirmation.
        let approved = ApprovedReplayRequest {
            draft_id,
            body,
            chat: &chat.id,
        };
        let plan =
            stage_plan(&tx, &owner, &approved, policy, &chat.source, now).map_err(|error| {
                match error {
                    PrepareTextError::RequestConflict => {
                        refusal(400, "Этот запрос уже относится к другому сообщению")
                    }
                    _ => uncertain(),
                }
            })?;
        same_writer_personal_send_credential(&tx, policy, headers, path, clock(), &expected)?;
        send(&tx)?;
        tx.commit().map_err(|_| uncertain())?;
        // Never invoke provider if the already-committed scope changed.
        if read_personal_send_credential(store, policy, headers, path, clock())
            .ok()
            .as_ref()
            != Some(&expected)
            || send(&store.connection).is_err()
        {
            return Err(uncertain());
        }
        let retained = read_existing(&store.connection, &owner, draft_id)
            .map_err(|_| uncertain())?
            .ok_or_else(uncertain)?;
        if retained.conversation != chat.id
            || retained.body != body
            || !matches!(retained.status.as_str(), "sending" | "approved")
        {
            return Err(uncertain());
        }
        let result = run_plan(writer, policy, plan, &mut clock).map_err(|_| uncertain())?;
        if result["ok"] != true || result["draft"]["status"] != "approved" {
            return Err(uncertain());
        }
        let receipt = result["receipt"]
            .as_str()
            .filter(|v| !v.is_empty())
            .ok_or_else(uncertain)?;
        let observed = read_existing(&store.connection, &owner, draft_id)
            .map_err(|_| uncertain())?
            .ok_or_else(uncertain)?;
        if observed.owner != owner.user_id()
            || observed.id != draft_id
            || observed.conversation != chat.id
            || observed.body != body
            || observed.status != "approved"
            || observed.receipt.as_deref() != Some(receipt)
        {
            return Err(uncertain());
        }
        if read_personal_send_credential(store, policy, headers, path, clock())
            .ok()
            .as_ref()
            != Some(&expected)
        {
            return Err(uncertain());
        }
        Ok(NativeReadReply {
            status: 200,
            body: json!({"id":draft_id,"status":"approved","receipt":receipt}),
        })
    };
    run().unwrap_or_else(|r| r)
}
