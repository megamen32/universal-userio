//! One owned MAX Web session over the fixed binary codec. This is native
//! protocol source, not a credential/permission/registered-account factory.
//! The caller must supply its already-selected personal identity, socket
//! route/TLS trust and original pinned CID; no new authority or replay.
use crate::max_wire::{decode, encode, Frame, WireValue as V};
#[path = "max_original_readback.rs"]
mod original_readback;
pub use original_readback::original_cid_for_draft;
#[path = "max_personal_poll.rs"]
mod personal_poll;
pub(crate) use personal_poll::{optional_field, timestamp};
pub use personal_poll::{ObservedPersonalPeer, PersonalPoll};
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

const INIT: i16 = 6;
const LOGIN: i16 = 19;
const PING: i16 = 1;
const HISTORY: i16 = 49;
const SEND: i16 = 64;
const GET_MESSAGE: i16 = 71;
const DISPATCH: i16 = 128;
const FILE_READY: i16 = 136;
const ROUNDTRIP: Duration = Duration::from_secs(20);
const HEARTBEAT: Duration = Duration::from_secs(25);
const PENDING_LIMIT: usize = 1000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinkError {
    Configuration,
    Transport,
    Closed,
    Protocol,
}

pub trait BinarySocket {
    fn send_binary(&mut self, data: &[u8]) -> Result<(), LinkError>;
    /// None means this bounded read timed out, not a successful provider ACK.
    fn recv_binary(&mut self, timeout: Duration) -> Result<Option<Vec<u8>>, LinkError>;
    fn close(&mut self);
}
pub trait ConnectSocket {
    type Socket: BinarySocket;
    fn connect(&mut self) -> Result<Self::Socket, LinkError>;
}

/// Existing runtime binding, not evidence that the caller has access to a
/// user. No credentials are loaded, generated or printed here.
pub struct SelectedIdentity<'a> {
    pub token: &'a str,
    pub device_id: &'a str,
    pub expected_user_id: &'a str,
    pub app_version: &'a str,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionError {
    Configuration,
    Link(LinkError),
    Protocol,
    Timeout,
    AuthenticationRequired,
    Identity,
    ProviderRefusal,
    PendingFull,
}
impl From<LinkError> for SessionError {
    fn from(error: LinkError) -> Self {
        Self::Link(error)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SendError {
    NotSubmitted,
    Unknown,
}

/// Accepted by a matching native OP64 ACK; the existing durable claim and
/// original-message readback remain a separate caller obligation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SendAcceptance {
    pub peer_id: i64,
    pub message_id: i128,
}

pub struct MaxSession<'a, C: ConnectSocket> {
    connector: C,
    identity: SelectedIdentity<'a>,
    socket: Option<C::Socket>,
    seq: i16,
    profile: Option<V>,
    authentication_required: bool,
    last_heartbeat: Instant,
    pending: VecDeque<V>,
    ready_files: VecDeque<String>,
}

fn text(value: &str) -> V {
    V::Text(value.to_owned())
}
fn map(items: Vec<(&str, V)>) -> V {
    V::Map(
        items
            .into_iter()
            .map(|(key, value)| (text(key), value))
            .collect(),
    )
}
fn field<'a>(value: &'a V, name: &str) -> Option<&'a V> {
    let V::Map(entries) = value else { return None };
    let mut matches = entries
        .iter()
        .filter_map(|(key, value)| matches!(key, V::Text(key) if key == name).then_some(value));
    let selected = matches.next()?;
    // Ambiguous wire map keys cannot prove a native identity or receipt.
    if matches.next().is_some() {
        None
    } else {
        Some(selected)
    }
}
fn number(value: &V) -> Option<i128> {
    match value {
        V::Integer(value) => Some(*value),
        V::Text(value) => {
            let number: i128 = value.parse().ok()?;
            (number.to_string() == *value).then_some(number)
        }
        _ => None,
    }
}
fn truthy(value: &V) -> bool {
    match value {
        V::Nil => false,
        V::Bool(value) => *value,
        V::Integer(value) => *value != 0,
        V::Float(value) => *value != 0.0,
        V::Text(value) => !value.is_empty(),
        V::Bytes(value) => !value.is_empty(),
        V::Array(value) => !value.is_empty(),
        V::Map(value) => !value.is_empty(),
    }
}
fn dispatch_payload(value: V) -> V {
    if truthy(&value) {
        value
    } else {
        V::Map(Vec::new())
    }
}

impl<'a, C: ConnectSocket> MaxSession<'a, C> {
    pub fn new(connector: C, identity: SelectedIdentity<'a>) -> Result<Self, SessionError> {
        if identity.token.is_empty()
            || identity.device_id.is_empty()
            || identity.app_version.is_empty()
            || !identity
                .expected_user_id
                .parse::<i128>()
                .is_ok_and(|id| id > 0 && id.to_string() == identity.expected_user_id)
        {
            return Err(SessionError::Configuration);
        }
        Ok(Self {
            connector,
            identity,
            socket: None,
            seq: 0,
            profile: None,
            authentication_required: false,
            last_heartbeat: Instant::now(),
            pending: VecDeque::new(),
            ready_files: VecDeque::new(),
        })
    }

    pub fn connect(&mut self) -> Result<(), SessionError> {
        if self.authentication_required {
            return Err(SessionError::AuthenticationRequired);
        }
        if self.socket.is_some() && self.profile.is_some() {
            return Ok(());
        }
        self.close();
        self.socket = Some(self.connector.connect()?);
        self.seq = 0;
        self.last_heartbeat = Instant::now();
        if let Err(error) = self.initialize_and_login() {
            self.close();
            return Err(error);
        }
        Ok(())
    }

    fn initialize_and_login(&mut self) -> Result<(), SessionError> {
        let init = map(vec![
            ("deviceId", text(self.identity.device_id)),
            ("userAgent", map(vec![
                ("deviceType",text("WEB")),("pushDeviceType",text("WEBPUSH")),
                ("locale",text("ru")),("deviceLocale",text("ru")),
                ("osVersion",text("Linux")),("deviceName",text("Firefox")),
                ("headerUserAgent",text("Mozilla/5.0 (X11; Linux x86_64; rv:130.0) Gecko/20100101 Firefox/130.0")),
                ("appVersion",text(self.identity.app_version)),("screen",text("1366x900 1.0x")),
                ("timezone",text("Europe/Moscow")),
            ])),
        ]);
        if !truthy(&self.exchange(INIT, init)?) {
            return Err(SessionError::ProviderRefusal);
        }
        let login = map(vec![
            ("interactive", V::Bool(true)),
            ("token", text(self.identity.token)),
            ("chatsCount", V::Integer(100)),
            ("chatsSync", V::Integer(100)),
            ("contactsSync", V::Integer(0)),
            ("presenceSync", V::Integer(0)),
            ("draftsSync", V::Integer(0)),
        ]);
        let response = self.exchange(LOGIN, login)?;
        let own = field(&response, "profile")
            .and_then(|v| field(v, "contact"))
            .and_then(|v| field(v, "id"))
            .and_then(number);
        if own.map(|id| id.to_string()).as_deref() != Some(self.identity.expected_user_id) {
            return Err(SessionError::Identity);
        }
        self.profile = Some(response);
        Ok(())
    }

    pub fn close(&mut self) {
        if let Some(mut socket) = self.socket.take() {
            socket.close();
        }
        self.profile = None;
    }

    fn send_frame(&mut self, opcode: i16, payload: V) -> Result<i16, SessionError> {
        self.seq = self.seq.checked_add(1).ok_or(SessionError::Protocol)?;
        let frame = encode(&Frame {
            cmd: 0,
            seq: self.seq,
            opcode,
            payload,
        })
        .map_err(|_| SessionError::Protocol)?;
        self.socket
            .as_mut()
            .ok_or(SessionError::Link(LinkError::Closed))?
            .send_binary(&frame)?;
        Ok(self.seq)
    }

    fn receive(&mut self, timeout: Duration) -> Result<Option<Frame>, SessionError> {
        let data = self
            .socket
            .as_mut()
            .ok_or(SessionError::Link(LinkError::Closed))?
            .recv_binary(timeout)?;
        data.map(|raw| decode(&raw).map_err(|_| SessionError::Protocol))
            .transpose()
    }

    fn remember_file(&mut self, frame: &Frame) {
        if frame.opcode == FILE_READY && frame.cmd == 0 {
            if let Some(id) = field(&frame.payload, "fileId")
                .and_then(number)
                .filter(|id| *id > 0)
            {
                if self.ready_files.len() == 64 {
                    self.ready_files.pop_front();
                }
                self.ready_files.push_back(id.to_string());
            }
        }
    }

    fn exchange(&mut self, opcode: i16, payload: V) -> Result<V, SessionError> {
        let seq = self.send_frame(opcode, payload)?;
        let deadline = Instant::now() + ROUNDTRIP;
        while let Some(remaining) = deadline.checked_duration_since(Instant::now()) {
            let Some(frame) = self.receive(remaining)? else {
                continue;
            };
            self.remember_file(&frame);
            if frame.opcode == DISPATCH {
                if self.pending.len() >= PENDING_LIMIT {
                    return Err(SessionError::PendingFull);
                }
                self.pending.push_back(dispatch_payload(frame.payload));
                continue;
            }
            if frame.seq != seq || frame.opcode != opcode || !matches!(frame.cmd, 1 | 3) {
                continue;
            }
            if frame.cmd == 3 {
                if opcode == LOGIN && field(&frame.payload, "error") == Some(&text("login.token")) {
                    self.authentication_required = true;
                    return Err(SessionError::AuthenticationRequired);
                }
                return Err(SessionError::ProviderRefusal);
            }
            return Ok(frame.payload);
        }
        Err(SessionError::Timeout)
    }

    fn read_once_with_retry(&mut self, opcode: i16, payload: V) -> Result<V, SessionError> {
        self.read_once_with_retry_checked(opcode, payload, &mut || Ok(()))
    }

    fn read_once_with_retry_checked(
        &mut self,
        opcode: i16,
        payload: V,
        verify: &mut impl FnMut() -> Result<(), SessionError>,
    ) -> Result<V, SessionError> {
        // Only existing read operations call this function; mutation
        // exchanges never reconnect/replay here. Recheck retained scope
        // before any reconnect/repeated request in selected poll sources.
        for attempt in 0..2 {
            verify()?;
            let result = self.connect().and_then(|_| {
                verify()?;
                self.exchange(opcode, payload.clone())
            });
            match result {
                Err(
                    error @ (SessionError::Link(LinkError::Closed | LinkError::Transport)
                    | SessionError::Timeout),
                ) => {
                    self.close();
                    if attempt != 0 {
                        return Err(error);
                    }
                }
                other => {
                    verify()?;
                    return other;
                }
            }
        }
        Err(SessionError::Timeout)
    }

    pub fn history(
        &mut self,
        peer: i64,
        backward: i64,
        before: i64,
    ) -> Result<Vec<V>, SessionError> {
        self.history_checked(peer, backward, before, &mut || Ok(()))
    }
    fn history_checked(
        &mut self,
        peer: i64,
        backward: i64,
        before: i64,
        verify: &mut impl FnMut() -> Result<(), SessionError>,
    ) -> Result<Vec<V>, SessionError> {
        let payload = self.read_once_with_retry_checked(
            HISTORY,
            map(vec![
                ("chatId", V::Integer(i128::from(peer))),
                ("from", V::Integer(i128::from(before))),
                ("backward", V::Integer(i128::from(backward.clamp(1, 100)))),
                ("forward", V::Integer(0)),
            ]),
            verify,
        )?;
        match field(&payload, "messages") {
            Some(V::Array(items)) => Ok(items.clone()),
            _ => Err(SessionError::Protocol),
        }
    }

    pub fn get_message(&mut self, peer: i64, message_id: i128) -> Result<Option<V>, SessionError> {
        if message_id <= 0 || message_id > u64::MAX as i128 {
            return Err(SessionError::Configuration);
        }
        let payload = self.read_once_with_retry(
            GET_MESSAGE,
            map(vec![
                ("chatId", V::Integer(i128::from(peer))),
                ("messageIds", V::Array(vec![V::Integer(message_id)])),
            ]),
        )?;
        match field(&payload, "messages") {
            Some(V::Array(items)) => {
                let mut matches = items
                    .iter()
                    .filter(|row| field(row, "id").and_then(number) == Some(message_id));
                let first = matches.next().cloned();
                if matches.next().is_some() {
                    Err(SessionError::Protocol)
                } else {
                    Ok(first)
                }
            }
            _ => Err(SessionError::Protocol),
        }
    }

    /// The caller already pinned the exact CID and approved peer/body.
    /// No implicit new CID; no write on a stale connection; no repeat after
    /// any submitted/uncertain result. The ACK is not durable delivery proof.
    pub fn send_original_text(
        &mut self,
        peer: i64,
        body: &str,
        cid: u64,
    ) -> Result<SendAcceptance, SendError> {
        if body.is_empty() || cid == 0 || cid >= (1u64 << 53) {
            return Err(SendError::NotSubmitted);
        }
        self.close();
        self.connect().map_err(|_| SendError::NotSubmitted)?;
        let payload = map(vec![
            ("chatId", V::Integer(i128::from(peer))),
            (
                "message",
                map(vec![
                    ("text", text(body)),
                    ("cid", V::Integer(i128::from(cid))),
                    ("elements", V::Array(vec![])),
                    ("attaches", V::Array(vec![])),
                ]),
            ),
            ("notify", V::Bool(true)),
        ]);
        let response = match self.exchange(SEND, payload) {
            Ok(response) => response,
            Err(_) => {
                self.close();
                return Err(SendError::Unknown);
            }
        };
        let matching_peer = field(&response, "chatId").and_then(number) == Some(i128::from(peer));
        let id = field(&response, "message")
            .and_then(|v| field(v, "id"))
            .and_then(number)
            .filter(|id| *id > 0 && *id <= u64::MAX as i128);
        match (matching_peer, id) {
            (true, Some(message_id)) => Ok(SendAcceptance {
                peer_id: peer,
                message_id,
            }),
            _ => {
                self.close();
                Err(SendError::Unknown)
            }
        }
    }

    pub fn dispatch(&mut self, timeout: Duration) -> Result<Option<V>, SessionError> {
        if let Some(value) = self.pending.pop_front() {
            return Ok(Some(value));
        }
        self.connect()?;
        if self.last_heartbeat.elapsed() >= HEARTBEAT {
            self.send_frame(PING, map(vec![("interactive", V::Bool(false))]))?;
            self.last_heartbeat = Instant::now();
        }
        let deadline = Instant::now()
            .checked_add(timeout)
            .ok_or(SessionError::Configuration)?;
        while let Some(remaining) = deadline.checked_duration_since(Instant::now()) {
            let Some(frame) = self.receive(remaining)? else {
                continue;
            };
            self.remember_file(&frame);
            if frame.opcode == DISPATCH {
                return Ok(Some(dispatch_payload(frame.payload)));
            }
            // PING ACKs do not trigger another PING.
        }
        Ok(None)
    }

    pub fn ready_file_ids(&self) -> &VecDeque<String> {
        &self.ready_files
    }
}
impl<'a, C: ConnectSocket> Drop for MaxSession<'a, C> {
    fn drop(&mut self) {
        self.close();
    }
}
