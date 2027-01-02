//! Original MAX nonce persistence, before any provider write. The caller
//! supplies an existing admitted owner and its selected writable connection.
//! No nonce derivation, provider execution, delivery success, new authority,
//! or public handler activation is performed here.
use crate::AdmittedOwner;
use rusqlite::{params, Connection, OptionalExtension, Transaction, TransactionBehavior};
use serde_json::{json, Value};

#[derive(Debug)]
pub(crate) enum PinMaxNonceError {
    InvalidIdentity,
    ChangedClaim,
    InvalidEvidence,
    Conflict,
    Storage(rusqlite::Error),
}

impl From<rusqlite::Error> for PinMaxNonceError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error)
    }
}

struct ClaimRow {
    status: String,
    evidence: Option<String>,
    source: String,
    account_ref: Option<String>,
    peer_id: Option<String>,
}

fn read_exact(
    tx: &Transaction<'_>,
    owner: &AdmittedOwner<'_>,
    draft_id: &str,
) -> Result<Option<ClaimRow>, PinMaxNonceError> {
    Ok(tx
        .query_row(
            include_str!("draft_max_nonce_pin_select.sql"),
            params![owner.user_id(), draft_id],
            |r| {
                Ok(ClaimRow {
                    status: r.get(0)?,
                    evidence: r.get(1)?,
                    source: r.get(2)?,
                    account_ref: r.get(3)?,
                    peer_id: r.get(4)?,
                })
            },
        )
        .optional()?)
}

fn scoped(
    row: ClaimRow,
    source: &str,
    account_ref: &str,
    peer_id: &str,
) -> Result<Option<String>, PinMaxNonceError> {
    if row.status != "sending"
        || row.source != source
        || row.account_ref.as_deref() != Some(account_ref)
        || row.peer_id.as_deref() != Some(peer_id)
    {
        return Err(PinMaxNonceError::ChangedClaim);
    }
    Ok(row.evidence)
}

// Keep the JSON decision pure. Existing evidence is preserved; only the
// identical first claim may be replayed. A missing/null prior claim is the
// one permitted first binding, as in the maintained Python store.
fn plan_pin(
    raw: Option<&str>,
    account_ref: &str,
    peer_id: &str,
    native_id: &str,
) -> Result<String, PinMaxNonceError> {
    let raw = raw.filter(|v| !v.is_empty()).unwrap_or("{}");
    let mut current: Value =
        serde_json::from_str(raw).map_err(|_| PinMaxNonceError::InvalidEvidence)?;
    let fields = current
        .as_object_mut()
        .ok_or(PinMaxNonceError::InvalidEvidence)?;
    let claim = json!({
        "version":1,"source":"max","account_ref":account_ref,
        "peer_id":peer_id,"native_id":native_id
    });
    if let Some(prior) = fields.get("native_claim") {
        if !prior.is_null() && prior != &claim {
            return Err(PinMaxNonceError::Conflict);
        }
    }
    fields.insert("native_claim".to_string(), claim);
    serde_json::to_string(&current).map_err(|_| PinMaxNonceError::InvalidEvidence)
}

/// Same-owner, same-connection BEGIN IMMEDIATE mutation matching
/// SQLiteUserIOStore.pin_native_delivery_request. In addition to the legacy
/// status predicate, require one updated row and exact post-update evidence
/// from the retained transaction before committing; no success on ignored or
/// replaced writes. A successful value is only a durable nonce pin, not a
/// provider receipt and not a permission to send.
pub(crate) fn pin_max_nonce(
    connection: &mut Connection,
    owner: &AdmittedOwner<'_>,
    draft_id: &str,
    source: &str,
    account_ref: &str,
    peer_id: &str,
    native_id: &str,
) -> Result<(), PinMaxNonceError> {
    if source != "max"
        || account_ref.is_empty()
        || peer_id.is_empty()
        || native_id.is_empty()
        || !native_id.bytes().all(|byte| byte.is_ascii_digit())
    {
        return Err(PinMaxNonceError::InvalidIdentity);
    }
    let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let previous = scoped(
        read_exact(&tx, owner, draft_id)?.ok_or(PinMaxNonceError::ChangedClaim)?,
        source,
        account_ref,
        peer_id,
    )?;
    let encoded = plan_pin(previous.as_deref(), account_ref, peer_id, native_id)?;
    let changed = tx.execute(
        include_str!("draft_max_nonce_pin_update.sql"),
        params![encoded, owner.user_id(), draft_id],
    )?;
    if changed != 1 {
        return Err(PinMaxNonceError::ChangedClaim);
    }
    let observed = scoped(
        read_exact(&tx, owner, draft_id)?.ok_or(PinMaxNonceError::ChangedClaim)?,
        source,
        account_ref,
        peer_id,
    )?;
    if observed.as_deref() != Some(encoded.as_str()) {
        return Err(PinMaxNonceError::ChangedClaim);
    }
    tx.commit()?;
    Ok(())
}

#[cfg(test)]
#[path = "draft_max_nonce_pin_tests.rs"]
mod tests;
