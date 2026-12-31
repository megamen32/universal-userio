//! Original SMS receipt readback and reconciliation for an already-approved
//! exact draft. This path never initiates a replacement SMS send.
use super::{digest, python_space, selected_chat, valid_receipt};
use crate::{
    auth_startup_config::{SelectedAuthStartup, SelectedSmsGateway},
    configured_owner_principal::VerifiedConfiguredOwner,
    draft_prepare_store::{ensure_plain_readback, read_existing, PrepareTextError},
    primary_approved_replay::{parse_approved_replay, ApprovedReplayRequest},
    primary_draft_status::read_upload_ids,
    primary_original_send_state::OriginalClaim,
    primary_write_transaction::{
        execute_configured_write, execute_stored_write, PrimaryWriteOperation,
    },
    private_stored_token::VerifiedStoredToken,
    AdmittedOwner, ReadStore,
};
use rusqlite::{params, Connection, Transaction};
use serde_json::{json, Value};

#[derive(Debug, PartialEq, Eq)]
struct SmsReconcileClaim {
    base: crate::primary_original_send_state::ReconcileClaim,
    device: String,
}
enum SmsReconcilePlan {
    Approved(Value),
    Pending(SmsReconcileClaim),
}
fn reconcile_plan(
    tx: &Transaction<'_>,
    owner: &AdmittedOwner<'_>,
    request: &ApprovedReplayRequest<'_>,
    gateway: &SelectedSmsGateway<'_>,
) -> Result<SmsReconcilePlan, PrepareTextError> {
    use crate::primary_original_send_state::{reconciled_response, ReconcileClaim};
    let draft = read_existing(tx, owner, request.draft_id)?.ok_or(PrepareTextError::Changed)?;
    if draft.owner != owner.user_id()
        || draft.id != request.draft_id
        || draft.conversation != request.chat
        || draft.body != request.body
    {
        return Err(PrepareTextError::RequestConflict);
    }
    let (account, peer, route, device) = selected_chat(tx, owner, request, gateway)?;
    if !read_upload_ids(tx, owner, &draft)?.is_empty() {
        return Err(PrepareTextError::Unsupported);
    }
    ensure_plain_readback(tx, owner, request.draft_id)?;
    let task:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM main.sqlite_schema WHERE type='table' AND name='task_mandate_draft_claims')",[],|r|r.get(0))?;
    if task && tx.query_row("SELECT EXISTS(SELECT 1 FROM main.task_mandate_draft_claims WHERE user_id=?1 AND draft_id=?2)",params![owner.user_id(),request.draft_id],|r|r.get::<_,bool>(0))?{return Err(PrepareTextError::Unsupported);}
    let (state,generation,evidence,approved,sending,schedule):(String,i64,String,Option<f64>,Option<f64>,Option<String>)=tx.query_row(
        "SELECT delivery_state,delivery_attempt_generation,delivery_evidence_json,approved_at,sending_at,schedule_date FROM main.drafts WHERE user_id=?1 AND id=?2",
        params![owner.user_id(),request.draft_id],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?,r.get(5)?)))?;
    // The existing native SMS claim uses generation one and stable draft ID
    // as original gateway key, not another attempt ID. After a successful
    // checked reconciliation only the exact attempt/channel audit remains.
    let parsed = serde_json::from_str::<Value>(&evidence).map_err(|_| PrepareTextError::Changed)?;
    if generation != 1
        || schedule.is_some()
        || (parsed != json!({}) && parsed != json!({"attempt_id":request.draft_id,"channel":"sms"}))
    {
        return Err(PrepareTextError::Changed);
    }
    let c = OriginalClaim {
        source: "sms".into(),
        owner: owner.user_id().into(),
        draft: request.draft_id.into(),
        chat: request.chat.into(),
        body: request.body.into(),
        account,
        peer,
        route,
        generation,
        evidence,
    };
    if draft.status == "approved"
        && state == "delivered"
        && approved.is_some_and(f64::is_finite)
        && sending.is_none()
    {
        let receipt = draft
            .receipt
            .as_deref()
            .filter(|r| valid_receipt(r))
            .ok_or(PrepareTextError::Changed)?;
        return Ok(SmsReconcilePlan::Approved(reconciled_response(
            &c,
            receipt,
            "android_sms_sent_callback",
            false,
        )));
    }
    if !matches!(
        (draft.status.as_str(), state.as_str()),
        ("sending", "claimed") | ("delivery_unknown", "unknown")
    ) || approved.is_some()
        || sending.is_none_or(|v| !v.is_finite())
        || draft.receipt.as_deref().is_some_and(|s| !s.is_empty())
    {
        return Err(PrepareTextError::Changed);
    }
    Ok(SmsReconcilePlan::Pending(SmsReconcileClaim {
        base: ReconcileClaim {
            original: c,
            status: draft.status,
            state,
        },
        device,
    }))
}
fn get_reconcile(gateway: &SelectedSmsGateway<'_>, claim: &SmsReconcileClaim) -> Option<String> {
    let d = &claim.base.original;
    gateway
        .read_original(
            &d.owner,
            &d.account,
            &digest(&d.peer),
            &digest(d.body.trim_matches(python_space)),
            &d.draft,
            &claim.device,
        )
        .ok()
        .flatten()
        .and_then(|v| {
            if v["status"] != "sent"
                || !matches!(
                    v["evidence"].as_str(),
                    Some("android_sms_sent_callback" | "termux_sms_sent")
                )
                || v["device_id"].as_str() != Some(claim.device.as_str())
            {
                return None;
            }
            v["id"]
                .as_str()
                .filter(|r| valid_receipt(r))
                .map(str::to_owned)
        })
}
fn finish_reconcile(
    tx: &Transaction<'_>,
    owner: &AdmittedOwner<'_>,
    request: &ApprovedReplayRequest<'_>,
    gateway: &SelectedSmsGateway<'_>,
    before: &SmsReconcileClaim,
    receipt: Option<&str>,
    now: f64,
) -> Result<Value, PrepareTextError> {
    match reconcile_plan(tx, owner, request, gateway)? {
        SmsReconcilePlan::Pending(ref actual) if actual == before => {
            crate::primary_original_send_state::persist_reconcile(
                tx,
                &actual.base,
                receipt,
                now,
                if receipt.is_some() {
                    "android_sms_sent_callback"
                } else {
                    "provider_readback_no_exact_match"
                },
                false,
            )
        }
        SmsReconcilePlan::Approved(value) if receipt.is_some_and(|r| value["receipt"] == r) => {
            Ok(value)
        }
        _ => Err(PrepareTextError::Changed),
    }
}
/// Exact retained original read plan for the direct HTTP counterpart.
pub(crate) struct DirectSmsReconcile(SmsReconcilePlan);
impl DirectSmsReconcile {
    pub(crate) fn stage(
        tx: &Transaction<'_>,
        owner: &AdmittedOwner<'_>,
        request: &ApprovedReplayRequest<'_>,
        policy: &SelectedAuthStartup,
    ) -> Result<Self, PrepareTextError> {
        let selected = policy
            .selected_sms_gateway()
            .ok_or(PrepareTextError::Unsupported)?;
        reconcile_plan(tx, owner, request, &selected).map(Self)
    }
    pub(crate) fn approved(&self) -> Option<Value> {
        match &self.0 {
            SmsReconcilePlan::Approved(value) => Some(value.clone()),
            _ => None,
        }
    }
    pub(crate) fn observe_original(
        &self,
        policy: &SelectedAuthStartup,
    ) -> Result<Option<String>, PrepareTextError> {
        let selected = policy
            .selected_sms_gateway()
            .ok_or(PrepareTextError::Unsupported)?;
        match &self.0 {
            SmsReconcilePlan::Pending(claim) => Ok(get_reconcile(&selected, claim)),
            _ => Err(PrepareTextError::Changed),
        }
    }
    pub(crate) fn finish(
        self,
        tx: &Transaction<'_>,
        owner: &AdmittedOwner<'_>,
        request: &ApprovedReplayRequest<'_>,
        policy: &SelectedAuthStartup,
        receipt: Option<&str>,
        now: f64,
    ) -> Result<Value, PrepareTextError> {
        let selected = policy
            .selected_sms_gateway()
            .ok_or(PrepareTextError::Unsupported)?;
        match self.0 {
            SmsReconcilePlan::Pending(claim) => {
                finish_reconcile(tx, owner, request, &selected, &claim, receipt, now)
            }
            _ => Err(PrepareTextError::Changed),
        }
    }
}
pub(crate) fn apply_primary_stored_sms_reconcile(
    connection: &mut Connection,
    policy: &SelectedAuthStartup,
    bearer: &str,
    outer: &VerifiedStoredToken<'_>,
    inner: &VerifiedStoredToken<'_>,
    args: &Value,
    mut clock: impl FnMut() -> f64,
) -> Result<Value, PrepareTextError> {
    let gateway = policy
        .selected_sms_gateway()
        .ok_or(PrepareTextError::Unsupported)?;
    let args = crate::primary_approved_replay::normalize_reconcile_args(args)?;
    let request = parse_approved_replay(&args)?;
    let before = execute_stored_write(
        connection,
        bearer,
        outer,
        inner,
        PrimaryWriteOperation::DraftReconcile,
        &mut clock,
        |tx, owner, _| reconcile_plan(tx, owner, &request, &gateway),
    )?;
    let c = match before {
        SmsReconcilePlan::Approved(value) => return Ok(value),
        SmsReconcilePlan::Pending(c) => c,
    };
    let receipt = get_reconcile(&gateway, &c);
    execute_stored_write(
        connection,
        bearer,
        outer,
        inner,
        PrimaryWriteOperation::DraftReconcile,
        &mut clock,
        |tx, owner, now| {
            finish_reconcile(tx, owner, &request, &gateway, &c, receipt.as_deref(), now)
        },
    )
}
pub(crate) fn apply_primary_configured_sms_reconcile(
    connection: &mut Connection,
    policy: &SelectedAuthStartup,
    authorization: &str,
    store: &ReadStore,
    outer: &VerifiedConfiguredOwner<'_>,
    inner: &VerifiedConfiguredOwner<'_>,
    args: &Value,
    mut clock: impl FnMut() -> f64,
) -> Result<Value, PrepareTextError> {
    let gateway = policy
        .selected_sms_gateway()
        .ok_or(PrepareTextError::Unsupported)?;
    let args = crate::primary_approved_replay::normalize_reconcile_args(args)?;
    let request = parse_approved_replay(&args)?;
    let before = execute_configured_write(
        connection,
        policy,
        authorization,
        store,
        outer,
        inner,
        PrimaryWriteOperation::DraftReconcile,
        &mut clock,
        |tx, owner, _| reconcile_plan(tx, owner, &request, &gateway),
    )?;
    let c = match before {
        SmsReconcilePlan::Approved(value) => return Ok(value),
        SmsReconcilePlan::Pending(c) => c,
    };
    let receipt = get_reconcile(&gateway, &c);
    execute_configured_write(
        connection,
        policy,
        authorization,
        store,
        outer,
        inner,
        PrimaryWriteOperation::DraftReconcile,
        &mut clock,
        |tx, owner, now| {
            finish_reconcile(tx, owner, &request, &gateway, &c, receipt.as_deref(), now)
        },
    )
}
