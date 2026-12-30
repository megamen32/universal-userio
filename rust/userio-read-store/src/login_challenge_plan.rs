//! Private pure parity plan for legacy email challenge admission prerequisites.
//! No OTP, hash, secret, mailer, database, external identity verifier, account
//! creation, session/owner grant, or public route. Verified facts have no
//! production constructors. Future trusted effects must bind the same scope
//! and observe actual transaction completion before identity lookup.
//! Telegram/widget or any other external identity is outside this email-only
//! plan and cannot be inferred here. No registration fallback is produced.

struct EmailScope<'a> {
    // Already normalized and independently validated by a trusted adapter.
    destination: &'a str,
    request_ip: &'a str,
}
struct Limits {
    destination_window: f64,
    ip_window: f64,
    per_destination: u64,
    per_ip: u64,
    max_attempts: u64,
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum CountKind {
    Destination,
    Ip,
}
struct Count<'a> {
    kind: CountKind,
    scope: &'a EmailScope<'a>,
    since: f64,
    total: u64,
}
#[derive(Debug, PartialEq, Eq)]
enum RequestPlan {
    Denied,
    DestinationLimited,
    IpLimited,
    Unverified,
    ChallengeCreationRequired,
}
fn plan_request(
    enabled: bool,
    scope: &EmailScope<'_>,
    limits: &Limits,
    now: f64,
    destination: Option<Count<'_>>,
    ip: Option<Count<'_>>,
) -> RequestPlan {
    if !enabled || scope.destination.is_empty() {
        return RequestPlan::Denied;
    }
    let valid_count = |count: &Count<'_>, kind: CountKind, window: f64| {
        count.kind == kind
            && window.is_finite()
            && window >= 0.0
            && now.is_finite()
            && count.since.is_finite()
            && count.since == now - window
            && std::ptr::eq(scope, count.scope)
    };
    let Some(destination) =
        destination.filter(|c| valid_count(c, CountKind::Destination, limits.destination_window))
    else {
        return RequestPlan::Unverified;
    };
    if destination.total >= limits.per_destination {
        return RequestPlan::DestinationLimited;
    }
    let Some(ip) = ip.filter(|c| valid_count(c, CountKind::Ip, limits.ip_window)) else {
        return RequestPlan::Unverified;
    };
    if scope.request_ip.is_empty() && ip.total != 0 {
        return RequestPlan::Unverified;
    }
    if ip.total >= limits.per_ip {
        return RequestPlan::IpLimited;
    }
    RequestPlan::ChallengeCreationRequired
}

// Shape is independently checked by the existing verifier before any
// candidate query. No submitted code or comparison value is carried here.
// This private per-request fact also prevents reusing another request's
// comparison/consumption observation for the same destination.
enum InputShape {
    Valid,
    Invalid,
    Unavailable,
}
struct VerificationRequest<'a> {
    scope: &'a EmailScope<'a>,
    shape: InputShape,
}

#[derive(Debug, PartialEq, Eq)]
enum CandidateReadPlan {
    Denied,
    Unverified,
    CandidatesRequired,
}
// The future trusted adapter calls this before reading candidate metadata.
// A malformed or unavailable shape cannot ask for candidate reads.
fn plan_candidate_read(enabled: bool, request: &VerificationRequest<'_>) -> CandidateReadPlan {
    if !enabled
        || request.scope.destination.is_empty()
        || matches!(request.shape, InputShape::Invalid)
    {
        return CandidateReadPlan::Denied;
    }
    if !matches!(request.shape, InputShape::Valid) {
        return CandidateReadPlan::Unverified;
    }
    CandidateReadPlan::CandidatesRequired
}

struct Candidate<'a> {
    scope: &'a EmailScope<'a>,
    id: &'a str,
    created_at: f64,
    expires_at: f64,
    consumed: bool,
    attempts: u64,
}
enum Comparison {
    Match,
    Mismatch,
    Unavailable,
}
enum Consumption {
    NotAttempted,
    LostRace,
    // Observed committed exactly-one-row CAS on the same challenge, scope,
    // expiry/attempt eligibility and verified comparison. Legacy CAS only
    // checks unconsumed id; any eventual trusted adapter must recheck the
    // exact eligibility at commit to avoid claiming stale authorization.
    // No raw bool in production, no indication before commit success.
    Committed,
    Unavailable,
}
struct Observation<'a> {
    request: &'a VerificationRequest<'a>,
    candidate: &'a Candidate<'a>,
    comparison: Comparison,
    consumption: Consumption,
}
enum VerifyPlan<'a> {
    Denied,
    Unverified,
    ConsumeRequired(&'a Candidate<'a>),
    // Identity lookup only, no principal. The absence of an existing
    // identity never grants a new user in this plan.
    IdentityLookupRequired(&'a EmailScope<'a>),
    BumpAttemptsRequired(Vec<&'a Candidate<'a>>),
}

// Candidates are the already independently verified complete newest-first
// email/destination query result, at most five, not arbitrary supplied rows.
// Legacy expiry is inclusive for challenge candidates (unlike web sessions).
// Unavailable comparison/consumption is not a mismatch and must not fall through.
fn plan_verification<'a>(
    enabled: bool,
    request: &'a VerificationRequest<'a>,
    limits: &Limits,
    now: f64,
    candidates: &'a [Candidate<'a>],
    observations: &[Observation<'a>],
) -> VerifyPlan<'a> {
    let scope = request.scope;
    match plan_candidate_read(enabled, request) {
        CandidateReadPlan::Denied => return VerifyPlan::Denied,
        CandidateReadPlan::Unverified => return VerifyPlan::Unverified,
        CandidateReadPlan::CandidatesRequired => (),
    }
    if !now.is_finite()
        || candidates.len() > 5
        || candidates.len() != observations.len()
        || candidates.iter().enumerate().any(|(i, row)| {
            !std::ptr::eq(scope, row.scope)
                || row.id.is_empty()
                || !row.created_at.is_finite()
                || !row.expires_at.is_finite()
                || row.consumed
                || row.expires_at < now
                || (i > 0 && candidates[i - 1].created_at < row.created_at)
                || candidates[..i].iter().any(|prior| prior.id == row.id)
                || !std::ptr::eq(request, observations[i].request)
                || !std::ptr::eq(row, observations[i].candidate)
        })
    {
        return VerifyPlan::Unverified;
    }
    for observation in observations {
        let row = observation.candidate;
        if row.attempts >= limits.max_attempts {
            if !matches!(observation.consumption, Consumption::NotAttempted) {
                return VerifyPlan::Unverified;
            }
            continue;
        }
        match (&observation.comparison, &observation.consumption) {
            (Comparison::Mismatch, Consumption::NotAttempted) => continue,
            (Comparison::Match, Consumption::NotAttempted) => {
                return VerifyPlan::ConsumeRequired(row);
            }
            (Comparison::Match, Consumption::LostRace) => continue,
            (Comparison::Match, Consumption::Committed) => {
                return VerifyPlan::IdentityLookupRequired(scope);
            }
            _ => return VerifyPlan::Unverified,
        }
    }
    // Existing legacy behavior bumps all candidate rows after no committed
    // match, including exhausted rows. Actual writes remain outside the plan.
    VerifyPlan::BumpAttemptsRequired(candidates.iter().collect())
}

#[cfg(test)]
#[path = "login_challenge_plan_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "login_challenge_transaction_fixture_tests.rs"]
mod transaction_fixture_tests;

#[cfg(test)]
#[path = "login_identity_lookup.rs"]
mod identity_fixture_tests;
