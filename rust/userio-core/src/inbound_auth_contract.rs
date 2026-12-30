//! Private pure contract for existing configured inbound connector credentials.
//! Configuration parsing, matching, and restricted route classification only.
//! No credential, file, store, registry, provider, archive or ingestion effect.
//! No construction of an owner/session/permission. The future trusted adapter
//! must actually resolve configured files and collision observations, including
//! outbound token-file rotations; an asserted request field is not evidence.
use crate::configured_auth_match::compare_ascii;
use serde_json::Value;
use std::collections::BTreeSet;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum InboundError {
    InvalidConfiguration,
    CredentialUnavailable,
    CredentialConflict,
    ObservationMismatch,
}

/// Configuration metadata only, not a credential or principal. Retain the
/// exact configured owner/account, token-file reference and archive scope.
#[derive(Eq, PartialEq)]
pub(crate) struct Registration {
    user_id: String,
    account_ref: String,
    token_file: String,
    scope: RegistrationScope,
}
#[derive(Eq, PartialEq)]
enum RegistrationScope {
    Passive,
    Archive {
        source_node: String,
        peer_refs: Vec<String>,
    },
}

fn text<'a>(entry: &'a Value, key: &str) -> Result<&'a str, InboundError> {
    entry
        .get(key)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or(InboundError::InvalidConfiguration)
}
fn account(value: &str) -> bool {
    (1..=128).contains(&value.len())
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.:-".contains(&b))
}
fn peer(value: &str) -> bool {
    value.strip_prefix("phone:v1:").is_some_and(|s| {
        s.len() == 64
            && s.bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    })
}

pub(crate) fn parse_config(raw: &str) -> Result<Vec<Registration>, InboundError> {
    let value: Value = serde_json::from_str(raw).map_err(|_| InboundError::InvalidConfiguration)?;
    let entries = value.as_array().ok_or(InboundError::InvalidConfiguration)?;
    entries
        .iter()
        .map(|entry| {
            let obj = entry
                .as_object()
                .ok_or(InboundError::InvalidConfiguration)?;
            let user = text(entry, "user_id")?;
            let acct = text(entry, "account_ref")?;
            let token_file = text(entry, "token_file")?;
            let scope = if obj.len() == 3 {
                RegistrationScope::Passive
            } else if obj.len() == 6
                && user.chars().count() <= 4096
                && token_file.chars().count() <= 4096
                && account(acct)
                && text(entry, "scope")? == "phone-archive-v1"
                && text(entry, "source_node")? == "server-44"
            {
                let peers = entry
                    .get("peer_refs")
                    .and_then(Value::as_array)
                    .ok_or(InboundError::InvalidConfiguration)?;
                if !(1..=4096).contains(&peers.len()) {
                    return Err(InboundError::InvalidConfiguration);
                }
                let mut seen = BTreeSet::new();
                let peer_refs = peers
                    .iter()
                    .map(|v| {
                        let p = v
                            .as_str()
                            .filter(|s| peer(s))
                            .ok_or(InboundError::InvalidConfiguration)?;
                        if !seen.insert(p) {
                            return Err(InboundError::InvalidConfiguration);
                        }
                        Ok(p.to_owned())
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                RegistrationScope::Archive {
                    source_node: "server-44".to_owned(),
                    peer_refs,
                }
            } else {
                return Err(InboundError::InvalidConfiguration);
            };
            Ok(Registration {
                user_id: user.to_owned(),
                account_ref: acct.to_owned(),
                token_file: token_file.to_owned(),
                scope,
            })
        })
        .collect()
}

fn space(c: char) -> bool {
    c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c)
}
fn secret(raw: &str) -> Option<&str> {
    let s = raw.trim_matches(space);
    (!s.is_empty() && s.is_ascii() && !s.chars().any(space)).then_some(s)
}

/// One observation must be bound to the exact configuration entry. No
/// production constructor exists; an authorized source adapter is required.
struct StartupObservation<'a> {
    entry: &'a Registration,
    file_text: Option<&'a str>,
    stored_token_conflict: Option<bool>,
    outbound_conflict: Option<bool>,
}
struct CurrentObservation<'a> {
    entry: &'a Registration,
    // None represents the existing unreadable/absent current file.
    file_text: Option<&'a str>,
}

/// Successful startup shape+collision validation does not retain credentials,
/// cannot grant owner rights, and is not proof of request-time collisions.
struct CheckedRegistrations<'a> {
    entries: &'a [Registration],
}

fn validate_startup<'a>(
    entries: &'a [Registration],
    observations: &[StartupObservation<'a>],
    service_token: &str,
) -> Result<CheckedRegistrations<'a>, InboundError> {
    if entries.len() != observations.len() {
        return Err(InboundError::ObservationMismatch);
    }
    let mut previous: Vec<&str> = Vec::new();
    for (entry, observation) in entries.iter().zip(observations) {
        if !std::ptr::eq(entry, observation.entry) {
            return Err(InboundError::ObservationMismatch);
        }
        let raw = observation
            .file_text
            .ok_or(InboundError::CredentialUnavailable)?;
        let value = secret(raw).ok_or(InboundError::CredentialConflict)?;
        // Compare equal ASCII secrets through the existing maintained helper.
        let service_conflict =
            service_token.is_ascii() && compare_ascii(value, service_token).unwrap_or(false);
        let duplicate = previous
            .iter()
            .any(|prior| compare_ascii(value, prior).unwrap_or(false));
        match (
            service_conflict,
            duplicate,
            observation.stored_token_conflict,
            observation.outbound_conflict,
        ) {
            (true, _, _, _) | (_, true, _, _) | (_, _, Some(true), _) | (_, _, _, Some(true)) => {
                return Err(InboundError::CredentialConflict)
            }
            (_, _, None, _) | (_, _, _, None) => return Err(InboundError::CredentialUnavailable),
            _ => previous.push(value),
        }
    }
    Ok(CheckedRegistrations { entries })
}

#[derive(Eq, PartialEq)]
enum InboundGate<'a> {
    NotMatched,
    InboundDenied,
    ArchiveNotConfigured,
    ArchiveDenied,
    // A distinct scoped match. Further existing payload/owner-account
    // verification must still occur; this is never an ingest permission.
    PassiveValidationRequired(&'a Registration),
    // Requires current collision checks, exact framing and archive descriptor
    // verification. No ordinary owner/service fallback is permitted.
    ArchiveValidationRequired(&'a Registration),
}

fn classify<'a>(
    checked: &CheckedRegistrations<'a>,
    current: &[CurrentObservation<'a>],
    header: Option<&str>,
    method: &str,
    parsed_path: &str,
) -> Result<InboundGate<'a>, InboundError> {
    if checked.entries.len() != current.len()
        || checked
            .entries
            .iter()
            .zip(current)
            .any(|(e, o)| !std::ptr::eq(e, o.entry))
    {
        return Err(InboundError::ObservationMismatch);
    }
    // Deliberately narrower than legacy authenticate(), which skips
    // unreadable or malformed current files. A complete current observation
    // is required before even a no-match can be reported; uncertainty must
    // never permit a later ordinary-auth fallback or a scoped validation.
    let mut matches = Vec::new();
    for observation in current {
        let raw = observation
            .file_text
            .ok_or(InboundError::CredentialUnavailable)?;
        let value = secret(raw).ok_or(InboundError::CredentialConflict)?;
        if let Some(header) = header.filter(|h| h.is_ascii()) {
            let expected = format!("Bearer {value}");
            if compare_ascii(header, &expected).unwrap_or(false) {
                matches.push(observation.entry);
            }
        }
    }
    // This classifier starts at the existing configured inbound gate, after
    // any earlier account-link route. Existing account-link matcher and
    // actual archive receiver / wire / current collision checks stay external.
    if method == "POST" && parsed_path == "/v1/internal/phone-archives" {
        if !checked
            .entries
            .iter()
            .any(|e| matches!(e.scope, RegistrationScope::Archive { .. }))
        {
            return Ok(InboundGate::ArchiveNotConfigured);
        }
        return Ok(match matches.as_slice() {
            [entry] if matches!(entry.scope, RegistrationScope::Archive { .. }) => {
                InboundGate::ArchiveValidationRequired(entry)
            }
            _ => InboundGate::ArchiveDenied,
        });
    }
    Ok(match matches.as_slice() {
        [] => InboundGate::NotMatched,
        [entry]
            if method == "POST"
                && parsed_path == "/v1/messages"
                && matches!(entry.scope, RegistrationScope::Passive) =>
        {
            InboundGate::PassiveValidationRequired(entry)
        }
        _ => InboundGate::InboundDenied,
    })
}

#[cfg(test)]
#[path = "inbound_auth_contract_tests.rs"]
mod tests;
