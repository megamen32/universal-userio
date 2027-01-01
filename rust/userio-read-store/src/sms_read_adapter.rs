//! Provider-independent read side of AndroidSmsChannel.
//!
//! The injected port supplies existing decoded inbound rows; this module
//! cannot configure a gateway, choose an account, access credentials, send,
//! or open a network connection. Peer normalization here matches existing
//! SDK history semantics and grants no access to a mailbox.

use sha2::{Digest, Sha256};
use std::collections::HashSet;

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

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SmsChatSummary {
    pub id: String,
    pub title: String,
    pub username: Option<String>,
    pub kind: &'static str,
    pub unread_count: u64,
}

/// Exact UTC timestamp at the SDK datetime's microsecond resolution. A zero
/// input timestamp is absent; a nonzero timestamp rounding to zero is present.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct UtcDate {
    pub unix_seconds: i64,
    pub microsecond: u32,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SmsChatMessage {
    pub chat_id: String,
    pub id: u64,
    pub text: String,
    pub sender_id: Option<String>,
    pub date: Option<UtcDate>,
    pub media_type: Option<String>,
    pub filename: Option<String>,
    pub caption: Option<String>,
    pub buttons: Vec<Vec<String>>,
    pub out: bool,
    pub reply_to_msg_id: Option<u64>,
    pub provider_message_id: Option<String>,
    pub provider_reply_to_message_id: Option<String>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SmsProjectionError {
    InvalidTimestamp,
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

fn utc_date(received_at: f64) -> Result<Option<UtcDate>, SmsProjectionError> {
    if received_at == 0.0 {
        return Ok(None);
    }
    // datetime.fromtimestamp in UTC accepts years 1..9999; check the range
    // again after rounding. Split the whole seconds before multiplying the
    // fractional portion, avoiding precision loss at contemporary epochs.
    const MIN: i64 = -62_135_596_800;
    const MAX: i64 = 253_402_300_799;
    let whole = received_at.trunc();
    if !whole.is_finite() || whole < (MIN - 1) as f64 || whole > (MAX + 1) as f64 {
        return Err(SmsProjectionError::InvalidTimestamp);
    }
    let micros = ((received_at - whole) * 1_000_000.0).round_ties_even() as i64;
    let unix_seconds = whole as i64 + micros.div_euclid(1_000_000);
    if !(MIN..=MAX).contains(&unix_seconds) {
        return Err(SmsProjectionError::InvalidTimestamp);
    }
    Ok(Some(UtcDate {
        unix_seconds,
        microsecond: micros.rem_euclid(1_000_000) as u32,
    }))
}

pub fn project_message(row: SmsInboundRow) -> Result<SmsChatMessage, SmsProjectionError> {
    let sender = normalized_sender(&row.sender).to_owned();
    Ok(SmsChatMessage {
        chat_id: sender.clone(),
        id: stable_ref_id(&row.message_id),
        text: row.body,
        sender_id: Some(sender),
        date: utc_date(row.received_at)?,
        media_type: None,
        filename: None,
        caption: None,
        buttons: Vec::new(),
        out: false,
        reply_to_msg_id: None,
        provider_message_id: None,
        provider_reply_to_message_id: None,
    })
}

pub fn project_chat_summaries(rows: Vec<SmsInboundRow>) -> Vec<SmsChatSummary> {
    let mut seen = HashSet::new();
    let mut summaries = Vec::new();
    for row in rows {
        let sender = normalized_sender(&row.sender);
        if sender.is_empty() || !seen.insert(sender.to_owned()) {
            continue;
        }
        summaries.push(SmsChatSummary {
            id: sender.to_owned(),
            title: sender.to_owned(),
            username: None,
            kind: "dm",
            unread_count: 0,
        });
    }
    summaries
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
