//! Pure anonymous visitor planning from explicit trusted configuration.
//! No environment, secret generation/hash, principal, account, cookie write,
//! database lookup or creation. These are instructions for a future verified
//! existing adapter, not authorization or a source of visitor grants.

use std::{collections::BTreeSet, net::Ipv6Addr};

fn python_strip(value: &str) -> &str {
    value.trim_matches(|c: char| c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c))
}

fn valid_ascii_hostname(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 253
        && value.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && label
                    .as_bytes()
                    .first()
                    .is_some_and(u8::is_ascii_alphanumeric)
                && label
                    .as_bytes()
                    .last()
                    .is_some_and(u8::is_ascii_alphanumeric)
                && label
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || c == b'-')
        })
}

fn configured_key(raw: &str) -> Option<String> {
    let host = python_strip(raw).trim_end_matches('.').to_ascii_lowercase();
    // Existing config contains host names, not authorities/ports. A malformed
    // entry never becomes an empty or wildcard grant.
    if valid_ascii_hostname(&host) || host.parse::<Ipv6Addr>().is_ok() {
        Some(host)
    } else {
        None
    }
}

fn valid_port(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 5
        && value.bytes().all(|c| c.is_ascii_digit())
        && value.parse::<u16>().is_ok()
}

/// Normal ASCII Host authorities retain Python's case/trailing-dot
/// normalization and ignore their valid port. Invalid authorities, duplicate
/// or absent hosts, non-ASCII names and otherwise permissive URL syntax are
/// deliberately refused rather than widening a host-scoped visitor decision.
/// IPv6 is parsed only as a literal, never resolved or canonicalized.
fn request_key(host_headers: &[&str]) -> Option<String> {
    let [raw] = host_headers else {
        return None;
    };
    if raw.is_empty()
        || !raw.is_ascii()
        || raw
            .bytes()
            .any(|c| c.is_ascii_control() || c.is_ascii_whitespace())
    {
        return None;
    }
    if let Some(bracketed) = raw.strip_prefix('[') {
        let (address, suffix) = bracketed.split_once(']')?;
        address.parse::<Ipv6Addr>().ok()?;
        if !suffix.is_empty() && !suffix.strip_prefix(':').is_some_and(valid_port) {
            return None;
        }
        return Some(address.to_ascii_lowercase());
    }
    let hostname = if let Some((host, port)) = raw.split_once(':') {
        if !valid_port(port) {
            return None;
        }
        host
    } else {
        raw
    };
    let key = hostname.trim_end_matches('.').to_ascii_lowercase();
    valid_ascii_hostname(&key).then_some(key)
}

/// Trusted deployment-supplied comma-separated allowlist. No built-in hosts,
/// wildcard, suffix matching, URL-derived entries or mutable global config.
pub(crate) struct AutoAccountHosts {
    hosts: BTreeSet<String>,
}
impl AutoAccountHosts {
    pub(crate) fn from_explicit_config(config: &str) -> Self {
        Self {
            hosts: config.split(',').filter_map(configured_key).collect(),
        }
    }

    pub(crate) fn allows(&self, host_headers: &[&str]) -> bool {
        request_key(host_headers).is_some_and(|host| self.hosts.contains(&host))
    }
}

/// Input is the already decoded userio_visitor cookie value from the existing
/// cookie parser. Its absent/malformed outcome is None. HTTP never trims it.
pub(crate) fn valid_decoded_visitor_cookie(value: &str) -> bool {
    (32..=128).contains(&value.len())
        && value
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
}

/// The old store separately strips a supplied token before validation.
/// This does not expose a normalized token or derive any digest.
pub(crate) fn valid_store_visitor_token(value: &str) -> bool {
    valid_decoded_visitor_cookie(python_strip(value))
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum VisitorRequestStep {
    DisabledByHost,
    ReuseRequestCache,
    LookupUsingValidCookie,
    NeedFreshOpaqueToken,
}

pub(crate) struct VisitorRequestPlan {
    step: VisitorRequestStep,
}

/// The caller must invoke this stage only after earlier existing principal
/// resolution candidates fail to match. A cache never bypasses host gating.
pub(crate) fn plan_visitor_request(
    hosts: &AutoAccountHosts,
    host_headers: &[&str],
    request_cache_present: bool,
    decoded_cookie: Option<&str>,
) -> VisitorRequestPlan {
    let step = if !hosts.allows(host_headers) {
        VisitorRequestStep::DisabledByHost
    } else if request_cache_present {
        VisitorRequestStep::ReuseRequestCache
    } else if decoded_cookie.is_some_and(valid_decoded_visitor_cookie) {
        VisitorRequestStep::LookupUsingValidCookie
    } else {
        VisitorRequestStep::NeedFreshOpaqueToken
    };
    VisitorRequestPlan { step }
}

impl VisitorRequestPlan {
    pub(crate) fn step(&self) -> VisitorRequestStep {
        self.step
    }

    /// The actual trusted adapter retains the exact cookie/generated value.
    /// This plan holds no token. A fresh-token step does not authorize lookup
    /// until the adapter supplies a validated generated value, and cannot
    /// replace the existing-cookie branch with a newly supplied token.
    pub(crate) fn plan_lookup(&self, generated_token: Option<&str>) -> Option<VisitorLookupPlan> {
        match self.step {
            VisitorRequestStep::LookupUsingValidCookie if generated_token.is_none() => {
                Some(VisitorLookupPlan { new_cookie: false })
            }
            VisitorRequestStep::NeedFreshOpaqueToken
                if generated_token.is_some_and(valid_decoded_visitor_cookie) =>
            {
                Some(VisitorLookupPlan { new_cookie: true })
            }
            _ => None,
        }
    }
}

pub(crate) const VISITOR_COOKIE_NAME: &str = "userio_visitor";
pub(crate) const VISITOR_COOKIE_MAX_AGE: u64 = 365 * 24 * 60 * 60;
pub(crate) const VISITOR_COOKIE_PATH: &str = "/";

pub(crate) struct VisitorLookupPlan {
    new_cookie: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum VisitorLookupOutcome {
    ExistingMapping,
    NoMapping,
    Unavailable,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum VisitorStoreStep {
    RefreshExistingLastSeen,
    InsertAnonymousAndSessionAtomically,
    StopUnavailable,
}

impl VisitorLookupPlan {
    /// Prospective cookie directive; only the real adapter may emit it after
    /// a successful existing lookup/transaction. The plan carries no value.
    pub(crate) fn new_cookie_required(&self) -> bool {
        self.new_cookie
    }

    pub(crate) fn after_lookup(&self, outcome: VisitorLookupOutcome) -> VisitorStoreStep {
        match outcome {
            VisitorLookupOutcome::ExistingMapping => VisitorStoreStep::RefreshExistingLastSeen,
            VisitorLookupOutcome::NoMapping => {
                VisitorStoreStep::InsertAnonymousAndSessionAtomically
            }
            VisitorLookupOutcome::Unavailable => VisitorStoreStep::StopUnavailable,
        }
    }
}

#[cfg(test)]
#[path = "anonymous_visitor_plan_tests.rs"]
mod tests;
