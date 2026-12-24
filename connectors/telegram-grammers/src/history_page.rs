//! Read-only bounded Telegram history. Cursor validation and message projection
//! are deliberately independent of the provider transport.
use crate::{operations, provider};
use grammers_session::types::PeerId;
use grammers_tl_types::{enums as e, Serializable};
use opentele2_grammers::client::Invoker;
use serde_json::{json, Value};

#[derive(Clone, Debug)]
pub struct PageRequest {
    pub account: String,
    pub conversation: String,
    pub peer: String,
    pub limit: i32,
    pub before: i32,
}

impl PageRequest {
    pub fn parse(account: &str, peer: &str, input: &Value) -> Result<Self, &'static str> {
        let obj = input
            .as_object()
            .filter(|o| o.len() == 3)
            .ok_or("invalid_request")?;
        let conversation = obj
            .get("conversation_id")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty() && s.len() <= 512)
            .ok_or("invalid_request")?;
        let limit = obj
            .get("limit")
            .and_then(Value::as_i64)
            .filter(|n| (1..=100).contains(n))
            .ok_or("invalid_request")? as i32;
        let cursor = obj
            .get("cursor")
            .and_then(Value::as_str)
            .filter(|s| s.len() <= 1024)
            .ok_or("invalid_request")?;
        let before = if cursor.is_empty() {
            0
        } else {
            let value: Value = serde_json::from_str(cursor).map_err(|_| "invalid_request")?;
            if value.as_object().is_none_or(|o| o.len() != 4)
                || value["account"] != account
                || value["conversation"] != conversation
                || value["peer"] != peer
            {
                return Err("invalid_request");
            }
            value["before"]
                .as_i64()
                .and_then(|n| i32::try_from(n).ok())
                .filter(|n| *n > 0)
                .ok_or("invalid_request")?
        };
        Ok(Self {
            account: account.into(),
            conversation: conversation.into(),
            peer: peer.into(),
            limit,
            before,
        })
    }

    fn cursor(&self, before: i32) -> String {
        json!({"account":self.account,"conversation":self.conversation,
               "peer":self.peer,"before":before})
        .to_string()
    }
}

fn peer_id(value: &e::Peer) -> Option<String> {
    match value {
        e::Peer::User(v) => PeerId::user(v.user_id),
        e::Peer::Chat(v) => PeerId::chat(v.chat_id),
        e::Peer::Channel(v) => PeerId::channel(v.channel_id),
    }?
    .bot_api_dialog_id()
    .map(|n| n.to_string())
}

fn project(
    request: &PageRequest,
    scope: &provider::Scope,
    raw: &e::Message,
) -> Result<(i32, Value), &'static str> {
    let (id, out, peer, sender, body, date, service) = match raw {
        e::Message::Message(m) => (
            m.id,
            m.out,
            &m.peer_id,
            m.from_id.as_ref(),
            m.message.clone(),
            m.date,
            false,
        ),
        e::Message::Service(m) => (
            m.id,
            m.out,
            &m.peer_id,
            m.from_id.as_ref(),
            crate::incoming::service_body(&m.action),
            m.date,
            true,
        ),
        _ => return Err("unavailable"),
    };
    if id <= 0
        || date <= 0
        || (request.before > 0 && id >= request.before)
        || peer.to_bytes() != scope.peer.to_bytes()
        || peer_id(peer).as_deref() != Some(request.peer.as_str())
    {
        return Err("unavailable");
    }
    let sender = if out {
        request
            .account
            .strip_prefix("telegram:")
            .filter(|s| !s.is_empty())
            .ok_or("unavailable")?
            .to_owned()
    } else {
        match sender {
            Some(s) => peer_id(s).ok_or("unavailable")?,
            None => request.peer.clone(),
        }
    };
    let mid = format!("{}|{}:{}", request.account, request.peer, id);
    let direction = if service {
        "system"
    } else if out {
        "outgoing"
    } else {
        "incoming"
    };
    let mut meta = json!({});
    let mut media = Vec::new();
    let mut edited_at = None;
    if let e::Message::Message(m) = raw {
        provider::add_reply_coordinates(&mut meta, m);
        edited_at = m.edit_date;
        if let Some(mut attachment) = m
            .media
            .as_ref()
            .map(crate::incoming::message_attachment)
            .filter(|item| !item.is_null())
        {
            attachment["provider_ref"] = json!(id.to_string());
            if matches!(attachment["kind"].as_str(), Some("voice" | "audio")) {
                attachment["transcription_status"] = json!("not_requested");
            }
            media.push(attachment);
        }
    }
    Ok((
        id,
        json!({
            "source":{"account_ref":request.account,"conversation_id":request.conversation,
                      "peer_id":request.peer,"channel":"telegram","message_id":mid,
                      "provider_message_id":id.to_string(),"direction":direction,
                      "thread_id":meta["provider_thread_id"].as_str().unwrap_or(""),
                      "reply_to_provider_message_id":meta["provider_reply_to"].as_str().unwrap_or(""),
                      "invocation":{"mention":false,"reply":false}},
            "author":{"id":sender,"name":"","role":if out {"owner"} else {"participant"}},
            "text":body,"at":date,"edited_at":edited_at,"media":media
        }),
    ))
}

// Provider results can be in either order; validate the entire page before
// returning any message. Only an observed empty page terminates pagination.
fn page(
    request: &PageRequest,
    scope: &provider::Scope,
    items: Vec<e::Message>,
) -> Result<Value, &'static str> {
    if items.len() > request.limit as usize {
        return Err("unavailable");
    }
    let mut messages: Vec<_> = items
        .iter()
        .map(|m| project(request, scope, m))
        .collect::<Result<_, _>>()?;
    messages.sort_by_key(|(id, _)| *id);
    if messages.windows(2).any(|w| w[0].0 == w[1].0) {
        return Err("unavailable");
    }
    let next = messages
        .first()
        .map(|(id, _)| request.cursor(*id))
        .unwrap_or_default();
    let more = !next.is_empty();
    Ok(
        json!({"messages":messages.into_iter().map(|(_,m)| m).collect::<Vec<_>>(),
              "next_cursor":next,"partial":false,"more_stored":more,"page_limit":request.limit}),
    )
}

pub(crate) async fn fetch<I: Invoker>(
    invoker: &I,
    scope: &provider::Scope,
    request: &PageRequest,
) -> Result<Value, &'static str> {
    if !provider::valid_scope(scope, &request.account)
        || peer_id(&scope.peer).as_deref() != Some(request.peer.as_str())
    {
        return Err("forbidden");
    }
    let native = operations::history_before(
        invoker,
        scope.input_peer.clone(),
        request.limit,
        request.before,
    )
    .await
    .map_err(|_| "unavailable")?;
    let items = provider::unpack(native).map_err(|_| "unavailable")?;
    page(request, scope, items)
}
