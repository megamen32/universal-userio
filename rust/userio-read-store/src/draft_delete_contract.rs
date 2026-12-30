//! Test-only contract of existing DELETE /v1/drafts/<raw-id> (not rejection).
//! This legacy operation physically removes eligible rows; the only writable
//! implementation below owns a fresh disposable fictional in-memory fixture.
//! No production constructor, arbitrary connection, public route, expiry,
//! send, provider, credential, or admission construction.
use crate::{
    owner_read_router::OwnerGetReply,
    private_read_target::{parse_read_target, ReadTargetError},
    AdmittedOwner,
};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde_json::json;

struct VerifiedDraftDelete<'a, 'r> {
    owner: &'a AdmittedOwner<'a>,
    selected_id: &'r str,
    method: &'r str,
    raw_target: &'r str,
}
struct SelectedDraft<'a, 'r> {
    request: &'a VerifiedDraftDelete<'a, 'r>,
    owner_id: String,
    id: String,
    status: String,
}
#[derive(Debug, PartialEq, Eq)]
enum Refusal {
    ImmutableReceipt,
    Changed,
    ScopeMismatch,
    Unavailable,
}
enum Eligibility<'a, 'r> {
    Missing,
    DeleteRequired(SelectedDraft<'a, 'r>),
}
fn plan_delete<'a, 'r>(
    request: &'a VerifiedDraftDelete<'a, 'r>,
    selected: Option<SelectedDraft<'a, 'r>>,
) -> Result<Eligibility<'a, 'r>, Refusal> {
    let Some(row) = selected else {
        return Ok(Eligibility::Missing);
    };
    if !std::ptr::eq(row.request, request)
        || row.owner_id != request.owner.user_id()
        || row.id != request.selected_id
    {
        return Err(Refusal::ScopeMismatch);
    }
    // Exact legacy three protected statuses; rejected or unknown legacy
    // states are not added to the deny-list by this candidate.
    if matches!(
        row.status.as_str(),
        "approved" | "sending" | "delivery_unknown"
    ) {
        return Err(Refusal::ImmutableReceipt);
    }
    Ok(Eligibility::DeleteRequired(row))
}

fn error(status: u16, reason: &str) -> OwnerGetReply {
    OwnerGetReply::Handled {
        status,
        body: json!({"error":reason}),
    }
}
fn deleted(value: bool) -> OwnerGetReply {
    OwnerGetReply::Handled {
        status: 200,
        body: json!({"deleted":value}),
    }
}
fn refusal(reason: Refusal) -> OwnerGetReply {
    match reason {
        Refusal::ImmutableReceipt => error(409, "approved drafts are immutable receipts"),
        Refusal::Changed => error(409, "draft changed during deletion"),
        Refusal::ScopeMismatch => error(403, "forbidden"),
        // Legacy uncaught storage failures do not have a stable successful
        // response; this private contract fails closed.
        Refusal::Unavailable => error(503, "draft deletion unavailable"),
    }
}

// Owner of a new private memory database only. No raw Connection constructor.
struct DisposableDeleteFixture {
    connection: Connection,
}
impl DisposableDeleteFixture {
    fn new() -> rusqlite::Result<Self> {
        Ok(Self {
            connection: Connection::open_in_memory()?,
        })
    }
    fn isolated(&self) -> rusqlite::Result<bool> {
        let mut stmt = self.connection.prepare("PRAGMA database_list")?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(1)?, r.get::<_, String>(2)?)))?;
        let mut main = false;
        for row in rows {
            let (name, file) = row?;
            if main || name != "main" || !file.is_empty() {
                return Ok(false);
            }
            main = true;
        }
        Ok(main)
    }

    fn observe_delete(&mut self, request: &VerifiedDraftDelete<'_, '_>) -> Result<bool, Refusal> {
        if !self.isolated().map_err(|_| Refusal::Unavailable)? {
            return Err(Refusal::Unavailable);
        }
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Deferred)
            .map_err(|_| Refusal::Unavailable)?;
        // Bind owner and raw selected ID to the actual fixture row, not an
        // asserted row derived from the request. No expiry and no body read.
        let selected = tx
            .query_row(
                "SELECT user_id,id,status FROM drafts WHERE user_id=?1 AND id=?2",
                params![request.owner.user_id(), request.selected_id],
                |r| {
                    Ok(SelectedDraft {
                        request,
                        owner_id: r.get(0)?,
                        id: r.get(1)?,
                        status: r.get(2)?,
                    })
                },
            )
            .optional()
            .map_err(|_| Refusal::Unavailable)?;
        let plan = plan_delete(request, selected)?;
        match plan {
            Eligibility::Missing => {
                tx.commit().map_err(|_| Refusal::Unavailable)?;
                Ok(false)
            }
            Eligibility::DeleteRequired(row) => {
                // Exact legacy status guard and scope. No other statement
                // removes a row. A zero/multi-row CAS is not success.
                let changed=tx.execute(
                    "DELETE FROM drafts WHERE user_id=?1 AND id=?2 AND status NOT IN ('approved','sending','delivery_unknown')",
                    params![row.owner_id,row.id],
                ).map_err(|_|Refusal::Unavailable)?;
                if changed != 1 {
                    return Err(Refusal::Changed);
                }
                tx.commit().map_err(|_| Refusal::Unavailable)?;
                Ok(true)
            }
        }
    }
}

fn compose_delete(
    fixture: &mut DisposableDeleteFixture,
    method: &str,
    raw_target: &str,
    verified: Option<&VerifiedDraftDelete<'_, '_>>,
) -> OwnerGetReply {
    if method != "DELETE" {
        return error(405, "method not allowed");
    }
    let Some(request) = verified else {
        return error(503, "draft deletion unavailable");
    };
    if request.method != method || request.raw_target != raw_target {
        return error(403, "forbidden");
    }
    let parsed = match parse_read_target(raw_target) {
        Ok(parsed) => parsed,
        Err(ReadTargetError::InvalidTarget) => return error(400, "invalid request target"),
        Err(ReadTargetError::TooLong) => return error(414, "request target too long"),
    };
    let Some(raw_id) = parsed.path.strip_prefix("/v1/drafts/") else {
        return error(404, "not found");
    };
    // Legacy DELETE strips outer slashes, does not unquote, does not require
    // nonempty ID or parse a body. Query has no effect; exact raw binding remains.
    if raw_id.trim_matches('/') != request.selected_id {
        return error(403, "forbidden");
    }
    match fixture.observe_delete(request) {
        Ok(value) => deleted(value),
        Err(reason) => refusal(reason),
    }
}

#[cfg(test)]
#[path = "draft_delete_contract_tests.rs"]
mod tests;
