//! Production-capable raw HTTP/1 head boundary for future configured metadata.
//! The existing tiny_http and httparse parsers trim trailing header OWS.
//! Use maintained httparse only for syntax and complete-head validation; the
//! original CRLF wire spans provide exact credential text. No route or
//! listener activates this module until its native/security review.
use std::{
    io::{self, Read},
    net::{Ipv4Addr, SocketAddr, TcpStream},
    ops::Range,
    time::{Duration, Instant},
};

// Conservative aggregate ceiling, no expansion of the legacy 65536-byte
// line/100-header limits. Only one bodyless request per connection.
const MAX_HEAD_BYTES: usize = 65_536;
const MAX_LINE_BYTES: usize = 65_536;
const MAX_HEADERS: usize = 100;
const HEAD_DEADLINE: Duration = Duration::from_secs(2);
// Private ordinary MCP read/control frames only; this deliberately does not
// claim the legacy large-upload body ceiling or a public upload receiver.
const MAX_PRIMARY_MCP_BODY: usize = 1_048_576;
const MAX_PASSWORD_LOGIN_BODY: usize = 16_384;
const MCP_SINGLETON_HEADERS: &[&str] = &[
    "origin",
    "content-type",
    "mcp-protocol-version",
    "mcp-method",
    "mcp-name",
    "accept",
    "sec-fetch-site",
];

#[derive(Clone, Copy, Eq, PartialEq)]
enum BodyPolicy {
    Empty,
    PrimaryMcp,
    PasswordLogin,
    WebSessionLogin,
    WorkspaceClaim,
    PassiveTelegram,
    PreferencesWrite,
    ContextPreferenceWrite,
    AiSettingsPublic,
    AutoReplyRules,
    ConversationAccountPin,
    AnalysisPolicyWrite,
    SecretaryDeep,
    SecretaryTriage,
    WorkspaceAutomaticTriage,
    SecretaryProgress,
    DraftPatch,
    MessagesPrepare,
    LocalConversationCreate,
    PersonalSend,
    LocalRead,
}

#[derive(Debug, Eq, PartialEq)]
pub(in super::super) enum RawHeadError {
    NotLocal,
    TooLarge,
    Malformed,
    AmbiguousAuthorization,
    AmbiguousMcpHeader,
    UnsupportedRoute,
    UnsupportedBody,
    TrailingBytes,
    Deadline,
    Io,
}

/// Original ASCII bytes retained once. Private spans contain no decoded or
/// copied credential values; no Debug/serialization. Only actual transport
/// or private synthetic parser fixtures can construct this observation.
pub(in super::super) struct RawRequestHead {
    raw: String,
    method: Range<usize>,
    target: Range<usize>,
    headers: Vec<(Range<usize>, Range<usize>)>,
}

impl RawRequestHead {
    pub(in super::super) fn method(&self) -> &str {
        &self.raw[self.method.clone()]
    }

    pub(in super::super) fn raw_target(&self) -> &str {
        &self.raw[self.target.clone()]
    }

    pub(in super::super) fn header_pairs(&self) -> impl Iterator<Item = (&str, &str)> + '_ {
        self.headers
            .iter()
            .map(|(name, value)| (&self.raw[name.clone()], &self.raw[value.clone()]))
    }
}

#[path = "raw_http_head_wire.rs"]
mod wire;
use wire::{bodyless_head, parse_head, parse_head_for, read_error, read_head, read_head_prefix};

fn local_socket_host(stream: &TcpStream) -> Result<String, RawHeadError> {
    let local = stream.local_addr().map_err(|_| RawHeadError::Io)?;
    let peer = stream.peer_addr().map_err(|_| RawHeadError::Io)?;
    let SocketAddr::V4(local) = local else {
        return Err(RawHeadError::NotLocal);
    };
    if *local.ip() != Ipv4Addr::LOCALHOST || local.port() == 0 || !peer.ip().is_loopback() {
        return Err(RawHeadError::NotLocal);
    }
    Ok(local.to_string())
}

fn read_before(stream: &mut TcpStream, deadline: Instant, buf: &mut [u8]) -> io::Result<usize> {
    let remaining = deadline
        .checked_duration_since(Instant::now())
        .filter(|value| !value.is_zero())
        .ok_or_else(|| io::Error::from(io::ErrorKind::TimedOut))?;
    stream.set_read_timeout(Some(remaining))?;
    stream.read(buf)
}

/// Actual TCP custody boundary, not a caller-supplied peer/Host assertion.
/// Future receiver must close the stream after one response, never reuse or
/// read a body, including any subsequent pipelined bytes not observed here.
pub(super) fn receive_configured_raw_request(
    stream: &mut TcpStream,
) -> Result<RawRequestHead, RawHeadError> {
    let host = local_socket_host(stream)?;
    let deadline = Instant::now() + HEAD_DEADLINE;
    let bytes = read_head(|buf| read_before(stream, deadline, buf))?;
    if Instant::now() >= deadline {
        return Err(RawHeadError::Deadline);
    }
    parse_head(bytes, &host)
}

struct PrimaryMcpHeadAndPrefix {
    head: RawRequestHead,
    declared_len: usize,
    prefix: Vec<u8>,
}

#[cfg(test)]
fn read_primary_mcp_head(
    read: &mut impl FnMut(&mut [u8]) -> io::Result<usize>,
    host: &str,
) -> Result<PrimaryMcpHeadAndPrefix, RawHeadError> {
    let (head, prefix) = read_head_prefix(read)?;
    parse_primary_mcp_head(head, prefix, host)
}

fn parse_primary_mcp_head(
    head: Vec<u8>,
    prefix: Vec<u8>,
    host: &str,
) -> Result<PrimaryMcpHeadAndPrefix, RawHeadError> {
    parse_pending_body_head(head,prefix,host,BodyPolicy::PrimaryMcp)
}

fn parse_pending_body_head(head:Vec<u8>,prefix:Vec<u8>,host:&str,policy:BodyPolicy)
    -> Result<PrimaryMcpHeadAndPrefix,RawHeadError> {
    let (head, declared_len) = parse_head_for(head, host, policy)?;
    if prefix.len() > declared_len {
        return Err(RawHeadError::TrailingBytes);
    }
    Ok(PrimaryMcpHeadAndPrefix {
        head,
        declared_len,
        prefix,
    })
}

/// No principal or route proof; this observation preserves only the exact
/// raw head and body from the same bounded TCP request.
pub(in super::super) struct RawPrimaryMcpRequest {
    head: RawRequestHead,
    body: Vec<u8>,
}

impl RawPrimaryMcpRequest {
    pub(in super::super) fn head(&self) -> &RawRequestHead {
        &self.head
    }

    pub(in super::super) fn body(&self) -> &[u8] {
        &self.body
    }
}

fn read_primary_mcp_body(
    pending: PrimaryMcpHeadAndPrefix,
    read: &mut impl FnMut(&mut [u8]) -> io::Result<usize>,
) -> Result<RawPrimaryMcpRequest, RawHeadError> {
    let PrimaryMcpHeadAndPrefix {
        head,
        declared_len,
        mut prefix,
    } = pending;
    prefix
        .try_reserve_exact(declared_len - prefix.len())
        .map_err(|_| RawHeadError::TooLarge)?;
    let mut chunk = [0u8; 4096];
    while prefix.len() < declared_len {
        let wanted = (declared_len - prefix.len()).min(chunk.len());
        let n = read(&mut chunk[..wanted]).map_err(read_error)?;
        if n == 0 || n > wanted {
            return Err(RawHeadError::Malformed);
        }
        prefix.extend_from_slice(&chunk[..n]);
    }
    Ok(RawPrimaryMcpRequest { head, body: prefix })
}

/// A single-use pending local TCP observation. The actual source receiver
/// can inspect the exact head before requesting the remainder of its body
/// (legacy POST checks inbound, origin, then principal before body parsing).
/// It is not a trusted external origin or authenticated caller receipt.
pub(in super::super) struct PendingPrimaryMcp<'s> {
    stream: &'s mut TcpStream,
    deadline: Instant,
    pending: PrimaryMcpHeadAndPrefix,
}

impl PendingPrimaryMcp<'_> {
    pub(in super::super) fn head(&self) -> &RawRequestHead {
        &self.pending.head
    }

    /// The caller must complete its independent authority gates first. No
    /// request activation, dispatch, or authorization follows from framing.
    pub(in super::super) fn read_body(self) -> Result<RawPrimaryMcpRequest, RawHeadError> {
        let Self {
            stream,
            deadline,
            pending,
        } = self;
        if Instant::now() >= deadline {
            return Err(RawHeadError::Deadline);
        }
        let message =
            read_primary_mcp_body(pending, &mut |buf| read_before(stream, deadline, buf))?;
        if Instant::now() >= deadline {
            return Err(RawHeadError::Deadline);
        }
        Ok(message)
    }
}

/// Classification of one already-read raw HTTP head. Only the exact
/// request line can select the distinct bounded primary body policy; the
/// full raw parser still independently validates path, method and headers.
/// This is parser selection, never principal/permission admission.
#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub(in super::super) enum WorkspaceClaimRoute { Claim, Renew(i64), Complete(i64), Fail(i64) }
pub(in super::super) fn workspace_claim_route(target:&str)->Option<WorkspaceClaimRoute>{
    if target=="/v1/workspace/claims"{return Some(WorkspaceClaimRoute::Claim);}
    let (seq,action)=target.strip_prefix("/v1/workspace/claims/")?.split_once('/')?;
    let parsed=seq.parse::<i64>().ok().filter(|v|*v>0&&v.to_string()==seq)?;
    match action{
        "renew"=>Some(WorkspaceClaimRoute::Renew(parsed)),
        "complete"=>Some(WorkspaceClaimRoute::Complete(parsed)),
        "fail"=>Some(WorkspaceClaimRoute::Fail(parsed)),
        _=>None,
    }
}
fn workspace_claim_request_line(head:&[u8])->bool{
    let Ok(text)=std::str::from_utf8(head) else{return false};
    let Some(line)=text.split("\r\n").next() else{return false};
    let mut parts=line.split(' ');
    matches!((parts.next(),parts.next(),parts.next(),parts.next()),
        (Some("POST"),Some(path),Some("HTTP/1.0"|"HTTP/1.1"),None) if workspace_claim_route(path).is_some())
}

pub(super) enum RawDispatch<'s> {
    Metadata(RawRequestHead),
    Primary(PendingPrimaryMcp<'s>),
    PasswordLogin(PendingPrimaryMcp<'s>),
    WebSessionLogin(PendingPrimaryMcp<'s>),
    WorkspaceClaim(PendingPrimaryMcp<'s>),
    PassiveTelegram(PendingPrimaryMcp<'s>),
    PreferencesWrite(PendingPrimaryMcp<'s>),
    ContextPreferenceWrite(PendingPrimaryMcp<'s>),
    AiSettingsPublic(PendingPrimaryMcp<'s>),
    AutoReplyRules(PendingPrimaryMcp<'s>),
    ConversationAccountPin(PendingPrimaryMcp<'s>),
    AnalysisPolicyWrite(PendingPrimaryMcp<'s>),
    SecretaryDeep(PendingPrimaryMcp<'s>),
    SecretaryTriage(PendingPrimaryMcp<'s>),
    WorkspaceAutomaticTriage(PendingPrimaryMcp<'s>),
    SecretaryProgress(PendingPrimaryMcp<'s>),
    DraftPatch(PendingPrimaryMcp<'s>),
    MessagesPrepare(PendingPrimaryMcp<'s>),
    LocalConversationCreate(PendingPrimaryMcp<'s>),
    PersonalSend(PendingPrimaryMcp<'s>),
    LocalRead(PendingPrimaryMcp<'s>),
}

fn draft_patch_target(target:&str)->bool{
    let path=target.split_once('?').map_or(target,|(path,_)|path);
    path.strip_prefix("/v1/drafts/").map(|id|id.trim_matches('/')).is_some_and(|id|id.len()<=256&&id.bytes().all(|b|b.is_ascii_alphanumeric()||b"-_.:%/".contains(&b)))
}
fn draft_patch_request_line(head:&[u8])->bool{
    let Some(end)=head.windows(2).position(|w|w==b"\r\n") else{return false;};
    let Ok(line)=std::str::from_utf8(&head[..end]) else{return false;};
    let mut fields=line.split(' ');
    fields.next()==Some("PATCH")&&fields.next().is_some_and(draft_patch_target)&&matches!(fields.next(),Some("HTTP/1.1"|"HTTP/1.0"))&&fields.next().is_none()
}
fn draft_approve_target(target:&str)->bool{
    let path=target.split_once('?').map_or(target,|(path,_)|path);
    path.strip_prefix("/v1/drafts/").and_then(|path|path.strip_suffix("/approve")).map(|id|id.trim_matches('/')).is_some_and(|id|!id.is_empty()&&id.len()<=512&&id.bytes().all(|b|b.is_ascii_alphanumeric()||b"-_.:%".contains(&b)))
}
fn personal_send_target(target:&str)->bool{
    if draft_approve_target(target){return true;}
    let path=target.split_once('?').map_or(target,|(path,_)|path);
    if path.strip_prefix("/v1/drafts/").and_then(|path|path.strip_suffix("/reconcile-delivery")).is_some_and(|id|!id.is_empty()&&id.len()<=256&&id.bytes().all(|b|b.is_ascii_alphanumeric()||b"-_.:%".contains(&b))){return true;}
    let path=target.split_once('?').map_or(target,|(path,_)|path);
    path.strip_prefix("/v1/conversations/").and_then(|path|path.strip_suffix("/send")).map(|id|id.trim_matches('/')).is_some_and(|id|!id.is_empty()&&id.len()<=512&&id.bytes().all(|b|b.is_ascii_alphanumeric()||b"-_.:%/".contains(&b)))
}
fn secretary_deep_target(target:&str)->bool{
    target.strip_prefix("/v1/conversations/").and_then(|path|path.strip_suffix("/secretary/deep"))
        .map(|id|id.trim_matches('/')).is_some_and(|id|!id.is_empty()&&id.len()<=512&&id.bytes().all(|b|b.is_ascii_alphanumeric()||b"-_.:%/".contains(&b)))
}
fn secretary_progress_target(target:&str)->bool{
    target.strip_prefix("/v1/workspace/secretary/deep-jobs/").and_then(|path|path.strip_suffix("/progress"))
        .map(|id|id.trim_matches('/')).is_some_and(|id|!id.is_empty()&&id.len()<=256&&id.bytes().all(|b|b.is_ascii_alphanumeric()||b"-%".contains(&b)))
}
fn secretary_progress_request_line(head:&[u8])->bool{
    let Some(end)=head.windows(2).position(|w|w==b"\r\n") else{return false;};
    let Ok(line)=std::str::from_utf8(&head[..end]) else{return false;};
    let mut fields=line.split(' ');
    fields.next()==Some("POST")&&fields.next().is_some_and(secretary_progress_target)&&matches!(fields.next(),Some("HTTP/1.1"|"HTTP/1.0"))&&fields.next().is_none()
}
fn analysis_policy_write_target(target:&str)->bool{
    target.strip_prefix("/v1/conversations/").and_then(|path|path.strip_suffix("/analysis-policy"))
        .map(|id|id.trim_matches('/')).is_some_and(|id|!id.is_empty()&&id.len()<=512&&id.bytes().all(|b|b.is_ascii_alphanumeric()||b"-_.:%/".contains(&b)))
}
fn analysis_policy_write_request_line(head:&[u8])->bool{
    let Some(end)=head.windows(2).position(|w|w==b"\r\n") else{return false;};
    let Ok(line)=std::str::from_utf8(&head[..end]) else{return false;};
    let mut fields=line.split(' ');
    fields.next()==Some("POST")&&fields.next().is_some_and(analysis_policy_write_target)&&matches!(fields.next(),Some("HTTP/1.1"|"HTTP/1.0"))&&fields.next().is_none()
}
fn secretary_triage_target(target:&str)->bool{
    target.strip_prefix("/v1/conversations/").and_then(|path|path.strip_suffix("/secretary/triage"))
        .map(|id|id.trim_matches('/')).is_some_and(|id|!id.is_empty()&&id.len()<=512&&id.bytes().all(|b|b.is_ascii_alphanumeric()||b"-_.:%/".contains(&b)))
}
fn secretary_triage_request_line(head:&[u8])->bool{
    let Some(end)=head.windows(2).position(|w|w==b"\r\n") else{return false;};
    let Ok(line)=std::str::from_utf8(&head[..end]) else{return false;};
    let mut fields=line.split(' ');
    fields.next()==Some("POST")&&fields.next().is_some_and(secretary_triage_target)&&matches!(fields.next(),Some("HTTP/1.1"|"HTTP/1.0"))&&fields.next().is_none()
}
fn secretary_deep_request_line(head:&[u8])->bool{
    let Some(end)=head.windows(2).position(|w|w==b"\r\n") else{return false;};
    let Ok(line)=std::str::from_utf8(&head[..end]) else{return false;};
    let mut fields=line.split(' ');
    fields.next()==Some("POST")&&fields.next().is_some_and(secretary_deep_target)&&matches!(fields.next(),Some("HTTP/1.1"|"HTTP/1.0"))&&fields.next().is_none()
}
fn local_read_target(target:&str)->bool{
    let path=target.split_once('?').map_or(target,|(path,_)|path);
    path.strip_prefix("/v1/conversations/").and_then(|path|path.strip_suffix("/read")).is_some_and(|id|!id.is_empty()&&id.len()<=512&&id.bytes().all(|b|b.is_ascii_alphanumeric()||b"-_.:%".contains(&b)))
}
fn local_read_request_line(head:&[u8])->bool{
    let Some(end)=head.windows(2).position(|w|w==b"\r\n") else{return false;};
    let Ok(line)=std::str::from_utf8(&head[..end]) else{return false;};
    let mut fields=line.split(' ');
    fields.next()==Some("POST")&&fields.next().is_some_and(local_read_target)&&matches!(fields.next(),Some("HTTP/1.1"|"HTTP/1.0"))&&fields.next().is_none()
}
fn personal_send_request_line(head:&[u8])->bool{
    let Some(end)=head.windows(2).position(|w|w==b"\r\n") else{return false;};
    let Ok(line)=std::str::from_utf8(&head[..end]) else{return false;};
    let mut fields=line.split(' ');
    fields.next()==Some("POST")&&fields.next().is_some_and(personal_send_target)&&matches!(fields.next(),Some("HTTP/1.1"|"HTTP/1.0"))&&fields.next().is_none()
}
pub(super) fn receive_dispatch_raw(
    stream: &mut TcpStream,
) -> Result<RawDispatch<'_>, RawHeadError> {
    let host = local_socket_host(stream)?;
    let deadline = Instant::now() + HEAD_DEADLINE;
    let (head, prefix) = read_head_prefix(&mut |buf| read_before(stream, deadline, buf))?;
    if head.starts_with(b"POST /mcp HTTP/1.1\r\n") || head.starts_with(b"POST /mcp HTTP/1.0\r\n") {
        let pending = parse_primary_mcp_head(head, prefix, &host)?;
        if Instant::now() >= deadline {
            return Err(RawHeadError::Deadline);
        }
        Ok(RawDispatch::Primary(PendingPrimaryMcp {
            stream,
            deadline,
            pending,
        }))
    } else if head.starts_with(b"POST /auth/login HTTP/1.1\r\n") ||
        head.starts_with(b"POST /auth/login HTTP/1.0\r\n") {
        let pending=parse_pending_body_head(head,prefix,&host,BodyPolicy::PasswordLogin)?;
        if Instant::now() >= deadline { return Err(RawHeadError::Deadline); }
        Ok(RawDispatch::PasswordLogin(PendingPrimaryMcp {stream,deadline,pending}))
    } else if head.starts_with(b"POST /auth/session HTTP/1.1\r\n") ||
        head.starts_with(b"POST /auth/session HTTP/1.0\r\n") {
        let pending=parse_pending_body_head(head,prefix,&host,BodyPolicy::WebSessionLogin)?;
        if Instant::now() >= deadline { return Err(RawHeadError::Deadline); }
        Ok(RawDispatch::WebSessionLogin(PendingPrimaryMcp {stream,deadline,pending}))
    } else if head.starts_with(b"POST /v1/preferences/context HTTP/1.1\r\n")||head.starts_with(b"POST /v1/preferences/context HTTP/1.0\r\n") {
        let pending=parse_pending_body_head(head,prefix,&host,BodyPolicy::ContextPreferenceWrite)?;
        if Instant::now() >= deadline {return Err(RawHeadError::Deadline);}
        Ok(RawDispatch::ContextPreferenceWrite(PendingPrimaryMcp{stream,deadline,pending}))
    } else if head.starts_with(b"POST /v1/ai-settings HTTP/1.1\r\n")||head.starts_with(b"POST /v1/ai-settings HTTP/1.0\r\n")||
        head.starts_with(b"POST /v1/ai-settings/reset HTTP/1.1\r\n")||head.starts_with(b"POST /v1/ai-settings/reset HTTP/1.0\r\n") {
        let pending=parse_pending_body_head(head,prefix,&host,BodyPolicy::AiSettingsPublic)?;
        if Instant::now() >= deadline {return Err(RawHeadError::Deadline);}
        Ok(RawDispatch::AiSettingsPublic(PendingPrimaryMcp{stream,deadline,pending}))
    } else if [b"POST /v1/preferences/capabilities HTTP/1.1\r\n".as_slice(),b"POST /v1/preferences/capabilities HTTP/1.0\r\n",b"POST /v1/preferences/send HTTP/1.1\r\n",b"POST /v1/preferences/send HTTP/1.0\r\n",b"POST /v1/preferences/reading HTTP/1.1\r\n",b"POST /v1/preferences/reading HTTP/1.0\r\n",b"POST /v1/preferences/ai HTTP/1.1\r\n",b"POST /v1/preferences/ai HTTP/1.0\r\n"].iter().any(|line|head.starts_with(line)) {
        let pending=parse_pending_body_head(head,prefix,&host,BodyPolicy::PreferencesWrite)?;
        if Instant::now() >= deadline {return Err(RawHeadError::Deadline);}
        Ok(RawDispatch::PreferencesWrite(PendingPrimaryMcp{stream,deadline,pending}))
    } else if head.starts_with(b"POST /v1/conversations/set-account HTTP/1.1\r\n")||head.starts_with(b"POST /v1/conversations/set-account HTTP/1.0\r\n") {
        let pending=parse_pending_body_head(head,prefix,&host,BodyPolicy::ConversationAccountPin)?;
        if Instant::now() >= deadline {return Err(RawHeadError::Deadline);}
        Ok(RawDispatch::ConversationAccountPin(PendingPrimaryMcp{stream,deadline,pending}))
    } else if head.starts_with(b"POST /v1/auto-replies HTTP/1.1\r\n") ||
        head.starts_with(b"POST /v1/auto-replies HTTP/1.0\r\n") ||
        head.starts_with(b"POST /v1/auto-replies/preview HTTP/1.1\r\n") ||
        head.starts_with(b"POST /v1/auto-replies/preview HTTP/1.0\r\n") {
        let pending=parse_pending_body_head(head,prefix,&host,BodyPolicy::AutoReplyRules)?;
        if Instant::now() >= deadline {return Err(RawHeadError::Deadline);}
        Ok(RawDispatch::AutoReplyRules(PendingPrimaryMcp{stream,deadline,pending}))
    } else if head.starts_with(b"POST /v1/workspace/triage HTTP/1.1\r\n")||head.starts_with(b"POST /v1/workspace/triage HTTP/1.0\r\n"){
        let pending=parse_pending_body_head(head,prefix,&host,BodyPolicy::WorkspaceAutomaticTriage)?;
        if Instant::now() >= deadline {return Err(RawHeadError::Deadline);}
        Ok(RawDispatch::WorkspaceAutomaticTriage(PendingPrimaryMcp{stream,deadline,pending}))
    } else if secretary_progress_request_line(&head) {
        let pending=parse_pending_body_head(head,prefix,&host,BodyPolicy::SecretaryProgress)?;
        if Instant::now() >= deadline {return Err(RawHeadError::Deadline);}
        Ok(RawDispatch::SecretaryProgress(PendingPrimaryMcp{stream,deadline,pending}))
    } else if analysis_policy_write_request_line(&head) {
        let pending=parse_pending_body_head(head,prefix,&host,BodyPolicy::AnalysisPolicyWrite)?;
        if Instant::now() >= deadline {return Err(RawHeadError::Deadline);}
        Ok(RawDispatch::AnalysisPolicyWrite(PendingPrimaryMcp{stream,deadline,pending}))
    } else if secretary_triage_request_line(&head) {
        let pending=parse_pending_body_head(head,prefix,&host,BodyPolicy::SecretaryTriage)?;
        if Instant::now() >= deadline {return Err(RawHeadError::Deadline);}
        Ok(RawDispatch::SecretaryTriage(PendingPrimaryMcp{stream,deadline,pending}))
    } else if secretary_deep_request_line(&head) {
        let pending=parse_pending_body_head(head,prefix,&host,BodyPolicy::SecretaryDeep)?;
        if Instant::now() >= deadline {return Err(RawHeadError::Deadline);}
        Ok(RawDispatch::SecretaryDeep(PendingPrimaryMcp{stream,deadline,pending}))
    } else if local_read_request_line(&head) {
        let pending=parse_pending_body_head(head,prefix,&host,BodyPolicy::LocalRead)?;
        if Instant::now() >= deadline {return Err(RawHeadError::Deadline);}
        Ok(RawDispatch::LocalRead(PendingPrimaryMcp{stream,deadline,pending}))
    } else if personal_send_request_line(&head) {
        let pending=parse_pending_body_head(head,prefix,&host,BodyPolicy::PersonalSend)?;
        if Instant::now() >= deadline {return Err(RawHeadError::Deadline);}
        Ok(RawDispatch::PersonalSend(PendingPrimaryMcp{stream,deadline,pending}))
    } else if head.starts_with(b"POST /v1/conversations HTTP/1.1\r\n")||head.starts_with(b"POST /v1/conversations HTTP/1.0\r\n") {
        let pending=parse_pending_body_head(head,prefix,&host,BodyPolicy::LocalConversationCreate)?;
        if Instant::now() >= deadline {return Err(RawHeadError::Deadline);}
        Ok(RawDispatch::LocalConversationCreate(PendingPrimaryMcp{stream,deadline,pending}))
    } else if head.starts_with(b"POST /v1/messages/prepare HTTP/1.1\r\n") || head.starts_with(b"POST /v1/messages/prepare HTTP/1.0\r\n") {
        let pending=parse_pending_body_head(head,prefix,&host,BodyPolicy::MessagesPrepare)?;
        if Instant::now() >= deadline {return Err(RawHeadError::Deadline);}
        Ok(RawDispatch::MessagesPrepare(PendingPrimaryMcp{stream,deadline,pending}))
    } else if draft_patch_request_line(&head) {
        let pending=parse_pending_body_head(head,prefix,&host,BodyPolicy::DraftPatch)?;
        if Instant::now() >= deadline {return Err(RawHeadError::Deadline);}
        Ok(RawDispatch::DraftPatch(PendingPrimaryMcp{stream,deadline,pending}))
    } else if workspace_claim_request_line(&head) {
        let pending=parse_pending_body_head(head,prefix,&host,BodyPolicy::WorkspaceClaim)?;
        if Instant::now() >= deadline {return Err(RawHeadError::Deadline);}
        Ok(RawDispatch::WorkspaceClaim(PendingPrimaryMcp{stream,deadline,pending}))

    } else if head.starts_with(b"POST /v1/messages HTTP/1.1\r\n") ||
        head.starts_with(b"POST /v1/messages HTTP/1.0\r\n") {
        let pending=parse_pending_body_head(head,prefix,&host,BodyPolicy::PassiveTelegram)?;
        if Instant::now() >= deadline { return Err(RawHeadError::Deadline); }
        Ok(RawDispatch::PassiveTelegram(PendingPrimaryMcp {stream,deadline,pending}))
    } else {
        let bytes = bodyless_head(head, prefix)?;
        if Instant::now() >= deadline {
            return Err(RawHeadError::Deadline);
        }
        parse_head(bytes, &host).map(RawDispatch::Metadata)
    }
}

/// Isolated socket fixture entry for the same parser/body custody.
/// Production dispatch always uses the one-head-read function above.
#[cfg(test)]
pub(in super::super) fn receive_primary_mcp_head(
    stream: &mut TcpStream,
) -> Result<PendingPrimaryMcp<'_>, RawHeadError> {
    let host = local_socket_host(stream)?;
    let deadline = Instant::now() + HEAD_DEADLINE;
    let pending = read_primary_mcp_head(&mut |buf| read_before(stream, deadline, buf), &host)?;
    if Instant::now() >= deadline {
        return Err(RawHeadError::Deadline);
    }
    Ok(PendingPrimaryMcp {
        stream,
        deadline,
        pending,
    })
}

#[cfg(test)]
fn read_primary_mcp(
    mut read: impl FnMut(&mut [u8]) -> io::Result<usize>,
    host: &str,
) -> Result<RawPrimaryMcpRequest, RawHeadError> {
    let pending = read_primary_mcp_head(&mut read, host)?;
    read_primary_mcp_body(pending, &mut read)
}

// Fixture-only parser entry; production callers must supply actual TCP custody.
#[cfg(test)]
pub(super) fn parse_fixture_head(
    bytes: Vec<u8>,
    expected_host: &str,
) -> Result<RawRequestHead, RawHeadError> {
    parse_head(bytes, expected_host)
}

#[cfg(test)]
#[path = "raw_http_head_tests.rs"]
mod tests;
