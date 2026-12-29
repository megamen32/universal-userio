//! Read-only bounded Telegram history. Cursor validation and message projection
//! are deliberately independent of the provider transport.
use crate::{operations, provider};
use grammers_session::types::{PeerAuth, PeerId, PeerRef};
use grammers_tl_types::{enums as e, functions, types as t, Serializable};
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
) -> Result<(i32, Option<Value>), &'static str> {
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
    let sender = match sender {
        Some(s) => peer_id(s).ok_or("unavailable")?,
        None if out => request
            .account
            .strip_prefix("telegram:")
            .filter(|s| !s.is_empty())
            .ok_or("unavailable")?
            .to_owned(),
        // A direct inbound dialog identifies its only counterparty, and a
        // native broadcast post explicitly identifies the channel as author.
        None if matches!(peer, e::Peer::User(_))
            || (matches!(peer, e::Peer::Channel(_))
                && matches!(raw, e::Message::Message(message) if message.post)) =>
        {
            request.peer.clone()
        }
        // Group membership establishes message scope, not the sender. Skip
        // unattributed items while retaining their observed native cursor.
        None => return Ok((id, None)),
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
    let mut projection = json!({
        "source":{"account_ref":request.account,"conversation_id":request.conversation,
                  "peer_id":request.peer,"channel":"telegram","message_id":mid,
                  "provider_message_id":id.to_string(),"direction":direction,
                  "thread_id":meta["provider_thread_id"].as_str().unwrap_or(""),
                  "reply_to_provider_message_id":meta["provider_reply_to"].as_str().unwrap_or(""),
                  "invocation":{"mention":false,"reply":false}},
        "author":{"id":sender,"name":"","role":if out {"owner"} else {"participant"}},
        "text":body,"at":date,"edited_at":edited_at,"media":media
    });
    // The provider page is fresh evidence, unlike the passive stored media
    // summary. Reuse the exact single-message poll projection, including null
    // for unknown counts, without adding voter identities or another RPC.
    if let e::Message::Message(m) = raw {
        if let Some(poll) = m.media.as_ref().and_then(provider::poll) {
            projection["poll"] = poll;
        }
    }
    Ok((id, Some(projection)))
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
    let partial = messages.iter().any(|(_, message)| message.is_none());
    Ok(
        json!({"messages":messages.into_iter().filter_map(|(_,m)| m).collect::<Vec<_>>(),
              "next_cursor":next,"partial":partial,"more_stored":more,"page_limit":request.limit}),
    )
}

// A converted session may not know a stored direct dialog's access hash.
// GetDialogs is passive and scoped to the verified account. Never use the
// library iterator here: it updates unrelated channel gap coordinates.
fn user_hash(users: &[e::User], id: i64) -> Option<i64> {
    users.iter().find_map(|value| match value {
        e::User::User(user) if user.id == id && !user.min => user.access_hash,
        _ => None,
    })
}

fn offset_peer(peer: &e::Peer, users: &[e::User], chats: &[e::Chat]) -> Option<e::InputPeer> {
    match peer {
        e::Peer::User(user) => Some(e::InputPeer::User(t::InputPeerUser {
            user_id: user.user_id,
            access_hash: user_hash(users, user.user_id)?,
        })),
        e::Peer::Chat(chat) => Some(e::InputPeer::Chat(t::InputPeerChat {
            chat_id: chat.chat_id,
        })),
        e::Peer::Channel(channel) => {
            let hash = chats.iter().find_map(|value| match value {
                e::Chat::Channel(chat) if chat.id == channel.channel_id && !chat.min => {
                    chat.access_hash
                }
                e::Chat::ChannelForbidden(chat) if chat.id == channel.channel_id => {
                    Some(chat.access_hash)
                }
                _ => None,
            })?;
            Some(e::InputPeer::Channel(t::InputPeerChannel {
                channel_id: channel.channel_id,
                access_hash: hash,
            }))
        }
    }
}

fn dialog_offset(
    dialogs: &[e::Dialog],
    messages: &[e::Message],
    users: &[e::User],
    chats: &[e::Chat],
) -> Option<(i32, i32, e::InputPeer)> {
    dialogs.iter().rev().find_map(|value| {
        let e::Dialog::Dialog(dialog) = value else {
            return None;
        };
        let date = messages.iter().find_map(|message| {
            let (id, peer, date) = match message {
                e::Message::Message(item) => (item.id, &item.peer_id, item.date),
                e::Message::Service(item) => (item.id, &item.peer_id, item.date),
                _ => return None,
            };
            (id == dialog.top_message && peer.to_bytes() == dialog.peer.to_bytes() && date > 0)
                .then_some(date)
        })?;
        Some((
            date,
            dialog.top_message,
            offset_peer(&dialog.peer, users, chats)?,
        ))
    })
}

// At most 500 dialog summaries, and no writes/acks. The caller has already
// established the exact owned stored conversation and verified account.
pub(crate) async fn resolve_stored_user<I: Invoker>(
    invoker: &I,
    id: PeerId,
) -> Result<PeerRef, &'static str> {
    let user_id = id.bare_id().ok_or("unavailable")?;
    if PeerId::user(user_id) != Some(id) {
        return Err("unavailable");
    }
    let mut request = functions::messages::GetDialogs {
        exclude_pinned: false,
        folder_id: None,
        offset_date: 0,
        offset_id: 0,
        offset_peer: e::InputPeer::Empty,
        limit: 100,
        hash: 0,
    };
    for _ in 0..5 {
        let response = invoker.invoke(&request).await.map_err(|_| "unavailable")?;
        let (dialogs, messages, users, chats, last) = match response {
            e::messages::Dialogs::Dialogs(d) => (d.dialogs, d.messages, d.users, d.chats, true),
            e::messages::Dialogs::Slice(d) => (d.dialogs, d.messages, d.users, d.chats, false),
            e::messages::Dialogs::NotModified(_) => return Err("unavailable"),
        };
        if let Some(hash) = user_hash(&users, user_id) {
            return Ok(PeerRef {
                id,
                auth: PeerAuth::from_hash(hash),
            });
        }
        if last || dialogs.is_empty() {
            break;
        }
        let (date, top, peer) =
            dialog_offset(&dialogs, &messages, &users, &chats).ok_or("unavailable")?;
        if date == request.offset_date
            && top == request.offset_id
            && peer.to_bytes() == request.offset_peer.to_bytes()
        {
            break;
        }
        request.exclude_pinned = true;
        request.offset_date = date;
        request.offset_id = top;
        request.offset_peer = peer;
    }
    Err("unavailable")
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

#[cfg(test)]
#[path = "../tests/fixtures.rs"]
mod history_test_fixtures;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_document_projection_identifies_media_separately_from_message() {
        let media = history_test_fixtures::document();
        let e::MessageMedia::Document(ref document) = media else {
            unreachable!()
        };
        let Some(e::Document::Document(native)) = &document.document else {
            unreachable!()
        };
        let expected = format!("document:{}", native.id);
        let attachment = crate::incoming::message_attachment(&media);
        assert_eq!(attachment["provider_media_id"], expected);
        assert!(attachment.get("provider_ref").is_none());
    }

    #[test]
    fn unattributed_group_message_is_partial_and_advances_native_cursor() {
        let request = PageRequest {
            account: "telegram:123".into(),
            conversation: "synthetic-room".into(),
            peer: "-1000000000042".into(),
            limit: 1,
            before: 0,
        };
        let peer = e::Peer::Channel(t::PeerChannel { channel_id: 42 });
        let scope = provider::Scope {
            account_ref: request.account.clone(),
            peer: peer.clone(),
            input_peer: e::InputPeer::Channel(t::InputPeerChannel {
                channel_id: 42,
                access_hash: 123,
            }),
        };
        let e::Message::Message(mut message) = history_test_fixtures::raw_message_id(None, 17)
        else {
            unreachable!()
        };
        message.peer_id = peer;
        message.out = false;
        message.post = false;
        message.from_id = None;
        message.date = 1700000017;
        let result = page(&request, &scope, vec![e::Message::Message(message)]).unwrap();
        assert_eq!(result["partial"], true);
        assert_eq!(result["messages"], json!([]));
        assert_eq!(result["next_cursor"], request.cursor(17));
    }

    #[test]
    fn fresh_history_preserves_native_poll_counts_and_unknown_without_voter_identities() {
        let request = PageRequest {
            account: "telegram:123".into(),
            conversation: "synthetic-room".into(),
            peer: "-1000000000042".into(),
            limit: 3,
            before: 0,
        };
        let peer = e::Peer::Channel(t::PeerChannel { channel_id: 42 });
        let scope = provider::Scope {
            account_ref: request.account.clone(),
            peer: peer.clone(),
            input_peer: e::InputPeer::Channel(t::InputPeerChannel {
                channel_id: 42,
                access_hash: 123,
            }),
        };
        let message = |id, media| {
            let e::Message::Message(mut m) = history_test_fixtures::channel_message_id(media, id, 42)
            else { unreachable!() };
            // Known owner on the already scoped conversation; no live peer.
            m.out = true;
            m.date = 1700000000 + id;
            e::Message::Message(m)
        };
        let e::MessageMedia::Poll(mut known) = history_test_fixtures::acceptance_poll(false)
        else { unreachable!() };
        let e::Poll::Poll(ref native) = known.poll;
        let e::PollAnswer::Answer(first) = &native.answers[0] else { unreachable!() };
        let e::PollResults::Results(ref mut results) = known.results;
        let voter = e::Peer::User(t::PeerUser { user_id: 987654321 });
        results.recent_voters = Some(vec![voter.clone()]);
        // The baseline deliberately reverses tally rows. Match by opaque option
        // bytes, not position, while keeping the result order unchanged.
        let row = results.results.as_mut().unwrap().iter_mut().find_map(|value| {
            let e::PollAnswerVoters::Voters(row) = value;
            (row.option == first.option).then_some(row)
        }).unwrap();
        // TL shares flag 2 between voters and recent_voters; keep both present.
        assert_eq!(row.voters, Some(4));
        row.recent_voters = Some(vec![voter]);
        let result = page(&request, &scope, vec![
            message(12, None),
            message(11, Some(history_test_fixtures::acceptance_poll(true))),
            message(10, Some(e::MessageMedia::Poll(known))),
        ]).unwrap();
        let items = result["messages"].as_array().unwrap();
        assert_eq!(items.len(), 3);
        assert_eq!(items[0]["source"]["provider_message_id"], "10");
        assert_eq!(items[0]["poll"], json!({
            "question":"Choose a season?",
            "options":[{"text":"Spring","votes":4},{"text":"Autumn","votes":5}],
            "total_voters":9,
        }));
        assert_eq!(items[1]["source"]["provider_message_id"], "11");
        assert_eq!(items[1]["poll"], json!({
            "question":"Choose a season?",
            "options":[{"text":"Spring","votes":null},{"text":"Autumn","votes":null}],
            "total_voters":null,
        }));
        // Keep the existing generic media summary for passive storage.
        assert_eq!(items[0]["media"][0]["kind"], "telegram_media");
        assert_eq!(items[1]["media"][0]["kind"], "telegram_media");
        assert!(items[2].get("poll").is_none());
        let serialized = result.to_string();
        assert!(!serialized.contains("recent_voters"));
        assert!(!serialized.contains("987654321"));
    }

}
