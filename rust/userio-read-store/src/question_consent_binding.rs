//! Private pure checks for the legacy question-consent browser boundary.
//! No cookie parser, session verification, credential loading, action lookup,
//! approval recording, route dispatch or provider effect. A trusted adapter
//! still must supply verified facts from the same existing owner/snapshot.

use ring::hmac;
use serde_json::json;

/// A verified interactive **web-session** result, never a bearer/proxy fact.
/// There is deliberately no constructor outside this module yet.
struct InteractiveSession<'a> {
    session: &'a str,
    user_id: &'a str,
    role: &'a str,
    service_account: bool,
    read_only: bool,
    messenger_accounts_present: bool,
    messenger_grants_present: bool,
}

/// Already verified, current consent prerequisites. Not caller assertions.
struct CurrentOwnerFacts<'a> {
    default_user_id: &'a str,
    send_enabled: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum GateRefusal {
    InteractiveOwnerSessionRequired,
    InteractiveOwnerApprovalRequired,
    UnrestrictedOwnerSessionRequired,
    CurrentSendGrantRequired,
    ApprovalSessionCsrfInvalid,
    BindingUnavailable,
}

/// Passing a pure gate only requires the actual next trusted check.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum GateProgress {
    ContinueToConsentSnapshot,
    ContinueToRevalidateAndRecord,
}

fn check_owner(
    session: Option<&InteractiveSession<'_>>,
    facts: Option<&CurrentOwnerFacts<'_>>,
) -> Result<GateProgress, GateRefusal> {
    let Some(session) = session else {
        return Err(GateRefusal::InteractiveOwnerSessionRequired);
    };
    if session.session.is_empty()
        || session.service_account || session.read_only || session.role != "owner"
    {
        return Err(GateRefusal::InteractiveOwnerSessionRequired);
    }
    let Some(facts) = facts else {
        return Err(GateRefusal::BindingUnavailable);
    };
    if session.user_id != facts.default_user_id {
        return Err(GateRefusal::InteractiveOwnerApprovalRequired);
    }
    if session.messenger_accounts_present || session.messenger_grants_present {
        return Err(GateRefusal::UnrestrictedOwnerSessionRequired);
    }
    if !facts.send_enabled {
        return Err(GateRefusal::CurrentSendGrantRequired);
    }
    Ok(GateProgress::ContinueToConsentSnapshot)
}

/// Only the authoritative snapshot returned by consent.preview may construct
/// this value, never a submitted form. It is not a permission or approval.
struct ConsentSnapshot<'a> {
    action_id: &'a str,
    action_hash: &'a str,
    body_sha256: &'a str,
    question_id: &'a str,
    epoch: i64,
}

/// Preserve the exact compact UTF-8 array used by the legacy browser binding.
/// The current snapshot is authoritative; submitted hash/epoch fields are
/// intentionally NOT used for this comparison.
fn binding_bytes(session: &InteractiveSession<'_>, snap: &ConsentSnapshot<'_>)
    -> Result<Vec<u8>, GateRefusal>
{
    serde_json::to_vec(&json!([
        session.session, snap.action_id, snap.action_hash,
        snap.body_sha256, snap.question_id, snap.epoch,
    ])).map_err(|_| GateRefusal::BindingUnavailable)
}

fn decode_lowercase_hex(value: &str) -> Option<[u8; 32]> {
    fn digit(b: u8) -> Option<u8> {
        match b {
            b'0'..=b'9' => Some(b - b'0'),
            b'a'..=b'f' => Some(b - b'a' + 10),
            _ => None,
        }
    }
    if value.len() != 64 {
        return None;
    }
    let mut decoded = [0; 32];
    for (out, pair) in decoded.iter_mut().zip(value.as_bytes().chunks_exact(2)) {
        *out = digit(pair[0])? * 16 + digit(pair[1])?;
    }
    Some(decoded)
}

/// Verify only; never mint a browser token or record approval. The existing
/// route must first enforce its origin, bounded form, exact decision and
/// current opaque consent snapshot. Even a match cannot bypass separately
/// revalidating all submitted fields and the transaction's current state.
fn verify_binding(
    session: Option<&InteractiveSession<'_>>,
    facts: Option<&CurrentOwnerFacts<'_>>,
    configured_key: Option<&[u8]>,
    current_snapshot: Option<&ConsentSnapshot<'_>>,
    submitted_csrf: &str,
) -> Result<GateProgress, GateRefusal> {
    check_owner(session, facts)?;
    let (Some(session), Some(key), Some(snap)) = (session, configured_key, current_snapshot) else {
        return Err(GateRefusal::BindingUnavailable);
    };
    if key.is_empty() {
        return Err(GateRefusal::BindingUnavailable);
    }
    let tag = decode_lowercase_hex(submitted_csrf)
        .ok_or(GateRefusal::ApprovalSessionCsrfInvalid)?;
    let key = hmac::Key::new(hmac::HMAC_SHA256, key);
    hmac::verify(&key, &binding_bytes(session, snap)?, &tag)
        .map_err(|_| GateRefusal::ApprovalSessionCsrfInvalid)?;
    Ok(GateProgress::ContinueToRevalidateAndRecord)
}

#[cfg(test)]
#[path = "question_consent_binding_tests.rs"]
mod tests;
