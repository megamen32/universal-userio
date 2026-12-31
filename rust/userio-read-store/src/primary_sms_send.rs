//! Existing registered local sms-reply approved text operation. Uses the
//! original stable draft ID, selected gateway and exact stored android
//! device. Positive original sent callback readback permits a fenced
//! durable receipt; never repeats an uncertain send or claims carrier delivery.
use crate::{
    auth_startup_config::{SelectedAuthStartup, SelectedSmsGateway},
    configured_owner_principal::VerifiedConfiguredOwner,
    conversation_identity::lookup_conversation_identity,
    draft_prepare_store::{ensure_plain_readback, read_existing, PrepareTextError},
    primary_approved_replay::{parse_approved_replay, ApprovedReplayRequest},
    primary_draft_status::read_upload_ids,
    primary_original_send_state::{
        commit_receipt, exact_claim, render_receipt, stage_fresh_claim, unknown, OriginalClaim,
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

struct SmsClaim {
    original: OriginalClaim,
    device: String,
}
enum SendPlan {
    Replay(Value),
    Claim(SmsClaim),
}
fn digest(value: &str) -> String {
    format!("{:x}", Sha256::digest(value.as_bytes()))
}
fn python_space(c: char) -> bool {
    c.is_whitespace() || ('\u{001c}'..='\u{001f}').contains(&c)
}
fn valid_receipt(s: &str) -> bool {
    s.len() == 36
        && s.bytes().enumerate().all(|(i, b)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                b == b'-'
            } else {
                b.is_ascii_digit() || (b'a'..=b'f').contains(&b)
            }
        })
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
        "sms",
        "Android gateway accepted the SMS; carrier delivery is not guaranteed.",
        replay,
    )
}

fn selected_chat(
    tx: &Connection,
    owner: &AdmittedOwner<'_>,
    request: &ApprovedReplayRequest<'_>,
    gateway: &SelectedSmsGateway<'_>,
) -> Result<(String, String, String, String), PrepareTextError> {
    let chat = lookup_conversation_identity(tx, owner, request.chat)?
        .ok_or(PrepareTextError::BindingChanged)?;
    if chat.id != request.chat
        || chat.source != "sms"
        || !gateway.accepts(owner.user_id(), &chat.account_ref)
        || !chat.account_ref.starts_with("sms:")
        || chat.peer_id.is_empty()
    {
        return Err(PrepareTextError::Unsupported);
    }
    let identity:Option<(String,String)>=tx.query_row("SELECT route_id,sender FROM main.conversations WHERE user_id=?1 AND id=?2 AND source='sms' AND account_ref=?3 AND peer_id=?4",params![owner.user_id(),chat.id,chat.account_ref,chat.peer_id],|r|Ok((r.get(0)?,r.get(1)?))).optional()?;
    let (route, sender) = identity
        .filter(|(r, s)| !r.is_empty() && s == &chat.peer_id)
        .ok_or(PrepareTextError::BindingChanged)?;
    let allowed:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM main.channel_routes WHERE user_id=?1 AND source='sms' AND route_id=?2)",params![owner.user_id(),route],|r|r.get(0))?;
    let account:Option<(i64,i64,i64,String,String)>=tx.query_row("SELECT enabled,can_reply,can_read,provider,credential_ref FROM main.provider_accounts WHERE user_id=?1 AND id=?2",params![owner.user_id(),chat.account_ref],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?))).optional()?;
    let Some((enabled, reply, read, provider, reference)) = account else {
        return Err(PrepareTextError::AccountUnavailable);
    };
    let device = reference
        .strip_prefix("sms-agent:")
        .filter(|v| !v.is_empty() && v.len() <= 1024)
        .ok_or(PrepareTextError::AccountUnavailable)?;
    if !allowed
        || enabled == 0
        || reply == 0
        || read == 0
        || provider != "sms"
        || chat.account_ref != format!("sms:{device}")
        || sender != chat.peer_id
    {
        return Err(PrepareTextError::AccountUnavailable);
    }
    Ok((chat.account_ref, chat.peer_id, route, device.to_owned()))
}

fn claim_draft(
    tx: &Transaction<'_>,
    owner: &AdmittedOwner<'_>,
    request: &ApprovedReplayRequest<'_>,
    gateway: &SelectedSmsGateway<'_>,
    now: f64,
) -> Result<SendPlan, PrepareTextError> {
    if !now.is_finite()
        || !(now + 5.).is_finite()
        || request.body.trim_matches(python_space).is_empty()
        || request.draft_id.len() > 1024
        || !request.draft_id.bytes().all(|b| (b'!'..=b'~').contains(&b))
    {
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
    let (account, peer, route, device) = selected_chat(tx, owner, request, gateway)?;
    if !read_upload_ids(tx, owner, &draft)?.is_empty() {
        return Err(PrepareTextError::Unsupported);
    }
    ensure_plain_readback(tx, owner, request.draft_id)?;
    let task_table:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM main.sqlite_schema WHERE type='table' AND name='task_mandate_draft_claims')",[],|r|r.get(0))?;
    if task_table&&tx.query_row("SELECT EXISTS(SELECT 1 FROM main.task_mandate_draft_claims WHERE user_id=?1 AND draft_id=?2)",params![owner.user_id(),request.draft_id],|r|r.get::<_,bool>(0))?{return Err(PrepareTextError::Unsupported);}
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
    stage_fresh_claim(
        tx,
        owner.user_id(),
        request.draft_id,
        request.chat,
        request.body,
        now,
    )?;
    // Legacy SMS uses the stable original draft ID (not the generation
    // suffix) as the gateway idempotency key. Existing journal fields
    // remain the exact original claim; do not invent a new SMS pin table.
    let original = OriginalClaim {
        source: "sms".to_owned(),
        owner: owner.user_id().to_owned(),
        draft: request.draft_id.to_owned(),
        chat: request.chat.to_owned(),
        body: request.body.to_owned(),
        account,
        peer,
        route,
        generation: 1,
        evidence: "{}".to_owned(),
    };
    if !exact_claim(tx, &original)? {
        return Err(PrepareTextError::Changed);
    }
    Ok(SendPlan::Claim(SmsClaim { original, device }))
}

fn selected_still_sendable(db: &Connection, c: &SmsClaim) -> Result<bool, PrepareTextError> {
    let original = &c.original;
    crate::owner_read_router::validate_preference_schema(db)
        .map_err(|_| PrepareTextError::Changed)?;
    let gate: Option<String> = db
        .query_row(
            include_str!("owner_send_preference_value.sql"),
            [&original.owner],
            |r| r.get(0),
        )
        .optional()?;
    if !crate::owner_read_router::project_capability_status(gate.as_deref()) {
        return Ok(false);
    }
    let reference = format!("sms-agent:{}", c.device);
    Ok(db.query_row("SELECT EXISTS(SELECT 1 FROM main.provider_accounts WHERE user_id=?1 AND id=?2 AND provider='sms' AND enabled!=0 AND can_reply!=0 AND can_read!=0 AND credential_ref=?3)
      AND EXISTS(SELECT 1 FROM main.channel_routes WHERE user_id=?1 AND source='sms' AND route_id=?4)
      AND EXISTS(SELECT 1 FROM main.conversations WHERE user_id=?1 AND id=?5 AND sender=?6 AND peer_id=?6)",
      params![original.owner,original.account,reference,original.route,original.chat,original.peer],|r|r.get(0))?)
}

fn run_claimed(
    connection: &mut Connection,
    gateway: &SelectedSmsGateway<'_>,
    plan: SendPlan,
    clock: &mut impl FnMut() -> f64,
) -> Result<Value, PrepareTextError> {
    let claim = match plan {
        SendPlan::Replay(value) => return Ok(value),
        SendPlan::Claim(c) => c,
    };
    let c = &claim.original;
    let uncertain = |db: &mut Connection| unknown(db, c, "native_sms_original_unknown");
    if !exact_claim(connection, c)? || !selected_still_sendable(connection, &claim)? {
        return Ok(uncertain(connection));
    }
    let direct = gateway
        .send_once(
            &c.owner,
            &c.account,
            &c.peer,
            &c.body,
            &c.draft,
            &claim.device,
        )
        .ok()
        .and_then(|v| {
            (v["idempotency_key"].as_str() == Some(c.draft.as_str())
                && v["device_id"].as_str() == Some(claim.device.as_str()))
            .then(|| {
                v["id"]
                    .as_str()
                    .filter(|r| valid_receipt(r))
                    .map(str::to_owned)
            })
            .flatten()
        });
    let receipt = gateway
        .read_original(
            &c.owner,
            &c.account,
            &digest(&c.peer),
            &digest(c.body.trim_matches(python_space)),
            &c.draft,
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
        });
    let Some(receipt) = receipt.filter(|r| direct.as_ref().is_none_or(|d| d == r)) else {
        return Ok(uncertain(connection));
    };
    let response = match result(&c.draft, &c.chat, &c.body, &receipt, false) {
        Ok(value) => value,
        Err(_) => return Ok(uncertain(connection)),
    };
    match commit_receipt(connection, c, &receipt, clock(), response) {
        Ok(value) => Ok(value),
        Err(_) => Ok(uncertain(connection)),
    }
}

/// Actual direct personal HTTP caller shares the exact selected claim and
/// original attempt engine. No new provider route or caller-selected endpoint.
pub(crate) struct DirectSmsPlan(SendPlan);
pub(crate) fn stage_direct_sms_claim(tx:&Transaction<'_>,owner:&AdmittedOwner<'_>,request:&ApprovedReplayRequest<'_>,policy:&SelectedAuthStartup,now:f64)->Result<DirectSmsPlan,PrepareTextError>{
    let gateway=policy.selected_sms_gateway().ok_or(PrepareTextError::Unsupported)?;
    claim_draft(tx,owner,request,&gateway,now).map(DirectSmsPlan)
}
pub(crate) fn run_direct_sms_claim(connection:&mut Connection,policy:&SelectedAuthStartup,plan:DirectSmsPlan,clock:&mut impl FnMut()->f64)->Result<Value,PrepareTextError>{
    let gateway=policy.selected_sms_gateway().ok_or(PrepareTextError::Unsupported)?;
    run_claimed(connection,&gateway,plan.0,clock)
}
pub(crate) fn apply_primary_stored_sms_send(
    connection: &mut Connection,
    policy: &SelectedAuthStartup,
    bearer: &str,
    read_outer: &VerifiedStoredToken<'_>,
    read_inner: &VerifiedStoredToken<'_>,
    args: &Value,
    mut clock: impl FnMut() -> f64,
) -> Result<Value, PrepareTextError> {
    let gateway = policy
        .selected_sms_gateway()
        .ok_or(PrepareTextError::Unsupported)?;
    let request = parse_approved_replay(args)?;
    let plan = execute_stored_write(
        connection,
        bearer,
        read_outer,
        read_inner,
        PrimaryWriteOperation::MessagesApprovedReplay,
        &mut clock,
        |tx, owner, now| claim_draft(tx, owner, &request, &gateway, now),
    )?;
    run_claimed(connection, &gateway, plan, &mut clock)
}
pub(crate) fn apply_primary_configured_sms_send(
    connection: &mut Connection,
    policy: &SelectedAuthStartup,
    authorization: &str,
    read_store: &ReadStore,
    read_outer: &VerifiedConfiguredOwner<'_>,
    read_inner: &VerifiedConfiguredOwner<'_>,
    args: &Value,
    mut clock: impl FnMut() -> f64,
) -> Result<Value, PrepareTextError> {
    let gateway = policy
        .selected_sms_gateway()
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
        |tx, owner, now| claim_draft(tx, owner, &request, &gateway, now),
    )?;
    run_claimed(connection, &gateway, plan, &mut clock)
}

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
    pub(crate) fn stage(tx:&Transaction<'_>,owner:&AdmittedOwner<'_>,request:&ApprovedReplayRequest<'_>,policy:&SelectedAuthStartup)->Result<Self,PrepareTextError>{
        let selected=policy.selected_sms_gateway().ok_or(PrepareTextError::Unsupported)?;
        reconcile_plan(tx,owner,request,&selected).map(Self)
    }
    pub(crate) fn approved(&self)->Option<Value>{
        match &self.0 {SmsReconcilePlan::Approved(value)=>Some(value.clone()),_=>None}
    }
    pub(crate) fn observe_original(&self,policy:&SelectedAuthStartup)->Result<Option<String>,PrepareTextError>{
        let selected=policy.selected_sms_gateway().ok_or(PrepareTextError::Unsupported)?;
        match &self.0 {SmsReconcilePlan::Pending(claim)=>Ok(get_reconcile(&selected,claim)),_=>Err(PrepareTextError::Changed)}
    }
    pub(crate) fn finish(self,tx:&Transaction<'_>,owner:&AdmittedOwner<'_>,request:&ApprovedReplayRequest<'_>,policy:&SelectedAuthStartup,receipt:Option<&str>,now:f64)->Result<Value,PrepareTextError>{
        let selected=policy.selected_sms_gateway().ok_or(PrepareTextError::Unsupported)?;
        match self.0 {SmsReconcilePlan::Pending(claim)=>finish_reconcile(tx,owner,request,&selected,&claim,receipt,now),_=>Err(PrepareTextError::Changed)}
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

#[cfg(test)]
#[path = "primary_sms_send_tests.rs"]
mod tests;
