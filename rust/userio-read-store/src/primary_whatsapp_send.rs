//! Actual existing registered local WhatsApp draft send. No fallback send,
//! caller endpoint, fake receipt or recovery retry. Claim and original pin
//! commit before the single provider effect; exact journal readback only
//! permits a fenced durable approved receipt.
use crate::{
    auth_startup_config::{SelectedAuthStartup, SelectedWhatsappBridge},
    configured_owner_principal::VerifiedConfiguredOwner,
    conversation_identity::lookup_conversation_identity,
    draft_prepare_store::{ensure_plain_readback, read_existing, PrepareTextError},
    draft_whatsapp_connector_pin::pin_whatsapp_connector_attempt_in_transaction,
    primary_approved_replay::{parse_approved_replay, ApprovedReplayRequest},
    primary_draft_status::read_upload_ids,
    primary_original_send_state::{
        commit_receipt, exact_claim, render_receipt, stage_fresh_claim, OriginalClaim as Claim,
    },
    primary_write_transaction::{
        execute_configured_write, execute_stored_write, PrimaryWriteOperation,
    },
    private_stored_token::VerifiedStoredToken,
    AdmittedOwner, ReadStore,
};
use rusqlite::{params, Connection, OptionalExtension, Transaction};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

enum SendPlan {
    Replay(Value),
    Claim(Claim),
}

fn body_digest(body: &str) -> String {
    format!("{:x}", Sha256::digest(body.as_bytes()))
}
fn valid_scope(s: &str) -> bool {
    !s.is_empty() && s.encode_utf16().count() < 512
}

fn selected_chat(
    tx: &Connection,
    owner: &AdmittedOwner<'_>,
    request: &ApprovedReplayRequest<'_>,
    bridge: &SelectedWhatsappBridge<'_>,
) -> Result<(String, String, String), PrepareTextError> {
    let chat = lookup_conversation_identity(tx, owner, request.chat)?
        .ok_or(PrepareTextError::BindingChanged)?;
    if chat.id != request.chat
        || chat.source != "whatsapp"
        || !bridge.accepts(owner.user_id(), &chat.account_ref)
        || !valid_scope(&chat.account_ref)
        || !valid_scope(&chat.peer_id)
        || !valid_scope(owner.user_id())
        || chat.peer_id.trim() != chat.peer_id
    {
        return Err(PrepareTextError::Unsupported);
    }
    let route:Option<String>=tx.query_row("SELECT route_id FROM main.conversations WHERE user_id=?1 AND id=?2 AND source='whatsapp' AND account_ref=?3 AND peer_id=?4",params![owner.user_id(),chat.id,chat.account_ref,chat.peer_id],|r|r.get(0)).optional()?;
    let route = route
        .filter(|r| !r.is_empty())
        .ok_or(PrepareTextError::BindingChanged)?;
    let allowed:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM main.channel_routes WHERE user_id=?1 AND source='whatsapp' AND route_id=?2)",params![owner.user_id(),route],|r|r.get(0))?;
    let reply:Option<(i64,i64,String,String)>=tx.query_row("SELECT enabled,can_reply,provider,credential_ref FROM main.provider_accounts WHERE user_id=?1 AND id=?2",params![owner.user_id(),chat.account_ref],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).optional()?;
    if !allowed
        || !reply.is_some_and(|(enabled, can_reply, provider, reference)| {
            enabled != 0
                && can_reply != 0
                && provider == "whatsapp"
                && reference.starts_with("whatsapp-qr:")
        })
    {
        return Err(PrepareTextError::AccountUnavailable);
    }
    Ok((chat.account_ref, chat.peer_id, route))
}

fn pin_matches(
    raw: &str,
    draft: &str,
    generation: i64,
    account: &str,
    peer: &str,
    body: &str,
) -> bool {
    serde_json::from_str::<Value>(raw).ok().is_some_and(|value|value["whatsapp_connector_claim"]==json!({
        "version":1,"attempt_id":format!("{draft}:{generation}"),"account_ref":account,"peer_id":peer,"body_sha256":body_digest(body),"generation":generation}))
}

fn result(
    draft: &str,
    chat: &str,
    body: &str,
    receipt: &str,
    replay: bool,
) -> Result<Value, PrepareTextError> {
    render_receipt(
        draft,
        chat,
        body,
        receipt,
        "whatsapp",
        "Sent through the WhatsApp bridge.",
        replay,
    )
}

fn claim_draft(
    tx: &Transaction<'_>,
    owner: &AdmittedOwner<'_>,
    request: &ApprovedReplayRequest<'_>,
    bridge: &SelectedWhatsappBridge<'_>,
    now: f64,
) -> Result<SendPlan, PrepareTextError> {
    if !now.is_finite() || !(now + 5.).is_finite() || request.body.trim().is_empty() {
        return Err(PrepareTextError::InvalidRequest);
    }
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
    // A task-mandate-owned draft stays on its original fenced operation.
    let task_table: bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM main.sqlite_schema WHERE type='table' AND name='task_mandate_draft_claims')",[],|r|r.get(0))?;
    if task_table && tx.query_row("SELECT EXISTS(SELECT 1 FROM main.task_mandate_draft_claims WHERE user_id=?1 AND draft_id=?2)",params![owner.user_id(),request.draft_id],|r|r.get::<_,bool>(0))? {
        return Err(PrepareTextError::Unsupported);
    }

    let (state,generation,evidence,approved_at,sending_at,schedule):(String,i64,String,Option<f64>,Option<f64>,Option<String>)=tx.query_row(
        "SELECT delivery_state,delivery_attempt_generation,delivery_evidence_json,approved_at,sending_at,schedule_date FROM main.drafts WHERE user_id=?1 AND id=?2",
        params![owner.user_id(),request.draft_id],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?,r.get(5)?)))?;
    if draft.status == "approved" {
        let receipt = draft
            .receipt
            .as_deref()
            .filter(|r| valid_receipt(r))
            .ok_or(PrepareTextError::Changed)?;
        if state != "delivered"
            || generation < 1
            || approved_at.is_none_or(|v| !v.is_finite())
            || sending_at.is_some()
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
        return Ok(SendPlan::Replay(result(
            request.draft_id,
            request.chat,
            request.body,
            receipt,
            true,
        )?));
    }
    // Only the actual fresh proposed attempt. Prior/unknown claims never
    // invoke the bridge. No retry or release based on a network error.
    if draft.status != "proposed"
        || !state.is_empty()
        || generation != 0
        || approved_at.is_some()
        || sending_at.is_some()
        || schedule.is_some()
        || draft.receipt.as_deref().is_some_and(|v| !v.is_empty())
        || serde_json::from_str::<Value>(&evidence).ok() != Some(json!({}))
    {
        return Err(PrepareTextError::Unsupported);
    }
    let next = 1;
    if !valid_scope(&format!("{}:{next}", request.draft_id)) {
        return Err(PrepareTextError::InvalidRequest);
    }
    stage_fresh_claim(
        tx,
        owner.user_id(),
        request.draft_id,
        request.chat,
        request.body,
        now,
    )?;
    pin_whatsapp_connector_attempt_in_transaction(
        tx,
        owner,
        request.draft_id,
        &account,
        &peer,
        next,
        request.body,
    )
    .map_err(|_| PrepareTextError::Changed)?;
    let evidence: String = tx.query_row(
        "SELECT delivery_evidence_json FROM main.drafts WHERE user_id=?1 AND id=?2",
        params![owner.user_id(), request.draft_id],
        |r| r.get(0),
    )?;
    let claim = Claim {
        source: "whatsapp".to_owned(),
        owner: owner.user_id().to_owned(),
        draft: request.draft_id.to_owned(),
        chat: request.chat.to_owned(),
        body: request.body.to_owned(),
        account,
        peer,
        route,
        generation: next,
        evidence,
    };
    if !exact_claim(tx, &claim)?
        || !pin_matches(
            &claim.evidence,
            &claim.draft,
            next,
            &claim.account,
            &claim.peer,
            &claim.body,
        )
    {
        return Err(PrepareTextError::Changed);
    }
    Ok(SendPlan::Claim(claim))
}

fn valid_receipt(s: &str) -> bool {
    (8..=128).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

fn verified_journal_receipt(state: &Value, c: &Claim) -> Option<String> {
    let digest = body_digest(&c.body);
    let response = userio_core::command::execute_pure(
        &json!({"version":1,"request_id":"wa-original","operation":"whatsapp.validate_original_readback","input":{
        "state":state["state"],"expected_body_sha256":digest,"observed_body_sha256":state["body_sha256"],
        "reply_absent":state["reply_id"]=="","message_id":state["message_id"]}}),
    );
    let receipt = response["result"]["message_id"].as_str()?;
    (response["ok"] == true
        && state["message_id"].as_str() == Some(receipt)
        && valid_receipt(receipt))
    .then(|| receipt.to_owned())
}

fn unknown(connection: &mut Connection, c: &Claim) -> Value {
    crate::primary_original_send_state::unknown(connection, c, "native_whatsapp_original_unknown")
}

fn selected_still_sendable(db: &Connection, c: &Claim) -> Result<bool, PrepareTextError> {
    crate::owner_read_router::validate_preference_schema(db)
        .map_err(|_| PrepareTextError::Changed)?;
    let gate: Option<String> = db
        .query_row(
            include_str!("owner_send_preference_value.sql"),
            [&c.owner],
            |r| r.get(0),
        )
        .optional()?;
    if !crate::owner_read_router::project_capability_status(gate.as_deref()) {
        return Ok(false);
    }
    Ok(db.query_row("SELECT EXISTS(SELECT 1 FROM main.provider_accounts WHERE user_id=?1 AND id=?2 AND provider='whatsapp' AND enabled!=0 AND can_reply!=0 AND substr(credential_ref,1,12)='whatsapp-qr:')
      AND EXISTS(SELECT 1 FROM main.channel_routes WHERE user_id=?1 AND source='whatsapp' AND route_id=?3)",
      params![c.owner,c.account,c.route],|r|r.get(0))?)
}

fn run_claimed(
    connection: &mut Connection,
    bridge: &SelectedWhatsappBridge<'_>,
    plan: SendPlan,
    clock: &mut impl FnMut() -> f64,
) -> Result<Value, PrepareTextError> {
    let c = match plan {
        SendPlan::Replay(value) => return Ok(value),
        SendPlan::Claim(c) => c,
    };
    if !exact_claim(connection, &c)? || !selected_still_sendable(connection, &c)? {
        return Ok(unknown(connection, &c));
    }
    let attempt = c.attempt();
    let scope = [
        c.peer.as_str(),
        c.owner.as_str(),
        c.account.as_str(),
        attempt.as_str(),
    ];
    // Exactly one send. Both positive direct receipt and independent original
    // attempt readback are correlated to this already committed pin.
    let direct = bridge.send_once(scope, &c.body).ok();
    let journal = bridge
        .read_original(scope)
        .ok()
        .flatten()
        .and_then(|state| verified_journal_receipt(&state, &c));
    let Some(receipt) = journal.filter(|r| direct.as_ref().is_none_or(|d| d == r)) else {
        return Ok(unknown(connection, &c));
    };
    let response = match result(&c.draft, &c.chat, &c.body, &receipt, false) {
        Ok(value) => value,
        Err(_) => return Ok(unknown(connection, &c)),
    };
    match commit_receipt(connection, &c, &receipt, clock(), response) {
        Ok(value) => Ok(value),
        Err(_) => Ok(unknown(connection, &c)),
    }
}

/// Actual direct personal HTTP caller shares the exact selected claim and
/// original attempt engine. No new provider route or caller-selected endpoint.
pub(crate) struct DirectWhatsappPlan(SendPlan);
pub(crate) fn stage_direct_whatsapp_claim(tx:&Transaction<'_>,owner:&AdmittedOwner<'_>,request:&ApprovedReplayRequest<'_>,policy:&SelectedAuthStartup,now:f64)->Result<DirectWhatsappPlan,PrepareTextError>{
    let bridge=policy.selected_whatsapp_bridge().ok_or(PrepareTextError::Unsupported)?;
    claim_draft(tx,owner,request,&bridge,now).map(DirectWhatsappPlan)
}
pub(crate) fn run_direct_whatsapp_claim(connection:&mut Connection,policy:&SelectedAuthStartup,plan:DirectWhatsappPlan,clock:&mut impl FnMut()->f64)->Result<Value,PrepareTextError>{
    let bridge=policy.selected_whatsapp_bridge().ok_or(PrepareTextError::Unsupported)?;
    run_claimed(connection,&bridge,plan.0,clock)
}
pub(crate) fn apply_primary_stored_whatsapp_send(
    connection: &mut Connection,
    policy: &SelectedAuthStartup,
    bearer: &str,
    read_outer: &VerifiedStoredToken<'_>,
    read_inner: &VerifiedStoredToken<'_>,
    args: &Value,
    mut clock: impl FnMut() -> f64,
) -> Result<Value, PrepareTextError> {
    let bridge = policy
        .selected_whatsapp_bridge()
        .ok_or(PrepareTextError::Unsupported)?;
    let request = parse_approved_replay(args)?;
    let plan = execute_stored_write(
        connection,
        bearer,
        read_outer,
        read_inner,
        PrimaryWriteOperation::MessagesApprovedReplay,
        &mut clock,
        |tx, owner, now| claim_draft(tx, owner, &request, &bridge, now),
    )?;
    run_claimed(connection, &bridge, plan, &mut clock)
}

pub(crate) fn apply_primary_configured_whatsapp_send(
    connection: &mut Connection,
    policy: &SelectedAuthStartup,
    authorization: &str,
    read_store: &ReadStore,
    read_outer: &VerifiedConfiguredOwner<'_>,
    read_inner: &VerifiedConfiguredOwner<'_>,
    args: &Value,
    mut clock: impl FnMut() -> f64,
) -> Result<Value, PrepareTextError> {
    let bridge = policy
        .selected_whatsapp_bridge()
        .ok_or(PrepareTextError::Unsupported)?;
    let request = parse_approved_replay(args)?;
    let plan = execute_configured_write(
        connection,
        policy,
        authorization,
        read_store,
        read_outer,
        read_inner,
        PrimaryWriteOperation::MessagesApprovedReplay,
        &mut clock,
        |tx, owner, now| claim_draft(tx, owner, &request, &bridge, now),
    )?;
    run_claimed(connection, &bridge, plan, &mut clock)
}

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
    pub(crate) fn stage(tx:&Transaction<'_>,owner:&AdmittedOwner<'_>,request:&ApprovedReplayRequest<'_>,policy:&SelectedAuthStartup)->Result<Self,PrepareTextError>{
        let selected=policy.selected_whatsapp_bridge().ok_or(PrepareTextError::Unsupported)?;
        reconcile_plan(tx,owner,request,&selected).map(Self)
    }
    pub(crate) fn approved(&self)->Option<Value>{
        match &self.0 {crate::primary_original_send_state::ReconcilePlan::Approved(value)=>Some(value.clone()),_=>None}
    }
    pub(crate) fn observe_original(&self,policy:&SelectedAuthStartup)->Result<Option<String>,PrepareTextError>{
        let selected=policy.selected_whatsapp_bridge().ok_or(PrepareTextError::Unsupported)?;
        match &self.0 {crate::primary_original_send_state::ReconcilePlan::Pending(claim)=>Ok(get_reconcile(&selected,claim)),_=>Err(PrepareTextError::Changed)}
    }
    pub(crate) fn finish(self,tx:&Transaction<'_>,owner:&AdmittedOwner<'_>,request:&ApprovedReplayRequest<'_>,policy:&SelectedAuthStartup,receipt:Option<&str>,now:f64)->Result<Value,PrepareTextError>{
        let selected=policy.selected_whatsapp_bridge().ok_or(PrepareTextError::Unsupported)?;
        match self.0 {crate::primary_original_send_state::ReconcilePlan::Pending(claim)=>finish_reconcile(tx,owner,request,&selected,&claim,receipt,now),_=>Err(PrepareTextError::Changed)}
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

#[cfg(test)]
#[path = "primary_whatsapp_send_tests.rs"]
mod tests;
