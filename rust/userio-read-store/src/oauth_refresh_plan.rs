//! Private pure record-state plan for existing OAuth refresh rotation.
//! No token hashing/minting, raw bearer, store write, permission construction,
//! public route, client authentication, grace period or fallback. A future
//! trusted effect must bind the actual authenticated client and current
//! matched refresh row under the same transaction. This is not authorization,
//! a token response or a committed receipt.
const ACCESS_SECONDS: f64 = 3600.0;
const REFRESH_SECONDS: f64 = 30.0 * 86400.0;

/// One exact observed authenticated client request; no production constructor.
/// The actual token lookup must perform digest matching for this request, not
/// accept an identifier as a credential. No raw bearer or digest is retained.
struct VerifiedRefreshRequest<'a> {
    client_id: &'a str,
    now: f64,
}
struct MatchedRefreshRow<'a> {
    request: &'a VerifiedRefreshRequest<'a>,
    id: &'a str,
    owner_id: &'a str,
    client_id: &'a str,
    scope: &'a str,
    kind: &'a str,
    token_type: &'a str,
    revoked: bool,
    expires_at: f64,
}
enum Lookup<'a> {
    NoMatch,
    Unavailable,
    Matched(MatchedRefreshRow<'a>),
}
#[derive(Debug, PartialEq, Eq)]
enum Refusal {
    InvalidGrant,
    Unavailable,
}

/// Exactly one old refresh revocation and two replacements in one transaction.
/// Existing access tokens are not revoked by refresh rotation. No token values
/// or generated IDs; the effect must obtain those from the trusted generator.
struct RotationRequired<'a> {
    row: MatchedRefreshRow<'a>,
    revoked_at: f64,
    access_expires_at: f64,
    refresh_expires_at: f64,
}
fn plan_rotation<'a>(
    request: Option<&'a VerifiedRefreshRequest<'a>>,
    lookup: Lookup<'a>,
) -> Result<RotationRequired<'a>, Refusal> {
    let request = request.ok_or(Refusal::InvalidGrant)?;
    if request.client_id.is_empty() || !request.now.is_finite() {
        return Err(Refusal::Unavailable);
    }
    let row = match lookup {
        Lookup::NoMatch => return Err(Refusal::InvalidGrant),
        Lookup::Unavailable => return Err(Refusal::Unavailable),
        Lookup::Matched(row) => row,
    };
    if !std::ptr::eq(row.request, request)
        || row.id.is_empty()
        || row.owner_id.is_empty()
        || !row.expires_at.is_finite()
    {
        return Err(Refusal::Unavailable);
    }
    if row.kind != "oauth"
        || row.token_type != "refresh"
        || row.revoked
        || row.expires_at <= request.now
        || row.client_id != request.client_id
    {
        return Err(Refusal::InvalidGrant);
    }
    // The existing supported OAuth authorization scope is userio. Treat
    // unexpected/corrupt stored scope as unavailable instead of creating
    // another credential with an unsupported or inferred grant.
    if row.scope != "userio" {
        return Err(Refusal::Unavailable);
    }
    let access_expires_at = request.now + ACCESS_SECONDS;
    let refresh_expires_at = request.now + REFRESH_SECONDS;
    if !access_expires_at.is_finite()
        || !refresh_expires_at.is_finite()
        || access_expires_at <= request.now
        || refresh_expires_at <= request.now
    {
        return Err(Refusal::Unavailable);
    }
    Ok(RotationRequired {
        row,
        revoked_at: request.now,
        access_expires_at,
        refresh_expires_at,
    })
}

/// A failed/zero old-row compare-and-set cannot issue replacements. Both new
/// rows, with exact owner/client/scope and expiries, must be observed committed
/// in that same transaction; an unavailable or mismatched receipt cannot
/// become a success. No production constructor for these trusted facts.
struct ReplacementReceipt<'a> {
    rows: u64,
    owner_id: &'a str,
    client_id: &'a str,
    scope: &'a str,
    kind: &'a str,
    token_type: &'a str,
    expires_at: f64,
    revoked: bool,
}
impl RotationRequired<'_> {
    fn exact_replacement(
        &self,
        receipt: &ReplacementReceipt<'_>,
        token_type: &str,
        expires_at: f64,
    ) -> bool {
        receipt.rows == 1
            && receipt.owner_id == self.row.owner_id
            && receipt.client_id == self.row.client_id
            && receipt.scope == self.row.scope
            && receipt.kind == "oauth"
            && receipt.token_type == token_type
            && receipt.expires_at == expires_at
            && !receipt.revoked
    }
}
enum CommitObservation<'a> {
    NotAttempted,
    LostRace,
    Unavailable,
    Committed {
        plan: &'a RotationRequired<'a>,
        revoked_rows: u64,
        access: ReplacementReceipt<'a>,
        refresh: ReplacementReceipt<'a>,
    },
}
#[derive(Debug, PartialEq, Eq)]
enum RotationStatus {
    TransactionRequired,
    InvalidGrant,
    Unavailable,
    ExactRecordsCommitted,
}
fn status<'a>(
    plan: &'a RotationRequired<'a>,
    observation: CommitObservation<'a>,
) -> RotationStatus {
    match observation {
        CommitObservation::NotAttempted => RotationStatus::TransactionRequired,
        CommitObservation::LostRace => RotationStatus::InvalidGrant,
        CommitObservation::Unavailable => RotationStatus::Unavailable,
        CommitObservation::Committed {
            plan: exact,
            revoked_rows: 1,
            access,
            refresh,
        } if std::ptr::eq(plan, exact)
            && plan.exact_replacement(&access, "access", plan.access_expires_at)
            && plan.exact_replacement(&refresh, "refresh", plan.refresh_expires_at) =>
        {
            RotationStatus::ExactRecordsCommitted
        }
        _ => RotationStatus::Unavailable,
    }
}

#[cfg(test)]
#[path = "oauth_refresh_plan_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "oauth_refresh_same_store_fixture_tests.rs"]
mod same_store_fixture_tests;

#[cfg(test)]
#[path = "oauth_refresh_transaction_fixture_tests.rs"]
mod transaction_fixture_tests;
