//! One persistent claim/receipt CAS shared by selected original send
//! providers. Callers must have actual operation admission and exact
//! provider-specific scoped selection before staging; no public grant.
use crate::draft_prepare_store::PrepareTextError;
use rusqlite::{params, Connection, OptionalExtension, Transaction, TransactionBehavior};
use serde_json::{json, Value};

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
