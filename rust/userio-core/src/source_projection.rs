//! Shared message author and source coordinates, matching source_projection.py.
//! Provider reads and Python's coercion of permissive legacy routing JSON stay
//! at the caller boundary; all identity/role/coordinate precedence lives here.
use serde_json::{json, Value};

#[derive(Debug, Clone, Copy, Default)]
pub struct Routing<'a> {
    pub author_id: &'a str,
    pub author_name: &'a str,
    pub author_username: &'a str,
    pub author_first_name: &'a str,
    pub author_last_name: &'a str,
    pub reply_to_message_id: &'a str,
    pub reply_to_msg_id: &'a str,
    pub reply_to_top_id: &'a str,
    pub thread_id: &'a str,
    pub forum_topic: bool,
    pub is_exact_account_mention: bool,
    pub is_reply_to_account: bool,
}

#[derive(Debug, Clone, Copy)]
pub struct Author<'a> {
    pub channel: &'a str,
    pub account_ref: &'a str,
    pub conversation_kind: &'a str,
    pub peer_id: &'a str,
    pub direction: &'a str,
    pub sender: &'a str,
    pub sender_name: &'a str,
    pub gmail_sender_id: &'a str,
}

fn first<'a>(candidates: &[&'a str]) -> &'a str {
    candidates
        .iter()
        .copied()
        .find(|s| !s.is_empty())
        .unwrap_or("")
}

/// Borrowed authoritative projection, shared by every serialization boundary.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AuthorView<'a> {
    pub id: &'a str,
    pub name: &'a str,
    pub username: &'a str,
    pub first_name: &'a str,
    pub last_name: &'a str,
    pub role: &'static str,
}

pub fn author_view<'a>(a: Author<'a>, r: Routing<'a>) -> AuthorView<'a> {
    let outgoing = a.direction == "outgoing";
    let default_id = match a.channel {
        "gmail" if outgoing => a.gmail_sender_id,
        "dion" if outgoing && a.account_ref.starts_with("dion:") => {
            a.account_ref.rsplit(':').next().unwrap_or("")
        }
        "telegram" if outgoing => a.account_ref.strip_prefix("telegram:").unwrap_or(a.sender),
        "telegram" if a.conversation_kind == "direct" => a.peer_id,
        _ => a.sender,
    };
    AuthorView {
        id: first(&[r.author_id, default_id]),
        name: first(&[
            r.author_name,
            a.sender_name,
            if outgoing { "" } else { a.sender },
        ]),
        username: r.author_username,
        first_name: r.author_first_name,
        last_name: r.author_last_name,
        role: if outgoing { "owner" } else { "interlocutor" },
    }
}

pub fn canonical_author(a: Author<'_>, r: Routing<'_>) -> Value {
    let v = author_view(a, r);
    json!({
        "id": v.id, "name": v.name, "username": v.username,
        "first_name": v.first_name, "last_name": v.last_name, "role": v.role,
    })
}

#[derive(Debug, Clone, Copy)]
pub struct Source<'a> {
    pub account_ref: &'a str,
    pub conversation_id: &'a str,
    pub peer_id: &'a str,
    pub conversation_kind: &'a str,
    pub channel: &'a str,
    pub message_id: &'a str,
    pub provider_message_id: &'a str,
    pub direction: &'a str,
    pub thread_id: &'a str,
    pub reply_to: &'a str,
}

/// Full unchanged source identity plus the two resolved coordinates and flags.
#[derive(Debug, Clone, Copy)]
pub struct SourceView<'a> {
    pub source: Source<'a>,
    pub thread_id: &'a str,
    pub reply_to_provider_message_id: &'a str,
    pub mention: bool,
    pub reply: bool,
}

pub fn source_view<'a>(s: Source<'a>, r: Routing<'a>) -> SourceView<'a> {
    let parent = first(&[s.reply_to, r.reply_to_message_id, r.reply_to_msg_id]);
    let mut topic = first(&[s.thread_id, r.reply_to_top_id, r.thread_id]);
    if topic.is_empty() && s.channel == "telegram" && r.forum_topic {
        topic = parent;
    }
    SourceView {
        source: s,
        thread_id: topic,
        reply_to_provider_message_id: parent,
        mention: r.is_exact_account_mention,
        reply: r.is_reply_to_account,
    }
}

pub fn canonical_source(s: Source<'_>, r: Routing<'_>) -> Value {
    let v = source_view(s, r);
    let s = v.source;
    json!({
        "account_ref": s.account_ref, "conversation_id": s.conversation_id,
        "peer_id": s.peer_id, "conversation_kind": s.conversation_kind,
        "message_id": s.message_id, "provider_message_id": s.provider_message_id,
        "channel": s.channel, "direction": s.direction,
        "thread_id": v.thread_id, "reply_to_provider_message_id": v.reply_to_provider_message_id,
        "invocation": {"mention": v.mention, "reply": v.reply},
    })
}
