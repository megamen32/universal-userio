//! Read original WhatsApp delivery evidence and commit exact fenced reconciliation.
use super::{pin_matches, selected_chat, valid_receipt, verified_journal_receipt};
use crate::{
    auth_startup_config::{SelectedAuthStartup, SelectedWhatsappBridge},
    configured_owner_principal::VerifiedConfiguredOwner,
    draft_prepare_store::{ensure_plain_readback, read_existing, PrepareTextError},
    primary_approved_replay::{parse_approved_replay, ApprovedReplayRequest},
    primary_draft_status::read_upload_ids,
    primary_original_send_state::OriginalClaim as Claim,
    primary_write_transaction::{
        execute_configured_write, execute_stored_write, PrimaryWriteOperation,
    },
    private_stored_token::VerifiedStoredToken,
    AdmittedOwner, ReadStore,
};
use rusqlite::{params, Connection, Transaction};
use serde_json::Value;

fn reconcile_plan(
    tx: &Transaction<'_>,
    owner: &AdmittedOwner<'_>,
    request: &ApprovedReplayRequest<'_>,
    bridge: &SelectedWhatsappBridge<'_>,
) -> Result<crate::primary_original_send_state::ReconcilePlan, PrepareTextError> {
    use crate::primary_original_send_state::{ReconcileClaim, ReconcilePlan};
    let draft = read_existing(tx, owner, request.draft_id)?.ok_or(PrepareTextError::Changed)?;
    if draft.owner != owner.user_id()
        || draft.id != request.draft_id
        || draft.conversation != request.chat
        || draft.body != request.body
    {
        return Err(PrepareTextError::RequestConflict);
    }
    let (account, peer, route) = selected_chat(tx, owner, request, bridge)?;
    if !read_upload_ids(tx, owner, &draft)?.is_empty() {
        return Err(PrepareTextError::Unsupported);
    }
    ensure_plain_readback(tx, owner, request.draft_id)?;
    let task:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM main.sqlite_schema WHERE type='table' AND name='task_mandate_draft_claims')",[],|r|r.get(0))?;
    if task && tx.query_row("SELECT EXISTS(SELECT 1 FROM main.task_mandate_draft_claims WHERE user_id=?1 AND draft_id=?2)",params![owner.user_id(),request.draft_id],|r|r.get::<_,bool>(0))?{return Err(PrepareTextError::Unsupported);}
    let (state,generation,evidence,approved,sending,schedule):(String,i64,String,Option<f64>,Option<f64>,Option<String>)=tx.query_row(
        "SELECT delivery_state,delivery_attempt_generation,delivery_evidence_json,approved_at,sending_at,schedule_date FROM main.drafts WHERE user_id=?1 AND id=?2",
        params![owner.user_id(),request.draft_id],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?,r.get(5)?)))?;
    if generation < 1
        || schedule.is_some()
        || !pin_matches(
            &evidence,
            request.draft_id,
            generation,
            &account,
            &peer,
            request.body,
        )
    {
        return Err(PrepareTextError::Changed);
    }
    let c = Claim {
        source: "whatsapp".into(),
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
        return Ok(ReconcilePlan::Approved(
            crate::primary_original_send_state::reconciled_response(
                &c,
                receipt,
                "exact_native_provider_receipt",
                true,
            ),
        ));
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
    Ok(ReconcilePlan::Pending(ReconcileClaim {
        original: c,
        status: draft.status,
        state,
    }))
}
fn get_reconcile(
    bridge: &SelectedWhatsappBridge<'_>,
    c: &crate::primary_original_send_state::ReconcileClaim,
) -> Option<String> {
    let d = &c.original;
    let attempt = d.attempt();
    bridge
        .read_original([
            d.peer.as_str(),
            d.owner.as_str(),
            d.account.as_str(),
            attempt.as_str(),
        ])
        .ok()
        .flatten()
        .and_then(|state| verified_journal_receipt(&state, d))
}
fn finish_reconcile(
    tx: &Transaction<'_>,
    owner: &AdmittedOwner<'_>,
    request: &ApprovedReplayRequest<'_>,
    bridge: &SelectedWhatsappBridge<'_>,
    before: &crate::primary_original_send_state::ReconcileClaim,
    receipt: Option<&str>,
    now: f64,
) -> Result<Value, PrepareTextError> {
    use crate::primary_original_send_state::{persist_reconcile, ReconcilePlan};
    match reconcile_plan(tx, owner, request, bridge)? {
        ReconcilePlan::Pending(ref actual) if actual == before => persist_reconcile(
            tx,
            actual,
            receipt,
            now,
            if receipt.is_some() {
                "exact_native_provider_receipt"
            } else {
                "provider_readback_no_exact_match"
            },
            true,
        ),
        ReconcilePlan::Approved(value) if receipt.is_some_and(|r| value["receipt"] == r) => {
            Ok(value)
        }
        _ => Err(PrepareTextError::Changed),
    }
}
/// Exact retained original read plan for the direct HTTP counterpart.
pub(crate) struct DirectWhatsappReconcile(crate::primary_original_send_state::ReconcilePlan);
impl DirectWhatsappReconcile {
    pub(crate) fn stage(
        tx: &Transaction<'_>,
        owner: &AdmittedOwner<'_>,
        request: &ApprovedReplayRequest<'_>,
        policy: &SelectedAuthStartup,
    ) -> Result<Self, PrepareTextError> {
        let selected = policy
            .selected_whatsapp_bridge()
            .ok_or(PrepareTextError::Unsupported)?;
        reconcile_plan(tx, owner, request, &selected).map(Self)
    }
    pub(crate) fn approved(&self) -> Option<Value> {
        match &self.0 {
            crate::primary_original_send_state::ReconcilePlan::Approved(value) => {
                Some(value.clone())
            }
            _ => None,
        }
    }
    pub(crate) fn observe_original(
        &self,
        policy: &SelectedAuthStartup,
    ) -> Result<Option<String>, PrepareTextError> {
        let selected = policy
            .selected_whatsapp_bridge()
            .ok_or(PrepareTextError::Unsupported)?;
        match &self.0 {
            crate::primary_original_send_state::ReconcilePlan::Pending(claim) => {
                Ok(get_reconcile(&selected, claim))
            }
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
            .selected_whatsapp_bridge()
            .ok_or(PrepareTextError::Unsupported)?;
        match self.0 {
            crate::primary_original_send_state::ReconcilePlan::Pending(claim) => {
                finish_reconcile(tx, owner, request, &selected, &claim, receipt, now)
            }
            _ => Err(PrepareTextError::Changed),
        }
    }
}
pub(crate) fn apply_primary_stored_whatsapp_reconcile(
    connection: &mut Connection,
    policy: &SelectedAuthStartup,
    bearer: &str,
    outer: &VerifiedStoredToken<'_>,
    inner: &VerifiedStoredToken<'_>,
    args: &Value,
    mut clock: impl FnMut() -> f64,
) -> Result<Value, PrepareTextError> {
    use crate::primary_approved_replay::normalize_reconcile_args;
    use crate::primary_original_send_state::ReconcilePlan;
    let bridge = policy
        .selected_whatsapp_bridge()
        .ok_or(PrepareTextError::Unsupported)?;
    let args = normalize_reconcile_args(args)?;
    let request = parse_approved_replay(&args)?;
    let before = execute_stored_write(
        connection,
        bearer,
        outer,
        inner,
        PrimaryWriteOperation::DraftReconcile,
        &mut clock,
        |tx, owner, _| reconcile_plan(tx, owner, &request, &bridge),
    )?;
    let c = match before {
        ReconcilePlan::Approved(value) => return Ok(value),
        ReconcilePlan::Pending(c) => c,
    };
    let receipt = get_reconcile(&bridge, &c);
    execute_stored_write(
        connection,
        bearer,
        outer,
        inner,
        PrimaryWriteOperation::DraftReconcile,
        &mut clock,
        |tx, owner, now| {
            finish_reconcile(tx, owner, &request, &bridge, &c, receipt.as_deref(), now)
        },
    )
}
pub(crate) fn apply_primary_configured_whatsapp_reconcile(
    connection: &mut Connection,
    policy: &SelectedAuthStartup,
    authorization: &str,
    store: &ReadStore,
    outer: &VerifiedConfiguredOwner<'_>,
    inner: &VerifiedConfiguredOwner<'_>,
    args: &Value,
    mut clock: impl FnMut() -> f64,
) -> Result<Value, PrepareTextError> {
    use crate::primary_approved_replay::normalize_reconcile_args;
    use crate::primary_original_send_state::ReconcilePlan;
    let bridge = policy
        .selected_whatsapp_bridge()
        .ok_or(PrepareTextError::Unsupported)?;
    let args = normalize_reconcile_args(args)?;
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
        |tx, owner, _| reconcile_plan(tx, owner, &request, &bridge),
    )?;
    let c = match before {
        ReconcilePlan::Approved(value) => return Ok(value),
        ReconcilePlan::Pending(c) => c,
    };
    let receipt = get_reconcile(&bridge, &c);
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
            finish_reconcile(tx, owner, &request, &bridge, &c, receipt.as_deref(), now)
        },
    )
}
