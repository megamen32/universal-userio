//! Candidate existing browser-displayed draft marker effect only. Separate
//! from ReadStore, not a notification, approval, send, receipt or expiry.
//! No route, writable runtime constructor, or new owner admission.
use crate::AdmittedOwner;
use rusqlite::{params, Connection, TransactionBehavior};
use std::collections::HashSet;

#[derive(Debug)]
pub(crate) enum DraftBrowserMarkError {
    InvalidClock,
    Conflict,
    Storage(rusqlite::Error),
}

impl From<rusqlite::Error> for DraftBrowserMarkError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error)
    }
}

/// Existing owner-wide browser marker admission and the exact already-decoded
/// string arguments. Only the fictional tests below construct this fact.
/// Future HTTP ingress retains the existing JSON/string conversion and gate.
pub(crate) struct AdmittedBrowserDraftMark<'a> {
    owner: &'a AdmittedOwner<'a>,
    ids: &'a [String],
}

/// Separate writable effect. No production constructor; ReadStore is unchanged.
pub(crate) struct DraftBrowserMarkEffect<'a> {
    connection: &'a mut Connection,
}

fn normalize(ids: &[String]) -> Vec<&str> {
    let mut seen = HashSet::new();
    ids.iter()
        // Python str.strip includes the four information separators as well
        // as Unicode whitespace. The legacy HTTP caller already stringifies.
        .map(|id| {
            id.trim_matches(|c: char| c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c))
        })
        .filter(|id| !id.is_empty() && seen.insert(*id))
        .take(200)
        .collect()
}

impl DraftBrowserMarkEffect<'_> {
    /// Match SQLiteUserIOStore.mark_drafts_browser_notified after existing
    /// endpoint admission. Exactly one provided clock sample for the batch.
    /// No other field changes; preserve already marked and non-proposed rows.
    /// A count is returned only after commit; error rolls back all changes.
    pub(crate) fn apply(
        &mut self,
        admitted: &AdmittedBrowserDraftMark<'_>,
        now: f64,
    ) -> Result<usize, DraftBrowserMarkError> {
        let ids = normalize(admitted.ids);
        if ids.is_empty() {
            return Ok(0);
        }
        if !now.is_finite() {
            return Err(DraftBrowserMarkError::InvalidClock);
        }
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut changed = 0;
        {
            let mut stmt = tx.prepare(include_str!("draft_browser_mark.sql"))?;
            for id in ids {
                let count = stmt.execute(params![now, admitted.owner.user_id(), id])?;
                // Legacy schema has unique (user_id,id). A malformed schema
                // must not report a successful duplicate mark.
                if count > 1 {
                    return Err(DraftBrowserMarkError::Conflict);
                }
                changed += count;
            }
        }
        tx.commit()?;
        Ok(changed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ReadStore;

    fn fixture() -> Connection {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(include_str!(
            "../tests/fixtures/draft_notification_read.sql"
        ))
        .unwrap();
        db
    }

    fn apply(
        db: &mut Connection,
        owner: &AdmittedOwner<'_>,
        ids: &[String],
        now: f64,
    ) -> Result<usize, DraftBrowserMarkError> {
        DraftBrowserMarkEffect { connection: db }
            .apply(&AdmittedBrowserDraftMark { owner, ids }, now)
    }

    fn strings(ids: &[&str]) -> Vec<String> {
        ids.iter().map(|id| (*id).into()).collect()
    }

    #[test]
    fn exact_owner_proposed_only_idempotent_and_limit() {
        let mut db = fixture();
        for n in 0..205 {
            db.execute(
                "INSERT INTO drafts VALUES ('owner-a',?1,'chat-a','fictional','proposed',NULL,NULL)",
                [format!("bulk-{n}")],
            )
            .unwrap();
        }
        let owner = AdmittedOwner::from_admission("owner-a").unwrap();
        let other = AdmittedOwner::from_admission("owner-b").unwrap();
        let ids = strings(&[
            "  same ",
            "\u{1c}",
            "\u{2003}pending-receipt\u{1f}",
            "same",
            "seen",
            "approved",
            "rejected",
            "missing",
            "foreign-only",
        ]);
        assert_eq!(apply(&mut db, &owner, &ids, 12.5).unwrap(), 2);
        assert_eq!(apply(&mut db, &owner, &ids, 14.0).unwrap(), 0);
        assert_eq!(
            apply(&mut db, &other, &strings(&["same", "bulk-0"]), 15.0).unwrap(),
            0
        );
        let bulk: Vec<String> = (0..205).map(|n| format!("bulk-{n}")).collect();
        let mut repeated = vec![bulk[0].clone()];
        repeated.extend(bulk);
        assert_eq!(apply(&mut db, &owner, &repeated, 16.0).unwrap(), 200);
        assert_eq!(
            apply(&mut db, &owner, &strings(&["", " ", "\u{1c}"]), f64::NAN).unwrap(),
            0
        );
        assert!(matches!(
            apply(&mut db, &owner, &strings(&["bulk-200"]), f64::NAN),
            Err(DraftBrowserMarkError::InvalidClock)
        ));
        let store = ReadStore { connection: db };
        assert!(store.draft_browser_notified(&owner, "same").unwrap());
        assert_eq!(
            store
                .connection
                .query_row(
                    "SELECT browser_notified_at FROM drafts WHERE user_id='owner-a' AND id='same'",
                    [],
                    |row| row.get::<_, f64>(0),
                )
                .unwrap(),
            12.5
        );
        assert!(store.draft_browser_notified(&owner, "seen").unwrap());
        assert!(!store.draft_browser_notified(&owner, "approved").unwrap());
        assert!(!store.draft_browser_notified(&owner, "bulk-200").unwrap());
        assert!(!store
            .draft_browser_notified(&other, "foreign-only")
            .unwrap());
        assert!(store
            .draft_notification_candidate(&owner, "same")
            .unwrap()
            .is_none());
    }

    #[test]
    fn trigger_failure_rolls_back_both_marks() {
        let mut db = fixture();
        db.execute_batch(
            "CREATE TRIGGER fixture_fail AFTER UPDATE ON drafts
             WHEN NEW.id='pending-receipt'
             BEGIN SELECT RAISE(FAIL,'fictional rollback'); END;",
        )
        .unwrap();
        let owner = AdmittedOwner::from_admission("owner-a").unwrap();
        let ids = strings(&["same", "pending-receipt"]);
        assert!(matches!(
            apply(&mut db, &owner, &ids, 42.0),
            Err(DraftBrowserMarkError::Storage(_))
        ));
        let unmarked: i64 = db
            .query_row(
                "SELECT count(*) FROM drafts WHERE user_id='owner-a' AND id IN
             ('same','pending-receipt') AND browser_notified_at IS NULL",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(unmarked, 2);
        db.execute_batch("DROP TRIGGER fixture_fail").unwrap();
        assert_eq!(apply(&mut db, &owner, &ids, 43.0).unwrap(), 2);
    }
}
