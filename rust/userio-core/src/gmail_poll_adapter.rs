//! Decoded read-only polling of the legacy HimalayaReader.
//!
//! The injected port is for an already selected existing mailbox only. It
//! supplies stable UID snapshots, decoded envelopes (sender already parsed),
//! and existing rendered body strings. This layer does not invoke commands,
//! parse raw provider JSON or MIME, select credentials, establish identity,
//! modify cursors or mailboxes, or expose a network listener.

use std::{
    collections::{HashMap, HashSet},
    time::Duration,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct UidSnapshotRequest;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DecodedUidSnapshot {
    pub uid_mode: bool,
    pub uids: Vec<u64>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct EnvelopeBatchRequest<'a> {
    pub uids: &'a [u32],
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DecodedEnvelope {
    /// Legacy envelope message ID before the existing strip/angle trim.
    pub message_id: String,
    /// Already parsed sender display string; raw address decoding is external.
    pub sender: String,
    pub subject: String,
    pub reply_to: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DecodedEnvelopeRow {
    pub uid: u64,
    pub envelope: Option<DecodedEnvelope>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MessageBodyRequest {
    pub uid: u32,
}

pub trait GmailPollEffects {
    type Error;
    fn snapshot(&mut self, request: UidSnapshotRequest) -> Result<DecodedUidSnapshot, Self::Error>;
    fn envelopes(
        &mut self,
        request: EnvelopeBatchRequest<'_>,
    ) -> Result<Vec<DecodedEnvelopeRow>, Self::Error>;
    /// The existing body renderer returns its complete plain display text.
    fn body(&mut self, request: MessageBodyRequest) -> Result<String, Self::Error>;
}

#[derive(Clone, Copy, Debug)]
pub struct GmailPollRequest<'a> {
    pub cursor: Option<&'a str>,
    pub limit: i64,
    pub snapshot_size: i64,
    pub known_message_ids: &'a [&'a str],
    pub mailbox_address: &'a str,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GmailReadMessage {
    pub message_id: String,
    pub fetch_id: String,
    pub sender: String,
    pub body: String,
    pub subject: String,
    pub mailbox_address: String,
    pub reply_to: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GmailPollResult {
    pub messages: Vec<GmailReadMessage>,
    pub cursor: Option<String>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PollSelectionError {
    InvalidSnapshot,
    InvalidUid,
    UnexpectedUid,
    InvalidEnvelope,
    CursorOutsideSnapshot,
}

#[derive(Debug, Eq, PartialEq)]
pub enum GmailPollError<E> {
    Effect(E),
    InvalidSnapshot,
    InvalidUid,
    UnexpectedUid,
    InvalidEnvelope,
    CursorOutsideSnapshot,
    Deadline,
}

impl<E> From<PollSelectionError> for GmailPollError<E> {
    fn from(error: PollSelectionError) -> Self {
        match error {
            PollSelectionError::InvalidSnapshot => Self::InvalidSnapshot,
            PollSelectionError::InvalidUid => Self::InvalidUid,
            PollSelectionError::UnexpectedUid => Self::UnexpectedUid,
            PollSelectionError::InvalidEnvelope => Self::InvalidEnvelope,
            PollSelectionError::CursorOutsideSnapshot => Self::CursorOutsideSnapshot,
        }
    }
}

fn python_space(c: char) -> bool {
    c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c)
}
fn strip(value: &str) -> &str {
    value.trim_matches(python_space)
}
fn normalized_id(value: &str) -> &str {
    // Python applies strip() first and then strip("<>"), not twice.
    strip(value).trim_matches(|c| matches!(c, '<' | '>'))
}

fn slice_end(len: usize, limit: i64) -> usize {
    if limit < 0 {
        len.saturating_sub(usize::try_from(limit.unsigned_abs()).unwrap_or(usize::MAX))
    } else {
        len.min(usize::try_from(limit).unwrap_or(usize::MAX))
    }
}

/// All decoded UIDs are validated before bounding; then one newest header
/// followed by groups of ten, matching the existing polling order.
pub fn plan_snapshot(
    snapshot: DecodedUidSnapshot,
    limit: i64,
    snapshot_size: i64,
) -> Result<Vec<Vec<u32>>, PollSelectionError> {
    if !snapshot.uid_mode {
        return Err(PollSelectionError::InvalidSnapshot);
    }
    let mut uids = Vec::with_capacity(snapshot.uids.len());
    for uid in snapshot.uids {
        let uid = u32::try_from(uid).map_err(|_| PollSelectionError::InvalidUid)?;
        if uid == 0 {
            return Err(PollSelectionError::InvalidUid);
        }
        uids.push(uid);
    }
    uids.sort_unstable_by(|a, b| b.cmp(a));
    uids.dedup();
    uids.truncate(slice_end(uids.len(), limit.max(snapshot_size)));
    let mut batches = Vec::new();
    if let Some((&first, remaining)) = uids.split_first() {
        batches.push(vec![first]);
        batches.extend(remaining.chunks(10).map(|part| part.to_vec()));
    }
    Ok(batches)
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct SelectedEnvelope {
    uid: u32,
    message_id: String,
    sender: String,
    subject: String,
    reply_to: String,
}

fn select_envelope(uid: u32, envelope: DecodedEnvelope) -> Option<SelectedEnvelope> {
    let normalized = normalized_id(&envelope.message_id);
    let message_id = if normalized.is_empty() {
        uid.to_string()
    } else {
        strip(normalized).to_owned()
    };
    // A nonempty normalized lexeme consisting only of whitespace is skipped
    // by the old pending loop; it is not the empty-ID UID fallback.
    if message_id.is_empty() {
        return None;
    }
    Some(SelectedEnvelope {
        uid,
        message_id,
        sender: envelope.sender,
        subject: strip(&envelope.subject).to_owned(),
        reply_to: normalized_id(&envelope.reply_to).to_owned(),
    })
}

fn order_envelopes(
    requested: &[u32],
    rows: Vec<DecodedEnvelopeRow>,
) -> Result<Vec<SelectedEnvelope>, PollSelectionError> {
    let mut by_uid = HashMap::new();
    for row in rows {
        let uid = u32::try_from(row.uid).map_err(|_| PollSelectionError::UnexpectedUid)?;
        if !requested.contains(&uid) || by_uid.contains_key(&uid) {
            return Err(PollSelectionError::UnexpectedUid);
        }
        let envelope = row.envelope.ok_or(PollSelectionError::InvalidEnvelope)?;
        by_uid.insert(uid, envelope);
    }
    // A deleted UID is missing, never repositioned or replaced by another.
    Ok(requested
        .iter()
        .filter_map(|uid| {
            by_uid
                .remove(uid)
                .and_then(|envelope| select_envelope(*uid, envelope))
        })
        .collect())
}

/// Pure pending selection, consuming only already validated header results.
struct Selection<'a> {
    cursor: Option<String>,
    known: HashSet<&'a str>,
    pending: Vec<SelectedEnvelope>,
    found: bool,
    fallback_count: Option<usize>,
}

impl<'a> Selection<'a> {
    fn new(cursor: Option<&str>, known: &'a [&'a str]) -> Self {
        Self {
            cursor: cursor.map(|value| normalized_id(value).to_owned()),
            known: known.iter().map(|value| normalized_id(value)).collect(),
            pending: Vec::new(),
            found: cursor.is_none(),
            fallback_count: None,
        }
    }

    fn has_anchor(&self) -> bool {
        self.cursor
            .as_deref()
            .is_some_and(|cursor| !cursor.is_empty())
    }

    fn ingest(&mut self, envelopes: Vec<SelectedEnvelope>) -> bool {
        for envelope in envelopes {
            if self.has_anchor() {
                if self.cursor.as_deref() == Some(envelope.message_id.as_str()) {
                    self.found = true;
                    break;
                }
                if self.known.contains(envelope.message_id.as_str()) {
                    // A committed message is not a contiguous UID watermark.
                    // Remember the first fallback, but seek the exact cursor.
                    self.fallback_count.get_or_insert(self.pending.len());
                    continue;
                }
            }
            self.pending.push(envelope);
        }
        self.has_anchor() && self.found
    }

    fn finish(
        mut self,
        limit: i64,
    ) -> Result<(Vec<SelectedEnvelope>, Option<String>), PollSelectionError> {
        if self.has_anchor() && !self.found {
            let Some(count) = self.fallback_count else {
                return Err(PollSelectionError::CursorOutsideSnapshot);
            };
            // The bounded header scan completed without the exact cursor.
            // Reuse the previous newest-known fallback in this case only.
            self.pending.truncate(count);
        }
        self.pending.reverse();
        self.pending.truncate(slice_end(self.pending.len(), limit));
        Ok((self.pending, self.cursor))
    }
}

pub fn poll<E: GmailPollEffects>(
    effects: &mut E,
    request: GmailPollRequest<'_>,
    mut monotonic: impl FnMut() -> Duration,
) -> Result<GmailPollResult, GmailPollError<E::Error>> {
    let mut selection = Selection::new(request.cursor, request.known_message_ids);
    let snapshot = effects
        .snapshot(UidSnapshotRequest)
        .map_err(GmailPollError::Effect)?;
    let batches = plan_snapshot(snapshot, request.limit, request.snapshot_size)?;
    let started = monotonic();
    for batch in batches {
        // The metadata budget starts after the stable UID snapshot and is
        // checked before each batch, not reset by provider page latency.
        if monotonic().saturating_sub(started) >= Duration::from_secs(45) {
            return Err(GmailPollError::Deadline);
        }
        let rows = effects
            .envelopes(EnvelopeBatchRequest { uids: &batch })
            .map_err(GmailPollError::Effect)?;
        if selection.ingest(order_envelopes(&batch, rows)?) {
            break;
        }
    }
    // No bodies are read before all selected headers and the anchor have been
    // processed. The next cursor is only returned after every selected body.
    let (selected, mut cursor) = selection.finish(request.limit)?;
    let mut messages = Vec::with_capacity(selected.len());
    for envelope in selected {
        let body = effects
            .body(MessageBodyRequest { uid: envelope.uid })
            .map_err(GmailPollError::Effect)?;
        cursor = Some(envelope.message_id.clone());
        let sender = if envelope.sender.is_empty() {
            envelope.message_id.clone()
        } else {
            envelope.sender
        };
        messages.push(GmailReadMessage {
            message_id: envelope.message_id,
            fetch_id: envelope.uid.to_string(),
            sender,
            body,
            subject: envelope.subject,
            mailbox_address: request.mailbox_address.to_owned(),
            reply_to: envelope.reply_to,
        });
    }
    Ok(GmailPollResult { messages, cursor })
}
