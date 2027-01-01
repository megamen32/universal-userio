use base64::{engine::general_purpose::STANDARD, Engine};
use grammers_tl_types::{enums as e, types as t, Serializable};
use opentele2_grammers::client::Invoker;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use crate::operations;

pub struct Scope { pub account_ref: String, pub peer: e::Peer, pub input_peer: e::InputPeer }

#[derive(Debug)]
pub enum Error { Forbidden, NotFound, Unsupported, Unavailable }

pub(crate) fn valid_scope(scope: &Scope, account: &str) -> bool {
    account == scope.account_ref && match (&scope.peer,&scope.input_peer) {
        (e::Peer::User(a), e::InputPeer::User(b)) => a.user_id == b.user_id,
        (e::Peer::Chat(a), e::InputPeer::Chat(b)) => a.chat_id == b.chat_id,
        (e::Peer::Channel(a), e::InputPeer::Channel(b)) => a.channel_id == b.channel_id,
        _ => false,
    }
}

fn scoped<'a>(scope: &Scope, account: &str, message: &'a e::Message) -> Result<&'a t::Message, Error> {
    if !valid_scope(scope,account) { return Err(Error::Forbidden); }
    let e::Message::Message(message) = message else { return Err(Error::NotFound) };
    if message.peer_id.to_bytes() != scope.peer.to_bytes() { return Err(Error::Forbidden); }
    Ok(message)
}

fn text(value: &e::TextWithEntities) -> &str {
    let e::TextWithEntities::Entities(value) = value; &value.text
}

pub(crate) fn poll(media: &e::MessageMedia) -> Option<Value> {
    let e::MessageMedia::Poll(media) = media else { return None };
    let e::Poll::Poll(poll) = &media.poll;
    let e::PollResults::Results(results) = &media.results;
    let options: Vec<_> = poll.answers.iter().filter_map(|item| {
        let e::PollAnswer::Answer(answer) = item else { return None };
        let votes = results.results.as_ref().and_then(|items| items.iter().find_map(|item| {
            let e::PollAnswerVoters::Voters(item) = item;
            (item.option == answer.option).then_some(item.voters).flatten()
        }));
        Some(json!({"text":text(&answer.text),"votes":votes}))
    }).collect();
    Some(json!({"question":text(&poll.question),"options":options,"total_voters":results.total_voters}))
}

pub(crate) fn unpack(response: e::messages::Messages) -> Result<Vec<e::Message>,Error> {
    match response { e::messages::Messages::Messages(v) => Ok(v.messages), e::messages::Messages::Slice(v) => Ok(v.messages), e::messages::Messages::ChannelMessages(v) => Ok(v.messages), _ => Err(Error::Unavailable) }
}

pub(crate) fn add_reply_coordinates(value: &mut Value, message: &t::Message) {
    let Some(e::MessageReplyHeader::Header(reply)) = &message.reply_to else { return };
    if reply.reply_to_peer_id.as_ref().is_some_and(|peer| peer != &message.peer_id) { return; }
    let parent = reply.reply_to_msg_id.filter(|id| *id > 0);
    if let Some(id) = parent { value["provider_reply_to"] = json!(id.to_string()); }
    let topic = reply.reply_to_top_id.filter(|id| *id > 0)
        .or_else(|| if reply.forum_topic { parent } else { None });
    if let Some(id) = topic { value["provider_thread_id"] = json!(id.to_string()); }
}

fn project_message(message: &t::Message) -> Value {
    let mut value = json!({"message_id":message.id.to_string(),"body":message.message,"received_at":message.date,"source":"telegram",
        "outgoing":message.out,"edited":message.edit_date.is_some(),"has_attachments":message.media.is_some(),
        "has_reply_context":message.reply_to.is_some()});
    if let Some(poll) = message.media.as_ref().and_then(poll) { value["poll"] = poll; }
    add_reply_coordinates(&mut value, message);
    value
}

fn project_item(scope: &Scope, account: &str, item: &e::Message) -> Result<Value, Error> {
    if !valid_scope(scope,account) { return Err(Error::Forbidden); }
    match item {
        e::Message::Message(message) if message.peer_id == scope.peer => Ok(project_message(message)),
        e::Message::Service(message) if message.peer_id == scope.peer => Ok(json!({
            "message_id":message.id.to_string(), "body":crate::incoming::service_body(&message.action),
            "received_at":message.date, "source":"telegram"
        })),
        _ => Err(Error::Forbidden),
    }
}

pub(crate) fn overlay(stored: &mut Value, native: &Value) {
    for key in ["body", "received_at", "poll", "outgoing", "edited", "has_attachments", "provider_reply_to", "provider_thread_id"] {
        if let Some(value) = native.get(key) { stored[key] = value.clone(); }
    }
}

pub async fn history<I: Invoker>(invoker: &I, scope: &Scope, account: &str, limit: i32) -> Result<Value,Error> {
    if !valid_scope(scope,account) { return Err(Error::Forbidden); }
    if !(1..=100).contains(&limit) { return Err(Error::Unsupported); }
    let result = operations::history(invoker,scope.input_peer.clone(),limit).await.map_err(|_| Error::Unavailable)?;
    let mut messages = Vec::new();
    let items=unpack(result)?;
    if items.len()>limit as usize { return Err(Error::Unavailable); }
    for item in items {
        messages.push(project_item(scope,account,&item)?);
    }
    Ok(json!({"messages":messages}))
}

pub async fn read<I: Invoker>(invoker: &I, scope: &Scope, account: &str, id: i32) -> Result<Value,Error> {
    let item = fetch(invoker,scope,account,id).await?;
    project_item(scope,account,&item)
}

pub async fn fetch<I: Invoker>(invoker: &I, scope: &Scope, account: &str, id: i32) -> Result<e::Message,Error> {
    if !valid_scope(scope,account) { return Err(Error::Forbidden); }
    let response = match &scope.input_peer {
        e::InputPeer::Channel(channel) => invoker.invoke(&grammers_tl_types::functions::channels::GetMessages {
            channel:e::InputChannel::Channel(t::InputChannel { channel_id:channel.channel_id, access_hash:channel.access_hash }),
            id:vec![e::InputMessage::Id(t::InputMessageId { id })],
        }).await,
        _ => operations::message(invoker,id).await,
    }.map_err(|_| Error::Unavailable)?;
    let messages = unpack(response)?;
    let item = messages.into_iter().find(|item| match item { e::Message::Message(message) => message.id == id, e::Message::Service(message) => message.id == id, _ => false }).ok_or(Error::NotFound)?;
    project_item(scope,account,&item)?;
    Ok(item)
}

pub async fn download<I: Invoker>(invoker: &I, scope: &Scope, account: &str, message: &e::Message, index: usize) -> Result<Value,Error> {
    let message = scoped(scope,account,message)?;
    if index != 0 { return Err(Error::NotFound); }
    let (location, size, name, mime) = match &message.media {
        Some(e::MessageMedia::Document(media)) => {
            let Some(e::Document::Document(document)) = &media.document else { return Err(Error::NotFound) };
            let name = document.attributes.iter().find_map(|a| if let e::DocumentAttribute::Filename(v) = a { Some(v.file_name.as_str()) } else { None }).filter(|s| !s.is_empty()).unwrap_or("telegram-file");
            (e::InputFileLocation::InputDocumentFileLocation(t::InputDocumentFileLocation { id:document.id, access_hash:document.access_hash, file_reference:document.file_reference.clone(), thumb_size:String::new() }), document.size, name.to_owned(), document.mime_type.clone())
        },
        Some(e::MessageMedia::Photo(media)) => {
            let Some(e::Photo::Photo(photo)) = &media.photo else { return Err(Error::NotFound) };
            let (thumb, size) = photo.sizes.iter().filter_map(|s| match s {
                e::PhotoSize::Size(s) => Some((s.r#type.as_str(), i64::from(s.size))),
                e::PhotoSize::Progressive(s) => s.sizes.last().map(|size| (s.r#type.as_str(), i64::from(*size))),
                _ => None,
            }).max_by_key(|(_, size)| *size).ok_or(Error::NotFound)?;
            (e::InputFileLocation::InputPhotoFileLocation(t::InputPhotoFileLocation { id:photo.id, access_hash:photo.access_hash, file_reference:photo.file_reference.clone(), thumb_size:thumb.into() }), size, "photo.jpg".to_owned(), "image/jpeg".to_owned())
        },
        _ => return Err(Error::Unsupported),
    };
    if !(0..=20 * 1_048_576).contains(&size) || mime.is_empty() { return Err(Error::Unsupported); }
    let mut bytes=Vec::with_capacity(size as usize);
    while (bytes.len() as i64) < size {
        let file = operations::media(invoker, location.clone(), bytes.len() as i64, 1_048_576).await.map_err(|_| Error::Unavailable)?;
        let e::upload::File::File(file) = file else { return Err(Error::Unsupported) };
        let remaining=(size as usize)-bytes.len();
        if file.bytes.is_empty() || file.bytes.len()>remaining || (file.bytes.len()<1_048_576 && file.bytes.len()!=remaining) { return Err(Error::Unavailable); }
        bytes.extend(file.bytes);
    }
    let hash: String = Sha256::digest(&bytes).iter().map(|b| format!("{b:02x}")).collect();
    Ok(json!({"kind":"file","status":"ready","filename":name,"mimeType":mime,"bytes":bytes.len(),"sha256":hash,"dataBase64":STANDARD.encode(bytes),"partial":false}))
}

// Compiles the concrete production binding without starting a client.
pub fn accepts_grammers_client(_: &grammers_client::Client) {
    fn accepts<T: Invoker>() {}
    accepts::<grammers_client::Client>();
}
