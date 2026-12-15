//! Passive update projection; the verified owner's live stream is not yet wired.
use grammers_session::types::PeerId;
use grammers_tl_types::enums as e;
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddrV4, TcpStream};
use std::time::Duration;
use sha2::{Digest,Sha256};

/// Persist a gap independently of the read-only UserIO store; no unverified reset exists.
pub fn record_gap(root:&std::path::Path, account:&str)->std::io::Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    let path=gap_path(root,account);
    let file=std::fs::OpenOptions::new().write(true).create(true).truncate(false).mode(0o600).custom_flags(0x20000).open(path)?;
    file.sync_all()?;
    std::fs::File::open(root)?.sync_all()
}
#[derive(Debug,PartialEq,Eq)]
pub enum GapState { Uninitialized, Incomplete }
pub fn gap_state(root:&std::path::Path, account:&str)->std::io::Result<GapState> {
    if !std::fs::metadata(root)?.is_dir() { return Err(std::io::Error::other("invalid gap root")); }
    match std::fs::symlink_metadata(gap_path(root,account)) {
        Ok(m) if m.is_file()=>Ok(GapState::Incomplete),
        Err(e) if e.kind()==std::io::ErrorKind::NotFound=>Ok(GapState::Uninitialized),
        Ok(_)=>Err(std::io::Error::other("invalid gap state")),
        Err(e)=>Err(e),
    }
}
fn gap_path(root:&std::path::Path,account:&str)->std::path::PathBuf {
    let name:String=Sha256::digest(account.as_bytes()).iter().map(|b| format!("{b:02x}")).collect();
    root.join(format!("incoming-gap-{name}"))
}

pub struct Binding<'a> { account: String, peer: String, conversation: String, port: String, token_file: String, owner:&'a crate::native::OwnershipGuard }

impl<'a> Binding<'a> {
    pub fn new(owner:&'a crate::native::OwnershipGuard, account: &str, peer: &str, conversation:&str, port: &str, token_file: &str) -> Result<Self, &'static str> {
        if account.is_empty() || peer.parse::<i64>().is_err() || conversation.is_empty() || port.parse::<u16>().is_err() || token_file.is_empty() {
            return Err("invalid binding");
        }
        if !account.strip_prefix("telegram:").and_then(|v| v.parse::<i64>().ok()).is_some_and(|id| owner.matches(id)) { return Err("owner mismatch"); }
        Ok(Self { account: account.into(), peer: peer.into(), conversation:conversation.into(), port: port.into(), token_file: token_file.into(),owner })
    }
}

/// Process injected updates synchronously with no queue; shutdown is checked before every read.
pub fn consume<I, F>(binding: &Binding, updates: &mut I, mut stopped: F) -> Result<usize, &'static str>
where I: Iterator<Item = (String, e::Update)>, F: FnMut() -> bool {
    let mut count = 0;
    while !stopped() {
        let Some((account, update)) = updates.next() else { break };
        if account != binding.account { continue; }
        if let Some(payload) = map_update(&binding.account, &binding.peer, &update) {
            if stopped() { break; }
            let delivery=post_loopback(binding, &payload)?;
            write_checkpoint(binding, &delivery).map_err(|_| "checkpoint unavailable")?;
            count += 1;
        }
    }
    Ok(count)
}

// Candidate state is committed only from the same MessageBoxes transition whose
// single mapped event was confirmed by the passive receiver.
pub(crate) async fn consume_ordered(owner:&crate::native::VerifiedIncomingOwner<'_>,peer:&str,conversation:&str,port:&str,token_file:&str,update:grammers_session::updates::UpdatesLike)->Result<(), &'static str> {
    use grammers_session::{Session,types::UpdateState,updates::MessageBoxes};
    let binding=Binding::new(owner.guard(),&owner.account(),peer,conversation,port,token_file)?;
    let session=owner.session();
    let baseline=session.updates_state().await.map_err(|_| "state unavailable")?;
    let mut boxes=MessageBoxes::new();
    boxes.set_state(grammers_tl_types::types::updates::State { pts:baseline.pts,qts:baseline.qts,date:baseline.date,seq:baseline.seq,unread_count:0 });
    let (events,users,chats)=boxes.process_updates(update).map_err(|_| "incomplete")?;
    if events.len()!=1 || !users.is_empty() || !chats.is_empty() || !matches!(&events[0].0,e::Update::NewMessage(_)) { return Err("unsupported update"); }
    let payload=map_update(&binding.account,&binding.peer,&events[0].0).ok_or("scope forbidden")?;
    let delivery=post_loopback(&binding,&payload)?;
    write_checkpoint(&binding,&delivery).map_err(|_| "checkpoint unavailable")?;
    let next=boxes.session_state();
    session.set_update_state(UpdateState::Primary { pts:next.pts,date:next.date,seq:next.seq }).await.map_err(|_| "state unavailable")?;
    Ok(())
}

pub(crate) async fn recover_ordered<I:opentele2_grammers::client::Invoker>(owner:&crate::native::VerifiedIncomingOwner<'_>,invoker:&I,peer:&str,conversation:&str,port:&str,token_file:&str,update:grammers_session::updates::UpdatesLike)->Result<(), &'static str> {
    use grammers_session::{Session,types::UpdateState,updates::MessageBoxes};
    let binding=Binding::new(owner.guard(),&owner.account(),peer,conversation,port,token_file)?;
    let session=owner.session();
    let baseline=session.updates_state().await.map_err(|_| "state unavailable")?;
    let mut boxes=MessageBoxes::load(baseline.clone());
    let grammers_session::updates::UpdatesLike::Updates(batch)=update else { return Err("unsupported update"); };
    let e::Updates::Updates(ref pending)=batch else { return Err("unsupported update"); };
    if pending.updates.len()!=1 || !pending.users.is_empty() || !pending.chats.is_empty() { return Err("unsupported update"); }
    let e::Update::NewMessage(ref later_update)=pending.updates[0] else { return Err("unsupported update"); };
    if later_update.pts_count!=1 || later_update.pts.checked_sub(baseline.pts).is_none_or(|gap| !(2..=33).contains(&gap)) { return Err("unsupported gap"); }
    if boxes.process_updates(grammers_session::updates::UpdatesLike::Updates(batch.clone())).is_ok() { return Err("gap not detected"); }
    let mut payloads=Vec::new();
    let mut previous=baseline.pts;
    let mut complete=false;
    for _ in 0..8 {
        let request=boxes.get_difference().ok_or("difference unavailable")?;
        let difference=invoker.invoke(&request).await.map_err(|_| "difference unavailable")?;
        let (messages,encrypted,updates,users,chats,state,is_complete)=match &difference {
            e::updates::Difference::Difference(d)=>(&d.new_messages,&d.new_encrypted_messages,&d.other_updates,&d.users,&d.chats,&d.state,true),
            e::updates::Difference::Slice(d)=>(&d.new_messages,&d.new_encrypted_messages,&d.other_updates,&d.users,&d.chats,&d.intermediate_state,false),
            _=>return Err("incomplete difference"),
        };
        let e::updates::State::State(state)=state;
        let count=messages.len();
        if count==0 || payloads.len()+count>32 || !encrypted.is_empty() || !updates.is_empty()
            || !users.is_empty() || !chats.is_empty() || state.qts!=baseline.qts || state.pts<=previous
            || state.pts>=later_update.pts || (is_complete && state.pts.checked_add(1)!=Some(later_update.pts)) { return Err("unsupported difference"); }
        previous=state.pts;
        let (events,users,chats)=boxes.apply_difference(difference);
        if events.len()!=count || !users.is_empty() || !chats.is_empty() { return Err("invalid difference"); }
        payloads.extend(events.iter().map(|(event,_)|map_update(&binding.account,&binding.peer,event).ok_or("scope forbidden")).collect::<Result<Vec<_>,_>>()?);
        if is_complete { complete=true; break; }
    }
    if !complete { return Err("incomplete difference"); }
    let (later,users,chats)=boxes.process_updates(grammers_session::updates::UpdatesLike::Updates(batch)).map_err(|_| "incomplete")?;
    if later.len()!=1 || !users.is_empty() || !chats.is_empty() || !matches!(&later[0].0,e::Update::NewMessage(_)) { return Err("unsupported update"); }
    payloads.push(map_update(&binding.account,&binding.peer,&later[0].0).ok_or("scope forbidden")?);
    let mut ids=std::collections::HashSet::new();
    if payloads.iter().any(|payload| !ids.insert(payload["message"]["message_id"].as_str())) { return Err("duplicate difference"); }
    for payload in payloads {
        let delivery=post_loopback(&binding,&payload)?;
        write_checkpoint(&binding,&delivery).map_err(|_| "checkpoint unavailable")?;
    }
    let next=boxes.session_state();
    session.set_update_state(UpdateState::Primary { pts:next.pts,date:next.date,seq:next.seq }).await.map_err(|_| "state unavailable")?;
    Ok(())
}
fn checkpoint_path(root:&std::path::Path,account:&str,conversation:&str)->std::path::PathBuf {
    let digest=Sha256::digest(format!("{account}\0{conversation}").as_bytes());
    root.join(format!("incoming-receipt-{}",digest.iter().map(|b| format!("{b:02x}")).collect::<String>()))
}
pub fn delivery_checkpoint(owner:&crate::native::OwnershipGuard,account:&str,conversation:&str)->std::io::Result<Option<String>> {
    if !account.strip_prefix("telegram:").and_then(|v|v.parse::<i64>().ok()).is_some_and(|id|owner.matches(id)) { return Err(std::io::Error::other("owner mismatch")); }
    match std::fs::read_to_string(checkpoint_path(owner.directory(),account,conversation)) { Ok(value)=>Ok(Some(value)),Err(e) if e.kind()==std::io::ErrorKind::NotFound=>Ok(None),Err(e)=>Err(e) }
}
struct ValidatedDelivery { message_id:String }
fn write_checkpoint(binding:&Binding<'_>,delivery:&ValidatedDelivery)->std::io::Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    let root=binding.owner.directory();
    let target=checkpoint_path(root,&binding.account,&binding.conversation);
    let temp=target.with_extension("tmp");
    let mut file=std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).custom_flags(0x20000).open(&temp)?;
    let result=(|| { file.write_all(delivery.message_id.as_bytes())?; file.sync_all()?; std::fs::rename(&temp,&target)?; std::fs::File::open(root)?.sync_all() })();
    if result.is_err() { let _=std::fs::remove_file(&temp); }
    result
}

/// Adapt the owner's grammers update without creating a client or a second update stream.
pub fn owner_update(update: &grammers_client::update::Update) -> Option<&e::Update> {
    match update {
        grammers_client::update::Update::NewMessage(message) => Some(&message.raw),
        _ => None,
    }
}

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
    let mut payload = json!({"route_id":"telegram","account_id":account,"message":{
        "schema":"universal.inbox.message.v1","source":"telegram",
        "message_id":format!("{account}|{peer}:{}",message.id),"sender":peer,
        "peer_id":peer,"body":message.message,"direction":"incoming"}});
    crate::provider::add_reply_coordinates(&mut payload["message"], message);
    Some(payload)
}

fn post_loopback(binding:&Binding<'_>, payload: &Value) -> Result<ValidatedDelivery, &'static str> {
    let port: u16 = binding.port.parse().map_err(|_| "invalid port")?;
    let token = std::fs::read_to_string(&binding.token_file).map_err(|_| "token unavailable")?;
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
    if response.len()>=8192 { return Err("unconfirmed"); }
    let split=response.windows(4).position(|v| v==b"\r\n\r\n").ok_or("unconfirmed")?;
    let headers=&response[..split];
    if !headers.starts_with(b"HTTP/1.0 202 ") && !headers.starts_with(b"HTTP/1.1 202 ") { return Err("refused"); }
    let receipt:Value=serde_json::from_slice(&response[split+4..]).map_err(|_| "unconfirmed")?;
    if receipt["account_id"]!=payload["account_id"] || receipt["message_id"]!=payload["message"]["message_id"]
        || !receipt["accepted"].is_boolean() || receipt["conversation_id"].as_str()!=Some(binding.conversation.as_str())
        || receipt.get("draft")!=Some(&Value::Null) { return Err("unconfirmed"); }
    Ok(ValidatedDelivery { message_id:receipt["message_id"].as_str().ok_or("unconfirmed")?.to_owned() })
}
