//! Private, unactivated bridge ticket redemption plan. This does not verify a
//! stored challenge, consume a ticket, create a session or authorize a user.
//! The existing SHA-256 primitive computes the exact request digests; a
//! maintained base64url/constant-time verifier and transactional store adapter
//! remain required. No client assertion can create a verified row or proof.

use crate::private_token_digest::credential_digest;
use rusqlite::Connection;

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
}

pub(crate) enum TicketLookupObservation<'a> {
    Unavailable,
    NoMatch,
    Verified(VerifiedTicketRow<'a>),
}

/// Successful comparison from the missing maintained base64url encoder and
/// constant-time comparator, bound to the exact verifier digest and stored
/// challenge. No public constructor or bool-to-verified conversion.
pub(crate) struct VerifiedPkceProof<'a> {
    verifier_digest: [u8; 32],
    stored_challenge: &'a str,
}

pub(crate) enum PkceObservation<'a> {
    Unavailable,
    Mismatch,
    Verified(VerifiedPkceProof<'a>),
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
    if !row.expires_at.is_finite() || row.user_id.is_empty() || !urlsafe(row.code_challenge, 43, 43)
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
            // Correlate already-verified proof facts; this is NOT the actual
            // PKCE secret comparison or a substitute for constant-time challenge comparison.
            if p.verifier_digest != prepared.verifier_digest
                || p.stored_challenge != row.code_challenge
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
