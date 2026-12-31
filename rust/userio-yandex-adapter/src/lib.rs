//! Actual Yandex Xiva read-only wire/session from the registered legacy
//! Messenger connector. A retained protected connector must establish the
//! TLS WebSocket and own the fresh request IDs; no credential loading,
//! active provider factory, mutation or production admission in this crate.
mod delivery_readback;
mod delivery_readback_match;
pub use delivery_readback::{
    plan_delivery_readback, DeliveryExpectation, DeliveryObservationError, DeliveryReadback,
};
mod selected_tls;
pub use selected_tls::{open_selected_history, validate_cookie_header};
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::time::{Duration, Instant};
use tungstenite::{Message, WebSocket};

const MAX_BYTES: usize = 4 * 1024 * 1024;
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReadError {
    Scope,
    Frame,
    Transport,
    Authentication,
    Refused,
    Missing,
    Changed,
}
#[derive(Clone, Debug, Eq, PartialEq)]
enum Field {
    Number(u32),
    String(String),
}
struct Packet {
    kind: u8,
    fields: Vec<Field>,
    body: Option<Value>,
}

fn take<'a>(input: &'a [u8], offset: &mut usize, n: usize) -> Result<&'a [u8], ReadError> {
    let end = offset.checked_add(n).ok_or(ReadError::Frame)?;
    let value = input.get(*offset..end).ok_or(ReadError::Frame)?;
    *offset = end;
    Ok(value)
}
fn number(input: &[u8], offset: &mut usize, n: usize) -> Result<u32, ReadError> {
    Ok(take(input, offset, n)?
        .iter()
        .fold(0, |v, b| (v << 8) | u32::from(*b)))
}
fn decode(input: &[u8]) -> Result<Packet, ReadError> {
    if input.is_empty() || input.len() > MAX_BYTES {
        return Err(ReadError::Frame);
    }
    let kind = input[0];
    let count = match kind {
        1 => 3,
        2 => 2,
        3 => 4,
        _ => return Err(ReadError::Frame),
    };
    if input.get(1) != Some(&(0x90 + count)) {
        return Err(ReadError::Frame);
    }
    let mut offset = 2;
    let mut fields = Vec::new();
    for _ in 0..count {
        let tag = take(input, &mut offset, 1)?[0];
        let field = match tag {
            0..=127 => Field::Number(u32::from(tag)),
            204..=206 => Field::Number(number(input, &mut offset, 1 << (tag - 204))?),
            160..=191 | 217..=219 => {
                let n = if tag <= 191 {
                    usize::from(tag - 160)
                } else {
                    usize::try_from(number(input, &mut offset, 1 << (tag - 217))?)
                        .map_err(|_| ReadError::Frame)?
                };
                let bytes = take(input, &mut offset, n)?;
                Field::String(
                    std::str::from_utf8(bytes)
                        .map_err(|_| ReadError::Frame)?
                        .to_owned(),
                )
            }
            _ => return Err(ReadError::Frame),
        };
        fields.push(field);
    }
    let body = if kind == 1 {
        let prefix = take(input, &mut offset, 12)?;
        if prefix[0] != 5 {
            return Err(ReadError::Frame);
        }
        Some(serde_json::from_slice(&input[offset..]).map_err(|_| ReadError::Frame)?)
    } else {
        None
    };
    Ok(Packet { kind, fields, body })
}

fn encode(number: u16, operation: &str, body: &Value) -> Result<Vec<u8>, ReadError> {
    if !matches!(operation, "whoami" | "history") {
        return Err(ReadError::Scope);
    }
    let mut out = vec![1, 0x93, 0];
    if number < 128 {
        out.push(number as u8);
    } else {
        out.push(0xcd);
        out.extend(number.to_be_bytes());
    }
    out.push(0xa0 + operation.len() as u8);
    out.extend(operation.as_bytes());
    out.push(5);
    out.extend([0; 11]);
    out.extend(serde_json::to_vec(body).map_err(|_| ReadError::Frame)?);
    if out.len() > MAX_BYTES {
        return Err(ReadError::Frame);
    }
    Ok(out)
}

fn read_message<S: Read + Write>(
    socket: &mut WebSocket<S>,
    deadline: Instant,
) -> Result<Message, ReadError> {
    if Instant::now() >= deadline {
        return Err(ReadError::Missing);
    }
    let message = socket.read().map_err(|_| ReadError::Transport)?;
    if Instant::now() >= deadline {
        return Err(ReadError::Missing);
    }
    Ok(message)
}
fn operation(value: &str) -> Result<Option<String>, ReadError> {
    if value.len() > MAX_BYTES {
        return Err(ReadError::Frame);
    }
    let event: Value = serde_json::from_str(value).map_err(|_| ReadError::Frame)?;
    if !event.is_object() {
        return Err(ReadError::Frame);
    }
    Ok(event
        .get("operation")
        .and_then(Value::as_str)
        .map(str::to_owned))
}
fn subscribe<S: Read + Write>(
    socket: &mut WebSocket<S>,
    deadline: Instant,
) -> Result<(), ReadError> {
    for _ in 0..16 {
        let Message::Text(text) = read_message(socket, deadline)? else {
            return Err(ReadError::Authentication);
        };
        match operation(text.as_str())?.as_deref() {
            Some("subscribed") => return Ok(()),
            Some("xivaws-error") => return Err(ReadError::Authentication),
            _ => {}
        }
    }
    Err(ReadError::Missing)
}
fn request<S: Read + Write>(
    socket: &mut WebSocket<S>,
    deadline: Instant,
    number: u16,
    name: &str,
    body: &Value,
) -> Result<Value, ReadError> {
    if Instant::now() >= deadline {
        return Err(ReadError::Missing);
    }
    socket
        .send(Message::Binary(encode(number, name, body)?.into()))
        .map_err(|_| ReadError::Transport)?;
    let number = Field::Number(u32::from(number));
    for _ in 0..64 {
        match read_message(socket, deadline)? {
            Message::Text(text) => {
                if operation(text.as_str())?.as_deref() == Some("xivaws-error") {
                    return Err(ReadError::Authentication);
                }
            }
            Message::Binary(raw) => {
                let packet = decode(&raw)?;
                if packet.kind == 2 && packet.fields.first() == Some(&number) {
                    return Err(ReadError::Refused);
                }
                if packet.kind == 1 && packet.fields.get(1) == Some(&number) {
                    return packet.body.filter(Value::is_object).ok_or(ReadError::Frame);
                }
            }
            _ => return Err(ReadError::Transport),
        }
    }
    Err(ReadError::Missing)
}
fn valid_request_id(value: &str) -> bool {
    value.len() == 32
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
}

/// Already-connected stream, not a provider factory or grant.
/// The selected transport must establish TLS against the exact configured
/// account and set read/write deadlines (at most eight seconds per receive).
/// Fresh IDs are supplied by that retained source, not a server response.
/// Only confirmed identity then history are possible through this API.
pub fn read_history<S: Read + Write>(
    socket: &mut WebSocket<S>,
    uid: &str,
    guid: &str,
    request_ids: [&str; 2],
    chat_id: &str,
    before: u64,
    limit: u8,
) -> Result<Value, ReadError> {
    read_history_checked(
        socket,
        uid,
        guid,
        request_ids,
        chat_id,
        before,
        limit,
        &mut || Ok(()),
    )
}
pub(crate) fn read_history_checked<S: Read + Write>(
    socket: &mut WebSocket<S>,
    uid: &str,
    guid: &str,
    request_ids: [&str; 2],
    chat_id: &str,
    before: u64,
    limit: u8,
    verify: &mut impl FnMut() -> Result<(), ReadError>,
) -> Result<Value, ReadError> {
    if uid.is_empty()
        || !uid.bytes().all(|b| b.is_ascii_digit())
        || guid.is_empty()
        || guid.len() > 200
        || guid.chars().any(char::is_control)
        || chat_id.chars().count() > 200
        || chat_id.chars().any(char::is_control)
        || !(1..=50).contains(&limit)
        || !request_ids.iter().all(|v| valid_request_id(v))
        || request_ids[0] == request_ids[1]
    {
        return Err(ReadError::Scope);
    }
    socket.set_config(|cfg| {
        cfg.max_message_size = Some(MAX_BYTES);
        cfg.max_frame_size = Some(MAX_BYTES);
    });
    let deadline = Instant::now() + Duration::from_secs(35);
    verify()?;
    subscribe(socket, deadline)?;
    verify()?;
    let who = request(
        socket,
        deadline,
        1,
        "whoami",
        &json!({"RequestId":request_ids[0]}),
    )?;
    verify()?;
    let user = who
        .get("UserInfo")
        .filter(|v| v.is_object())
        .ok_or(ReadError::Authentication)?;
    let actual_uid = user.get("Uid").ok_or(ReadError::Authentication)?;
    let uid_matches = actual_uid.as_str() == Some(uid)
        || actual_uid.as_u64().is_some_and(|v| v.to_string() == uid);
    if !uid_matches || user.get("Guid").and_then(Value::as_str) != Some(guid) {
        return Err(ReadError::Authentication);
    }
    let mut query = json!({"Limit":limit,"ChatDataFilter":{},"RequestId":request_ids[1]});
    if !chat_id.is_empty() {
        query["ChatId"] = json!(chat_id);
    }
    if before != 0 {
        query["MaxTimestamp"] = json!(before);
    }
    verify()?;
    let response = request(socket, deadline, 2, "history", &query)?;
    verify()?;
    let empty = Vec::new();
    let chats = match response.get("Chats") {
        None => &empty,
        Some(v) => v.as_array().ok_or(ReadError::Frame)?,
    };
    if chats.iter().any(|v| {
        !v.is_object()
            || v.get("ChatId").and_then(Value::as_str).is_none()
            || (!chat_id.is_empty() && v.get("ChatId").and_then(Value::as_str) != Some(chat_id))
    }) {
        return Err(ReadError::Scope);
    }
    verify()?;
    Ok(json!({"user":user,"chats":chats}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;
    use tungstenite::protocol::Role;
    struct Fixture {
        incoming: Cursor<Vec<u8>>,
        sent: Vec<u8>,
    }
    impl Read for Fixture {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            self.incoming.read(buf)
        }
    }
    impl Write for Fixture {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.sent.extend_from_slice(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    fn server_frame(out: &mut Vec<u8>, opcode: u8, payload: &[u8]) {
        out.push(0x80 | opcode);
        if payload.len() < 126 {
            out.push(payload.len() as u8);
        } else {
            out.push(126);
            out.extend((payload.len() as u16).to_be_bytes());
        }
        out.extend(payload);
    }
    fn fixture(uid: &str, peer: &str) -> WebSocket<Fixture> {
        let mut input = Vec::new();
        server_frame(&mut input, 1, br#"{"operation":"subscribed"}"#);
        server_frame(
            &mut input,
            2,
            &encode(
                1,
                "whoami",
                &json!({"UserInfo":{"Uid":uid,"Guid":"fixture-guid"}}),
            )
            .unwrap(),
        );
        server_frame(
            &mut input,
            2,
            &encode(
                2,
                "history",
                &json!({"Chats":[{"ChatId":peer,"Messages":[]}]}),
            )
            .unwrap(),
        );
        WebSocket::from_raw_socket(
            Fixture {
                incoming: Cursor::new(input),
                sent: Vec::new(),
            },
            Role::Client,
            None,
        )
    }
    fn sent_packets(mut bytes: &[u8]) -> Vec<Packet> {
        let mut frames = Vec::new();
        while !bytes.is_empty() {
            assert_eq!(bytes[0], 0x82);
            assert!(bytes[1] & 0x80 != 0);
            let mut size = usize::from(bytes[1] & 0x7f);
            bytes = &bytes[2..];
            if size == 126 {
                size = usize::from(u16::from_be_bytes([bytes[0], bytes[1]]));
                bytes = &bytes[2..];
            }
            let key = &bytes[..4];
            bytes = &bytes[4..];
            let payload: Vec<_> = bytes[..size]
                .iter()
                .enumerate()
                .map(|(i, b)| b ^ key[i % 4])
                .collect();
            frames.push(decode(&payload).unwrap());
            bytes = &bytes[size..];
        }
        frames
    }
    const IDS: [&str; 2] = [
        "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
    ];
    #[test]
    fn actual_xiva_fixture_read_wire_and_foreign_refusal() {
        let mut socket = fixture("123", "fixture-peer");
        let value = read_history(
            &mut socket,
            "123",
            "fixture-guid",
            IDS,
            "fixture-peer",
            987,
            20,
        )
        .unwrap();
        assert_eq!(value["chats"][0]["ChatId"], "fixture-peer");
        let packets = sent_packets(&socket.get_ref().sent);
        assert_eq!(packets.len(), 2);
        assert_eq!(
            packets[0].fields,
            [
                Field::Number(0),
                Field::Number(1),
                Field::String("whoami".into())
            ]
        );
        assert_eq!(
            packets[1].body,
            Some(
                json!({"RequestId":IDS[1],"Limit":20,"ChatDataFilter":{},"ChatId":"fixture-peer","MaxTimestamp":987})
            )
        );
        let mut foreign = fixture("124", "fixture-peer");
        assert_eq!(
            read_history(
                &mut foreign,
                "123",
                "fixture-guid",
                IDS,
                "fixture-peer",
                987,
                20
            ),
            Err(ReadError::Authentication)
        );
        assert_eq!(sent_packets(&foreign.get_ref().sent).len(), 1);
        let mut wrong_peer = fixture("123", "foreign-peer");
        assert_eq!(
            read_history(
                &mut wrong_peer,
                "123",
                "fixture-guid",
                IDS,
                "fixture-peer",
                987,
                20
            ),
            Err(ReadError::Scope)
        );
    }
    #[test]
    fn retained_source_change_stops_before_history() {
        let mut socket = fixture("123", "fixture-peer");
        let mut checks = 0;
        let result = read_history_checked(
            &mut socket,
            "123",
            "fixture-guid",
            IDS,
            "fixture-peer",
            987,
            20,
            &mut || {
                checks += 1;
                if checks >= 3 {
                    Err(ReadError::Changed)
                } else {
                    Ok(())
                }
            },
        );
        assert_eq!(result, Err(ReadError::Changed));
        assert_eq!(sent_packets(&socket.get_ref().sent).len(), 1);
    }
    #[test]
    fn exact_header_bounds_and_no_mutation() {
        let bytes = encode(5, "history", &json!({"Limit":20})).unwrap();
        let packet = decode(&bytes).unwrap();
        assert_eq!(
            packet.fields,
            [
                Field::Number(0),
                Field::Number(5),
                Field::String("history".into())
            ]
        );
        for prefix in 0..bytes.len() {
            assert!(decode(&bytes[..prefix]).is_err());
        }
        assert!(encode(2, "push", &json!({})).is_err());
    }
}
