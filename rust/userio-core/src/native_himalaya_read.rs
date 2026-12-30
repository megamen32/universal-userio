//! Read-only Himalaya port for the existing Gmail UID poll contract.
//!
//! The embedding runtime must supply its already-selected mailbox runner
//! and compatible pure display decoders. This module cannot establish
//! account authority, retrieve credentials, select a mailbox, launch a
//! process, construct an arbitrary command, or write mail/cursor state.
use crate::{
    gmail_poll_adapter::{DecodedEnvelope, DecodedEnvelopeRow, DecodedUidSnapshot, EnvelopeBatchRequest,
        GmailPollEffects, MessageBodyRequest, UidSnapshotRequest},
    mail_read_sdk_bridge::read_gmail_poll,
};
use serde_json::Value;
use std::{collections::HashSet, fmt, time::Duration};

pub use crate::gmail_poll_adapter::{GmailPollError, GmailPollRequest, GmailPollResult, GmailReadMessage};
pub use crate::mail_read_sdk_bridge::GmailSdkPollError;

/// Exact executable installed by the existing backend image, not a caller path.
pub const HIMALAYA_READ_EXECUTABLE: &str = "/opt/userio-migration-deps/himalaya";
pub const HIMALAYA_READ_TIMEOUT: Duration = Duration::from_secs(30);

/// Closed operations corresponding to the existing IMAP UID search,
/// envelope fetch, and JSON message read. The runner is already scoped to
/// the selected mailbox; no account or mailbox argument is accepted here.
#[derive(Clone, Copy, Eq, PartialEq)]
pub enum HimalayaReadOperation<'a> {
    Snapshot,
    Envelopes(&'a [u32]),
    Body(u32),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HimalayaReadKind {
    Search,
    Fetch,
    Read,
}

impl HimalayaReadOperation<'_> {
    fn kind(&self) -> HimalayaReadKind {
        match self {
            Self::Snapshot => HimalayaReadKind::Search,
            Self::Envelopes(_) => HimalayaReadKind::Fetch,
            Self::Body(_) => HimalayaReadKind::Read,
        }
    }
}

/// A fixed invocation descriptor, issued only through this read port.
/// No arbitrary argv, shell, external executable or account choice.
#[derive(Clone, Copy)]
pub struct HimalayaReadInvocation<'a> {
    operation: HimalayaReadOperation<'a>,
}

impl<'a> HimalayaReadInvocation<'a> {
    pub fn operation(&self) -> HimalayaReadOperation<'a> { self.operation }
    pub fn executable(&self) -> &'static str { HIMALAYA_READ_EXECUTABLE }
    pub fn timeout(&self) -> Duration { HIMALAYA_READ_TIMEOUT }
}

/// Sanitized legacy command failure; never carries stdout, stderr or arguments.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HimalayaCommandFailure {
    Timeout,
    SpawnError,
    NonzeroExit(i32),
    InvalidResponse,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HimalayaReadError {
    Command { kind: HimalayaReadKind, failure: HimalayaCommandFailure },
    InvalidSnapshot,
    InvalidUid,
    UnexpectedUid,
    InvalidEnvelopeResponse,
    InvalidEnvelope,
    InvalidMessage,
    AddressDecode,
    HtmlDecode,
}

impl fmt::Display for HimalayaReadError {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Command { kind, failure } => {
                let operation = match kind {
                    HimalayaReadKind::Search => "search",
                    HimalayaReadKind::Fetch => "fetch",
                    HimalayaReadKind::Read => "read",
                };
                let (reason, code) = match failure {
                    HimalayaCommandFailure::Timeout => ("timeout", None),
                    HimalayaCommandFailure::SpawnError => ("spawn_error", None),
                    HimalayaCommandFailure::NonzeroExit(code) => ("nonzero_exit", Some(*code)),
                    HimalayaCommandFailure::InvalidResponse => ("invalid_response", None),
                };
                write!(out, "himalaya operation={operation} reason={reason} exit_code=")?;
                match code {
                    Some(code) => write!(out, "{code}"),
                    None => out.write_str("none"),
                }
            }
            Self::InvalidSnapshot => out.write_str("Himalaya must return stable IMAP UIDs"),
            Self::InvalidUid => out.write_str("invalid Himalaya IMAP UID"),
            Self::UnexpectedUid => out.write_str("Himalaya fetched an unexpected IMAP UID"),
            Self::InvalidEnvelopeResponse => out.write_str("invalid Himalaya envelope response"),
            Self::InvalidEnvelope => out.write_str("invalid Himalaya IMAP envelope"),
            Self::InvalidMessage => out.write_str("invalid Himalaya message response"),
            Self::AddressDecode => out.write_str("Himalaya address decoding unavailable"),
            Self::HtmlDecode => out.write_str("Himalaya HTML decoding unavailable"),
        }
    }
}

impl std::error::Error for HimalayaReadError {}

/// Existing trusted mailbox runner, not constructed by this library.
/// The runtime must preserve the bound mailbox and enforce the fixed
/// invocation timeout. Only successful JSON stdout bytes cross this port.
pub trait BoundHimalayaReadRunner {
    fn invoke(&mut self, read: HimalayaReadInvocation<'_>)
        -> Result<Vec<u8>, HimalayaCommandFailure>;
}

/// Failure of a required pure display decoder, without raw provider text.
#[derive(Clone, Copy, Debug)]
pub struct HimalayaDisplayDecodeError;

/// Existing compatible address parsing and visible HTML lexical reduction.
/// Neither function may visit URLs, perform I/O or select a mailbox.
/// HTML returns the visible text before the existing shared normalizer,
/// with the same tolerant lexical/filtering behavior as the existing reader.
pub trait HimalayaDisplayDecoder {
    fn sender_address(&mut self, sender: &str)
        -> Result<Option<String>, HimalayaDisplayDecodeError>;
    fn visible_html(&mut self, html: &str) -> Result<String, HimalayaDisplayDecodeError>;
}

pub struct NativeHimalayaRead<'a, R: BoundHimalayaReadRunner, D: HimalayaDisplayDecoder> {
    runner: &'a mut R,
    decoder: &'a mut D,
}

impl<'a, R: BoundHimalayaReadRunner, D: HimalayaDisplayDecoder> NativeHimalayaRead<'a, R, D> {
    pub fn from_existing_binding(
        runner: Option<&'a mut R>, decoder: Option<&'a mut D>,
    ) -> Result<Self, GmailSdkPollError<HimalayaReadError>> {
        match (runner, decoder) {
            (Some(runner), Some(decoder)) => Ok(Self { runner, decoder }),
            _ => Err(GmailSdkPollError::Unbound),
        }
    }

    pub fn poll(&mut self, request: GmailPollRequest<'_>, monotonic: impl FnMut() -> Duration)
        -> Result<GmailPollResult, GmailSdkPollError<HimalayaReadError>>
    {
        read_gmail_poll(Some(self), request, monotonic)
    }

    fn json(&mut self, operation: HimalayaReadOperation<'_>) -> Result<Value, HimalayaReadError> {
        let kind = operation.kind();
        let data = self.runner.invoke(HimalayaReadInvocation { operation })
            .map_err(|failure| HimalayaReadError::Command { kind, failure })?;
        serde_json::from_slice(&data).map_err(|_| HimalayaReadError::Command {
            kind, failure: HimalayaCommandFailure::InvalidResponse,
        })
    }
}

fn python_space(c: char) -> bool {
    c.is_whitespace() || matches!(c, '\u{001c}'..='\u{001f}')
}

fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(value) => *value,
        Value::Number(value) => value.as_f64().is_some_and(|n| n != 0.0),
        Value::String(value) => !value.is_empty(),
        Value::Array(value) => !value.is_empty(),
        Value::Object(value) => !value.is_empty(),
    }
}

/// These supported envelope fields are strings. Preserve the legacy empty
/// fallback; a malformed truthy non-string is not guessed into a display ID.
fn text_field(value: Option<&Value>) -> Result<String, HimalayaReadError> {
    match value {
        Some(Value::String(value)) => Ok(value.clone()),
        Some(value) if truthy(value) => Err(HimalayaReadError::InvalidEnvelope),
        _ => Ok(String::new()),
    }
}

fn uid(value: Option<&Value>) -> Option<u32> {
    u32::try_from(value?.as_u64()?).ok().filter(|value| *value != 0)
}

fn ascii_suffix<'a>(input: &'a str, tag: &str) -> Option<&'a str> {
    let mut chars = input.chars();
    for expected in tag.chars() {
        if chars.next()?.to_ascii_lowercase() != expected { return None; }
    }
    Some(chars.as_str())
}

/// The existing Gmail reader detects only a doctype-html or an html tag in
/// plain text, not every possible bracketed string. Preserve that boundary.
fn looks_like_mail_html(chunk: &str) -> bool {
    chunk.match_indices('<').any(|(offset, _)| {
        let rest = &chunk[offset + 1..];
        if ascii_suffix(rest, "html").is_some_and(|after|
            after.chars().next().is_some_and(|c| c == '>' || python_space(c)))
        {
            return true;
        }
        ascii_suffix(rest, "!doctype").is_some_and(|after| {
            after.chars().next().is_some_and(python_space)
                && ascii_suffix(after.trim_start_matches(python_space), "html").is_some()
        })
    })
}

fn part_index(value: &Value) -> Option<usize> {
    // Python isinstance(index, int) includes booleans. Other non-integers
    // and negative/out-of-range indexes are ignored by the existing reader.
    if let Some(value) = value.as_bool() { return Some(if value { 1 } else { 0 }); }
    usize::try_from(value.as_u64()?).ok()
}

fn message_body<D: HimalayaDisplayDecoder>(payload: &Value, decoder: &mut D)
    -> Result<String, HimalayaReadError>
{
    let parts = payload.get("parts").and_then(Value::as_array).ok_or(HimalayaReadError::InvalidMessage)?;
    for key in ["text_body", "html_body"] {
        let Some(indexes) = payload.get(key).and_then(Value::as_array) else { continue; };
        let mut chunks = Vec::new();
        for index in indexes {
            let Some(part) = part_index(index).and_then(|i| parts.get(i)).and_then(Value::as_object) else { continue; };
            let Some(mut value) = part.get("body") else { continue; };
            let mut is_html = key == "html_body";
            if let Some(alternatives) = value.as_object() {
                let plain = alternatives.get("Text");
                let html = alternatives.get("Html");
                if key == "text_body" && plain.is_some_and(truthy) {
                    value = plain.unwrap();
                } else if html.is_some_and(truthy) {
                    value = html.unwrap();
                    is_html = true;
                } else if let Some(plain) = plain {
                    value = plain;
                } else {
                    continue;
                }
            }
            let Some(text) = value.as_str() else { continue; };
            let text = text.trim_matches(python_space);
            if text.is_empty() { continue; }
            let chunk = if is_html || looks_like_mail_html(text) {
                let visible = decoder.visible_html(text).map_err(|_| HimalayaReadError::HtmlDecode)?;
                crate::search_html_text::normalize_text(&visible)
            } else {
                text.to_owned()
            };
            if !chunk.is_empty() { chunks.push(chunk); }
        }
        if !chunks.is_empty() { return Ok(chunks.join("\n\n")); }
    }
    Ok(String::new())
}

impl<R: BoundHimalayaReadRunner, D: HimalayaDisplayDecoder> GmailPollEffects for NativeHimalayaRead<'_, R, D> {
    type Error = HimalayaReadError;

    fn snapshot(&mut self, _: UidSnapshotRequest) -> Result<DecodedUidSnapshot, Self::Error> {
        let payload = self.json(HimalayaReadOperation::Snapshot)?;
        let ids = payload.get("ids").and_then(Value::as_array).ok_or(HimalayaReadError::InvalidSnapshot)?;
        if payload.get("uid_mode").and_then(Value::as_bool) != Some(true) {
            return Err(HimalayaReadError::InvalidSnapshot);
        }
        let uids = ids.iter().map(|row| uid(row.get("id")).map(u64::from).ok_or(HimalayaReadError::InvalidUid))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(DecodedUidSnapshot { uid_mode: true, uids })
    }

    fn envelopes(&mut self, request: EnvelopeBatchRequest<'_>) -> Result<Vec<DecodedEnvelopeRow>, Self::Error> {
        if request.uids.is_empty() || request.uids.len() > 10 || request.uids.contains(&0) {
            return Err(HimalayaReadError::UnexpectedUid);
        }
        let payload = self.json(HimalayaReadOperation::Envelopes(request.uids))?;
        let rows = payload.get("messages").and_then(Value::as_array).ok_or(HimalayaReadError::InvalidEnvelopeResponse)?;
        let mut seen = HashSet::new();
        let mut decoded = Vec::with_capacity(rows.len().min(request.uids.len()));
        for row in rows {
            let id = uid(row.get("uid")).ok_or(HimalayaReadError::UnexpectedUid)?;
            if !request.uids.contains(&id) || !seen.insert(id) {
                return Err(HimalayaReadError::UnexpectedUid);
            }
            let envelope = row.get("envelope").and_then(Value::as_object).ok_or(HimalayaReadError::InvalidEnvelope)?;
            let raw_sender = match envelope.get("from").and_then(Value::as_array).and_then(|rows| rows.first()) {
                None => "",
                Some(sender) => sender.as_str().ok_or(HimalayaReadError::InvalidEnvelope)?,
            };
            let sender = self.decoder.sender_address(raw_sender).map_err(|_| HimalayaReadError::AddressDecode)?
                .filter(|address| !address.is_empty()).unwrap_or_else(|| raw_sender.to_owned());
            decoded.push(DecodedEnvelopeRow {
                uid: u64::from(id),
                envelope: Some(DecodedEnvelope {
                    message_id: text_field(envelope.get("message_id"))?,
                    sender,
                    subject: text_field(envelope.get("subject"))?,
                    reply_to: text_field(envelope.get("in_reply_to"))?,
                }),
            });
        }
        Ok(decoded)
    }

    fn body(&mut self, request: MessageBodyRequest) -> Result<String, Self::Error> {
        if request.uid == 0 { return Err(HimalayaReadError::InvalidUid); }
        let payload = self.json(HimalayaReadOperation::Body(request.uid))?;
        message_body(&payload, &mut *self.decoder)
    }
}
