//! Pure phases of SQLiteUserIOStore.update_draft, after owner admission.
//! Reference: Python store.py at da66aab3. No identity selection, expiry,
//! transaction, row update, read receipt, send, model, or provider call.
//! The caller owns the verified owner/ID, expiry and locked selected row,
//! applies the proposed body compare-and-set, and observes its commit.

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DraftEditError {
    BodyRequired,
    DraftNotFound,
    OnlyProposed,
}

impl DraftEditError {
    pub fn message(self) -> &'static str {
        match self {
            Self::BodyRequired => "draft body is required",
            Self::DraftNotFound => "draft not found",
            Self::OnlyProposed => "only proposed drafts can be edited",
        }
    }

    pub fn legacy_error_type(self) -> &'static str {
        match self {
            Self::DraftNotFound => "KeyError",
            _ => "ValueError",
        }
    }
}

/// Nonempty normalized text. Construct before expiry/row lookup, matching
/// the legacy validation order; this is not permission to change a draft.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PreparedDraftEditBody(String);

pub fn prepare_draft_edit_body(raw: &str) -> Result<PreparedDraftEditBody, DraftEditError> {
    let text = raw.trim_matches(|c: char| {
        c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c)
    });
    if text.is_empty() {
        return Err(DraftEditError::BodyRequired);
    }
    Ok(PreparedDraftEditBody(text.to_owned()))
}

/// The existing transaction supplies these fields from its exact owner row
/// after expiry. This value does not establish a principal or authorize an
/// effect, and is never constructed by the candidate from a request ID.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DraftEditSnapshot<'a> {
    pub id: &'a str,
    pub conversation_id: &'a str,
    pub status: &'a str,
}

/// Plan one body-only conditional update, not a status/delivery transition.
/// Keep the selected row identity and normalized text immutable.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DraftEditPlan {
    id: String,
    conversation_id: String,
    body: String,
}

pub fn plan_draft_edit_after_expiry(
    prepared: PreparedDraftEditBody,
    selected_row: Option<DraftEditSnapshot<'_>>,
) -> Result<DraftEditPlan, DraftEditError> {
    let row = selected_row.ok_or(DraftEditError::DraftNotFound)?;
    if row.status != "proposed" {
        return Err(DraftEditError::OnlyProposed);
    }
    Ok(DraftEditPlan {
        id: row.id.to_owned(),
        conversation_id: row.conversation_id.to_owned(),
        body: prepared.0,
    })
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DraftEditProjection {
    pub id: String,
    pub conversation_id: String,
    pub body: String,
    pub status: &'static str,
    pub receipt: &'static str,
    pub replayed: bool,
}

impl DraftEditPlan {
    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn body(&self) -> &str {
        &self.body
    }

    /// The caller still binds its admitted owner and same selected ID in the
    /// existing SQL transaction; this constant only expresses the old CAS.
    pub fn expected_status(&self) -> &'static str {
        "proposed"
    }

    /// Pure projection after the caller has actually observed exactly one
    /// body update in the same committed transaction. No commit, readback or
    /// durable outcome is inferred from this function itself.
    pub fn project_observed_edit(
        self,
        changed_rows: usize,
    ) -> Result<DraftEditProjection, DraftEditError> {
        if changed_rows != 1 {
            return Err(DraftEditError::OnlyProposed);
        }
        Ok(DraftEditProjection {
            id: self.id,
            conversation_id: self.conversation_id,
            body: self.body,
            status: "proposed",
            // ReplyDraft returned by the existing edit does not copy any
            // stored receipt/replayed state and leaves all storage metadata alone.
            receipt: "",
            replayed: false,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    fn result_projection(result: Result<DraftEditProjection, DraftEditError>) -> Value {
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
    fn exact_existing_edit_validation_scope_independent_cas_and_response() {
        let cases: Value = serde_json::from_str(include_str!(
            "../tests/fixtures/draft_edit_transition.json"
        )).unwrap();
        for case in cases.as_array().unwrap() {
            let prepared = prepare_draft_edit_body(case["body"].as_str().unwrap());
            // Only a valid body reaches the existing expiry effect, and its
            // result supplies the later owner row. Effects are not run here.
            assert_eq!(json!(prepared.is_ok()), case["expected"]["expiry_called"]);
            let selected = if case["expired"] == true {
                None
            } else {
                case["row_status"].as_str().map(|status| DraftEditSnapshot {
                    id: "fixture-draft",
                    conversation_id: "fixture-chat",
                    status,
                })
            };
            let result = prepared
                .and_then(|body| plan_draft_edit_after_expiry(body, selected))
                .and_then(|plan| {
                    assert_eq!(plan.id(), "fixture-draft");
                    assert_eq!(plan.expected_status(), "proposed");
                    let changed = if case["cas_failure"] == true { 0 } else { 1 };
                    if changed == 1 {
                        assert_eq!(plan.body(), case["expected"]["post_owner"]["body"].as_str().unwrap());
                    }
                    plan.project_observed_edit(changed)
                });
            assert_eq!(
                result_projection(result),
                case["expected"]["response"],
                "{}", case["name"]
            );
        }
    }

    #[test]
    fn more_than_one_changed_row_cannot_project_success() {
        let plan = plan_draft_edit_after_expiry(
            prepare_draft_edit_body("fixture").unwrap(),
            Some(DraftEditSnapshot {
                id: "fixture-draft",
                conversation_id: "fixture-chat",
                status: "proposed",
            }),
        ).unwrap();
        assert_eq!(plan.project_observed_edit(2), Err(DraftEditError::OnlyProposed));
    }
}
