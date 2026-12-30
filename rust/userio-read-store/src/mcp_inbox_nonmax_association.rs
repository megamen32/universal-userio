//! Exact stored-only non-MAX branch of legacy task reply association.
//! UserIOStoreTaskReplyReaders.read_operation_receipts returns empty BEFORE
//! receipt SQL for provider != max. This does not imply absent task scope:
//! read the exact legacy scope query, and only then project its two actual
//! no-exact-receipt outcomes. MAX receipt proof remains unavailable.
use super::{strip, AssociationUnavailable, CurrentRow, InboxRow};
use crate::AdmittedOwner;
use rusqlite::{params, Connection};
use serde_json::{json, Value};

const TASK_SCOPES_SQL: &str =
    "SELECT DISTINCT m.task_id,m.actor_id,m.account_ref,m.channel,m.version,
                   o.mandate_version,d.conversation_id,q.project_id,q.catalog_contact_id,
                   q.catalog_namespace,q.catalog_record_id
            FROM task_mandate_draft_claims c
            JOIN task_mandates m ON m.user_id=c.user_id AND m.id=c.mandate_id
            JOIN task_mandate_operations o ON o.user_id=c.user_id
                 AND o.mandate_id=c.mandate_id AND o.operation_id=c.operation_id
            JOIN task_contact_qualifications q ON q.user_id=c.user_id
                 AND q.id=c.qualification_id
            JOIN drafts d ON d.user_id=c.user_id AND d.id=c.draft_id
            WHERE c.user_id=? AND d.conversation_id=?
              AND m.account_ref=? AND lower(m.channel)=lower(?)
              AND c.operation_hash=o.operation_hash
              AND c.binding_hash=q.binding_hash
              AND m.version=o.mandate_version
              AND q.account_ref=m.account_ref AND lower(q.provider)=lower(m.channel)
              AND q.conversation_id=d.conversation_id LIMIT 101";

/// The legacy resolver converts every scope row before deciding. Bound the
/// read and check the same fields; malformed/missing/overbound proof is
/// unavailable, never interpreted as an empty scope set.
fn read_task_scopes(
    db: &Connection,
    owner: &AdmittedOwner<'_>,
    row: &InboxRow,
    provider: &str,
) -> Result<bool, AssociationUnavailable> {
    use AssociationUnavailable::ScopeEvidenceUnavailable;
    let mut statement = db
        .prepare(TASK_SCOPES_SQL)
        .map_err(|_| ScopeEvidenceUnavailable)?;
    let mut rows = statement
        .query(params![
            owner.user_id(),
            &row.conversation_id,
            &row.account_ref,
            provider
        ])
        .map_err(|_| ScopeEvidenceUnavailable)?;
    let mut count = 0;
    while let Some(scope) = rows.next().map_err(|_| ScopeEvidenceUnavailable)? {
        count += 1;
        if count > 100 {
            return Err(ScopeEvidenceUnavailable);
        }
        // Never skip an invalid row to create an apparently valid non-link.
        for index in [0, 1, 2, 3, 6, 7, 8, 9, 10] {
            let _: String = scope.get(index).map_err(|_| ScopeEvidenceUnavailable)?;
        }
        let _: i64 = scope.get(5).map_err(|_| ScopeEvidenceUnavailable)?;
    }
    Ok(count != 0)
}

pub(super) fn resolve(
    db: &Connection,
    owner: &AdmittedOwner<'_>,
    row: &InboxRow,
    current: &CurrentRow,
) -> Result<Value, AssociationUnavailable> {
    use AssociationUnavailable::{
        AliasOrInvalidIdentity, AmbiguousOrNoncanonical, ExactReplyNeedsResolver,
    };
    if row.has_alias
        || !row.conversation_source.is_ascii()
        || !row.source.is_ascii()
        || [
            &row.conversation_id,
            &row.message_id,
            &row.account_ref,
            &row.conversation_source,
        ]
        .iter()
        .any(|s| strip(s).is_empty())
    {
        return Err(AliasOrInvalidIdentity);
    }
    let provider = row.conversation_source.to_ascii_lowercase();
    if current.rowid != row.rowid
        || current.conversation_id != row.conversation_id
        || current.direction != "incoming"
        || row.source.to_ascii_lowercase() != provider
        || current
            .provider_reply_to
            .as_deref()
            .map_or(true, |s| strip(s).is_empty())
    {
        return Err(AmbiguousOrNoncanonical);
    }
    // Never use the non-MAX early return for an unresolved MAX receipt.
    if provider == "max" {
        return Err(ExactReplyNeedsResolver);
    }
    let has_scopes = read_task_scopes(db, owner, row, &provider)?;
    // Actual legacy rule given the proven non-MAX empty receipt branch.
    Ok(if has_scopes {
        json!({"status":"unresolved","reason":"no_exact_replied_to_operation"})
    } else {
        json!({"status":"denied","reason":"orphan_reply_target"})
    })
}
