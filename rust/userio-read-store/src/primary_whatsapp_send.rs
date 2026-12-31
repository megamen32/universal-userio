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
    primary_write_transaction::{
        execute_configured_write, execute_stored_write, PrimaryWriteOperation,
    },
    private_stored_token::VerifiedStoredToken,
    AdmittedOwner, ReadStore,
};
use rusqlite::{params, Connection, OptionalExtension, Transaction, TransactionBehavior};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

struct Claim {
    owner: String,
    draft: String,
    chat: String,
    body: String,
    account: String,
    peer: String,
    route: String,
    generation: i64,
    evidence: String,
}
impl Claim {
    fn attempt(&self) -> String {
        format!("{}:{}", self.draft, self.generation)
    }
}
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
    let presentation = userio_core::command::execute_pure(
        &json!({"version":1,"request_id":"wa-send","operation":"delivery.present_receipt","input":{"receipt":receipt}}),
    );
    if presentation["ok"] != true || presentation["result"]["delivery_status"] != "delivered" {
        return Err(PrepareTextError::Changed);
    }
    let mut response = json!({"ok":true,"draft":{"id":draft,"conversation_id":chat,"body":body,"status":"approved","sent":true,"receipt":receipt},
       "retry_allowed":false,"receipt":receipt,"channel":"whatsapp","delivery_note":"Sent through the WhatsApp bridge.","replay":replay});
    response
        .as_object_mut()
        .ok_or(PrepareTextError::Changed)?
        .extend(
            presentation["result"]
                .as_object()
                .ok_or(PrepareTextError::Changed)?
                .clone(),
        );
    Ok(response)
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
    let changed=tx.execute("UPDATE main.drafts SET status='sending',sending_at=?1,delivery_state='claimed',schedule_date=NULL,
      delivery_attempt_generation=delivery_attempt_generation+1,delivery_attempts=0,delivery_next_check_at=?2,
      delivery_last_checked_at=NULL,delivery_reason='',delivery_evidence_json='{}'
      WHERE user_id=?3 AND id=?4 AND conversation_id=?5 AND body=?6 AND status='proposed' AND delivery_attempt_generation=0
      AND approved_at IS NULL AND sending_at IS NULL AND schedule_date IS NULL AND (outbox_receipt IS NULL OR outbox_receipt='')",
      params![now,now+5.,owner.user_id(),request.draft_id,request.chat,request.body])?;
    if changed != 1 {
        return Err(PrepareTextError::Changed);
    }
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

fn exact_claim(db: &Connection, c: &Claim) -> Result<bool, PrepareTextError> {
    Ok(db.query_row("SELECT EXISTS(SELECT 1 FROM main.drafts d JOIN main.conversations c ON d.user_id=c.user_id AND d.conversation_id=c.id
         WHERE d.user_id=?1 AND d.id=?2 AND d.conversation_id=?3 AND d.body=?4 AND d.status='sending' AND d.delivery_state='claimed'
          AND d.delivery_attempt_generation=?5 AND d.delivery_evidence_json=?6 AND d.approved_at IS NULL AND d.sending_at IS NOT NULL AND d.schedule_date IS NULL
          AND (d.outbox_receipt IS NULL OR d.outbox_receipt='') AND c.source='whatsapp' AND c.account_ref=?7 AND c.peer_id=?8 AND c.route_id=?9)",
        params![c.owner,c.draft,c.chat,c.body,c.generation,c.evidence,c.account,c.peer,c.route],|r|r.get(0))?)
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

fn commit_receipt(
    connection: &mut Connection,
    c: &Claim,
    receipt: &str,
    now: f64,
) -> Result<Value, PrepareTextError> {
    if !now.is_finite() {
        return Err(PrepareTextError::Changed);
    }
    let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    if !exact_claim(&tx, c)? {
        return Err(PrepareTextError::Changed);
    }
    let changed=tx.execute("UPDATE main.drafts SET status='approved',approved_at=?1,outbox_receipt=?2,sending_at=NULL,delivery_state='delivered',delivery_next_check_at=NULL
      WHERE user_id=?3 AND id=?4 AND status='sending' AND delivery_attempt_generation=?5 AND delivery_evidence_json=?6",
      params![now,receipt,c.owner,c.draft,c.generation,c.evidence])?;
    if changed != 1 {
        return Err(PrepareTextError::Changed);
    }
    let observed:Option<(String,String,String,i64,String,f64)>=tx.query_row(
       "SELECT status,delivery_state,outbox_receipt,delivery_attempt_generation,delivery_evidence_json,approved_at FROM main.drafts
        WHERE user_id=?1 AND id=?2 AND body=?3 AND conversation_id=?4 AND sending_at IS NULL",
        params![c.owner,c.draft,c.body,c.chat],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?,r.get(5)?))).optional()?;
    if observed
        != Some((
            "approved".to_owned(),
            "delivered".to_owned(),
            receipt.to_owned(),
            c.generation,
            c.evidence.clone(),
            now,
        ))
    {
        return Err(PrepareTextError::Changed);
    }
    let response = result(&c.draft, &c.chat, &c.body, receipt, false)?;
    tx.commit()?;
    Ok(response)
}

fn unknown(connection: &mut Connection, c: &Claim) -> Value {
    // A failed receipt commit leaves the original claim fenced. Never make
    // a network failure into a not-submitted fact or an approval.
    if let Ok(tx) = connection.transaction_with_behavior(TransactionBehavior::Immediate) {
        if let Ok(1)=tx.execute("UPDATE main.drafts SET status='delivery_unknown',delivery_state='unknown',delivery_reason='native_whatsapp_original_unknown'
          WHERE user_id=?1 AND id=?2 AND status='sending' AND delivery_attempt_generation=?3 AND body=?4 AND conversation_id=?5 AND delivery_evidence_json=?6",
           params![c.owner,c.draft,c.generation,c.body,c.chat,c.evidence]){let _=tx.commit();}
    }
    json!({"ok":false,"error":"delivery_outcome_unknown","retry_allowed":false})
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
    match commit_receipt(connection, &c, &receipt, clock()) {
        Ok(value) => Ok(value),
        Err(_) => Ok(unknown(connection, &c)),
    }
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

#[cfg(test)]
#[path = "primary_whatsapp_send_tests.rs"]
mod tests;
