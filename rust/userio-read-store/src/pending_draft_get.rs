//! Private standalone pending-draft GET result composition after actual
//! existing expiry. No public router, authority construction, expiry effect,
//! write, send or provider. Missing or foreign proof cannot return drafts.
use super::{AdmittedPendingDraftList, CompletedPendingDraftExpiry, PendingDraftListError};
use crate::{
    owner_read_router::OwnerGetReply,
    private_read_target::{parse_read_target, ReadTargetError},
    read_contract::decimal,
    workspace_chat_policy::ReadCapabilityFact,
    ReadStore,
};
use serde_json::json;

struct VerifiedPendingDraftGet<'a, 'r> {
    admitted: AdmittedPendingDraftList<'a>,
    method: &'r str,
    raw_target: &'r str,
    query: &'r [(&'r str, &'r str)],
}

struct CompletedPendingDraftGetExpiry<'g, 'a, 'r> {
    // Exact one request, selected owner and store; no production constructor.
    request: &'g VerifiedPendingDraftGet<'a, 'r>,
    completed: &'g CompletedPendingDraftExpiry<'a>,
}

fn error(status: u16, reason: &str) -> OwnerGetReply {
    OwnerGetReply::Handled {
        status,
        body: json!({"error":reason}),
    }
}

// Legacy Python parse_qs discards blank values, takes the first nonblank
// limit and catches int() ValueError (default100). The integer clamp is
// independent of magnitude: saturate at 201 rather than allocate a bigint.
// Reuse the existing Unicode decimal table and CPython digit-bound contract.
pub(super) fn selected_limit(query: &[(&str, &str)]) -> i64 {
    let Some(raw) = query
        .iter()
        .find_map(|(k, v)| (*k == "limit" && !v.is_empty()).then_some(*v))
    else {
        return 100;
    };
    let text = raw.trim();
    let (negative, digits) = if let Some(rest) = text.strip_prefix('-') {
        (true, rest)
    } else {
        (false, text.strip_prefix('+').unwrap_or(text))
    };
    let (mut value, mut count, mut after_digit) = (0_u16, 0_usize, false);
    for c in digits.chars() {
        if let Some(digit) = decimal(c) {
            count += 1;
            if count > 4300 {
                return 100;
            }
            value = value.saturating_mul(10).saturating_add(digit).min(201);
            after_digit = true;
        } else if c == '_' && after_digit {
            after_digit = false;
        } else {
            return 100;
        }
    }
    if count == 0 || !after_digit {
        return 100;
    }
    if negative {
        1
    } else {
        i64::from(value.clamp(1, 200))
    }
}

fn compose_pending_draft_get(
    store: &ReadStore,
    method: &str,
    raw_target: &str,
    verified: Option<&VerifiedPendingDraftGet<'_, '_>>,
    expiry: Option<&CompletedPendingDraftGetExpiry<'_, '_, '_>>,
) -> OwnerGetReply {
    if method != "GET" {
        return error(405, "method not allowed");
    }
    let Some(verified) = verified else {
        return error(503, "read service unavailable");
    };
    if verified.method != method || verified.raw_target != raw_target {
        return error(403, "forbidden");
    }
    // Existing read gate precedes parsing and any expiry/SELECT effect.
    match verified.admitted.read {
        ReadCapabilityFact::Disabled => return error(403, "read_capability_disabled"),
        ReadCapabilityFact::Unverified => return error(503, "read service unavailable"),
        ReadCapabilityFact::Enabled => (),
    }
    let parsed = match parse_read_target(raw_target) {
        Ok(parsed) => parsed,
        Err(ReadTargetError::InvalidTarget) => return error(400, "invalid request target"),
        Err(ReadTargetError::TooLong) => return error(414, "request target too long"),
    };
    let pairs = parsed.query_pairs();
    if parsed.path != "/v1/drafts/pending" || verified.query != pairs.as_slice() {
        return error(403, "forbidden");
    }
    let limit = selected_limit(&pairs);
    let Some(expiry) = expiry else {
        return error(503, "pending draft expiry unavailable");
    };
    if !std::ptr::eq(expiry.request, verified) {
        return error(403, "forbidden");
    }
    // Existing query verifies exact owner/store receipt independently and
    // returns the complete legacy drafts envelope. Never perform expiry here.
    match store.pending_drafts_after_expiry(&verified.admitted, Some(expiry.completed), limit) {
        Ok(body) => OwnerGetReply::Handled { status: 200, body },
        Err(PendingDraftListError::ReadCapabilityDisabled) => {
            error(403, "read_capability_disabled")
        }
        Err(PendingDraftListError::ReadCapabilityUnverified) => {
            error(503, "read service unavailable")
        }
        Err(PendingDraftListError::MissingVerifiedExpiry) => {
            error(503, "pending draft expiry unavailable")
        }
        Err(PendingDraftListError::ExpiryScopeMismatch) => error(403, "forbidden"),
        Err(_) => error(500, "pending drafts unavailable"),
    }
}

#[cfg(test)]
#[path = "pending_draft_get_tests.rs"]
mod tests;
