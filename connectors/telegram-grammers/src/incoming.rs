//! Offline fixture-only mapping; this module is never enabled by default.
use grammers_session::types::PeerId;
use grammers_tl_types::enums as e;
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddrV4, TcpStream};
use std::time::Duration;

pub fn map_update(account: &str, expected_peer: &str, update: &e::Update) -> Option<Value> {
    let raw = match update {
        e::Update::NewMessage(v) => &v.message,
        e::Update::NewChannelMessage(v) => &v.message,
        _ => return None,
    };
    let e::Message::Message(message) = raw else { return None };
    if message.out || message.id <= 0 || message.media.is_some() || account.is_empty() { return None; }
    let peer = match &message.peer_id {
        e::Peer::User(v) => PeerId::user(v.user_id),
        e::Peer::Chat(v) => PeerId::chat(v.chat_id),
        e::Peer::Channel(v) => PeerId::channel(v.channel_id),
    }?.bot_api_dialog_id()?.to_string();
    if peer != expected_peer { return None; }
    Some(json!({"route_id":"telegram","account_id":account,"message":{
        "schema":"universal.inbox.message.v1","source":"telegram",
        "message_id":format!("{account}|{peer}:{}",message.id),"sender":peer,
        "peer_id":peer,"body":message.message,"direction":"incoming"}}))
}

pub fn post_loopback(port: &str, token_file: &str, payload: &Value) -> Result<(), &'static str> {
    let port: u16 = port.parse().map_err(|_| "invalid port")?;
    let token = std::fs::read_to_string(token_file).map_err(|_| "token unavailable")?;
    let token = token.trim();
    if token.is_empty() || token.chars().any(char::is_whitespace) { return Err("invalid token"); }
    let body = serde_json::to_vec(payload).map_err(|_| "invalid payload")?;
    if body.len() > 1_048_576 { return Err("payload too large"); }
    let mut stream = TcpStream::connect_timeout(&SocketAddrV4::new(Ipv4Addr::LOCALHOST, port).into(), Duration::from_secs(3)).map_err(|_| "unavailable")?;
    stream.set_read_timeout(Some(Duration::from_secs(3))).map_err(|_| "unavailable")?;
    write!(stream, "POST /v1/messages HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).map_err(|_| "unknown")?;
    stream.write_all(&body).map_err(|_| "unknown")?;
    let mut response = Vec::new();
    stream.take(8192).read_to_end(&mut response).map_err(|_| "unknown")?;
    if !response.starts_with(b"HTTP/1.0 202 ") && !response.starts_with(b"HTTP/1.1 202 ") { return Err("refused"); }
    Ok(())
}
