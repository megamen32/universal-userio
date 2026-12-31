//! One persistent claim/receipt CAS shared by selected original send
//! providers. Callers must have actual operation admission and exact
//! provider-specific scoped selection before staging; no public grant.
use crate::draft_prepare_store::PrepareTextError;
use rusqlite::{params, Connection, OptionalExtension, Transaction, TransactionBehavior};
use serde_json::{json, Value};

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct OriginalClaim {
    pub(crate) source: String,
    pub(crate) owner: String,
    pub(crate) draft: String,
    pub(crate) chat: String,
    pub(crate) body: String,
    pub(crate) account: String,
    pub(crate) peer: String,
    pub(crate) route: String,
    pub(crate) generation: i64,
    pub(crate) evidence: String,
}
impl OriginalClaim {
    pub(crate) fn attempt(&self) -> String {
        format!("{}:{}", self.draft, self.generation)
    }
}
pub(crate) fn render_receipt(
    draft: &str,
    chat: &str,
    body: &str,
    receipt: &str,
    source: &str,
    note: &str,
    replay: bool,
) -> Result<Value, PrepareTextError> {
    let presentation = userio_core::command::execute_pure(
        &json!({"version":1,"request_id":"original-send","operation":"delivery.present_receipt","input":{"receipt":receipt}}),
    );
    if presentation["ok"] != true || presentation["result"]["delivery_status"] != "delivered" {
        return Err(PrepareTextError::Changed);
    }
    let mut response = json!({"ok":true,"draft":{"id":draft,"conversation_id":chat,"body":body,"status":"approved","sent":true,"receipt":receipt},
       "retry_allowed":false,"receipt":receipt,"channel":source,"delivery_note":note,"replay":replay});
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

pub(crate) fn stage_fresh_claim(
    tx: &Transaction<'_>,
    owner: &str,
    draft: &str,
    chat: &str,
    body: &str,
    now: f64,
) -> Result<(), PrepareTextError> {
    let changed=tx.execute("UPDATE main.drafts SET status='sending',sending_at=?1,delivery_state='claimed',schedule_date=NULL,
      delivery_attempt_generation=delivery_attempt_generation+1,delivery_attempts=0,delivery_next_check_at=?2,
      delivery_last_checked_at=NULL,delivery_reason='',delivery_evidence_json='{}'
      WHERE user_id=?3 AND id=?4 AND conversation_id=?5 AND body=?6 AND status='proposed' AND delivery_attempt_generation=0
      AND approved_at IS NULL AND sending_at IS NULL AND schedule_date IS NULL AND (outbox_receipt IS NULL OR outbox_receipt='')",
      params![now,now+5.,owner,draft,chat,body])?;
    if changed != 1 {
        return Err(PrepareTextError::Changed);
    }
    Ok(())
}

pub(crate) fn exact_claim(db: &Connection, c: &OriginalClaim) -> Result<bool, PrepareTextError> {
    Ok(db.query_row("SELECT EXISTS(SELECT 1 FROM main.drafts d JOIN main.conversations c ON d.user_id=c.user_id AND d.conversation_id=c.id
         WHERE d.user_id=?1 AND d.id=?2 AND d.conversation_id=?3 AND d.body=?4 AND d.status='sending' AND d.delivery_state='claimed'
          AND d.delivery_attempt_generation=?5 AND d.delivery_evidence_json=?6 AND d.approved_at IS NULL AND d.sending_at IS NOT NULL AND d.schedule_date IS NULL
          AND (d.outbox_receipt IS NULL OR d.outbox_receipt='') AND c.source=?10 AND c.account_ref=?7 AND c.peer_id=?8 AND c.route_id=?9)",
        params![c.owner,c.draft,c.chat,c.body,c.generation,c.evidence,c.account,c.peer,c.route,c.source],|r|r.get(0))?)
}
pub(crate) fn commit_receipt(
    connection: &mut Connection,
    c: &OriginalClaim,
    receipt: &str,
    now: f64,
    response: Value,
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
    tx.commit()?;
    Ok(response)
}

pub(crate) fn unknown(
    connection: &mut Connection,
    c: &OriginalClaim,
    reason: &'static str,
) -> Value {
    // A failed receipt commit leaves the original claim fenced. Never make
    // a network failure into a not-submitted fact or an approval.
    if let Ok(tx) = connection.transaction_with_behavior(TransactionBehavior::Immediate) {
        if let Ok(1)=tx.execute("UPDATE main.drafts SET status='delivery_unknown',delivery_state='unknown',delivery_reason=?7
          WHERE user_id=?1 AND id=?2 AND status='sending' AND delivery_attempt_generation=?3 AND body=?4 AND conversation_id=?5 AND delivery_evidence_json=?6",
           params![c.owner,c.draft,c.generation,c.body,c.chat,c.evidence,reason]){let _=tx.commit();}
    }
    json!({"ok":false,"error":"delivery_outcome_unknown","retry_allowed":false})
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct ReconcileClaim {
    pub(crate) original: OriginalClaim,
    pub(crate) status: String,
    pub(crate) state: String,
}
pub(crate) enum ReconcilePlan {
    Approved(Value),
    Pending(ReconcileClaim),
}
pub(crate) fn reconciled_response(
    c: &OriginalClaim,
    receipt: &str,
    reason: &str,
    confirmed: bool,
) -> Value {
    json!({"ok":true,"resolution":"delivered","draft_id":c.draft,"status":"approved","receipt":receipt,
        "reason":reason,"delivery_confirmed":confirmed,"retry_allowed":false,
        "evidence":{"attempt_id":c.draft,"channel":c.source}})
}
fn record_reconcile_audit(
    tx: &Transaction<'_>,
    c: &ReconcileClaim,
    status: &str,
    state: &str,
    resolution: &str,
    reason: &str,
    encoded: &str,
    now: f64,
) -> Result<(), PrepareTextError> {
    let d = &c.original;
    if tx.execute("INSERT INTO main.draft_delivery_reconciliation_events(user_id,draft_id,checked_at,automatic,previous_status,previous_delivery_state,new_status,new_delivery_state,resolution,reason,evidence_json) VALUES(?1,?2,?3,0,?4,?5,?6,?7,?8,?9,?10)",params![d.owner,d.draft,now,c.status,c.state,status,state,resolution,reason,encoded])?!=1{return Err(PrepareTextError::Changed);}
    let event = tx.last_insert_rowid();
    let audited:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM main.draft_delivery_reconciliation_events WHERE event_id=?1 AND user_id=?2 AND draft_id=?3 AND checked_at=?4 AND automatic=0 AND previous_status=?5 AND previous_delivery_state=?6 AND new_status=?7 AND new_delivery_state=?8 AND resolution=?9 AND reason=?10 AND evidence_json=?11)",params![event,d.owner,d.draft,now,c.status,c.state,status,state,resolution,reason,encoded],|r|r.get(0))?;
    if !audited {
        return Err(PrepareTextError::Changed);
    }
    Ok(())
}
pub(crate) fn persist_reconcile(
    tx: &Transaction<'_>,
    c: &ReconcileClaim,
    receipt: Option<&str>,
    now: f64,
    reason: &str,
    confirmed: bool,
) -> Result<Value, PrepareTextError> {
    let d = &c.original;
    if !now.is_finite() {
        return Err(PrepareTextError::Changed);
    }
    let ambiguous:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM main.drafts WHERE user_id=?1 AND conversation_id=?2 AND id<>?3 AND body<>?4 AND status IN ('sending','delivery_unknown'))",params![d.owner,d.chat,d.draft,d.body],|r|r.get(0))?;
    if ambiguous && receipt.is_some() {
        return Err(PrepareTextError::Changed);
    }
    let mut evidence =
        serde_json::from_str::<Value>(&d.evidence).map_err(|_| PrepareTextError::Changed)?;
    let fields = evidence.as_object_mut().ok_or(PrepareTextError::Changed)?;
    fields.insert("attempt_id".into(), json!(d.draft));
    fields.insert("channel".into(), json!(d.source));
    let encoded = serde_json::to_string(&evidence).map_err(|_| PrepareTextError::Changed)?;
    // A GET with no exact match while the original provider call is still
    // active cannot rewrite its immutable evidence or scheduled fence.
    // The audit is durable; the original persisted claim remains eligible
    // for its own eventual positive receipt or unknown transition.
    if receipt.is_none() && c.status == "sending" && c.state == "claimed" {
        if !exact_claim(tx, d)? {
            return Err(PrepareTextError::Changed);
        }
        record_reconcile_audit(tx, c, &c.status, &c.state, "unknown", reason, &encoded, now)?;
        if !exact_claim(tx, d)? {
            return Err(PrepareTextError::Changed);
        }
        return Ok(
            json!({"ok":true,"resolution":"unknown","draft_id":d.draft,"status":c.status,"reason":reason,"retry_allowed":false,"evidence":{"attempt_id":d.draft,"channel":d.source}}),
        );
    }
    let (status, state, resolution) = if receipt.is_some() {
        ("approved", "delivered", "delivered")
    } else {
        (c.status.as_str(), c.state.as_str(), "unknown")
    };
    let changed=tx.execute("UPDATE main.drafts SET status=?1,delivery_state=?2,approved_at=CASE WHEN ?3 IS NULL THEN approved_at ELSE ?4 END,
        outbox_receipt=CASE WHEN ?3 IS NULL THEN outbox_receipt ELSE ?3 END,sending_at=CASE WHEN ?3 IS NULL THEN sending_at ELSE NULL END,
        delivery_next_check_at=NULL,delivery_last_checked_at=?4,delivery_reason=?5,delivery_evidence_json=?6
        WHERE user_id=?7 AND id=?8 AND conversation_id=?9 AND body=?10 AND delivery_attempt_generation=?11
          AND delivery_evidence_json=?12 AND status=?13 AND delivery_state=?14 AND approved_at IS NULL AND schedule_date IS NULL AND (outbox_receipt IS NULL OR outbox_receipt='')",
        params![status,state,receipt,now,reason,encoded,d.owner,d.draft,d.chat,d.body,d.generation,d.evidence,c.status,c.state])?;
    if changed != 1 {
        return Err(PrepareTextError::Changed);
    }
    let observed:(String,String,Option<String>,i64,String,f64,String,Option<f64>,Option<f64>)=tx.query_row(
        "SELECT status,delivery_state,outbox_receipt,delivery_attempt_generation,delivery_evidence_json,delivery_last_checked_at,delivery_reason,approved_at,sending_at
         FROM main.drafts WHERE user_id=?1 AND id=?2 AND conversation_id=?3 AND body=?4",
        params![d.owner,d.draft,d.chat,d.body],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?,r.get(5)?,r.get(6)?,r.get(7)?,r.get(8)?)))?;
    if observed.0 != status
        || observed.1 != state
        || observed.3 != d.generation
        || observed.4 != encoded
        || observed.5 != now
        || observed.6 != reason
        || (receipt.is_some()
            && (observed.2.as_deref() != receipt
                || observed.7 != Some(now)
                || observed.8.is_some()))
        || (receipt.is_none()
            && (observed.2.as_deref().is_some_and(|s| !s.is_empty()) || observed.7.is_some()))
    {
        return Err(PrepareTextError::Changed);
    }
    record_reconcile_audit(tx, c, status, state, resolution, reason, &encoded, now)?;
    // Audit insertion is itself a write boundary; recheck the selected
    // conversation and receipt after it, not just before it.
    let final_match:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM main.drafts d JOIN main.conversations c ON d.user_id=c.user_id AND d.conversation_id=c.id
      WHERE d.user_id=?1 AND d.id=?2 AND d.conversation_id=?3 AND d.body=?4 AND d.status=?5 AND d.delivery_state=?6
      AND d.delivery_attempt_generation=?7 AND d.delivery_evidence_json=?8 AND d.delivery_last_checked_at=?9 AND d.delivery_reason=?10
      AND d.outbox_receipt IS ?11 AND d.approved_at IS ?12 AND d.sending_at IS ?13 AND d.delivery_next_check_at IS NULL
      AND d.schedule_date IS NULL AND c.source=?14 AND c.account_ref=?15 AND c.peer_id=?16 AND c.route_id=?17)",
      params![d.owner,d.draft,d.chat,d.body,status,state,d.generation,encoded,now,reason,observed.2,observed.7,observed.8,d.source,d.account,d.peer,d.route],|r|r.get(0))?;
    if !final_match {
        return Err(PrepareTextError::Changed);
    }
    Ok(if let Some(receipt) = receipt {
        reconciled_response(d, receipt, reason, confirmed)
    } else {
        json!({"ok":true,"resolution":"unknown","draft_id":d.draft,"status":status,"reason":reason,"retry_allowed":false,"evidence":{"attempt_id":d.draft,"channel":d.source}})
    })
}
