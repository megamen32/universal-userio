//! Exact one-row registered Telegram source lookup shape from
//! messenger.resolve and connector_source.resolve_source. This is a local
//! metadata plan only, not a cursor advancement, provider request, admission,
//! registry binding, credential or effect permission. No native registered
//! history_page client/verified selection producer is bound yet.
use super::Target;
use crate::telegram_replay_readback::Equality;

// Ordinary deployed Python >=3.11 default int string conversion bound; never
// approximate an unrepresentable arbitrary decimal or allocate without limit.
const DECIMAL_LIMIT: usize = 4300;

pub(crate) struct RequestFacts<'a> {
    pub target: &'a Target<'a>,
    pub owner: Equality,
    pub account: Equality,
    pub source: Equality,
    pub peer: Equality,
    pub read_scope: Equality,
    // Observed registry account membership, not a request assertion.
    pub registry_account: Equality,
    // Exact number of advertised capabilities containing history_page for the
    // observed same owner/account. None represents unavailable evidence.
    pub history_page_capability_count: Option<usize>,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct RequestMetadata<'a> {
    pub operation: &'static str,
    pub peer_ref: &'a str,
    // Exclusive upper bound to find one source, not a persisted cursor.
    pub cursor_upper_bound: String,
    pub limit: usize,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum RequestError {
    ScopeRefused,
    ScopeUnavailable,
    RegisteredHistoryNotSelected,
    UnsupportedBound,
}

fn successor(value: &str) -> Result<String, RequestError> {
    // Target already validated exact positive ASCII decimal without leading zero.
    if value.len() > DECIMAL_LIMIT {
        return Err(RequestError::UnsupportedBound);
    }
    let mut digits = value.as_bytes().to_vec();
    for index in (0..digits.len()).rev() {
        if digits[index] != b'9' {
            digits[index] += 1;
            return String::from_utf8(digits).map_err(|_| RequestError::UnsupportedBound);
        }
        digits[index] = b'0';
    }
    if digits.len() == DECIMAL_LIMIT {
        return Err(RequestError::UnsupportedBound);
    }
    digits.insert(0, b'1');
    String::from_utf8(digits).map_err(|_| RequestError::UnsupportedBound)
}

/// Legacy selection requires already allowed read, registered Telegram account
/// and exactly one advertised history_page capability. NotSelected is not
/// authority to take the alternate provider branch. All facts MUST be supplied
/// by an independent exact bound producer, never an input request.
pub(crate) fn plan<'a>(
    target: &'a Target<'a>,
    facts: &RequestFacts<'a>,
) -> Result<RequestMetadata<'a>, RequestError> {
    if !std::ptr::eq(target, facts.target) {
        return Err(RequestError::ScopeRefused);
    }
    let scope = [
        facts.owner,
        facts.account,
        facts.source,
        facts.peer,
        facts.read_scope,
    ];
    if scope.contains(&Equality::Different) {
        return Err(RequestError::ScopeRefused);
    }
    if scope.contains(&Equality::Unavailable) {
        return Err(RequestError::ScopeUnavailable);
    }
    match facts.registry_account {
        Equality::Different => return Err(RequestError::RegisteredHistoryNotSelected),
        Equality::Unavailable => return Err(RequestError::ScopeUnavailable),
        Equality::Equal => {}
    }
    match facts.history_page_capability_count {
        None => return Err(RequestError::ScopeUnavailable),
        Some(1) => {}
        Some(_) => return Err(RequestError::RegisteredHistoryNotSelected),
    }
    Ok(RequestMetadata {
        operation: "history_page",
        peer_ref: target.peer,
        cursor_upper_bound: successor(target.message)?,
        limit: 1,
    })
}

#[cfg(test)]
#[path = "telegram_source_request_bound_tests.rs"]
mod tests;
