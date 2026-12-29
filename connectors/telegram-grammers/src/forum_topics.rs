//! Listing and creating topics of one stored forum supergroup.
//!
//! Pure request parsing and response projection are separate from the two
//! provider calls. Every request first reads the channel itself: it must be a
//! joined forum supergroup, and creation additionally needs creator or
//! manage_topics admin rights. Creation is claimed in the durable admin journal
//! before the single mutation and is reported complete only after readback.
use crate::group_create::Journal;
use crate::store::Config;
use grammers_mtsender::InvocationError;
use grammers_tl_types::{enums as e, functions as f, types as t};
use opentele2_grammers::client::Invoker;
use serde_json::{json, Map, Value};

pub struct TopicError {
    pub(crate) code: &'static str,
    pub(crate) no_effect: bool,
    pub(crate) reason: Option<&'static str>,
    pub(crate) rpc_error: Option<String>,
}

impl TopicError {
    fn refused(code: &'static str, reason: &'static str) -> Self {
        Self { code, no_effect: true, reason: Some(reason), rpc_error: None }
    }
}

impl From<&'static str> for TopicError {
    fn from(code: &'static str) -> Self {
        Self {
            code,
            no_effect: matches!(code, "invalid_request" | "not_found" | "forbidden" | "unavailable"),
            reason: None,
            rpc_error: None,
        }
    }
}

type Result<T> = std::result::Result<T, TopicError>;

/// The three-part cursor Telegram uses for forum topics.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub(crate) struct Offset {
    date: i32,
    id: i32,
    topic: i32,
}

impl Offset {
    fn json(self) -> Value {
        json!({"offset_date":self.date,"offset_id":self.id,"offset_topic":self.topic})
    }
}

pub(crate) fn parse_limit(value: &Value) -> Result<i32> {
    match value {
        Value::Null => Ok(100),
        value => value
            .as_i64()
            .filter(|limit| (1..=100).contains(limit))
            .map(|limit| limit as i32)
            .ok_or_else(|| TopicError::refused("invalid_request", "invalid_topic_limit")),
    }
}

pub(crate) fn parse_offset(value: &Value) -> Result<Offset> {
    let invalid = || TopicError::refused("invalid_request", "invalid_topic_offset");
    let empty = Map::new();
    let map = match value {
        Value::Null => &empty,
        Value::Object(map) => map,
        _ => return Err(invalid()),
    };
    if map.keys().any(|key| !matches!(key.as_str(), "offset_date" | "offset_id" | "offset_topic")) {
        return Err(invalid());
    }
    let field = |key: &str| -> Result<i32> {
        match map.get(key) {
            None => Ok(0),
            Some(value) => value
                .as_i64()
                .filter(|n| (0..=i64::from(i32::MAX)).contains(n))
                .map(|n| n as i32)
                .ok_or_else(invalid),
        }
    };
    Ok(Offset { date: field("offset_date")?, id: field("offset_id")?, topic: field("offset_topic")? })
}

/// Exact title: not blank, at most 128 UTF-8 bytes, no control characters.
pub(crate) fn parse_title(value: &Value) -> Result<&str> {
    value
        .as_str()
        .filter(|title| {
            !title.trim().is_empty()
                && title.len() <= 128
                && !title.chars().any(|c| (c as u32) < 32 || c as u32 == 127)
        })
        .ok_or_else(|| TopicError::refused("invalid_request", "invalid_topic_title"))
}

/// Whether the account may manage topics, or why the channel is refused.
pub(crate) fn forum_rights(chats: &[e::Chat], id: i64) -> Result<bool> {
    let channel = chats
        .iter()
        .find_map(|chat| match chat {
            e::Chat::Channel(channel) if channel.id == id => Some(channel),
            _ => None,
        })
        .ok_or_else(|| TopicError::refused("not_found", "forum_supergroup_required"))?;
    if channel.min || channel.left {
        return Err(TopicError::refused("forbidden", "forum_membership_required"));
    }
    if !channel.megagroup || !channel.forum || channel.broadcast || channel.monoforum {
        return Err(TopicError::refused("invalid_request", "forum_supergroup_required"));
    }
    let admin = matches!(&channel.admin_rights,
        Some(e::ChatAdminRights::Rights(rights)) if rights.manage_topics);
    Ok(channel.creator || admin)
}

fn topic_json(topic: &t::ForumTopic) -> Value {
    let mut row = json!({"topic_id":topic.id.to_string(),"thread_id":topic.id.to_string(),
        "title":topic.title,"date":topic.date,"top_message_id":topic.top_message.to_string(),
        "closed":topic.closed,"hidden":topic.hidden,"pinned":topic.pinned,"icon_color":topic.icon_color});
    if let Some(emoji) = topic.icon_emoji_id {
        row["icon_emoji_id"] = json!(emoji.to_string());
    }
    row
}

fn live_topics(result: &t::messages::ForumTopics) -> Vec<&t::ForumTopic> {
    result
        .topics
        .iter()
        .filter_map(|topic| match topic {
            e::ForumTopic::Topic(topic) if topic.id > 0 => Some(topic),
            _ => None,
        })
        .collect()
}

/// The cursor after this page. A short page is not the end; only an empty one is.
pub(crate) fn next_offset(result: &t::messages::ForumTopics, cursor: Offset) -> Result<Option<Offset>> {
    let Some(last) = live_topics(result).last().copied() else { return Ok(None) };
    let date = if result.order_by_create_date {
        Some(last.date)
    } else {
        result.messages.iter().find_map(|message| match message {
            e::Message::Message(m) if m.id == last.top_message => Some(m.date),
            e::Message::Service(m) if m.id == last.top_message => Some(m.date),
            _ => None,
        })
    };
    let date = date.filter(|date| *date >= 0).ok_or("unknown")?;
    let next = Offset { date, id: last.top_message, topic: last.id };
    if next == cursor {
        return Err("unknown".into());
    }
    Ok(Some(next))
}

/// The id of the topic this request created, from its service message.
pub(crate) fn created_topic(updates: &e::Updates, channel: i64, title: &str) -> Option<i32> {
    let updates = match updates {
        e::Updates::Updates(value) => &value.updates,
        e::Updates::Combined(value) => &value.updates,
        _ => return None,
    };
    let mut ids = updates.iter().filter_map(|update| {
        let message = match update {
            e::Update::NewChannelMessage(update) => &update.message,
            e::Update::NewMessage(update) => &update.message,
            _ => return None,
        };
        match message {
            e::Message::Service(service) => match (&service.action, &service.peer_id) {
                (e::MessageAction::TopicCreate(action), e::Peer::Channel(peer))
                    if action.title == title && peer.channel_id == channel && service.id > 0 =>
                {
                    Some(service.id)
                }
                _ => None,
            },
            _ => None,
        }
    });
    let id = ids.next()?;
    ids.next().is_none().then_some(id)
}

fn random_id(request: &str) -> i64 {
    let digest = crate::native::hash(request.as_bytes());
    u64::from_str_radix(&digest[..16], 16).unwrap_or(1) as i64
}

async fn rights<I: Invoker>(invoker: &I, channel: &t::InputChannel) -> Result<bool> {
    let chats = match invoker
        .invoke(&f::channels::GetChannels { id: vec![e::InputChannel::Channel(channel.clone())] })
        .await
    {
        Ok(e::messages::Chats::Chats(value)) => value.chats,
        Ok(e::messages::Chats::Slice(value)) => value.chats,
        Err(InvocationError::Rpc(_)) => {
            return Err(TopicError::refused("forbidden", "forum_membership_required"))
        }
        Err(_) => return Err("unavailable".into()),
    };
    forum_rights(&chats, channel.channel_id)
}

fn input_peer(channel: &t::InputChannel) -> e::InputPeer {
    e::InputPeer::Channel(t::InputPeerChannel {
        channel_id: channel.channel_id,
        access_hash: channel.access_hash,
    })
}

pub(crate) async fn list<I: Invoker>(invoker: &I, config: &Config, channel: &t::InputChannel, input: &Value) -> Result<Value> {
    let limit = parse_limit(&input["limit"])?;
    let cursor = parse_offset(&input["offset"])?;
    let can_create = rights(invoker, channel).await?;
    let e::messages::ForumTopics::Topics(result) = invoker
        .invoke(&f::messages::GetForumTopics {
            peer: input_peer(channel),
            q: None,
            offset_date: cursor.date,
            offset_id: cursor.id,
            offset_topic: cursor.topic,
            limit,
        })
        .await
        .map_err(|_| TopicError::from("unavailable"))?;
    let next = next_offset(&result, cursor)?;
    Ok(json!({"ok":true,"account_id":config.account,"conversation_id":input["conversation_id"],
        "forum":true,"can_create_topic":can_create,
        "topics":live_topics(&result).into_iter().map(topic_json).collect::<Vec<_>>(),
        "total_count":result.count,"next_offset":next.map(Offset::json)}))
}

async fn read_back<I: Invoker>(invoker: &I, journal: &Journal<'_>, channel: &t::InputChannel, mut result: Value) -> Result<Value> {
    if result["status"] != "unknown" {
        return Ok(result);
    }
    let Some(id) = result["topic_id"].as_str().and_then(|id| id.parse::<i32>().ok()) else {
        return Ok(result);
    };
    let Ok(e::messages::ForumTopics::Topics(found)) = invoker
        .invoke(&f::messages::GetForumTopicsById { peer: input_peer(channel), topics: vec![id] })
        .await
    else {
        return Ok(result);
    };
    let Some(topic) = live_topics(&found).into_iter().find(|topic| topic.id == id) else {
        return Ok(result);
    };
    if result["title"].as_str() != Some(topic.title.as_str()) {
        return Ok(result);
    }
    result["status"] = json!("complete");
    result["verified"] = json!(true);
    result["topic"] = topic_json(topic);
    result.as_object_mut().map(|row| row.remove("error"));
    journal.save(&result)?;
    Ok(result)
}

pub(crate) async fn create<I: Invoker>(invoker: &I, config: &Config, channel: &t::InputChannel, input: &Value) -> Result<Value> {
    let id = input["request_id"]
        .as_str()
        .filter(|id| {
            id.strip_prefix("action_").is_some_and(|hex| {
                hex.len() == 64 && hex.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            })
        })
        .ok_or("invalid_request")?;
    let title = parse_title(&input["title"])?;
    let conversation = input["conversation_id"].as_str().ok_or("invalid_request")?;
    let journal = Journal { config, id };
    let intent = crate::native::hash(
        json!({"operation":"forum_topic_create","conversation_id":conversation,"title":title})
            .to_string()
            .as_bytes(),
    );
    if let Some((old, prior)) = journal.read(&journal.open()?)? {
        if old != intent {
            return Err(TopicError::refused("invalid_request", "idempotency_conflict"));
        }
        return read_back(invoker, &journal, channel, prior).await;
    }
    if !rights(invoker, channel).await? {
        return Err(TopicError::refused("forbidden", "forum_manage_topics_required"));
    }
    let result = json!({"ok":true,"account_id":config.account,"operation":"forum_topic_create",
        "conversation_id":conversation,"status":"unknown","title":title,"topic_id":"",
        "receipt":format!("telegram-admin:{id}"),"error":"provider_outcome_unknown"});
    if let Some(prior) = journal.claim(&intent, &result)? {
        return read_back(invoker, &journal, channel, prior).await;
    }
    let updates = match invoker
        .invoke(&f::messages::CreateForumTopic {
            title_missing: false,
            peer: input_peer(channel),
            title: title.into(),
            icon_color: None,
            icon_emoji_id: None,
            random_id: random_id(id),
            send_as: None,
        })
        .await
    {
        Ok(updates) => updates,
        Err(InvocationError::Rpc(error)) => {
            journal.release()?;
            return Err(TopicError { code: "provider_rejected", no_effect: true, reason: None, rpc_error: Some(error.name) });
        }
        Err(_) => return Ok(result),
    };
    let Some(topic) = created_topic(&updates, channel.channel_id, title) else { return Ok(result) };
    let mut result = result;
    result["topic_id"] = json!(topic.to_string());
    journal.save(&result)?;
    read_back(invoker, &journal, channel, result).await
}

/// Only a stored supergroup or channel peer can be a forum.
pub(crate) fn channel_peer(peer_id: &str) -> Result<()> {
    use grammers_session::types::{PeerId, PeerKind};
    match peer_id.parse::<i64>().ok().and_then(PeerId::from_bot_api_dialog_id) {
        Some(id) if id.kind() == PeerKind::Channel => Ok(()),
        _ => Err(TopicError::refused("invalid_request", "forum_supergroup_conversation_required")),
    }
}

pub(crate) fn input_channel(peer: grammers_session::types::PeerRef) -> Result<t::InputChannel> {
    match e::InputPeer::from(peer) {
        e::InputPeer::Channel(peer) => Ok(t::InputChannel { channel_id: peer.channel_id, access_hash: peer.access_hash }),
        _ => Err(TopicError::refused("invalid_request", "forum_supergroup_conversation_required")),
    }
}

pub(crate) async fn run<I: Invoker>(invoker: &I, config: &Config, operation: &str, channel: &t::InputChannel, input: &Value) -> Result<Value> {
    match operation {
        "forum_topics.list" => list(invoker, config, channel, input).await,
        "forum_topics.create" => create(invoker, config, channel, input).await,
        _ => Err("invalid_request".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_are_bounded_and_exact() {
        assert_eq!(parse_limit(&Value::Null).ok(), Some(100));
        assert_eq!(parse_limit(&json!(100)).ok(), Some(100));
        for bad in [json!(0), json!(101), json!(true), json!("5")] {
            assert!(parse_limit(&bad).is_err());
        }
        assert_eq!(parse_offset(&json!({"offset_id":9})).ok(), Some(Offset { date: 0, id: 9, topic: 0 }));
        for bad in [json!({"offset_id":-1}), json!({"offset_topic":2147483648u64}), json!({"account_id":"x"}), json!([])] {
            assert!(parse_offset(&bad).is_err());
        }
        assert_eq!(parse_title(&json!("  Exact  ")).ok(), Some("  Exact  "));
        for bad in [json!(""), json!(" "), json!("x".repeat(129)), json!("Ж".repeat(65)), json!("a\nb"), json!(1)] {
            assert_eq!(parse_title(&bad).err().and_then(|e| e.reason), Some("invalid_topic_title"));
        }
    }

    #[test]
    fn random_id_is_stable_per_request() {
        assert_eq!(random_id("action_a"), random_id("action_a"));
        assert_ne!(random_id("action_a"), random_id("action_b"));
    }
}
