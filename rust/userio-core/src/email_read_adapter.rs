//! Provider-independent read side of the legacy EmailChannel.
//!
//! The injected port supplies already-decoded rows for the caller's existing
//! mailbox selection. This module does not select accounts, establish identity,
//! open IMAP, decode MIME, access attachment bytes, or perform writes. Its peer
//! comparison reproduces the adapter's history semantics, not an access check.

use std::collections::HashSet;

/// The read requests a transport adapter must support. The effect boundary
/// retains the provider-neutral UID and limit without converting to commands.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct EmailPageRequest {
    pub limit: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct EmailOneRequest {
    pub uid: u32,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AttachmentDisplay {
    pub filename: String,
    pub media_type: String,
}

/// Existing parsed mail row. Date stays generic so the actual transport can
/// preserve its date representation and no new timestamp conversion is made.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EmailHistoryRow<D> {
    pub uid: u32,
    pub sender: String,
    pub body: String,
    pub message_id: String,
    pub reply_to_message_id: Option<String>,
    pub date: Option<D>,
    pub attachments: Vec<AttachmentDisplay>,
}

pub trait EmailReadEffects {
    type Date;
    type Error;

    fn fetch_page(
        &mut self,
        request: EmailPageRequest,
    ) -> Result<Vec<EmailHistoryRow<Self::Date>>, Self::Error>;
    fn fetch_one(
        &mut self,
        request: EmailOneRequest,
    ) -> Result<Option<EmailHistoryRow<Self::Date>>, Self::Error>;
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EmailChatSummary {
    pub id: String,
    pub title: String,
    pub username: Option<String>,
    pub kind: &'static str,
    pub unread_count: u64,
}

/// Provider-neutral display fields of the legacy SDK ChatMessage. The
/// provider reply ID comes from the existing parsed message, never guessed.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EmailChatMessage<D> {
    pub chat_id: String,
    pub id: u32,
    pub text: String,
    pub sender_id: Option<String>,
    pub date: Option<D>,
    pub media_type: Option<String>,
    pub filename: Option<String>,
    pub caption: Option<String>,
    pub buttons: Vec<Vec<String>>,
    pub out: bool,
    pub reply_to_msg_id: Option<u32>,
    pub provider_message_id: Option<String>,
    pub provider_reply_to_message_id: Option<String>,
}

fn python_space(c: char) -> bool {
    c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c)
}

/// Legacy _single_message_id for the one already supplied lexical ID. No
/// header parsing or multi-parent inference belongs here.
fn displayed_message_id(value: &str) -> Option<String> {
    if value.chars().count() > 998 {
        return None;
    }
    let trimmed = value.trim_matches(python_space);
    let inside = trimmed.strip_prefix('<')?.strip_suffix('>')?;
    if inside.is_empty()
        || inside
            .chars()
            .any(|c| matches!(c, '<' | '>') || python_space(c))
    {
        return None;
    }
    Some(trimmed.to_owned())
}

/// Pure projection of the SDK message from a decoded row; attachment bytes
/// and transport-specific message objects are intentionally absent.
pub fn project_message<D>(row: EmailHistoryRow<D>) -> EmailChatMessage<D> {
    let first = row.attachments.into_iter().next();
    let (filename, media_type) = first
        .map(|attachment| (Some(attachment.filename), Some(attachment.media_type)))
        .unwrap_or((None, None));
    EmailChatMessage {
        chat_id: row.sender.clone(),
        id: row.uid,
        text: row.body,
        sender_id: Some(row.sender),
        date: row.date,
        media_type,
        filename,
        caption: None,
        buttons: Vec::new(),
        out: false,
        reply_to_msg_id: None,
        provider_message_id: displayed_message_id(&row.message_id),
        provider_reply_to_message_id: row.reply_to_message_id,
    }
}

/// Preserve provider page order and the first occurrence of each nonempty
/// sender, matching the insertion-ordered Python chat summary dictionary.
pub fn project_chat_summaries<D>(rows: Vec<EmailHistoryRow<D>>) -> Vec<EmailChatSummary> {
    project_sender_summaries(rows.into_iter().map(|row| row.sender))
}

/// Pure display summary projection without message bodies or attachment data.
pub(crate) fn project_sender_summaries(
    senders: impl IntoIterator<Item = String>,
) -> Vec<EmailChatSummary> {
    let mut seen = HashSet::new();
    let mut summaries = Vec::new();
    for sender in senders {
        if sender.is_empty() || !seen.insert(sender.clone()) {
            continue;
        }
        summaries.push(EmailChatSummary {
            id: sender.clone(),
            title: sender,
            username: None,
            kind: "dm",
            unread_count: 0,
        });
    }
    summaries
}

/// The legacy Python contract treats None and zero as a default of 100;
/// it fetches at least 100 before filtering. Keep Python's negative slicing
/// behavior too, rather than silently changing the existing adapter API.
fn effective_limit(limit: Option<i64>) -> i64 {
    match limit {
        None | Some(0) => 100,
        Some(limit) => limit,
    }
}

pub fn history_request(limit: Option<i64>) -> EmailPageRequest {
    EmailPageRequest {
        limit: effective_limit(limit).max(100) as u64,
    }
}

pub fn project_history<D>(
    rows: Vec<EmailHistoryRow<D>>,
    peer: &str,
    limit: Option<i64>,
) -> Vec<EmailChatMessage<D>> {
    let mut matching: Vec<_> = rows
        .into_iter()
        .filter(|row| row.sender == peer)
        .map(project_message)
        .collect();
    let limit = effective_limit(limit);
    let end = if limit < 0 {
        matching
            .len()
            .saturating_sub(usize::try_from(limit.unsigned_abs()).unwrap_or(usize::MAX))
    } else {
        usize::try_from(limit).unwrap_or(usize::MAX)
    };
    matching.truncate(end);
    matching
}

pub fn list_chats<E: EmailReadEffects>(effects: &mut E) -> Result<Vec<EmailChatSummary>, E::Error> {
    effects
        .fetch_page(EmailPageRequest { limit: 100 })
        .map(project_chat_summaries)
}

pub fn read_chat<E: EmailReadEffects>(
    effects: &mut E,
    peer: &str,
    limit: Option<i64>,
) -> Result<Vec<EmailChatMessage<E::Date>>, E::Error> {
    effects
        .fetch_page(history_request(limit))
        .map(|rows| project_history(rows, peer, limit))
}

pub fn read_message<E: EmailReadEffects>(
    effects: &mut E,
    peer: &str,
    uid: u32,
) -> Result<Option<EmailChatMessage<E::Date>>, E::Error> {
    effects
        .fetch_one(EmailOneRequest { uid })
        .map(|row| row.filter(|r| r.sender == peer).map(project_message))
}
