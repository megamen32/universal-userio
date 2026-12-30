//! SQLiteUserIOStore.reject: existing owner-local status-only transaction.
//! Uses the existing core pure rejection plan and the same schema; no owner
//! selection, new authority, send, approval, receipt mutation or deletion.
use crate::AdmittedOwner;
use rusqlite::{params, Connection, OptionalExtension};
use userio_core::draft_rejection_transition::{
    plan_draft_rejection, DraftRejectionError, DraftRejectionPlan, DraftRejectionProjection,
    DraftRejectionSnapshot,
};

#[derive(Debug)]
pub(crate) enum DraftRejectionStoreError {
    Transition(DraftRejectionError),
    Storage(rusqlite::Error),
}

impl From<DraftRejectionError> for DraftRejectionStoreError {
    fn from(error: DraftRejectionError) -> Self {
        Self::Transition(error)
    }
}
impl From<rusqlite::Error> for DraftRejectionStoreError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error)
    }
}

/// Translate the existing bounded transaction directly. The caller supplies
/// the existing authorized owner and its selected writable connection, not a
/// new owner or a default. ReadStore remains read-only. This internal source
/// is not wired to a public handler or a production database.
pub(crate) fn reject_draft(
    connection: &mut Connection,
    owner: &AdmittedOwner<'_>,
    draft_id: &str,
) -> Result<DraftRejectionProjection, DraftRejectionStoreError> {
    let tx = connection.transaction()?;
    let row: Option<(String, String, String, String)> = tx
        .query_row(
            include_str!("draft_rejection_select.sql"),
            params![owner.user_id(), draft_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()?;
    let snapshot = row.as_ref().map(
        |(id, conversation_id, body, status)| DraftRejectionSnapshot {
            id,
            conversation_id,
            body,
            status,
        },
    );
    let plan = plan_draft_rejection(snapshot)?;
    match plan {
        DraftRejectionPlan::Unchanged(reply) => {
            tx.commit()?;
            Ok(reply)
        }
        DraftRejectionPlan::Conditional(plan) => {
            let changed = tx.execute(
                include_str!("draft_rejection_update.sql"),
                params![owner.user_id(), draft_id],
            )?;
            if changed != 1 {
                return Err(DraftRejectionError::ChangedDuringRejection.into());
            }
            tx.commit()?;
            Ok(plan.project_observed_rejection(changed)?)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    fn fixture() -> Connection {
        let connection = Connection::open_in_memory().unwrap();
        connection
            .execute_batch(include_str!("../tests/fixtures/draft_rejection_store.sql"))
            .unwrap();
        connection
    }
    fn response(result: Result<DraftRejectionProjection, DraftRejectionStoreError>) -> Value {
        match result {
            Ok(draft) => json!({"ok":true,"draft":{
                "id":draft.id,"conversation_id":draft.conversation_id,"body":draft.body,
                "status":draft.status,"receipt":draft.receipt,"replayed":draft.replayed,
            }}),
            Err(DraftRejectionStoreError::Transition(error)) => json!({
                "ok":false,"error_type":error.legacy_error_type(),"error":error.message()
            }),
            Err(error) => panic!("unexpected storage error: {error:?}"),
        }
    }

    #[test]
    fn exact_existing_store_rejection_vectors() {
        let cases: Vec<Value> = serde_json::from_str(include_str!(
            "../../userio-core/tests/fixtures/draft_rejection_transition.json"
        ))
        .unwrap();
        let owner = AdmittedOwner::from_admission("fixture-owner").unwrap();
        for case in cases {
            let mut db = fixture();
            if let Some(status) = case["row_status"].as_str() {
                db.execute(
                    "INSERT INTO drafts VALUES (?1,?2,?3,?4,?5,?6)",
                    params![
                        "fixture-owner",
                        "fixture-draft",
                        "fixture-chat",
                        case["body"].as_str().unwrap(),
                        status,
                        case["receipt"].as_str()
                    ],
                )
                .unwrap();
            }
            if case["cas_failure"] == true {
                db.execute_batch(
                    "CREATE TRIGGER ignore_fixture_update BEFORE UPDATE OF status ON drafts
                  WHEN NEW.user_id='fixture-owner' BEGIN SELECT RAISE(IGNORE); END",
                )
                .unwrap();
            }
            let mut responses = Vec::new();
            let mut updates = Vec::new();
            for _ in 0..case["repeat"].as_u64().unwrap() {
                responses.push(response(reject_draft(&mut db, &owner, "fixture-draft")));
                updates.push(
                    db.query_row("SELECT COUNT(*) FROM state_changes", [], |r| {
                        r.get::<_, i64>(0)
                    })
                    .unwrap(),
                );
            }
            let post: Option<Value> = db
                .query_row(
                    "SELECT body,status,outbox_receipt FROM drafts WHERE user_id='fixture-owner'",
                    [],
                    |r| {
                        Ok(
                            json!({"body":r.get::<_,String>(0)?,"status":r.get::<_,String>(1)?,
                    "outbox_receipt":r.get::<_,Option<String>>(2)?}),
                        )
                    },
                )
                .optional()
                .unwrap();
            assert_eq!(
                json!({"responses":responses,"cumulative_status_updates":updates,
                "post_owner":post}),
                case["expected"],
                "{}",
                case["name"]
            );
            let foreign: (String, String, String) = db
                .query_row(
                    "SELECT body,status,outbox_receipt FROM drafts WHERE user_id='foreign-owner'",
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .unwrap();
            assert_eq!(
                foreign,
                (
                    "foreign body".into(),
                    "proposed".into(),
                    "foreign receipt".into()
                )
            );
        }
    }

    #[test]
    fn trigger_failure_rolls_back_status_and_audit() {
        let mut db = fixture();
        db.execute_batch(
            "INSERT INTO drafts VALUES ('fixture-owner','fixture-draft','fixture-chat',
            'fictional','proposed','receipt'); CREATE TRIGGER reject_failure AFTER UPDATE ON drafts
            WHEN NEW.user_id='fixture-owner' BEGIN SELECT RAISE(FAIL,'fictional failure'); END;",
        )
        .unwrap();
        let owner = AdmittedOwner::from_admission("fixture-owner").unwrap();
        assert!(matches!(
            reject_draft(&mut db, &owner, "fixture-draft"),
            Err(DraftRejectionStoreError::Storage(_))
        ));
        let state: String = db
            .query_row(
                "SELECT status FROM drafts WHERE user_id='fixture-owner'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(state, "proposed");
        let changes: i64 = db
            .query_row("SELECT count(*) FROM state_changes", [], |r| r.get(0))
            .unwrap();
        assert_eq!(changes, 0);
    }
}
