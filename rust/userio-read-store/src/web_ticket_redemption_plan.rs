//! Private, unactivated bridge ticket redemption plan. This verifies a proof,
//! but cannot consume a ticket, create a session or authorize a user.
//! The existing SHA-256 primitive and maintained base64url/constant-time
//! libraries verify the exact proof; a transactional store adapter remains
//! required. No client assertion can create a verified row or proof.

use crate::private_token_digest::credential_digest;
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use rusqlite::Connection;
use subtle::ConstantTimeEq;

const AUDIENCE: &str = "https://userio.dmo.airlockrun.ru";

fn urlsafe(s: &str, min: usize, max: usize) -> bool {
    (min..=max).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum TicketRefusal {
    AudienceNotAllowed,
    InvalidOrExpiredTicket,
    Unavailable,
}

/// Exact original bridge input after validation. Hashes are never serialized,
/// logged or used as bearer credentials. No credential text is retained.
pub(crate) struct PreparedTicketLookup {
    ticket_digest: [u8; 32],
    verifier_digest: [u8; 32],
}

impl PreparedTicketLookup {
    pub(crate) fn ticket_digest(&self) -> &[u8; 32] {
        &self.ticket_digest
    }
    pub(crate) fn verifier_digest(&self) -> &[u8; 32] {
        &self.verifier_digest
    }
    pub(crate) fn audience(&self) -> &'static str {
        AUDIENCE
    }
}

/// Existing HTTP bridge first verifies its one admitted audience; the store
/// then checks exact ASCII URL-safe input lengths before any lookup.
pub(crate) fn prepare_ticket_lookup(
    ticket: &str,
    code_verifier: &str,
    audience: &str,
) -> Result<PreparedTicketLookup, TicketRefusal> {
    if audience != AUDIENCE {
        return Err(TicketRefusal::AudienceNotAllowed);
    }
    if !urlsafe(ticket, 40, 128) || !urlsafe(code_verifier, 43, 128) {
        return Err(TicketRefusal::InvalidOrExpiredTicket);
    }
    Ok(PreparedTicketLookup {
        ticket_digest: credential_digest(ticket),
        verifier_digest: credential_digest(code_verifier),
    })
}

/// Future trusted effect adapter must obtain this exact row from the same
/// connection under the ticket transaction. Private fields intentionally have
/// no production constructor in this source-only lane.
pub(crate) struct VerifiedTicketRow<'a> {
    connection: &'a Connection,
    ticket_digest: [u8; 32],
    audience: &'a str,
    user_id: &'a str,
    code_challenge: &'a str,
    expires_at: f64,
    source_token_id: Option<&'a str>,
}

pub(crate) enum TicketLookupObservation<'a> {
    Unavailable,
    NoMatch,
    Verified(VerifiedTicketRow<'a>),
}

/// Successful maintained-library comparison bound to the exact validated
/// request and stored challenge. No public constructor or bool conversion.
pub(crate) struct VerifiedPkceProof<'a> {
    prepared: &'a PreparedTicketLookup,
    stored_challenge: &'a str,
}

pub(crate) enum PkceObservation<'a> {
    Unavailable,
    Mismatch,
    Verified(VerifiedPkceProof<'a>),
}

/// Python computes base64url(SHA256(ASCII verifier)) without padding, then
/// compares the stored challenge in constant time. The input digest already
/// came from the validated verifier in prepare_ticket_lookup. Invalid stored
/// shape is unusable metadata, not success. No ticket, row or session effect.
pub(crate) fn verify_pkce_proof<'a>(
    prepared: &'a PreparedTicketLookup,
    stored_challenge: &'a str,
) -> PkceObservation<'a> {
    if !urlsafe(stored_challenge, 43, 43) {
        return PkceObservation::Unavailable;
    }
    let expected = URL_SAFE_NO_PAD.encode(prepared.verifier_digest());
    if !bool::from(expected.as_bytes().ct_eq(stored_challenge.as_bytes())) {
        return PkceObservation::Mismatch;
    }
    PkceObservation::Verified(VerifiedPkceProof {
        prepared,
        stored_challenge,
    })
}

/// Not a consumed-ticket receipt and not a user principal. This private plan
/// merely preserves the facts needed for an atomic compare-and-delete on the
/// same connection. No operation may create a session from this plan; only the
/// eventual effect adapter's successful, committed exactly-one consumption
/// under revalidation can provide a separate consumed receipt.
pub(crate) struct TicketConsumptionRequired<'a> {
    row: VerifiedTicketRow<'a>,
}

pub(crate) fn plan_ticket_consumption<'a>(
    connection: &'a Connection,
    prepared: &PreparedTicketLookup,
    observation: TicketLookupObservation<'a>,
    proof: PkceObservation<'_>,
    now: f64,
) -> Result<TicketConsumptionRequired<'a>, TicketRefusal> {
    use TicketRefusal::*;
    if !now.is_finite() {
        return Err(Unavailable);
    }
    let row = match observation {
        TicketLookupObservation::Unavailable => return Err(Unavailable),
        TicketLookupObservation::NoMatch => return Err(InvalidOrExpiredTicket),
        TicketLookupObservation::Verified(row) => row,
    };
    if !std::ptr::eq(connection, row.connection)
        || prepared.ticket_digest != row.ticket_digest
        || row.audience != AUDIENCE
    {
        return Err(Unavailable);
    }
    // A linked ticket must resolve and retain the original bearer policy.
    // This source-only candidate cannot do so and must not consume it.
    if row.source_token_id.is_some() || !row.expires_at.is_finite() || row.user_id.is_empty() || !urlsafe(row.code_challenge, 43, 43)
    {
        return Err(Unavailable);
    }
    if row.expires_at <= now {
        return Err(InvalidOrExpiredTicket);
    }
    match proof {
        PkceObservation::Unavailable => return Err(Unavailable),
        PkceObservation::Mismatch => return Err(InvalidOrExpiredTicket),
        PkceObservation::Verified(p) => {
            // Correlate already verified proof to this exact request and row.
            if !std::ptr::eq(p.prepared, prepared)
                || !bool::from(
                    p.stored_challenge
                        .as_bytes()
                        .ct_eq(row.code_challenge.as_bytes()),
                )
            {
                return Err(Unavailable);
            }
        }
    }
    Ok(TicketConsumptionRequired { row })
}

#[cfg(test)]
#[path = "web_ticket_redemption_plan_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "web_ticket_transaction_fixture_tests.rs"]
mod transaction_fixture_tests;
