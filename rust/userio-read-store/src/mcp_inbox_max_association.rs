//! Exact stored-only MAX association proof. Only a single unique, canonical,
//! accepted hydrated receipt and matching full task scope can link. Unproven
//! or ambiguous candidates stay pending; no send, provider or grant effects.
use super::{strip, AssociationUnavailable, CurrentRow, InboxRow};
use crate::AdmittedOwner;
use rusqlite::{params, Connection};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

const RECEIPTS_SQL: &str = "SELECT m.task_id,m.actor_id,m.account_ref,m.channel,m.version,
                   o.operation_id,o.mandate_version,o.operation_hash,o.operation_json,
                   o.status AS operation_status,c.operation_hash AS claim_hash,
                   c.binding_hash AS claim_binding_hash,d.id AS draft_id,d.body,
                   d.status AS draft_status,d.delivery_state,d.outbox_receipt,
                   q.id AS qualification_id,q.project_id,q.catalog_contact_id,
                   q.catalog_namespace,q.catalog_record_id,q.binding_hash,
                   q.account_ref AS qualification_account_ref,q.provider AS qualification_provider,
                   q.peer_id,q.conversation_id AS qualification_conversation_id,
                   cv.source AS conversation_provider,cv.account_ref AS conversation_account_ref,
                   cv.peer_id AS conversation_peer_id
            FROM drafts d
            JOIN task_mandate_draft_claims c ON c.user_id=d.user_id AND c.draft_id=d.id
            JOIN task_mandates m ON m.user_id=c.user_id AND m.id=c.mandate_id
            JOIN task_mandate_operations o ON o.user_id=c.user_id
                 AND o.mandate_id=c.mandate_id AND o.operation_id=c.operation_id
            JOIN task_contact_qualifications q ON q.user_id=c.user_id
                 AND q.id=c.qualification_id
            JOIN conversations cv ON cv.user_id=d.user_id AND cv.id=d.conversation_id
            WHERE d.user_id=? AND d.conversation_id=? AND d.status='approved'
              AND d.delivery_state='delivered' AND d.outbox_receipt=?
              AND lower(m.channel)='max' AND m.account_ref=?
              AND cv.source='max' AND cv.account_ref=m.account_ref
              AND cv.id=d.conversation_id AND cv.peer_id=q.peer_id
              AND q.account_ref=m.account_ref AND lower(q.provider)='max'
              AND q.conversation_id=d.conversation_id
              AND c.operation_hash=o.operation_hash
              AND c.binding_hash=q.binding_hash
              AND m.version=o.mandate_version LIMIT 2";

fn hash(s: &str) -> String {
    format!("{:x}", Sha256::digest(s.as_bytes()))
}
fn valid_hash(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
}

/// The actual persisted TaskMandates._normalize_operation shape consists of
/// strings, a version integer, and up to eight lowercase SHA-256 attachment
/// hashes. They are part of the exact canonical operation identity, not proof
/// of attachment bytes or a media grant. Reject malformed hashes, duplicates
/// in object encoding and unsupported extensions before the existing receipt,
/// mirror, mandate and full owner-scope proofs.
fn canonical_operation(raw: &str) -> Option<Value> {
    if raw.len() > 65_536 {
        return None;
    }
    let value: Value = serde_json::from_str(raw).ok()?;
    let fields = value.as_object()?;
    let names = [
        "operation_id",
        "task_id",
        "actor_id",
        "account_ref",
        "channel",
        "conversation_id",
        "endpoint_id",
        "recipient_id",
        "qualification_id",
        "catalog_binding_hash",
        "purpose",
        "content_sha256",
    ];
    if fields.len() != 14
        || names.iter().any(|key| {
            fields
                .get(*key)
                .and_then(Value::as_str)
                .map_or(true, |s| strip(s).is_empty())
        })
    {
        return None;
    }
    if value["mandate_version"]
        .as_i64()
        .filter(|v| *v > 0)
        .is_none()
        || value["attachment_sha256"].as_array().is_none_or(|hashes| {
            hashes.len() > 8
                || hashes
                    .iter()
                    .any(|hash| hash.as_str().is_none_or(|value| !valid_hash(value)))
        })
        || !valid_hash(value["catalog_binding_hash"].as_str()?)
        || !valid_hash(value["content_sha256"].as_str()?)
    {
        return None;
    }
    let ordered: BTreeMap<&str, &Value> = fields
        .iter()
        .map(|(key, value)| (key.as_str(), value))
        .collect();
    if serde_json::to_string(&ordered).ok()?.as_str() != raw {
        return None;
    }
    Some(value)
}

struct Receipt {
    task_id: String,
    actor_id: String,
    account_ref: String,
    channel: String,
    version: i64,
    operation_id: String,
    mandate_version: i64,
    operation_hash: String,
    operation_json: String,
    operation_status: String,
    claim_hash: String,
    claim_binding_hash: String,
    draft_id: String,
    body: String,
    draft_status: String,
    delivery_state: String,
    outbox_receipt: String,
    qualification_id: String,
    project_id: String,
    contact_id: String,
    namespace: String,
    source_id: String,
    binding_hash: String,
    qualification_account: String,
    qualification_provider: String,
    peer_id: String,
    qualification_conversation: String,
    conversation_provider: String,
    conversation_account: String,
    conversation_peer: String,
}

fn exact_receipt(
    db: &Connection,
    owner: &AdmittedOwner<'_>,
    row: &InboxRow,
    native_id: &str,
) -> Option<Receipt> {
    let mut statement = db.prepare(RECEIPTS_SQL).ok()?;
    let mut rows = statement
        .query(params![
            owner.user_id(),
            &row.conversation_id,
            native_id,
            &row.account_ref
        ])
        .ok()?;
    let first = rows.next().ok()??;
    let r = Receipt {
        task_id: first.get(0).ok()?,
        actor_id: first.get(1).ok()?,
        account_ref: first.get(2).ok()?,
        channel: first.get(3).ok()?,
        version: first.get(4).ok()?,
        operation_id: first.get(5).ok()?,
        mandate_version: first.get(6).ok()?,
        operation_hash: first.get(7).ok()?,
        operation_json: first.get(8).ok()?,
        operation_status: first.get(9).ok()?,
        claim_hash: first.get(10).ok()?,
        claim_binding_hash: first.get(11).ok()?,
        draft_id: first.get(12).ok()?,
        body: first.get(13).ok()?,
        draft_status: first.get(14).ok()?,
        delivery_state: first.get(15).ok()?,
        outbox_receipt: first.get(16).ok()?,
        qualification_id: first.get(17).ok()?,
        project_id: first.get(18).ok()?,
        contact_id: first.get(19).ok()?,
        namespace: first.get(20).ok()?,
        source_id: first.get(21).ok()?,
        binding_hash: first.get(22).ok()?,
        qualification_account: first.get(23).ok()?,
        qualification_provider: first.get(24).ok()?,
        peer_id: first.get(25).ok()?,
        qualification_conversation: first.get(26).ok()?,
        conversation_provider: first.get(27).ok()?,
        conversation_account: first.get(28).ok()?,
        conversation_peer: first.get(29).ok()?,
    };
    // Even identical duplicate rows remain unproven here: no arbitrary
    // receipt selection or accidental deduplication of distinct operations.
    if rows.next().ok()?.is_some() {
        return None;
    }
    Some(r)
}

fn exact_mirror(
    db: &Connection,
    owner: &AdmittedOwner<'_>,
    row: &InboxRow,
    receipt: &Receipt,
    native_id: &str,
) -> Option<()> {
    let id = if row.account_ref.starts_with("max:") {
        format!(
            "{}|{}:{}",
            row.account_ref, receipt.conversation_peer, native_id
        )
    } else {
        format!("max-{}-{}", receipt.conversation_peer, native_id)
    };
    let mut stmt = db
        .prepare(
            "SELECT direction,conversation_id,body FROM messages
        WHERE user_id=?1 AND source='max' AND message_id=?2 AND deleted_at IS NULL
        ORDER BY received_at DESC LIMIT 2",
        )
        .ok()?;
    let mut rows = stmt.query(params![owner.user_id(), id]).ok()?;
    let current = rows.next().ok()??;
    let direction: String = current.get(0).ok()?;
    let conversation: String = current.get(1).ok()?;
    let body: String = current.get(2).ok()?;
    if direction != "outgoing"
        || conversation != row.conversation_id
        || body != receipt.body
        || rows.next().ok()?.is_some()
    {
        return None;
    }
    Some(())
}

fn verified_link(
    db: &Connection,
    owner: &AdmittedOwner<'_>,
    row: &InboxRow,
    current: &CurrentRow,
) -> Option<Value> {
    let native_id = current.provider_reply_to.as_deref()?;
    if row.has_alias
        || row.source != "max"
        || row.conversation_source != "max"
        || current.rowid != row.rowid
        || current.conversation_id != row.conversation_id
        || current.direction != "incoming"
        || strip(&row.conversation_id).is_empty()
        || strip(&row.message_id).is_empty()
        || !(row.account_ref == "max"
            || row
                .account_ref
                .strip_prefix("max:")
                .is_some_and(|s| !strip(s).is_empty()))
        || native_id.is_empty()
        || native_id.len() > 256
        || !native_id.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let receipt = exact_receipt(db, owner, row, native_id)?;
    // Legacy Store.message() truncates the outgoing mirror body to 65,536
    // Unicode codepoints before comparison with the full draft. Do not
    // link a longer otherwise valid canonical receipt.
    if receipt.body.chars().take(65_537).count() > 65_536 {
        return None;
    }
    let op = canonical_operation(&receipt.operation_json)?;
    if [
        &receipt.task_id,
        &receipt.actor_id,
        &receipt.operation_id,
        &receipt.project_id,
        &receipt.contact_id,
        &receipt.namespace,
        &receipt.source_id,
        &receipt.draft_id,
        &receipt.peer_id,
        &receipt.body,
    ]
    .iter()
    .any(|s| strip(s).is_empty())
        || receipt.version < 1
        || receipt.version != receipt.mandate_version
        || receipt.account_ref != row.account_ref
        || receipt.channel.to_ascii_lowercase() != "max"
        || receipt.operation_status != "reserved"
        || receipt.claim_hash != receipt.operation_hash
        || receipt.claim_binding_hash != receipt.binding_hash
        || receipt.draft_status != "approved"
        || receipt.delivery_state != "delivered"
        || receipt.outbox_receipt != native_id
        || receipt.qualification_account != row.account_ref
        || receipt.qualification_provider.to_ascii_lowercase() != "max"
        || receipt.qualification_conversation != row.conversation_id
        || receipt.conversation_provider != "max"
        || receipt.conversation_account != row.account_ref
        || receipt.conversation_peer != receipt.peer_id
        || hash(&receipt.operation_json) != receipt.operation_hash
        || !valid_hash(&receipt.binding_hash)
    {
        return None;
    }
    let expected = [
        ("operation_id", receipt.operation_id.as_str()),
        ("task_id", receipt.task_id.as_str()),
        ("actor_id", receipt.actor_id.as_str()),
        ("account_ref", row.account_ref.as_str()),
        ("channel", "max"),
        ("conversation_id", row.conversation_id.as_str()),
        ("recipient_id", receipt.peer_id.as_str()),
        ("qualification_id", receipt.qualification_id.as_str()),
        ("catalog_binding_hash", receipt.binding_hash.as_str()),
    ];
    if expected
        .iter()
        .any(|(key, value)| op[*key].as_str() != Some(*value))
        || op["mandate_version"].as_i64() != Some(receipt.mandate_version)
        || op["content_sha256"].as_str() != Some(hash(&receipt.body).as_str())
    {
        return None;
    }
    exact_mirror(db, owner, row, &receipt, native_id)?;
    let scopes = super::nonmax_association::read_task_scopes(db, owner, row, "max").ok()?;
    let mut matching = scopes.iter().filter(|s| s.task_id == receipt.task_id);
    let scope = matching.next()?;
    if matching.next().is_some()
        || scope.actor_id != receipt.actor_id
        || scope.project_id != receipt.project_id
        || scope.version != receipt.mandate_version
        || scope.provider != "max"
        || scope.account_ref != row.account_ref
        || scope.conversation_id != row.conversation_id
        || scope.contact_id != receipt.contact_id
        || scope.source_namespace != receipt.namespace
        || scope.source_id != receipt.source_id
    {
        return None;
    }
    Some(
        json!({"status":"linked","reason":"exact_replied_to_operation","task_id":receipt.task_id,
        "operation_id":receipt.operation_id,"contact_id":receipt.contact_id,"source_namespace":receipt.namespace,
        "source_id":receipt.source_id,"provider_message_id":native_id}),
    )
}

pub(super) fn resolve(
    db: &Connection,
    owner: &AdmittedOwner<'_>,
    row: &InboxRow,
    current: &CurrentRow,
) -> Result<Value, AssociationUnavailable> {
    verified_link(db, owner, row, current).ok_or(AssociationUnavailable::ExactReplyNeedsResolver)
}
