//! Candidate local draft expiry lifecycle effect. No provider, sends, public
//! authority or production constructor. ReadStore remains read-only.
//! Conversation reads currently invoke this owner-wide lifecycle after the
//! existing admission; a real service adapter must preserve that exact scope.

use crate::AdmittedOwner;
use rusqlite::{
    params, params_from_iter, types::Value, Connection, Transaction, TransactionBehavior,
};
use std::collections::HashSet;
use std::fmt::Write as _;

const DRAFT_RETENTION_SECONDS: f64 = 3.0 * 24.0 * 60.0 * 60.0;

#[derive(Debug)]
pub(crate) enum DraftExpiryError {
    InvalidClock,
    InvalidDraftIds,
    ScopeMismatch,
    Conflict,
    Storage(rusqlite::Error),
}

impl From<rusqlite::Error> for DraftExpiryError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error)
    }
}

/// Existing owner-wide lifecycle scope; never a delegated conversation grant.
/// Private fields: only synthetic tests construct this candidate token.
pub(crate) struct AdmittedDraftExpiry<'a> {
    owner: &'a AdmittedOwner<'a>,
}

impl<'a> AdmittedDraftExpiry<'a> {
    /// An existing owner-wide token must bind to the exact admitted owner
    /// instance. This does not construct an expiry scope from an owner.
    pub(crate) fn matches_owner(&self, owner: &AdmittedOwner<'_>) -> bool {
        std::ptr::eq(self.owner, owner)
    }

    /// Synthetic-only fixture helper; no production token constructor.
    #[cfg(test)]
    pub(crate) fn for_synthetic_fixture(owner: &'a AdmittedOwner<'a>) -> Self {
        Self { owner }
    }
}

/// Compose the existing expiry effect only when the caller provides its
/// already admitted owner-wide token for this exact owner. No new scope,
/// listener, or writable runtime constructor.
pub(crate) fn apply_owner_expiry(
    connection: &mut Connection,
    admitted: &AdmittedDraftExpiry<'_>,
    owner: &AdmittedOwner<'_>,
    now: f64,
) -> Result<usize, DraftExpiryError> {
    if !admitted.matches_owner(owner) {
        return Err(DraftExpiryError::ScopeMismatch);
    }
    DraftExpiryEffect { connection }.apply(admitted, now)
}

/// Same owner-wide expiry stage inside an already-owned transaction. This
/// mirrors the legacy store's in-transaction branch and does not commit or
/// create admission. Failure belongs to the caller's rollback boundary.
pub(crate) fn stage_owner_expiry(
    transaction: &Transaction<'_>,
    admitted: &AdmittedDraftExpiry<'_>,
    owner: &AdmittedOwner<'_>,
    now: f64,
) -> Result<usize, DraftExpiryError> {
    if !admitted.matches_owner(owner) {
        return Err(DraftExpiryError::ScopeMismatch);
    }
    stage_expiry(transaction, admitted, now)
}

#[cfg(test)]
pub(crate) fn apply_existing_owner_expiry(
    connection: &mut Connection,
    admitted: &AdmittedDraftExpiry<'_>,
    owner: &AdmittedOwner<'_>,
    now: f64,
) -> Result<usize, DraftExpiryError> {
    apply_owner_expiry(connection, admitted, owner, now)
}

/// Separate writable effect; no access via ReadStore and no production
/// constructor. The top-level effect uses an immediate transaction; nested
/// caller-owned transactions are deliberately not activated by this candidate.
pub(crate) struct DraftExpiryEffect<'a> {
    connection: &'a mut Connection,
}

fn compact_ascii_ids(ids: &[String]) -> Result<String, DraftExpiryError> {
    let utf8 = serde_json::to_string(ids).map_err(|_| DraftExpiryError::InvalidDraftIds)?;
    // Match json.dumps(..., separators=(",", ":"), ensure_ascii=True) for
    // valid string IDs, including non-ASCII and supplementary scalars.
    let mut ascii = String::new();
    for c in utf8.chars() {
        if (c as u32) < 0x7f {
            ascii.push(c);
        } else {
            let mut buffer = [0_u16; 2];
            for unit in c.encode_utf16(&mut buffer).iter().copied() {
                let _ = write!(ascii, "\\u{unit:04x}");
            }
        }
    }
    Ok(ascii)
}

impl DraftExpiryEffect<'_> {
    /// Exact permitted expiry store transaction, with strict malformed JSON
    /// refusal and rowcount CAS checks. No send lease/receipt state is modified.
    pub(crate) fn apply(
        &mut self,
        admitted: &AdmittedDraftExpiry<'_>,
        now: f64,
    ) -> Result<usize, DraftExpiryError> {
        // Preserve the existing early clock refusal before opening a tx.
        expiry_cutoff(now)?;
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let changed = stage_expiry(&tx, admitted, now)?;
        tx.commit()?;
        Ok(changed)
    }
}

fn expiry_cutoff(now: f64) -> Result<f64, DraftExpiryError> {
    let cutoff = now - DRAFT_RETENTION_SECONDS;
    if !now.is_finite() || !cutoff.is_finite() {
        return Err(DraftExpiryError::InvalidClock);
    }
    Ok(cutoff)
}

fn stage_expiry(
    tx: &Transaction<'_>,
    admitted: &AdmittedDraftExpiry<'_>,
    now: f64,
) -> Result<usize, DraftExpiryError> {
    let cutoff = expiry_cutoff(now)?;
    let owner = admitted.owner.user_id();
    let expired_ids: Vec<String> = {
        let mut stmt = tx.prepare(
            "SELECT d.id FROM drafts d WHERE d.user_id=?1 AND d.status='proposed'
                 AND d.created_at<=?2 AND NOT EXISTS (
                     SELECT 1 FROM workspace_triage t WHERE t.user_id=d.user_id
                     AND t.selected_draft_id=d.id AND t.send_state IN ('sending','sent'))",
        )?;
        let rows = stmt.query_map(params![owner, cutoff], |row| row.get(0))?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    if expired_ids.is_empty() {
        return Ok(0);
    }
    let expired: HashSet<&str> = expired_ids.iter().map(String::as_str).collect();
    let triage: Vec<(i64, String, Option<String>)> = {
        let mut stmt = tx.prepare(
            "SELECT event_seq,draft_ids_json,selected_draft_id FROM workspace_triage
                 WHERE user_id=?1 AND send_state='none'",
        )?;
        let rows = stmt.query_map(params![owner], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    // Validate every relevant JSON row in the transaction; malformed non-string/list data is
    // not an admissible draft ID list. Refuse rather than coerce/delete.
    for (event_seq, raw_ids, selected) in triage {
        let mut ids: Vec<String> =
            serde_json::from_str(if raw_ids.is_empty() { "[]" } else { &raw_ids })
                .map_err(|_| DraftExpiryError::InvalidDraftIds)?;
        let previous_len = ids.len();
        ids.retain(|id| !expired.contains(id.as_str()));
        let selected_expired = expired.contains(selected.as_deref().unwrap_or(""));
        if ids.len() != previous_len || selected_expired {
            let kept = compact_ascii_ids(&ids)?;
            let selected = if selected_expired { None } else { selected };
            let changed = tx.execute(
                "UPDATE workspace_triage SET draft_ids_json=?1,selected_draft_id=?2
                     WHERE user_id=?3 AND event_seq=?4 AND send_state='none'",
                params![kept, selected, owner, event_seq],
            )?;
            if changed != 1 {
                return Err(DraftExpiryError::Conflict);
            }
        }
    }
    // Match the existing parameterized bulk deletes with one owner scope.
    // Never allow a changed draft state to leave its dependent rows deleted.
    let placeholders = (0..expired_ids.len())
        .map(|_| "?")
        .collect::<Vec<_>>()
        .join(",");
    let mut values = Vec::with_capacity(expired_ids.len() + 2);
    values.push(Value::Text(owner.to_owned()));
    values.extend(expired_ids.iter().cloned().map(Value::Text));
    tx.execute(
        &format!(
            "DELETE FROM draft_context_snapshots WHERE user_id=? AND draft_id IN ({placeholders})"
        ),
        params_from_iter(values.iter()),
    )?;
    tx.execute(
        &format!(
            "DELETE FROM draft_reply_origins WHERE user_id=? AND draft_id IN ({placeholders})"
        ),
        params_from_iter(values.iter()),
    )?;
    values.push(Value::Real(cutoff));
    let changed = tx.execute(
        &format!(
                "DELETE FROM drafts WHERE user_id=? AND id IN ({placeholders})
                      AND status='proposed' AND created_at<=? AND NOT EXISTS (
                          SELECT 1 FROM workspace_triage t WHERE t.user_id=drafts.user_id
                          AND t.selected_draft_id=drafts.id AND t.send_state IN ('sending','sent'))"
            ),
        params_from_iter(values.iter()),
    )?;
    if changed != expired_ids.len() {
        return Err(DraftExpiryError::Conflict);
    }
    Ok(changed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> Connection {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(include_str!("../tests/fixtures/draft_expiry.sql"))
            .unwrap();
        db
    }

    fn apply(
        db: &mut Connection,
        owner: &AdmittedOwner<'_>,
        now: f64,
    ) -> Result<usize, DraftExpiryError> {
        let admitted = AdmittedDraftExpiry { owner };
        DraftExpiryEffect { connection: db }.apply(&admitted, now)
    }

    fn rows(db: &Connection, sql: &str) -> Vec<String> {
        let mut stmt = db.prepare(sql).unwrap();
        let rows = stmt.query_map([], |r| r.get(0)).unwrap();
        rows.collect::<rusqlite::Result<_>>().unwrap()
    }

    fn snapshot(db: &Connection) -> Vec<Vec<String>> {
        [
            "SELECT user_id||'|'||id||'|'||status||'|'||created_at FROM drafts ORDER BY user_id,id",
            "SELECT user_id||'|'||event_seq||'|'||draft_ids_json||'|'||COALESCE(selected_draft_id,'<null>')||'|'||send_state FROM workspace_triage ORDER BY user_id,event_seq",
            "SELECT user_id||'|'||draft_id||'|'||context_json FROM draft_context_snapshots ORDER BY user_id,draft_id",
            "SELECT user_id||'|'||draft_id||'|'||account_ref FROM draft_reply_origins ORDER BY user_id,draft_id",
        ].iter().map(|sql| rows(db,sql)).collect()
    }

    #[test]
    fn exact_cutoff_protected_terminal_owners_and_idempotency() {
        let mut db = fixture();
        let owner = AdmittedOwner::from_admission("owner-a").unwrap();
        let before = snapshot(&db);
        assert_eq!(apply(&mut db, &owner, 300_000.0).unwrap(), 2);
        let after = snapshot(&db);
        for index in [0, 2, 3] {
            let expected: Vec<_> = before[index]
                .iter()
                .filter(|row| {
                    !row.starts_with("owner-a|old|") && !row.starts_with("owner-a|boundary|")
                })
                .cloned()
                .collect();
            assert_eq!(after[index], expected);
        }
        assert_eq!(
            after[1],
            vec![
                "owner-a|1|[\"fresh\",\"\\u00e9clair\"]|<null>|none",
                "owner-a|2|[\"protected-sending\",\"old\"]|protected-sending|sending",
                "owner-a|3|[\"protected-sent\",\"boundary\"]|protected-sent|sent",
                "owner-a|4|[ \"fresh\" ]|fresh|none",
                "owner-a|5|[\"fresh\"]|fresh|none",
                "owner-b|1|[\"old\"]|old|none",
            ]
        );
        assert_eq!(apply(&mut db, &owner, 300_000.0).unwrap(), 0);
        assert_eq!(snapshot(&db), after);
        let absent = AdmittedOwner::from_admission("absent").unwrap();
        assert_eq!(apply(&mut db, &absent, 300_000.0).unwrap(), 0);
        assert_eq!(snapshot(&db), after);
    }

    #[test]
    fn failed_delete_and_cas_conflict_roll_back_related_rows() {
        let mut db = fixture();
        let owner = AdmittedOwner::from_admission("owner-a").unwrap();
        let before = snapshot(&db);
        db.execute_batch(
            "CREATE TRIGGER expiry_failure AFTER DELETE ON drafts WHEN OLD.id='old'
                          BEGIN SELECT RAISE(FAIL,'synthetic rollback fixture'); END;",
        )
        .unwrap();
        assert!(matches!(
            apply(&mut db, &owner, 300_000.0),
            Err(DraftExpiryError::Storage(_))
        ));
        assert_eq!(snapshot(&db), before);
        db.execute_batch("DROP TRIGGER expiry_failure;
                          CREATE TRIGGER expiry_conflict AFTER DELETE ON draft_context_snapshots WHEN OLD.draft_id='old'
                          BEGIN UPDATE drafts SET status='sending' WHERE user_id=OLD.user_id AND id=OLD.draft_id; END;").unwrap();
        assert!(matches!(
            apply(&mut db, &owner, 300_000.0),
            Err(DraftExpiryError::Conflict)
        ));
        assert_eq!(snapshot(&db), before);
        db.execute_batch("DROP TRIGGER expiry_conflict;
                          CREATE TRIGGER expiry_lease_conflict AFTER DELETE ON draft_context_snapshots WHEN OLD.draft_id='old'
                          BEGIN UPDATE workspace_triage SET selected_draft_id=OLD.draft_id,send_state='sending'
                                WHERE user_id=OLD.user_id AND event_seq=1; END;").unwrap();
        assert!(matches!(
            apply(&mut db, &owner, 300_000.0),
            Err(DraftExpiryError::Conflict)
        ));
        assert_eq!(snapshot(&db), before);
        db.execute_batch("DROP TRIGGER expiry_lease_conflict;")
            .unwrap();
        assert_eq!(apply(&mut db, &owner, 300_000.0).unwrap(), 2);
    }

    #[test]
    fn malformed_ids_and_invalid_clock_fail_closed_without_deleting() {
        let mut db = fixture();
        let owner = AdmittedOwner::from_admission("owner-a").unwrap();
        db.execute_batch("UPDATE workspace_triage SET draft_ids_json='[1]' WHERE user_id='owner-a' AND event_seq=5;").unwrap();
        let before = snapshot(&db);
        assert!(matches!(
            apply(&mut db, &owner, 300_000.0),
            Err(DraftExpiryError::InvalidDraftIds)
        ));
        assert_eq!(snapshot(&db), before);
        assert!(matches!(
            apply(&mut db, &owner, f64::NAN),
            Err(DraftExpiryError::InvalidClock)
        ));
        assert_eq!(snapshot(&db), before);
    }
}
