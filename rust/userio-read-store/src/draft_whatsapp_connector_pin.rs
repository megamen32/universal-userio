//! Original WhatsApp connector attempt persistence before provider I/O.
//! An existing admitted owner and selected writable connection are required.
//! No delivery success, new account authority, connector execution or
//! public handler is provided by this store transaction.
use crate::AdmittedOwner;
use rusqlite::{params, Connection, OptionalExtension, Transaction, TransactionBehavior};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

#[derive(Debug)]
pub(crate) enum WhatsappPinError {
    ChangedClaim,
    InvalidEvidence,
    Conflict,
    Storage(rusqlite::Error),
}

impl From<rusqlite::Error> for WhatsappPinError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error)
    }
}

struct ClaimRow {
    status: String,
    body: String,
    generation: Option<i64>,
    evidence: Option<String>,
    source: String,
    account_ref: Option<String>,
    peer_id: Option<String>,
}

fn read_exact(
    tx: &Transaction<'_>,
    owner: &AdmittedOwner<'_>,
    draft_id: &str,
) -> Result<Option<ClaimRow>, WhatsappPinError> {
    Ok(tx
        .query_row(
            include_str!("draft_whatsapp_connector_pin_select.sql"),
            params![owner.user_id(), draft_id],
            |r| {
                Ok(ClaimRow {
                    status: r.get(0)?,
                    body: r.get(1)?,
                    generation: r.get(2)?,
                    evidence: r.get(3)?,
                    source: r.get(4)?,
                    account_ref: r.get(5)?,
                    peer_id: r.get(6)?,
                })
            },
        )
        .optional()?)
}

fn scoped(
    row: ClaimRow,
    account_ref: &str,
    peer_id: &str,
    generation: i64,
    body: &str,
) -> Result<Option<String>, WhatsappPinError> {
    if row.status != "sending"
        || row.source != "whatsapp"
        || row.account_ref.as_deref() != Some(account_ref)
        || row.peer_id.as_deref() != Some(peer_id)
        || row.generation != Some(generation)
        || row.body != body
    {
        return Err(WhatsappPinError::ChangedClaim);
    }
    Ok(row.evidence)
}

// Legacy WhatsApp differs from MAX: a present JSON null is a conflict,
// not an absent binding. Only the exact existing object is replayable.
fn plan_pin(
    raw: Option<&str>,
    draft_id: &str,
    account_ref: &str,
    peer_id: &str,
    generation: i64,
    body: &str,
) -> Result<String, WhatsappPinError> {
    let raw = raw.filter(|v| !v.is_empty()).unwrap_or("{}");
    let mut current: Value =
        serde_json::from_str(raw).map_err(|_| WhatsappPinError::InvalidEvidence)?;
    let fields = current
        .as_object_mut()
        .ok_or(WhatsappPinError::InvalidEvidence)?;
    let claim = json!({
        "version":1,"attempt_id":format!("{draft_id}:{generation}"),
        "account_ref":account_ref,"peer_id":peer_id,
        "body_sha256":format!("{:x}", Sha256::digest(body.as_bytes())),
        "generation":generation
    });
    if let Some(prior) = fields.get("whatsapp_connector_claim") {
        if prior != &claim {
            return Err(WhatsappPinError::Conflict);
        }
    }
    fields.insert("whatsapp_connector_claim".to_string(), claim);
    serde_json::to_string(&current).map_err(|_| WhatsappPinError::InvalidEvidence)
}

/// Same-owner BEGIN IMMEDIATE rewrite of the existing evidence object.
/// The generation/body CAS and same-transaction readback refuse an ignored
/// or replaced update. Success marks only a durable original attempt pin.
pub(crate) fn pin_whatsapp_connector_attempt(
    connection: &mut Connection,
    owner: &AdmittedOwner<'_>,
    draft_id: &str,
    account_ref: &str,
    peer_id: &str,
    generation: i64,
    body: &str,
) -> Result<(), WhatsappPinError> {
    let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    pin_whatsapp_connector_attempt_in_transaction(
        &tx,
        owner,
        draft_id,
        account_ref,
        peer_id,
        generation,
        body,
    )?;
    tx.commit()?;
    Ok(())
}

pub(crate) fn pin_whatsapp_connector_attempt_in_transaction(
    tx: &Transaction<'_>,
    owner: &AdmittedOwner<'_>,
    draft_id: &str,
    account_ref: &str,
    peer_id: &str,
    generation: i64,
    body: &str,
) -> Result<(), WhatsappPinError> {
    let previous = scoped(
        read_exact(&tx, owner, draft_id)?.ok_or(WhatsappPinError::ChangedClaim)?,
        account_ref,
        peer_id,
        generation,
        body,
    )?;
    let encoded = plan_pin(
        previous.as_deref(),
        draft_id,
        account_ref,
        peer_id,
        generation,
        body,
    )?;
    let changed = tx.execute(
        include_str!("draft_whatsapp_connector_pin_update.sql"),
        params![encoded, owner.user_id(), draft_id, generation, body],
    )?;
    if changed != 1 {
        return Err(WhatsappPinError::ChangedClaim);
    }
    let observed = scoped(
        read_exact(&tx, owner, draft_id)?.ok_or(WhatsappPinError::ChangedClaim)?,
        account_ref,
        peer_id,
        generation,
        body,
    )?;
    if observed.as_deref() != Some(encoded.as_str()) {
        return Err(WhatsappPinError::ChangedClaim);
    }
    Ok(())
}

#[cfg(test)]
#[path = "draft_whatsapp_connector_pin_tests.rs"]
mod tests;
