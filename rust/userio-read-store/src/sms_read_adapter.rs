//! Provider-independent read side of AndroidSmsChannel.
//!
//! The injected port supplies existing decoded inbound rows; this module
//! cannot configure a gateway, choose an account, access credentials, send,
//! or open a network connection. Peer normalization here matches existing
//! SDK history semantics and grants no access to a mailbox.

use sha2::{Digest, Sha256};
pub use userio_core::SmsChatSummary;
pub use userio_core::sms_message_projection::{SmsChatMessage, SmsProjectionError, UtcDate};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SmsInboundRequest;

#[derive(Clone, Debug, PartialEq)]
pub struct SmsInboundRow {
    pub message_id: String,
    pub sender: String,
    pub body: String,
    pub received_at: f64,
}

pub trait SmsReadEffects {
    type Error;
    fn inbound(&mut self, request: SmsInboundRequest) -> Result<Vec<SmsInboundRow>, Self::Error>;
}

#[derive(Debug, Eq, PartialEq)]
pub enum SmsReadError<E> {
    Effect(E),
    Projection(SmsProjectionError),
}

/// Preserve the SDK's stable_ref_id: the first six bytes of SHA-256, big
/// endian, a 48-bit display ID. This is not a credential or authority token.
pub fn stable_ref_id(opaque_id: &str) -> u64 {
    let digest = Sha256::digest(opaque_id.as_bytes());
    u64::from_be_bytes([
        0, 0, digest[0], digest[1], digest[2], digest[3], digest[4], digest[5],
    ])
}

fn normalized_sender(sender: &str) -> &str {
    sender.trim_start_matches('+')
}

pub fn project_message(row: SmsInboundRow) -> Result<SmsChatMessage, SmsProjectionError> {
    userio_core::sms_message_projection::project_message(
        normalized_sender(&row.sender).to_owned(), stable_ref_id(&row.message_id),
        row.body, row.received_at,
    )
}

pub fn project_chat_summaries(rows: Vec<SmsInboundRow>) -> Vec<SmsChatSummary> {
    userio_core::project_sms_sender_summaries(
        rows.into_iter()
            .map(|row| normalized_sender(&row.sender).to_owned()),
    )
}

fn effective_limit(limit: Option<i64>) -> i64 {
    match limit {
        None | Some(0) => 100,
        Some(limit) => limit,
    }
}

pub fn project_history(
    rows: Vec<SmsInboundRow>,
    peer: &str,
    limit: Option<i64>,
) -> Result<Vec<SmsChatMessage>, SmsProjectionError> {
    let peer = normalized_sender(peer);
    // Python constructs all matching message projections before slicing.
    // Preserve timestamp failures even in a later matching row.
    let mut matching: Vec<_> = rows
        .into_iter()
        .filter(|row| normalized_sender(&row.sender) == peer)
        .map(project_message)
        .collect::<Result<_, _>>()?;
    let limit = effective_limit(limit);
    let end = if limit < 0 {
        matching
            .len()
            .saturating_sub(usize::try_from(limit.unsigned_abs()).unwrap_or(usize::MAX))
    } else {
        usize::try_from(limit).unwrap_or(usize::MAX)
    };
    matching.truncate(end);
    Ok(matching)
}

pub fn project_one(
    rows: Vec<SmsInboundRow>,
    peer: &str,
    id: u64,
) -> Result<Option<SmsChatMessage>, SmsProjectionError> {
    let peer = normalized_sender(peer);
    rows.into_iter()
        .find(|row| normalized_sender(&row.sender) == peer && stable_ref_id(&row.message_id) == id)
        .map(project_message)
        .transpose()
}

pub fn list_chats<E: SmsReadEffects>(
    effects: &mut E,
) -> Result<Vec<SmsChatSummary>, SmsReadError<E::Error>> {
    effects
        .inbound(SmsInboundRequest)
        .map(project_chat_summaries)
        .map_err(SmsReadError::Effect)
}

pub fn read_chat<E: SmsReadEffects>(
    effects: &mut E,
    peer: &str,
    limit: Option<i64>,
) -> Result<Vec<SmsChatMessage>, SmsReadError<E::Error>> {
    let rows = effects
        .inbound(SmsInboundRequest)
        .map_err(SmsReadError::Effect)?;
    project_history(rows, peer, limit).map_err(SmsReadError::Projection)
}

pub fn read_message<E: SmsReadEffects>(
    effects: &mut E,
    peer: &str,
    id: u64,
) -> Result<Option<SmsChatMessage>, SmsReadError<E::Error>> {
    let rows = effects
        .inbound(SmsInboundRequest)
        .map_err(SmsReadError::Effect)?;
    project_one(rows, peer, id).map_err(SmsReadError::Projection)
}
