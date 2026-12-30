//! Private pure eligibility and one-time consumption plan for the legacy
//! OAuth authorization-code exchange (not the web bridge ticket or refresh).
//! No raw code/verifier/client secret, auth parser, hashing, minting, write,
//! session, grant or route. Verified facts have no production constructors.
//! Future trusted effects must bind the actual authenticated client and
//! computed/matched proof to an exact current code row under the transaction.
#[derive(Clone, Copy, PartialEq, Eq)]
enum AuthMethod {
    PublicNone,
    ConfidentialBasic,
    ConfidentialPost,
}
struct VerifiedClient<'a> {
    id: &'a str,
    method: AuthMethod,
    registered_redirects: &'a [&'a str],
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum VerifierPresence {
    Absent,
    Present,
}
enum ClientObservation<'a> {
    Denied,
    Unavailable,
    Verified(&'a VerifiedClient<'a>),
}
struct ExchangeRequest<'a> {
    client: ClientObservation<'a>,
    redirect_uri: &'a str,
    code_present: bool,
    verifier: VerifierPresence,
}
#[derive(Debug, PartialEq, Eq)]
enum Refusal {
    InvalidClient,
    InvalidGrant,
    VerifierRequired,
    Unavailable,
}
struct LookupRequired<'a> {
    request: &'a ExchangeRequest<'a>,
    client: &'a VerifiedClient<'a>,
    now: f64,
}
fn plan_lookup<'a>(
    request: &'a ExchangeRequest<'a>,
    now: f64,
) -> Result<LookupRequired<'a>, Refusal> {
    let client = match &request.client {
        ClientObservation::Denied => return Err(Refusal::InvalidClient),
        ClientObservation::Unavailable => return Err(Refusal::Unavailable),
        ClientObservation::Verified(client) => *client,
    };
    if client.id.is_empty() || !now.is_finite() {
        return Err(Refusal::Unavailable);
    }
    // Exact raw redirect membership, before any code lookup. No URI
    // canonicalization and no bridge-ticket verifier length restrictions:
    // existing OAuth _pkce_challenge hashes any nonempty verifier's UTF-8.
    if !request.code_present || !client.registered_redirects.contains(&request.redirect_uri) {
        return Err(Refusal::InvalidGrant);
    }
    if client.method == AuthMethod::PublicNone && request.verifier == VerifierPresence::Absent {
        return Err(Refusal::VerifierRequired);
    }
    Ok(LookupRequired {
        request,
        client,
        now,
    })
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum StoredChallengePresence {
    NoneOrEmpty,
    Nonempty,
}
struct MatchedCodeRow<'a> {
    lookup: &'a LookupRequired<'a>,
    owner_id: &'a str,
    client_id: &'a str,
    redirect_uri: &'a str,
    scope: &'a str,
    used: bool,
    expires_at: f64,
    challenge: StoredChallengePresence,
}
enum CodeLookup<'a> {
    Unavailable,
    NoMatch,
    Matched(&'a MatchedCodeRow<'a>),
}
enum Comparison {
    // Actual legacy constant-time comparison supplied by the verifier.
    Matched,
    Mismatch,
    Unavailable,
}
struct ProofObservation<'a> {
    lookup: &'a LookupRequired<'a>,
    row: &'a MatchedCodeRow<'a>,
    comparison: Comparison,
}
struct ConsumptionRequired<'a> {
    lookup: &'a LookupRequired<'a>,
    row: &'a MatchedCodeRow<'a>,
}
fn plan_consumption<'a>(
    lookup: &'a LookupRequired<'a>,
    row_observation: CodeLookup<'a>,
    proof: Option<ProofObservation<'a>>,
) -> Result<ConsumptionRequired<'a>, Refusal> {
    let row = match row_observation {
        CodeLookup::NoMatch => return Err(Refusal::InvalidGrant),
        CodeLookup::Unavailable => return Err(Refusal::Unavailable),
        CodeLookup::Matched(row) => row,
    };
    if !std::ptr::eq(row.lookup, lookup) || row.owner_id.is_empty() || !row.expires_at.is_finite() {
        return Err(Refusal::Unavailable);
    }
    if row.used
        || row.expires_at <= lookup.now
        || row.client_id != lookup.client.id
        || row.redirect_uri != lookup.request.redirect_uri
    {
        return Err(Refusal::InvalidGrant);
    }
    // Existing supported OAuth authorization scope is userio; an unknown
    // stored scope is conservatively unavailable, not an inferred grant.
    if row.scope != "userio" {
        return Err(Refusal::Unavailable);
    }
    let proof = proof.ok_or(Refusal::Unavailable)?;
    if !std::ptr::eq(proof.lookup, lookup) || !std::ptr::eq(proof.row, row) {
        return Err(Refusal::Unavailable);
    }
    match proof.comparison {
        Comparison::Unavailable => return Err(Refusal::Unavailable),
        Comparison::Mismatch => return Err(Refusal::InvalidGrant),
        Comparison::Matched => (),
    }
    // Legacy compares stored challenge or empty against computed challenge
    // or empty. The verified comparator must be consistent with presence.
    // Present verifier never matches absent stored challenge, and vice versa.
    if (lookup.request.verifier == VerifierPresence::Present)
        != (row.challenge == StoredChallengePresence::Nonempty)
    {
        return Err(Refusal::InvalidGrant);
    }
    Ok(ConsumptionRequired { lookup, row })
}
/// Only a committed exactly-one-row consume with the exact current request
/// and row under revalidation may allow the next independent issuance plan.
enum ConsumeObservation<'a> {
    NotAttempted,
    LostRace,
    Unavailable,
    Committed {
        plan: &'a ConsumptionRequired<'a>,
        rows: u64,
    },
}
#[derive(Debug, PartialEq, Eq)]
enum Status {
    ConsumeRequired,
    InvalidGrant,
    Unavailable,
    ExactCodeConsumed,
}
fn status<'a>(plan: &'a ConsumptionRequired<'a>, observation: ConsumeObservation<'a>) -> Status {
    match observation {
        ConsumeObservation::NotAttempted => Status::ConsumeRequired,
        ConsumeObservation::LostRace => Status::InvalidGrant,
        ConsumeObservation::Unavailable => Status::Unavailable,
        ConsumeObservation::Committed {
            plan: exact,
            rows: 1,
        } if std::ptr::eq(plan, exact) => Status::ExactCodeConsumed,
        ConsumeObservation::Committed {
            plan: exact,
            rows: 0,
        } if std::ptr::eq(plan, exact) => Status::InvalidGrant,
        _ => Status::Unavailable,
    }
}

#[cfg(test)]
#[path = "oauth_code_exchange_plan_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "oauth_code_read_fixture_tests.rs"]
mod read_fixture_tests;

#[cfg(test)]
#[path = "oauth_code_transaction_fixture_tests.rs"]
mod transaction_fixture_tests;
