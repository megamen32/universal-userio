//! Pure reconciliation recording transition from Python Store.
//!
//! Reference: src/universal_userio/store.py::record_draft_delivery_reconciliation
//! at eaa6ce74c26cbf0386f5272035400456b3c8c76b, after the provider read or
//! guarded approve/release has already run. This function never submits,
//! approves a send, obtains a lease, decides retry, or touches the clock/DB.
//! The caller owns the locked SQLite row, transaction, canonical evidence
//! encoding (including pinned native claims), and atomic event insertion.

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum DraftStatus {
    Proposed,
    Sending,
    DeliveryUnknown,
    Approved,
    Other(String),
}

impl DraftStatus {
    pub fn from_stored(value: &str) -> Self {
        match value {
            "proposed" => Self::Proposed,
            "sending" => Self::Sending,
            "delivery_unknown" => Self::DeliveryUnknown,
            "approved" => Self::Approved,
            other => Self::Other(other.to_owned()),
        }
    }

    pub fn as_str(&self) -> &str {
        match self {
            Self::Proposed => "proposed",
            Self::Sending => "sending",
            Self::DeliveryUnknown => "delivery_unknown",
            Self::Approved => "approved",
            Self::Other(value) => value,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Resolution {
    Delivered,
    NotSubmitted,
    Unknown,
    RetryReady,
    Superseded,
    Other(String),
}

impl Resolution {
    /// Python normalizes a missing/empty result resolution to "unknown".
    pub fn from_result(value: Option<&str>) -> Self {
        match value.unwrap_or("") {
            "delivered" => Self::Delivered,
            "not_submitted" => Self::NotSubmitted,
            "unknown" | "" => Self::Unknown,
            "retry_ready" => Self::RetryReady,
            "superseded" => Self::Superseded,
            other => Self::Other(other.to_owned()),
        }
    }

    pub fn as_str(&self) -> &str {
        match self {
            Self::Delivered => "delivered",
            Self::NotSubmitted => "not_submitted",
            Self::Unknown => "unknown",
            Self::RetryReady => "retry_ready",
            Self::Superseded => "superseded",
            Self::Other(value) => value,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct CheckMetadata {
    pub attempts: i64,
    pub next_check_at: Option<f64>,
    pub last_checked_at: Option<f64>,
    pub reason: String,
    /// Opaque normalized JSON; encoding/pinned-claim composition is retained
    /// at the existing boundary, not inferred or discarded here.
    pub evidence_json: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DraftState {
    pub status: DraftStatus,
    pub delivery_state: String,
    pub generation: i64,
    pub receipt: String,
    pub metadata: CheckMetadata,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Lease<'a> {
    pub worker_id: &'a str,
    pub lease_until: f64,
}

#[derive(Clone, Debug)]
pub struct Check<'a> {
    pub now: f64,
    pub automatic: bool,
    pub terminal_unknown: bool,
    pub next_check_at: Option<f64>,
    pub previous_status: Option<&'a str>,
    pub previous_delivery_state: Option<&'a str>,
    pub expected_generation: Option<i64>,
    pub expected_lease_owner: Option<&'a str>,
    pub resolution: Option<&'a str>,
    pub receipt: Option<&'a str>,
    pub reason: Option<&'a str>,
    /// Canonical evidence payload used by the existing audit writer.
    pub evidence_json: &'a str,
}

#[derive(Clone, Debug, PartialEq)]
pub enum RowWrite {
    /// No row update; an audit event still records this check.
    None,
    Metadata(CheckMetadata),
    /// The existing UPDATE predicate is WHERE status='sending'.
    MarkDeliveryUnknown(CheckMetadata),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum StaleReason {
    GenerationChanged,
    LeaseExpiredOrReplaced,
    AlreadyTerminal,
}

impl StaleReason {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::GenerationChanged => "attempt_generation_changed",
            Self::LeaseExpiredOrReplaced => "reconciliation_lease_expired_or_replaced",
            Self::AlreadyTerminal => "attempt_already_terminal",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct AuditEvent {
    pub checked_at: f64,
    pub automatic: bool,
    pub previous_status: DraftStatus,
    pub previous_delivery_state: String,
    pub new_status: DraftStatus,
    pub new_delivery_state: String,
    pub resolution: String,
    pub reason: String,
    pub evidence_json: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Transition {
    pub write: RowWrite,
    pub final_state: DraftState,
    pub event: AuditEvent,
    pub stale: Option<StaleReason>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TransitionError {
    /// SQLite INTEGER cannot bind a value beyond i64; do not generate a
    /// truncated or wrapped metadata write.
    AttemptsOverflow,
}

pub fn reconcile_record(
    row: &DraftState,
    lease: Option<Lease<'_>>,
    check: &Check<'_>,
) -> Result<Transition, TransitionError> {
    let resolution = Resolution::from_result(check.resolution);
    let reason = check
        .reason
        .filter(|value| !value.is_empty())
        .or(check.resolution.filter(|value| !value.is_empty()))
        .unwrap_or("provider_state_unreported");
    let prior_status = check
        .previous_status
        .filter(|value| !value.is_empty())
        .map(DraftStatus::from_stored)
        .unwrap_or_else(|| row.status.clone());
    let prior_state = check
        .previous_delivery_state
        .unwrap_or(&row.delivery_state)
        .to_owned();

    let generation_matches = check
        .expected_generation
        .map_or(true, |expected| expected == row.generation);
    let lease_matches = check.expected_lease_owner.map_or(true, |owner| {
        lease.map_or(false, |current| {
            current.worker_id == owner && current.lease_until > check.now
        })
    });
    let valid_terminal_result = (resolution == Resolution::Delivered
        && row.status == DraftStatus::Approved
        && row.receipt == check.receipt.unwrap_or(""))
        || (resolution == Resolution::NotSubmitted
            && row.status == DraftStatus::Proposed
            && row.delivery_state == "not_submitted");

    let stale = if !generation_matches {
        Some(StaleReason::GenerationChanged)
    } else if !lease_matches {
        Some(StaleReason::LeaseExpiredOrReplaced)
    } else if matches!(&row.status, DraftStatus::Sending | DraftStatus::DeliveryUnknown)
        || valid_terminal_result
    {
        None
    } else {
        Some(StaleReason::AlreadyTerminal)
    };

    let mut final_state = row.clone();
    let write = if stale.is_some() {
        RowWrite::None
    } else {
        let attempts = if check.automatic {
            row.metadata
                .attempts
                .checked_add(1)
                .ok_or(TransitionError::AttemptsOverflow)?
        } else {
            row.metadata.attempts
        };
        let metadata = CheckMetadata {
            attempts,
            next_check_at: check.next_check_at,
            last_checked_at: Some(check.now),
            reason: reason.to_owned(),
            evidence_json: check.evidence_json.to_owned(),
        };

        if check.terminal_unknown && prior_status == DraftStatus::Sending {
            // Preserve a subtle Store SQL behavior: can_update can be true
            // for a valid terminal result or an already-unknown row, while
            // the guarded UPDATE ... WHERE status='sending' then changes
            // nothing. Its audit event remains non-stale, and metadata remains
            // old. Do not silently reinterpret that SQL as an unconditional
            // status update.
            if row.status == DraftStatus::Sending {
                final_state.status = DraftStatus::DeliveryUnknown;
                final_state.metadata = metadata.clone();
                RowWrite::MarkDeliveryUnknown(metadata)
            } else {
                RowWrite::None
            }
        } else {
            final_state.metadata = metadata.clone();
            RowWrite::Metadata(metadata)
        }
    };

    let event = AuditEvent {
        checked_at: check.now,
        automatic: check.automatic,
        previous_status: prior_status,
        previous_delivery_state: prior_state,
        new_status: final_state.status.clone(),
        new_delivery_state: final_state.delivery_state.clone(),
        resolution: stale
            .as_ref()
            .map_or(resolution.as_str(), |_| "stale_check_ignored")
            .to_owned(),
        reason: match stale.as_ref() {
            Some(stale_reason) => stale_reason.as_str().to_owned(),
            None => reason.to_owned(),
        },
        evidence_json: check.evidence_json.to_owned(),
    };

    Ok(Transition {
        write,
        final_state,
        event,
        stale,
    })
}

/// Timing metadata for an already selected automatic Telegram delivery
/// reconciliation. Neither a claim, evidence, nor permission to send/retry.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AutomaticTelegramCheckPlan {
    pub next_check_at: f64,
    pub terminal_unknown: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AutomaticTelegramScheduleError {
    InvalidAttemptCount,
    InvalidClock,
}

/// Exact TelegramDeliveryReconciliationWorker.run_once timing, including
/// the capped two-hour checks after the sixth unknown. The caller must
/// supply its actual leased row and observed wall clock. Refuse values
/// that the existing SQLite attempt counter cannot record or that cannot
/// produce a finite strictly future deadline.
pub fn plan_automatic_telegram_check(
    attempts: i64,
    observed_at: f64,
) -> Result<AutomaticTelegramCheckPlan, AutomaticTelegramScheduleError> {
    const DELAYS: [f64; 5] = [30.0, 120.0, 600.0, 1800.0, 7200.0];
    let check_number = attempts
        .checked_add(1)
        .filter(|_| attempts >= 0)
        .ok_or(AutomaticTelegramScheduleError::InvalidAttemptCount)?;
    let next_check_at = observed_at + DELAYS[attempts.min(4) as usize];
    if !observed_at.is_finite()
        || observed_at < 0.0
        || !next_check_at.is_finite()
        || next_check_at <= observed_at
    {
        return Err(AutomaticTelegramScheduleError::InvalidClock);
    }
    Ok(AutomaticTelegramCheckPlan {
        next_check_at,
        terminal_unknown: check_number >= 6,
    })
}

#[cfg(test)]
#[path = "delivery_state_automatic_schedule_tests.rs"]
mod automatic_schedule_tests;
