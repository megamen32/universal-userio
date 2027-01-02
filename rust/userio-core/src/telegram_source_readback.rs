//! Negative-only structural precursor of messenger.resolve and
//! connector_source.resolve_source registered Telegram history_page path.
//! No request dispatch, provider access, source import, body output, ACK,
//! admission, verified receipt or cursor advancement. The actual existing
//! scoped history receipt producer must supply the comparison evidence.

use crate::{
    inbox_envelope_metadata::{python_trim, truthy},
    telegram_replay_readback::Equality,
};
use serde_json::Value;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Refusal {
    ExactPeerRequired,
    ExactProviderMessageIdRequired,
    ProviderSourceNotFound,
    ProviderSourceMismatch,
    ProviderSourceHasNoText,
}
impl Refusal {
    pub(crate) fn legacy_message(self) -> &'static str {
        match self {
            Self::ExactPeerRequired => "exact_peer_required",
            Self::ExactProviderMessageIdRequired => "exact_provider_message_id_required",
            Self::ProviderSourceNotFound => "provider_source_not_found",
            Self::ProviderSourceMismatch => "provider_source_mismatch",
            Self::ProviderSourceHasNoText => "provider_source_has_no_text",
        }
    }
}

#[derive(Debug, PartialEq)]
pub(crate) struct Target<'a> {
    peer: &'a str,
    message: &'a str,
}

fn positive_ascii(value: &str) -> bool {
    value
        .as_bytes()
        .first()
        .is_some_and(|b| (b'1'..=b'9').contains(b))
        && value.bytes().all(|b| b.is_ascii_digit())
}

/// Telegram-specific lexical input shape from the existing caller. Never
/// grants the account read capability or selects a provider.
pub(crate) fn parse_target<'a>(peer: &'a Value, message: &'a Value) -> Result<Target<'a>, Refusal> {
    let peer = peer
        .as_str()
        .filter(|v| positive_ascii(v.strip_prefix('-').unwrap_or(v)))
        .ok_or(Refusal::ExactPeerRequired)?;
    let message = message
        .as_str()
        .filter(|v| positive_ascii(v))
        .ok_or(Refusal::ExactProviderMessageIdRequired)?;
    Ok(Target { peer, message })
}

/// These are externally observed facts from the exact selected history_page
/// receipt. Pointer equality prevents reusing otherwise equal target/page
/// facts on another object. No native trusted producer is yet bound.
pub(crate) struct ScopedHistoryFacts<'a> {
    pub target: &'a Target<'a>,
    pub page: &'a Value,
    pub owner: Equality,
    pub account: Equality,
    pub source: Equality,
    pub peer: Equality,
    pub history_operation: Equality,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Observation {
    ScopeRefused,
    ScopeUnavailable,
    Refused(Refusal),
    // Only the structural refusal rules did not trigger. Not admission or
    // permission to receive, store, acknowledge, or return message content.
    NoRefusalObserved,
}

pub(crate) fn observe<'a>(
    target: &'a Target<'a>,
    page: &'a Value,
    facts: &ScopedHistoryFacts<'a>,
) -> Observation {
    if !std::ptr::eq(target, facts.target) || !std::ptr::eq(page, facts.page) {
        return Observation::ScopeRefused;
    }
    let scope = [
        facts.owner,
        facts.account,
        facts.source,
        facts.peer,
        facts.history_operation,
    ];
    if scope.contains(&Equality::Different) {
        return Observation::ScopeRefused;
    }
    if scope.contains(&Equality::Unavailable) {
        return Observation::ScopeUnavailable;
    }
    match structural_refusal(target, page) {
        Some(reason) => Observation::Refused(reason),
        None => Observation::NoRefusalObserved,
    }
}

/// The exact first-row structure refusal, not receipt scope or authority.
/// The existing scoped observer above still requires all evidence first.
fn structural_refusal(target: &Target<'_>, page: &Value) -> Option<Refusal> {
    // Never use a later row: the bounded page starts below the requested
    // reference, so a deleted message may yield an older first row.
    let Some(row) = page
        .get("messages")
        .and_then(Value::as_array)
        .and_then(|rows| rows.first())
        .and_then(Value::as_object)
    else {
        return Some(Refusal::ProviderSourceNotFound);
    };
    if row.get("message_ref").and_then(Value::as_str) != Some(target.message)
        || row.get("service").is_some_and(truthy)
    {
        return Some(Refusal::ProviderSourceNotFound);
    }
    if row.get("peer_ref").and_then(Value::as_str) != Some(target.peer)
        || row.get("outgoing").and_then(Value::as_bool).is_none()
    {
        return Some(Refusal::ProviderSourceMismatch);
    }
    // Content is not projected, retained, or returned: only the legacy
    // normalized nonempty text shape is observed on the existing receipt.
    if !row
        .get("text")
        .and_then(Value::as_str)
        .is_some_and(|v| !python_trim(v).is_empty())
    {
        return Some(Refusal::ProviderSourceHasNoText);
    }
    None
}

#[path = "telegram_registry_response.rs"]
pub(crate) mod registry_response;

/// Fixed provider response observation only, never a connector handle,
/// authorization proof, permission to read history, or dispatch receipt.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RegisteredTelegramCapabilityObservation {
    HistoryPageAdvertised(bool),
    Forbidden,
    Unavailable,
}

/// Consume exactly the existing registry capability GET response using its
/// existing bounded decoder. The configured provider owner retains custody.
pub fn observe_registered_telegram_capability(
    status: u16,
    body: impl std::io::Read,
) -> RegisteredTelegramCapabilityObservation {
    use registry_response::reader::{consume_response, FixedOperation, ResponseObservation};
    match consume_response(FixedOperation::Capabilities, status, body) {
        ResponseObservation::Capabilities { history_page } => {
            RegisteredTelegramCapabilityObservation::HistoryPageAdvertised(history_page)
        }
        ResponseObservation::Refusal {
            code: "forbidden", ..
        } => RegisteredTelegramCapabilityObservation::Forbidden,
        _ => RegisteredTelegramCapabilityObservation::Unavailable,
    }
}

#[path = "telegram_source_request_bound.rs"]
pub(crate) mod request_bound;

#[path = "telegram_history_registry_selection.rs"]
pub(crate) mod registry_selection;

#[cfg(test)]
#[path = "telegram_source_readback_tests.rs"]
mod tests;
