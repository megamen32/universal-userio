//! Pure plan of the pre-reconciliation receipt/release guard in Store.
//! Reference 60b649f2 store.py::approve_reconciled_delivery and
//! release_reconciled_delivery. Existing delivery_state::reconcile_record
//! runs after those writes and is not changed here.
//!
//! An internal caller must admit the owner/account and lock the exact draft +
//! lease, verify provider evidence independently, and apply the existing
//! generation/status CAS and readback inside the same transaction. A plan is
//! neither durable success nor permission to send. No provider, database,
//! clock, public command, or authorization lives in this function.

use crate::delivery_state::{DraftStatus, Lease};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AttemptScope<'a> {
    pub owner: &'a str,
    pub account: &'a str,
    pub draft: &'a str,
    pub conversation: &'a str,
}

pub struct LockedAttempt<'a> {
    pub scope: AttemptScope<'a>,
    pub status: &'a DraftStatus,
    pub generation: i64,
    pub body: &'a str,
    /// Existing SQLite schedule_date IS NOT NULL result.
    pub scheduled: bool,
    pub lease: Option<Lease<'a>>,
}

pub enum ReviewedOutcome<'a> {
    /// Caller already proved a provider receipt for this attempt; optional
    /// text/chat evidence must match, and a different pending sibling must
    /// not make a reviewed text match ambiguous.
    Delivered {
        receipt: &'a str,
        expected_text: Option<&'a str>,
        expected_conversation: Option<&'a str>,
        competing_different_pending: bool,
    },
    /// Caller already proved no submission. Never infer this from absence
    /// of a receipt, timeout, malformed output, or an unknown outcome.
    NotSubmitted {
        reason: &'a str,
    },
    Unknown,
}

pub struct Guard<'a> {
    pub admitted: AttemptScope<'a>,
    pub expected_generation: i64,
    pub expected_lease_owner: Option<&'a str>,
    pub now: f64,
    pub outcome: ReviewedOutcome<'a>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Refusal {
    Unknown,
    StaleGeneration,
    StaleLease,
    Terminal,
    PayloadChanged,
    CompetingDifferentPending,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum InvalidFacts {
    Scope,
    ClockOrGeneration,
    MissingProof,
}

/// Only instructions for the existing SQL CAS. Neither variant is an
/// acknowledged mutation, and neither permits a new provider send.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Plan<'a> {
    NoWrite(Refusal),
    /// Existing UPDATE: approved + approved_at + exact receipt, clear sending
    /// and next check, preserve attempt generation and every other field.
    Approve {
        expected_generation: i64,
        approved_at: f64,
        receipt: &'a str,
        delivery_state: &'static str,
    },
    /// Existing UPDATE: proposed/not_submitted, clear sending and next check,
    /// set reason; do not clear any other metadata or generation/receipt.
    Release {
        expected_generation: i64,
        reason: &'a str,
    },
}

fn nonempty(value: &str) -> bool {
    !value.is_empty()
}

fn meaningful(value: &str) -> bool {
    !value
        .trim_matches(|c: char| c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c))
        .is_empty()
}

pub fn plan_resolution<'a>(
    row: &LockedAttempt<'a>,
    guard: &Guard<'a>,
) -> Result<Plan<'a>, InvalidFacts> {
    // The existing store locks user+draft; this native account-bound seam
    // also requires both prevalidated scope records to be identical and
    // nonempty. This is not a new account discovery/permission decision.
    if row.scope != guard.admitted
        || ![
            row.scope.owner,
            row.scope.account,
            row.scope.draft,
            row.scope.conversation,
        ]
        .into_iter()
        .all(nonempty)
    {
        return Err(InvalidFacts::Scope);
    }
    if row.generation < 0 || guard.expected_generation < 0 || !guard.now.is_finite() {
        return Err(InvalidFacts::ClockOrGeneration);
    }
    if matches!(&guard.outcome, ReviewedOutcome::Unknown) {
        return Ok(Plan::NoWrite(Refusal::Unknown));
    }
    if row.generation != guard.expected_generation {
        return Ok(Plan::NoWrite(Refusal::StaleGeneration));
    }
    if let Some(owner) = guard.expected_lease_owner {
        if row.lease.is_none_or(|lease| {
            lease.worker_id != owner
                || !lease.lease_until.is_finite()
                || lease.lease_until <= guard.now
        }) {
            return Ok(Plan::NoWrite(Refusal::StaleLease));
        }
    }
    if !matches!(
        row.status,
        DraftStatus::Sending | DraftStatus::DeliveryUnknown
    ) {
        return Ok(Plan::NoWrite(Refusal::Terminal));
    }
    match &guard.outcome {
        ReviewedOutcome::Unknown => Ok(Plan::NoWrite(Refusal::Unknown)),
        ReviewedOutcome::Delivered {
            receipt,
            expected_text,
            expected_conversation,
            competing_different_pending,
        } => {
            if expected_text.is_some_and(|text| text != row.body)
                || expected_conversation.is_some_and(|chat| chat != row.scope.conversation)
            {
                return Ok(Plan::NoWrite(Refusal::PayloadChanged));
            }
            // Python checks competing payloads only when expected_text is
            // supplied. An exact native receipt may use the no-text path.
            if expected_text.is_some() && *competing_different_pending {
                return Ok(Plan::NoWrite(Refusal::CompetingDifferentPending));
            }
            // Stricter internal proof boundary: do not copy the old SQL's
            // ability to store empty/unproven receipt strings.
            if !meaningful(receipt) {
                return Err(InvalidFacts::MissingProof);
            }
            Ok(Plan::Approve {
                expected_generation: row.generation,
                approved_at: guard.now,
                receipt: *receipt,
                delivery_state: if row.scheduled {
                    "scheduled"
                } else {
                    "delivered"
                },
            })
        }
        ReviewedOutcome::NotSubmitted { reason } => {
            if !meaningful(reason) {
                return Err(InvalidFacts::MissingProof);
            }
            Ok(Plan::Release {
                expected_generation: row.generation,
                reason: *reason,
            })
        }
    }
}
