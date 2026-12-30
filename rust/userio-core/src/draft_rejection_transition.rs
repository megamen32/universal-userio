//! Pure phases of SQLiteUserIOStore.reject (Python at 15b1c24c).
//! The caller owns the verified owner/ID, existing transaction, exact
//! selected row and conditional update/commit/readback. No DB, auth,
//! provider, model, approval or send operation occurs in this module.

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DraftRejectionError {
    DraftNotFound,
    ChangedDuringRejection,
}

impl DraftRejectionError {
    pub fn message(self) -> &'static str {
        match self {
            Self::DraftNotFound => "draft not found",
            Self::ChangedDuringRejection => "draft changed during rejection",
        }
    }

    pub fn legacy_error_type(self) -> &'static str {
        match self {
            Self::DraftNotFound => "KeyError",
            Self::ChangedDuringRejection => "ValueError",
        }
    }
}

/// Facts from the already owner-scoped selected row, never request-derived
/// identity. The caller must not treat a pure plan as a grant or admission.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DraftRejectionSnapshot<'a> {
    pub id: &'a str,
    pub conversation_id: &'a str,
    pub body: &'a str,
    pub status: &'a str,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DraftRejectionProjection {
    pub id: String,
    pub conversation_id: String,
    pub body: String,
    pub status: String,
    pub receipt: &'static str,
    pub replayed: bool,
}

fn project(row: DraftRejectionSnapshot<'_>, status: &str) -> DraftRejectionProjection {
    DraftRejectionProjection {
        id: row.id.to_owned(),
        conversation_id: row.conversation_id.to_owned(),
        body: row.body.to_owned(),
        status: status.to_owned(),
        // Legacy reject always returns the default receipt/replayed values,
        // even for an already-approved row. It does not erase stored receipt.
        receipt: "",
        replayed: false,
    }
}

/// The legacy selector only writes for proposed rows. An existing other
/// status is returned unchanged with no write, including unknown legacy values.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum DraftRejectionPlan {
    Unchanged(DraftRejectionProjection),
    Conditional(ProposedDraftRejection),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProposedDraftRejection {
    projection: DraftRejectionProjection,
}

pub fn plan_draft_rejection(
    selected_row: Option<DraftRejectionSnapshot<'_>>,
) -> Result<DraftRejectionPlan, DraftRejectionError> {
    let row = selected_row.ok_or(DraftRejectionError::DraftNotFound)?;
    if row.status == "proposed" {
        Ok(DraftRejectionPlan::Conditional(ProposedDraftRejection {
            projection: project(row, "rejected"),
        }))
    } else {
        Ok(DraftRejectionPlan::Unchanged(project(row, row.status)))
    }
}

impl ProposedDraftRejection {
    pub fn id(&self) -> &str {
        &self.projection.id
    }

    pub fn expected_status(&self) -> &'static str {
        "proposed"
    }

    pub fn next_status(&self) -> &'static str {
        "rejected"
    }

    /// The caller still owns the admitted owner and same selected ID in the
    /// status-only CAS. This projection can only follow its actual observed
    /// single-row committed update, not an inferred durable outcome.
    pub fn project_observed_rejection(
        self,
        changed_rows: usize,
    ) -> Result<DraftRejectionProjection, DraftRejectionError> {
        if changed_rows != 1 {
            return Err(DraftRejectionError::ChangedDuringRejection);
        }
        Ok(self.projection)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    fn response(result: Result<DraftRejectionProjection, DraftRejectionError>) -> Value {
        match result {
            Ok(draft) => json!({
                "ok": true,
                "draft": {
                    "id": draft.id, "conversation_id": draft.conversation_id,
                    "body": draft.body, "status": draft.status,
                    "receipt": draft.receipt, "replayed": draft.replayed,
                },
            }),
            Err(error) => json!({
                "ok": false, "error_type": error.legacy_error_type(), "error": error.message(),
            }),
        }
    }

    #[test]
    fn exact_existing_proposed_only_rejection_and_unchanged_response() {
        let cases: Value = serde_json::from_str(include_str!(
            "../tests/fixtures/draft_rejection_transition.json"
        )).unwrap();
        for case in cases.as_array().unwrap() {
            let mut status = case["row_status"].as_str().map(str::to_owned);
            let mut writes = 0;
            let body = case["body"].as_str().unwrap();
            let repeat = case["repeat"].as_u64().unwrap() as usize;
            for step in 0..repeat {
                // Simulate the caller's current selected owner row from the
                // fictional fixture; no SQLite or write is performed here.
                let selected = status.as_deref().map(|status| DraftRejectionSnapshot {
                    id: "fixture-draft", conversation_id: "fixture-chat", body, status,
                });
                let result = match plan_draft_rejection(selected) {
                    Ok(DraftRejectionPlan::Unchanged(projected)) => {
                        assert_eq!(projected.status, status.as_deref().unwrap());
                        Ok(projected)
                    }
                    Ok(DraftRejectionPlan::Conditional(plan)) => {
                        assert_eq!(plan.id(), "fixture-draft");
                        assert_eq!(plan.expected_status(), "proposed");
                        assert_eq!(plan.next_status(), "rejected");
                        let changed = if case["cas_failure"] == true { 0 } else { 1 };
                        let result = plan.project_observed_rejection(changed);
                        if changed == 1 {
                            // Model only the externally observed committed
                            // state update for the next synthetic call.
                            writes += 1;
                            status = Some("rejected".to_owned());
                        }
                        result
                    }
                    Err(error) => Err(error),
                };
                assert_eq!(
                    response(result), case["expected"]["responses"][step],
                    "{}", case["name"]
                );
                assert_eq!(json!(writes), case["expected"]["cumulative_status_updates"][step]);
            }
            assert_eq!(json!(status), case["expected"]["post_owner"]["status"]);
        }
    }

    #[test]
    fn more_than_one_changed_row_cannot_project_rejection() {
        let DraftRejectionPlan::Conditional(plan) = plan_draft_rejection(Some(
            DraftRejectionSnapshot {
                id: "fixture-draft", conversation_id: "fixture-chat",
                body: "fixture", status: "proposed",
            },
        )).unwrap() else { panic!("expected conditional rejection plan") };
        assert_eq!(
            plan.project_observed_rejection(2),
            Err(DraftRejectionError::ChangedDuringRejection)
        );
    }
}
