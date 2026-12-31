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
pub(crate) fn direct_reconcile_draft_id(raw: &str) -> Option<String> {
    let path = raw.split_once('?').map_or(raw, |(path, _)| path);
    super::direct_delete_draft_id(path.strip_suffix("/reconcile-delivery")?)
        .filter(|id| !id.is_empty() && !id.contains('/'))
        .map(str::to_owned)
}
pub(crate) fn direct_approve_draft_id(raw: &str) -> Option<String> {
    let path = raw.split_once('?').map_or(raw, |(path, _)| path);
    super::direct_delete_draft_id(path.strip_suffix("/approve")?)
        .filter(|id| !id.is_empty() && !id.contains('/'))
        .map(str::to_owned)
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
enum DirectReconcile {
    #[cfg(feature = "whatsapp-native-draft-send")]
    Whatsapp(crate::primary_whatsapp_send::DirectWhatsappReconcile),
    #[cfg(feature = "sms-native-draft-send")]
    Sms(crate::primary_sms_send::DirectSmsReconcile),
}
impl DirectReconcile {
    fn stage(
        tx: &Transaction<'_>,
        owner: &AdmittedOwner<'_>,
        request: &crate::primary_approved_replay::ApprovedReplayRequest<'_>,
        policy: &SelectedAuthStartup,
        source: &str,
    ) -> Result<Self, crate::draft_prepare_store::PrepareTextError> {
        #[cfg(feature = "whatsapp-native-draft-send")]
        if source == "whatsapp" {
            return crate::primary_whatsapp_send::DirectWhatsappReconcile::stage(
                tx, owner, request, policy,
            )
            .map(Self::Whatsapp);
        }
        #[cfg(feature = "sms-native-draft-send")]
        if source == "sms" {
            return crate::primary_sms_send::DirectSmsReconcile::stage(tx, owner, request, policy)
                .map(Self::Sms);
        }
        Err(crate::draft_prepare_store::PrepareTextError::Unsupported)
    }
    fn approved(&self) -> Option<Value> {
        match self {
            #[cfg(feature = "whatsapp-native-draft-send")]
            Self::Whatsapp(plan) => plan.approved(),
            #[cfg(feature = "sms-native-draft-send")]
            Self::Sms(plan) => plan.approved(),
            #[allow(unreachable_patterns)]
            _ => None,
        }
    }
    fn observe_original(
        &self,
        policy: &SelectedAuthStartup,
    ) -> Result<Option<String>, crate::draft_prepare_store::PrepareTextError> {
        match self {
            #[cfg(feature = "whatsapp-native-draft-send")]
            Self::Whatsapp(plan) => plan.observe_original(policy),
            #[cfg(feature = "sms-native-draft-send")]
            Self::Sms(plan) => plan.observe_original(policy),
            #[allow(unreachable_patterns)]
            _ => Err(crate::draft_prepare_store::PrepareTextError::Unsupported),
        }
    }
    fn finish(
        self,
        tx: &Transaction<'_>,
        owner: &AdmittedOwner<'_>,
        request: &crate::primary_approved_replay::ApprovedReplayRequest<'_>,
        policy: &SelectedAuthStartup,
        receipt: Option<&str>,
        now: f64,
    ) -> Result<Value, crate::draft_prepare_store::PrepareTextError> {
        match self {
            #[cfg(feature = "whatsapp-native-draft-send")]
            Self::Whatsapp(plan) => plan.finish(tx, owner, request, policy, receipt, now),
            #[cfg(feature = "sms-native-draft-send")]
            Self::Sms(plan) => plan.finish(tx, owner, request, policy, receipt, now),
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
        let reconciliation = direct_reconcile_draft_id(raw);
        let approval = direct_approve_draft_id(raw);
        let immediate = personal_send_chat_id(raw);
        if reconciliation.is_none() && approval.is_none() && immediate.is_none() {
            return Err(refusal(404, "conversation or draft not found"));
        }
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
        if reconciliation.is_none() && approval.is_none() && !expected.is_personal() {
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
                if reconciliation.is_some() {
                    PrimaryWriteOperation::DraftReconcile
                } else {
                    PrimaryWriteOperation::MessagesPrepare
                },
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
        let payload: Value = if approval.is_some() && raw_body.is_empty() {
            json!({})
        } else {
            serde_json::from_slice(&raw_body).map_err(|_| refusal(400, "invalid JSON"))?
        };
        let fields = payload
            .as_object()
            .ok_or_else(|| refusal(400, "JSON object required"))?;
        let reconcile_args = if let Some(id) = reconciliation.as_ref() {
            let mut fields = fields.clone();
            if fields.contains_key("draft_id") {
                return Err(refusal(400, "draft id is selected by path"));
            }
            fields.insert("draft_id".into(), json!(id));
            Some(
                crate::primary_approved_replay::normalize_reconcile_args(&Value::Object(fields))
                    .map_err(|_| refusal(400, "exact_confirmation_required"))?,
            )
        } else {
            None
        };
        let prepare_args = if reconciliation.is_some() {
            None
        } else if approval.is_some() {
            if !fields.is_empty() {
                return Err(refusal(400, "approval uses existing draft"));
            }
            None
        } else {
            if fields.keys().any(|key| {
                !matches!(
                    key.as_str(),
                    "body" | "request_id" | "upload_id" | "source_message_id"
                )
            }) || fields.get("upload_id").is_some_and(|v| {
                !v.is_null() && v.as_str() != Some("") && v.as_bool() != Some(false)
            }) {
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
            Some(
                json!({"conversation_id":immediate.as_ref().ok_or_else(unavailable)?,"text":text,"request_id":request_id}),
            )
        };
        let tx = writer
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| unavailable())?;
        let now = clock();
        if !now.is_finite() || now < started {
            return Err(unavailable());
        }
        same_writer_personal_send_credential(&tx, policy, headers, path, now, &expected)?;
        send(&tx)?;
        stage_owner_expiry(&tx, &AdmittedDraftExpiry { owner: &owner }, &owner, now)
            .map_err(|_| unavailable())?;
        let existing = match approval.as_ref().or(reconciliation.as_ref()) {
            Some(id) => Some(
                read_existing(&tx, &owner, id)
                    .map_err(|_| unavailable())?
                    .ok_or_else(|| refusal(404, "draft not found"))?,
            ),
            None => None,
        };
        let id = existing
            .as_ref()
            .map(|d| d.conversation.as_str())
            .or(immediate.as_deref())
            .ok_or_else(unavailable)?;
        let chat = lookup_conversation_identity(&tx, &owner, id)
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
        if let Some(args) = reconcile_args.as_ref() {
            let request = crate::primary_approved_replay::parse_approved_replay(args)
                .map_err(|_| refusal(400, "exact_confirmation_required"))?;
            let plan = DirectReconcile::stage(&tx, &owner, &request, policy, &chat.source)
                .map_err(|error| match error {
                    PrepareTextError::RequestConflict => refusal(409, "draft_snapshot_conflict"),
                    _ => unavailable(),
                })?;
            same_writer_personal_send_credential(&tx, policy, headers, path, clock(), &expected)?;
            send(&tx)?;
            tx.commit().map_err(|_| unavailable())?;
            if read_personal_send_credential(store, policy, headers, path, clock())
                .ok()
                .as_ref()
                != Some(&expected)
                || send(&store.connection).is_err()
            {
                return Err(unavailable());
            }
            let result = if let Some(value) = plan.approved() {
                value
            } else {
                let receipt = plan.observe_original(policy).map_err(|_| unavailable())?;
                let now = clock();
                if !now.is_finite() {
                    return Err(unavailable());
                }
                let tx = writer
                    .transaction_with_behavior(TransactionBehavior::Immediate)
                    .map_err(|_| unavailable())?;
                same_writer_personal_send_credential(&tx, policy, headers, path, now, &expected)?;
                send(&tx)?;
                let result = plan
                    .finish(&tx, &owner, &request, policy, receipt.as_deref(), now)
                    .map_err(|_| unavailable())?;
                same_writer_personal_send_credential(
                    &tx,
                    policy,
                    headers,
                    path,
                    clock(),
                    &expected,
                )?;
                send(&tx)?;
                tx.commit().map_err(|_| unavailable())?;
                result
            };
            let observed = read_existing(&store.connection, &owner, request.draft_id)
                .map_err(|_| unavailable())?
                .ok_or_else(unavailable)?;
            if observed.body != request.body
                || observed.conversation != request.chat
                || result["status"] != observed.status
                || (result["resolution"] == "delivered"
                    && result["receipt"].as_str() != observed.receipt.as_deref())
                || read_personal_send_credential(store, policy, headers, path, clock())
                    .ok()
                    .as_ref()
                    != Some(&expected)
            {
                return Err(unavailable());
            }
            return Ok(NativeReadReply {
                status: 200,
                body: result,
            });
        }
        let draft = if let Some(draft) = existing {
            if !crate::primary_draft_status::read_upload_ids(&tx, &owner, &draft)
                .map_err(|_| unavailable())?
                .is_empty()
            {
                return Err(refusal(409, "file_upload_not_supported"));
            }
            json!({"draft_id":draft.id,"body":draft.body,"conversation_id":draft.conversation,"expected_attachments":[]})
        } else {
            let args = prepare_args.as_ref().ok_or_else(unavailable)?;
            let request = parse_known_text_prepare(args)
                .map_err(|_| refusal(400, "invalid_prepare_request"))?;
            apply_admitted_prepare(&tx, &owner, &request, now).map_err(|error| match error {
                PrepareTextError::RequestConflict | PrepareTextError::MediaConflict => {
                    refusal(400, "Этот запрос уже относится к другому сообщению")
                }
                PrepareTextError::InFlight => uncertain(),
                _ => unavailable(),
            })?
        };
        let draft_id = draft["draft_id"].as_str().ok_or_else(unavailable)?;
        let body = draft["body"].as_str().ok_or_else(unavailable)?;
        if draft["conversation_id"] != chat.id || draft["expected_attachments"] != json!([]) {
            return Err(unavailable());
        }
        // Both existing direct explicit send actions use the retained
        // draft snapshot, not invented claim state or MCP confirmation.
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
            status: if approval.is_some() { 202 } else { 200 },
            body: if approval.is_some() {
                json!({"id":draft_id,"status":"approved"})
            } else {
                json!({"id":draft_id,"status":"approved","receipt":receipt})
            },
        })
    };
    run().unwrap_or_else(|r| r)
}
