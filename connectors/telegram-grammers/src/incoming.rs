//! Passive update projection. Account scope uses the standard grammers
//! `UpdatesReceiver` (gap catch-up, arbitrary batches) and delivers incoming
//! messages for the owner's account; the single-conversation binding
//! stays for the offline fixtures.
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

fn owned(owner:&crate::native::OwnershipGuard, account:&str) -> bool {
    account.strip_prefix("telegram:").and_then(|v| v.parse::<i64>().ok()).is_some_and(|id| owner.matches(id))
}

impl<'a> Binding<'a> {
    pub fn new(owner:&'a crate::native::OwnershipGuard, account: &str, peer: &str, conversation:&str, port: &str, token_file: &str) -> Result<Self, &'static str> {
        if account.is_empty() || peer.parse::<i64>().is_err() || conversation.is_empty() || port.parse::<u16>().is_err() || token_file.is_empty() {
            return Err("invalid binding");
        }
        if !owned(owner,account) { return Err("owner mismatch"); }
        Ok(Self { account: account.into(), peer: peer.into(), conversation:conversation.into(), port: port.into(), token_file: token_file.into(),owner })
    }
    /// Every incoming peer of the owner's account; the core names the conversation.
    pub fn account(owner:&'a crate::native::OwnershipGuard, account:&str, port:&str, token_file:&str) -> Result<Self, &'static str> {
        if account.is_empty() || port.parse::<u16>().is_err() || token_file.is_empty() { return Err("invalid binding"); }
        if !owned(owner,account) { return Err("owner mismatch"); }
        Ok(Self { account:account.into(), peer:String::new(), conversation:String::new(), port:port.into(), token_file:token_file.into(), owner })
    }
}

/// Process injected updates synchronously with no queue; shutdown is checked before every read.
pub fn consume<I, F>(binding: &Binding, updates: &mut I, mut stopped: F) -> Result<usize, &'static str>
where I: Iterator<Item = (String, e::Update)>, F: FnMut() -> bool {
    let mut count = 0;
    while !stopped() {
        let Some((account, update)) = updates.next() else { break };
        if account != binding.account { continue; }
        if let Some(payload) = map_update(&binding.account, Some(&binding.peer), &update) {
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
    let payload=map_update(&binding.account,Some(&binding.peer),&events[0].0).ok_or("scope forbidden")?;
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
        payloads.extend(events.iter().map(|(event,_)|map_update(&binding.account,Some(&binding.peer),event).ok_or("scope forbidden")).collect::<Result<Vec<_>,_>>()?);
        if is_complete { complete=true; break; }
    }
    if !complete { return Err("incomplete difference"); }
    let (later,users,chats)=boxes.process_updates(grammers_session::updates::UpdatesLike::Updates(batch)).map_err(|_| "incomplete")?;
    if later.len()!=1 || !users.is_empty() || !chats.is_empty() || !matches!(&later[0].0,e::Update::NewMessage(_)) { return Err("unsupported update"); }
    payloads.push(map_update(&binding.account,Some(&binding.peer),&later[0].0).ok_or("scope forbidden")?);
    deliver_recovered(&payloads, |payload| {
        let delivery=post_loopback(&binding,payload)?;
        write_checkpoint(&binding,&delivery).map_err(|_| "checkpoint unavailable")
    })?;
    let next=boxes.session_state();
    session.set_update_state(UpdateState::Primary { pts:next.pts,date:next.date,seq:next.seq }).await.map_err(|_| "state unavailable")?;
    Ok(())
}
// Passive ingestion owns identity and acknowledges an existing row. Confirm
// each delivery in order; an overlapping slice must not stop unrelated rows.
// This does not retry an uncertain outbound send or advance without a receipt.
fn deliver_recovered(
    payloads: &[Value],
    confirm: impl FnMut(&Value) -> Result<(), &'static str>,
) -> Result<(), &'static str> {
    payloads.iter().try_for_each(confirm)
}

fn checkpoint_path(root:&std::path::Path,account:&str,conversation:&str)->std::path::PathBuf {
    let digest=Sha256::digest(format!("{account}\0{conversation}").as_bytes());
    root.join(format!("incoming-receipt-{}",digest.iter().map(|b| format!("{b:02x}")).collect::<String>()))
}
pub fn delivery_checkpoint(owner:&crate::native::OwnershipGuard,account:&str,conversation:&str)->std::io::Result<Option<String>> {
    if !account.strip_prefix("telegram:").and_then(|v|v.parse::<i64>().ok()).is_some_and(|id|owner.matches(id)) { return Err(std::io::Error::other("owner mismatch")); }
    match std::fs::read_to_string(checkpoint_path(owner.directory(),account,conversation)) { Ok(value)=>Ok(Some(value)),Err(e) if e.kind()==std::io::ErrorKind::NotFound=>Ok(None),Err(e)=>Err(e) }
}
#[derive(Debug,PartialEq,Eq)]
struct ValidatedDelivery { message_id:String, conversation:String }
fn write_checkpoint(binding:&Binding<'_>,delivery:&ValidatedDelivery)->std::io::Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    let root=binding.owner.directory();
    let target=checkpoint_path(root,&binding.account,&delivery.conversation);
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

pub(crate) fn service_body(action: &e::MessageAction) -> String {
    match action {
        e::MessageAction::ChatEditTitle(action) => format!("Название чата изменено: {}", action.title),
        e::MessageAction::CustomAction(action) if !action.message.is_empty() => action.message.clone(),
        e::MessageAction::PinMessage => "Сообщение закреплено".into(),
        e::MessageAction::ChatAddUser(_) => "Участники добавлены".into(),
        e::MessageAction::ChatDeleteUser(_) => "Участник удалён".into(),
        action => {
            let kind = format!("{action:?}");
            let kind = kind.split(['(', '{']).next().unwrap_or("event");
            format!("Сервисное сообщение Telegram: {kind}")
        },
    }
}

pub(crate) fn message_attachment(media: &e::MessageMedia) -> Value {
    match media {
                e::MessageMedia::Photo(value) => {
                    let mut attachment = json!({"kind":"photo","content_type":"image/jpeg","filename":"photo.jpg"});
                    if let Some(e::Photo::Photo(photo)) = &value.photo {
                        if photo.id!=0 { attachment["provider_media_id"]=json!(format!("photo:{}",photo.id)); }
                        if let Some(size) = photo.sizes.iter().filter_map(|s| match s {
                            e::PhotoSize::Size(s) => Some(i64::from(s.size)),
                            e::PhotoSize::Progressive(s) => s.sizes.last().map(|size| i64::from(*size)),
                            _ => None,
                        }).max() { attachment["size"] = json!(size); }
                    }
                    attachment
                },
                e::MessageMedia::Document(value) => {
                    let mut attachment = json!({"kind":if value.voice {"voice"} else if value.video {"video"} else {"document"}});
                    if let Some(e::Document::Document(doc)) = &value.document {
                        if doc.id!=0 { attachment["provider_media_id"]=json!(format!("document:{}",doc.id)); }
                        attachment["content_type"] = json!(doc.mime_type);
                        attachment["size"] = json!(doc.size);
                        let name = doc.attributes.iter().find_map(|a| match a { e::DocumentAttribute::Filename(v) if !v.file_name.is_empty() => Some(v.file_name.as_str()), _ => None }).unwrap_or("telegram-file");
                        attachment["filename"] = json!(name);
                    }
                    attachment
                },
                e::MessageMedia::Empty => Value::Null,
                _ => json!({"kind":"telegram_media"}),
            }
}

/// `expected_peer` is the single-conversation binding; `None` accepts every peer of the account.
pub fn map_update(account: &str, expected_peer: Option<&str>, update: &e::Update) -> Option<Value> {
    let raw = match update {
        e::Update::NewMessage(v) => &v.message,
        e::Update::NewChannelMessage(v) => &v.message,
        _ => return None,
    };
    map_incoming_message(account,expected_peer,raw)
}

fn map_incoming_message(account:&str, expected_peer:Option<&str>, raw:&e::Message)->Option<Value>{
    let (id, out, peer_id, body, date) = match raw {
        e::Message::Message(message) => (message.id, message.out, &message.peer_id, message.message.clone(), message.date),
        e::Message::Service(message) => {
            let body = service_body(&message.action);
            (message.id, message.out, &message.peer_id, body, message.date)
        },
        _ => return None,
    };
    if out || id <= 0 || account.is_empty() { return None; }
    let peer = match peer_id {
        e::Peer::User(v) => PeerId::user(v.user_id),
        e::Peer::Chat(v) => PeerId::chat(v.chat_id),
        e::Peer::Channel(v) => PeerId::channel(v.channel_id),
    }?.bot_api_dialog_id()?.to_string();
    if expected_peer.is_some_and(|expected| expected != peer) { return None; }
    let mut payload = json!({"route_id":"telegram","account_id":account,"message":{
        "schema":"universal.inbox.message.v1","source":"telegram",
        "message_id":format!("{account}|{peer}:{id}"),"sender":peer,
        "peer_id":peer,"body":body,"direction":"incoming"}});
    if date > 0 { payload["message"]["received_at"] = json!(date); }
    if let e::Message::Message(message) = raw {
        crate::provider::add_reply_coordinates(&mut payload["message"], message);
        if let Some(media) = &message.media {
            let attachment = message_attachment(media);
            if !attachment.is_null() { payload["message"]["attachments"] = json!([attachment]); }
        }
    }
    if payload["message"]["body"] == "" && payload["message"]["attachments"].is_null() { return None; }
    Some(payload)
}

/// Only the standard account-wide gap-free receiver consumes edits. The
/// ordered/scoped new-message and recovery checkpoint contract is unchanged.
fn map_account_edit(account:&str,update:&e::Update)->Result<Option<Value>,&'static str>{
    let raw=match update {
        e::Update::EditMessage(v)=>&v.message,
        e::Update::EditChannelMessage(v)=>&v.message,
        _=>return Ok(None),
    };
    let message=match raw {
        e::Message::Message(message)=>message,
        e::Message::Service(message) if message.out=>return Ok(None),
        _=>return Err("unsupported incoming edit"),
    };
    if message.out{return Ok(None);}
    // Preserve the actual original and provider edit times. No arrival-time
    // surrogate can prove an edit's version against the retained receiver.
    let edited=message.edit_date.filter(|v|message.date>0 && *v>=message.date).ok_or("edit version unavailable")?;
    let mut payload=map_incoming_message(account,None,raw).ok_or("unsupported incoming edit")?;
    payload["message"]["edited_at"]=json!(edited);
    Ok(Some(payload))
}

/// The global provider update carries its own actual PTS. Channel outbox
/// updates have no PTS and cannot manufacture this control cursor.
fn map_account_outbox_read(account:&str,update:&e::Update)->Result<Option<Value>,&'static str>{
    let e::Update::ReadHistoryOutbox(value)=update else{return Ok(None);};
    if account.is_empty() || value.pts<=0 || value.max_id<0{return Err("outbox read scope unavailable");}
    let peer=match &value.peer {
        e::Peer::User(v)=>PeerId::user(v.user_id),
        e::Peer::Chat(v)=>PeerId::chat(v.chat_id),
        e::Peer::Channel(v)=>PeerId::channel(v.channel_id),
    }.and_then(|peer|peer.bot_api_dialog_id()).ok_or("outbox read scope unavailable")?.to_string();
    Ok(Some(json!({"route_id":"telegram","account_id":account,"event":{"event_type":"message_read","cursor":value.pts.to_string(),"inbox":false,"peer_id":peer,"max_id":value.max_id}})))
}

#[derive(Debug,PartialEq,Eq)]
pub(crate) enum Posted { Delivered(ValidatedDelivery), ObservedOutboxRead{account:String,cursor:String}, Unscoped }

/// `scoped` is the bound conversation; account scope lets the core name it.
fn interpret(status:u16, body:&[u8], payload:&Value, scoped:Option<&str>) -> Result<Posted, &'static str> {
    if status!=202 { return Err("refused"); }
    let receipt:Value=serde_json::from_slice(body).map_err(|_| "unconfirmed")?;
    if let Some(event)=payload.get("event") {
        let account=payload["account_id"].as_str().ok_or("unconfirmed")?;
        let cursor=event["cursor"].as_str().ok_or("unconfirmed")?;
        if scoped.is_some() || event["event_type"]!="message_read" || event["inbox"]!=false
            || receipt.as_object().map_or(true,|value|value.len()!=2)
            || receipt["account_id"]!=account || receipt["cursor"]!=cursor {
            return Err("unconfirmed");
        }
        return Ok(Posted::ObservedOutboxRead{account:account.into(),cursor:cursor.into()});
    }
    if receipt["account_id"]!=payload["account_id"] || receipt["message_id"]!=payload["message"]["message_id"]
        || !receipt["accepted"].is_boolean() || receipt.get("draft")!=Some(&Value::Null) { return Err("unconfirmed"); }
    if scoped.is_some_and(|expected| receipt["conversation_id"].as_str()!=Some(expected)) { return Err("unconfirmed"); }
    let conversation=receipt["conversation_id"].as_str().filter(|value| !value.is_empty()).ok_or("unconfirmed")?;
    Ok(Posted::Delivered(ValidatedDelivery { message_id:receipt["message_id"].as_str().ok_or("unconfirmed")?.to_owned(), conversation:conversation.to_owned() }))
}

fn split_response(response:&[u8]) -> Result<(u16,&[u8]), &'static str> {
    if response.len()>=8192 { return Err("unconfirmed"); }
    let split=response.windows(4).position(|v| v==b"\r\n\r\n").ok_or("unconfirmed")?;
    let line=response[..split].split(|b| *b==b'\n').next().unwrap_or_default();
    let text=std::str::from_utf8(line).map_err(|_| "unconfirmed")?.trim_end_matches('\r');
    let mut parts=text.split(' ');
    if !matches!(parts.next(),Some("HTTP/1.0"|"HTTP/1.1")) { return Err("unconfirmed"); }
    let status=parts.next().and_then(|value| value.parse::<u16>().ok()).ok_or("unconfirmed")?;
    Ok((status,&response[split+4..]))
}

pub(crate) fn post(binding:&Binding<'_>, payload: &Value, scoped:Option<&str>) -> Result<Posted, &'static str> {
    let port: u16 = binding.port.parse().map_err(|_| "invalid port")?;
    let token = std::fs::read_to_string(&binding.token_file).map_err(|_| "token unavailable")?;
    let token = token.trim();
    if token.is_empty() || token.chars().any(char::is_whitespace) { return Err("invalid token"); }
    let body = serde_json::to_vec(payload).map_err(|_| "invalid payload")?;
    if body.len() > 1_048_576 { return Err("payload too large"); }
    let target=SocketAddrV4::new(Ipv4Addr::LOCALHOST,port);
    let mut stream = TcpStream::connect_timeout(&target.into(), Duration::from_secs(3)).map_err(|_| "unavailable")?;
    stream.set_read_timeout(Some(Duration::from_secs(3))).map_err(|_| "unavailable")?;
    write!(stream, "POST /v1/messages HTTP/1.1\r\nHost: {target}\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).map_err(|_| "unknown")?;
    stream.write_all(&body).map_err(|_| "unknown")?;
    let mut response = Vec::new();
    stream.take(8192).read_to_end(&mut response).map_err(|_| "unknown")?;
    let (status, body) = split_response(&response)?;
    interpret(status, body, payload, scoped)
}

fn post_loopback(binding:&Binding<'_>, payload: &Value) -> Result<ValidatedDelivery, &'static str> {
    match post(binding, payload, Some(&binding.conversation))? {
        Posted::Delivered(delivery) => Ok(delivery),
        Posted::Unscoped | Posted::ObservedOutboxRead{..} => Err("refused"),
    }
}

/// Only whitelisted fields from a full provider User in this actual batch.
/// Never an access hash, cached partial user, or independent contact event.
pub(crate) struct ObservedPeerProfile {
    peer:String,
    username:String,
    first_name:String,
    last_name:String,
    phone:String,
    sender_name:String,
}
impl ObservedPeerProfile {
    fn envelope(&self)->Value{
        json!({"username":self.username,"first_name":self.first_name,"last_name":self.last_name,"phone":self.phone})
    }
}
fn observe_batch_profiles(users:&[e::User])->std::collections::HashMap<String,ObservedPeerProfile>{
    let mut result=std::collections::HashMap::new();
    let mut seen=std::collections::HashSet::new();
    let bounded=|value:Option<&str>|value.unwrap_or("").chars().take(256).collect::<String>();
    for value in users {
        let id=match value {e::User::User(user)=>user.id,e::User::Empty(user)=>user.id};
        if id<=0 {continue;}
        let peer=id.to_string();
        if !seen.insert(peer.clone()) {result.remove(&peer);continue;}
        let e::User::User(user)=value else{continue;};
        if user.min || user.deleted {continue;}
        let username=bounded(user.username.as_deref());
        let first_name=bounded(user.first_name.as_deref());
        let last_name=bounded(user.last_name.as_deref());
        let phone=bounded(user.phone.as_deref());
        if [&username,&first_name,&last_name,&phone].iter().all(|v|v.is_empty()){continue;}
        let name=format!("{first_name} {last_name}").trim().to_owned();
        let sender_name=if name.is_empty(){username.clone()}else{name};
        result.insert(peer.clone(),ObservedPeerProfile{peer,username,first_name,last_name,phone,sender_name});
    }
    result
}

/// One gap-free batch from the standard grammers receiver.
pub(crate) trait Batches {
    async fn next(&mut self) -> Option<Result<Vec<e::Update>, &'static str>>;
    async fn persist(&self) -> Result<(), &'static str>;
    fn label(&self, _peer: &str) -> Option<&str> { None }
    fn profile(&self, _peer:&str)->Option<&ObservedPeerProfile>{None}
}
pub(crate) struct AccountUpdates {
    pub receiver: grammers_mtsender::UpdatesReceiver,
    pub labels: std::collections::HashMap<String, String>,
    pub profiles:std::collections::HashMap<String,ObservedPeerProfile>,
    pub session: std::sync::Arc<grammers_session::storages::ErasedSession>,
    pub client: grammers_client::Client,
}
impl Batches for AccountUpdates {
    async fn next(&mut self) -> Option<Result<Vec<e::Update>, &'static str>> {
        match self.receiver.next().await {
            Ok((updates, users, chats)) => {
                // Start from this batch only, not the existing label or peer cache.
                self.profiles=observe_batch_profiles(&users);
                use grammers_session::{Session, types::PeerInfo};
                let peers = users.iter().map(PeerInfo::from).chain(chats.iter().filter_map(|chat| match chat {
                    e::Chat::Chat(_) | e::Chat::Channel(_) | e::Chat::Forbidden(_) | e::Chat::ChannelForbidden(_) => Some(PeerInfo::from(chat)),
                    _ => None,
                })).filter(|peer| peer.auth().is_some()).collect();
                if self.session.cache_peers(peers).await.is_err() { eprintln!("telegram peer cache unavailable"); }
                for user in users {
                    if let e::User::User(user) = user {
                        let name = [user.first_name.as_deref().unwrap_or(""), user.last_name.as_deref().unwrap_or("")].join(" ").trim().to_owned();
                        let name = if name.is_empty() { user.username.unwrap_or_default() } else { name };
                        if !name.is_empty() { self.labels.insert(user.id.to_string(), name); }
                    }
                }
                for chat in chats {
                    let (id, name) = match chat {
                        e::Chat::Chat(c) => (PeerId::chat(c.id), c.title),
                        e::Chat::Channel(c) => (PeerId::channel(c.id), c.title),
                        _ => continue,
                    };
                    if let Some(id) = id.and_then(|id| id.bot_api_dialog_id()) {
                        if !name.is_empty() { self.labels.insert(id.to_string(), name); }
                    }
                }
                for (update, _) in &updates {
                    let message = match update { e::Update::NewMessage(v) => &v.message, e::Update::NewChannelMessage(v) => &v.message, _ => continue };
                    let peer = match message { e::Message::Message(m) => &m.peer_id, e::Message::Service(m) => &m.peer_id, _ => continue };
                    let id = match peer { e::Peer::User(v) => PeerId::user(v.user_id), e::Peer::Chat(v) => PeerId::chat(v.chat_id), e::Peer::Channel(v) => PeerId::channel(v.channel_id) };
                    let Some(id) = id else { continue };
                    let Some(key) = id.bot_api_dialog_id().map(|value| value.to_string()) else { continue };
                    if self.labels.contains_key(&key) { continue; }
                    if let Ok(Some(info)) = self.session.peer(id).await {
                        if let Some(auth) = info.auth() {
                            if let Ok(Ok(peer)) = tokio::time::timeout(Duration::from_secs(2), self.client.resolve_peer(grammers_session::types::PeerRef { id, auth })).await {
                                if let Some(name) = peer.name().filter(|name| !name.is_empty()) { self.labels.insert(key, name.into()); }
                            }
                        }
                    }
                }
                Some(Ok(updates.into_iter().map(|(update, _)| update).collect()))
            },
            Err(grammers_mtsender::InvocationError::Dropped(_)) => None,
            Err(_) => Some(Err("update stream failed")),
        }
    }
    async fn persist(&self) -> Result<(), &'static str> {
        self.receiver.sync_update_state().await.map_err(|_| "state unavailable")
    }
    fn label(&self, peer: &str) -> Option<&str> { self.labels.get(peer).map(String::as_str) }
    fn profile(&self,peer:&str)->Option<&ObservedPeerProfile>{self.profiles.get(peer)}
}

/// Production retry: one second per attempt for ten minutes (a core or Telegram hiccup must not
/// flap the owner into the supervisor's restart limit), then a restart re-fetches from the saved state.
pub(crate) fn retry_policy(attempt: u32) -> Duration {
    if attempt < 600 { Duration::from_secs(1) } else { Duration::ZERO }
}

/// Account scope: every incoming text message is delivered, then the batch state is
/// persisted. A failed delivery returns before `persist`, so the restart re-fetches it.
pub(crate) async fn receive_account<S:Batches>(binding:&Binding<'_>, stream:&mut S, mut deliver: impl FnMut(&Value)->Result<Posted,&'static str>, retry: impl Fn(u32)->Duration) -> Result<(), &'static str> {
    let mut failures = 0u32;
    while let Some(batch) = stream.next().await {
        let batch = match batch {
            Ok(batch) => batch,
            Err(error) => {
                failures += 1;
                let wait = retry(failures);
                if wait.is_zero() { return Err(error); }
                tokio::time::sleep(wait).await;
                continue;
            }
        };
        crate::scheduled_receipts::record_batch(binding.owner,&binding.account,&batch)?;
        for update in batch {
            let (mut payload,is_edit,is_outbox_read)=if let Some(payload)=map_update(&binding.account,None,&update) {
                (payload,false,false)
            } else if let Some(payload)=map_account_edit(&binding.account,&update)? {
                (payload,true,false)
            } else if let Some(payload)=map_account_outbox_read(&binding.account,&update)? {
                (payload,false,true)
            } else {continue;};
            if let Some(peer)=payload["message"]["peer_id"].as_str().map(str::to_owned) {
                if let Some(label)=stream.label(&peer){payload["message"]["sender"]=json!(label);}
                if let Some(profile)=stream.profile(&peer) {
                    if profile.peer!=peer{return Err("profile scope unavailable");}
                    payload["message"]["peer_profile"]=profile.envelope();
                    if !profile.sender_name.is_empty(){payload["message"]["sender_name"]=json!(profile.sender_name);}
                }
            }
            let mut attempts = 0u32;
            let posted = loop {
                match deliver(&payload) {
                    Ok(posted) => break posted,
                    Err(error) => {
                        attempts += 1;
                        let wait = retry(attempts);
                        if wait.is_zero() { return Err(error); }
                        tokio::time::sleep(wait).await;
                    }
                }
            };
            match posted {
                Posted::ObservedOutboxRead{account,cursor} if is_outbox_read && account==binding.account && payload["event"]["cursor"]==cursor=>{},
                Posted::Delivered(delivery) if !is_outbox_read=>{
                    // A receipt for an edit of an older native ID is not a new
                    // message delivery checkpoint. A read observation also
                    // never writes this message-only checkpoint.
                    if !is_edit {write_checkpoint(binding,&delivery).map_err(|_|"checkpoint unavailable")?;}
                }
                Posted::Unscoped if !is_edit && !is_outbox_read=>{},
                _ if is_edit=>return Err("unconfirmed edit"),
                _=>return Err("unconfirmed outbox read"),
            }
        }
        stream.persist().await?;
        failures = 0;
    }
    Ok(())
}

#[cfg(test)]
mod account_tests {
    use super::*;
    use grammers_tl_types::{types as t, Deserializable, Serializable};
    use std::cell::RefCell;
    use std::collections::VecDeque;
    use std::rc::Rc;

    fn text_update(id: i32, peer: e::Peer, pts: i32) -> e::Update {
        let mut bytes = Vec::new();
        0x7600b9d3u32.serialize(&mut bytes);
        0i32.serialize(&mut bytes);
        0i32.serialize(&mut bytes);
        id.serialize(&mut bytes);
        peer.serialize(&mut bytes);
        0i32.serialize(&mut bytes);
        "Synthetic message".to_string().serialize(&mut bytes);
        e::Update::NewMessage(t::UpdateNewMessage { message: e::Message::from_bytes(&bytes).unwrap(), pts, pts_count: 1 })
    }
    fn user(id: i64) -> e::Peer { e::Peer::User(t::PeerUser { user_id: id }) }
    fn channel(id: i64) -> e::Peer { e::Peer::Channel(t::PeerChannel { channel_id: id }) }

    #[test]
    fn incoming_media_and_service_are_not_discarded() {
        let mut update = text_update(10, user(1), 11);
        let e::Update::NewMessage(ref mut item) = update else { panic!() };
        let e::Message::Message(ref mut message) = item.message else { panic!() };
        message.media = Some(e::MessageMedia::Photo(t::MessageMediaPhoto {
            spoiler:false, live_photo:false, photo:None, ttl_seconds:None, video:None,
        }));
        message.message.clear();
        let payload = map_update("telegram:123", None, &update).expect("photo update");
        assert_eq!(payload["message"]["attachments"][0]["kind"], "photo");
        let service = e::Message::Service(t::MessageService {
            out:false, mentioned:false, media_unread:false, reactions_are_possible:false,
            silent:false, post:false, legacy:false, id:11, from_id:Some(user(1)),
            peer_id:user(1), saved_peer_id:None, reply_to:None, date:100,
            action:e::MessageAction::ChatEditTitle(t::MessageActionChatEditTitle { title:"New title".into() }),
            reactions:None, ttl_period:None,
        });
        let update = e::Update::NewMessage(t::UpdateNewMessage {message:service,pts:12,pts_count:1});
        let payload = map_update("telegram:123", None, &update).expect("service update");
        assert!(payload["message"]["body"].as_str().unwrap().contains("New title"));
    }

    struct Scripted { batches: VecDeque<Result<Vec<e::Update>, &'static str>>, log: Rc<RefCell<Vec<String>>> }
    impl Batches for Scripted {
        async fn next(&mut self) -> Option<Result<Vec<e::Update>, &'static str>> { self.batches.pop_front() }
        async fn persist(&self) -> Result<(), &'static str> { self.log.borrow_mut().push("persist".into()); Ok(()) }
        fn label(&self, peer: &str) -> Option<&str> { (peer == "9").then_some("Synthetic chat") }
    }

    #[test]
    fn account_scope_maps_every_incoming_text_peer_of_the_batch() {
        let account = "telegram:123";
        let ids = [text_update(5, user(1), 11), text_update(6, channel(42), 11), text_update(7, user(9), 12)]
            .iter().map(|update| map_update(account, None, update).map(|payload| payload["message"]["message_id"].as_str().unwrap().to_owned()).unwrap_or_default())
            .collect::<Vec<_>>();
        assert_eq!(ids, ["telegram:123|1:5", "telegram:123|-1000000000042:6", "telegram:123|9:7"]);
        assert_eq!(map_update(account, Some("9"), &text_update(7, user(9), 12)).unwrap()["message"]["body"], "Synthetic message");
    }

    #[test]
    fn recovered_overlap_is_confirmed_by_the_sink_before_the_next_message() {
        let repeated = text_update(5, user(1), 11);
        let later = text_update(7, user(1), 13);
        let payloads = [&repeated, &repeated, &later]
            .map(|update| map_update("telegram:123", Some("1"), update).unwrap());
        for (refuse, expected) in [(false, Ok(())), (true, Err("unconfirmed"))] {
            let mut observed = Vec::new();
            let result = deliver_recovered(&payloads, |payload| {
                let id = payload["message"]["message_id"].as_str().unwrap();
                observed.push(id.to_owned());
                if refuse && observed.len() == 2 { return Err("unconfirmed"); }
                // The UserIO sink returns accepted:false for the same durable row.
                let receipt = json!({"account_id":"telegram:123","message_id":id,"conversation_id":"room",
                    "draft":null,"accepted":observed.len()!=2});
                interpret(202, receipt.to_string().as_bytes(), payload, Some("room")).map(|_| ())
            });
            assert_eq!(result, expected);
            let ids = ["telegram:123|1:5", "telegram:123|1:5", "telegram:123|1:7"];
            assert_eq!(observed, &ids[..if refuse { 2 } else { 3 }]);
        }
    }

    #[test]
    fn receipt_interpretation_is_bound_to_the_sent_message() {
        let payload = json!({"account_id":"telegram:123","message":{"message_id":"telegram:123|1:5"}});
        let receipt = |conversation: &str| json!({"account_id":"telegram:123","message_id":"telegram:123|1:5","accepted":true,"conversation_id":conversation,"draft":null}).to_string().into_bytes();
        assert_eq!(interpret(202, &receipt("room"), &payload, Some("room")), Ok(Posted::Delivered(ValidatedDelivery { message_id:"telegram:123|1:5".into(), conversation:"room".into() })));
        assert_eq!(interpret(202, &receipt("other"), &payload, Some("room")), Err("unconfirmed"));
        assert_eq!(interpret(202, &receipt("any"), &payload, None), Ok(Posted::Delivered(ValidatedDelivery { message_id:"telegram:123|1:5".into(), conversation:"any".into() })));
        assert_eq!(interpret(403, b"{\"error\":\"inbound_scope_denied\"}", &payload, None), Err("refused"));
        assert_eq!(interpret(403, b"{\"error\":\"inbound_scope_denied\"}", &payload, Some("room")), Err("refused"));
        assert_eq!(interpret(500, b"", &payload, None), Err("refused"));
        assert_eq!(interpret(202, b"{", &payload, None), Err("unconfirmed"));
        assert_eq!(split_response(b"HTTP/1.1 202 OK\r\nContent-Type: application/json\r\n\r\n{}").unwrap(), (202, &b"{}"[..]));
        assert_eq!(split_response(&vec![b'x'; 9000]), Err("unconfirmed"));
    }

    fn owner() -> (tempfile::TempDir, Box<crate::native::OwnershipGuard>) {
        let dir = tempfile::tempdir().unwrap();
        let guard = Box::new(crate::native::OwnershipGuard::live(dir.path(), "telegram:123", &[42; 256]).unwrap());
        (dir, guard)
    }

    #[test]
    fn actual_producer_post_matches_strict_loopback_receiver_wire_and_receipt() {
        use std::{io::{BufRead,BufReader},net::TcpListener};
        let (dir,guard)=owner();
        let token=dir.path().join("fictional-token");
        std::fs::write(&token,"synthetic-inbound-token").unwrap();
        let listener=TcpListener::bind((Ipv4Addr::LOCALHOST,0)).unwrap();
        let target=listener.local_addr().unwrap();
        let binding=Binding::account(&guard,"telegram:123",&target.port().to_string(),token.to_str().unwrap()).unwrap();
        let mut update=text_update(5,user(1),11);
        let e::Update::NewMessage(ref mut item)=update else {panic!()};
        let e::Message::Message(ref mut message)=item.message else {panic!()};
        message.media=Some(e::MessageMedia::Photo(t::MessageMediaPhoto{spoiler:false,live_photo:false,photo:None,ttl_seconds:None,video:None}));
        message.message.clear();
        let payload=map_update("telegram:123",None,&update).unwrap();
        let expected=payload.clone();
        let receiver=std::thread::spawn(move || {
            let (mut socket,_)=listener.accept().unwrap();
            socket.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
            let mut reader=BufReader::new(&mut socket);
            let mut line=String::new();
            reader.read_line(&mut line).unwrap();
            assert_eq!(line,"POST /v1/messages HTTP/1.1\r\n");
            let mut headers=std::collections::BTreeMap::new();
            loop {
                line.clear();reader.read_line(&mut line).unwrap();
                if line=="\r\n"{break;}
                let (name,value)=line.trim_end().split_once(": ").unwrap();
                assert!(headers.insert(name.to_owned(),value.to_owned()).is_none());
            }
            assert_eq!(headers["Host"],target.to_string());
            assert_eq!(headers["Authorization"],"Bearer synthetic-inbound-token");
            let mut body=vec![0u8;headers["Content-Length"].parse::<usize>().unwrap()];
            reader.read_exact(&mut body).unwrap();
            assert_eq!(serde_json::from_slice::<Value>(&body).unwrap(),expected);
            drop(reader);
            let reply=json!({"account_id":"telegram:123","message_id":"telegram:123|1:5","conversation_id":"fictional-room","accepted":true,"draft":null}).to_string();
            write!(socket,"HTTP/1.1 202 Accepted\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",reply.len(),reply).unwrap();
        });
        assert!(matches!(post(&binding,&payload,None).unwrap(),Posted::Delivered(_)));
        receiver.join().unwrap();
    }
    fn edit_update(id:i32,peer:e::Peer,pts:i32,date:i32,edited:i32)->e::Update {
        let e::Update::NewMessage(mut new)=text_update(id,peer,pts) else {panic!()};
        let e::Message::Message(ref mut message)=new.message else {panic!()};
        message.date=date;message.edit_date=Some(edited);message.message="Edited synthetic".into();
        e::Update::EditMessage(t::UpdateEditMessage{message:new.message,pts,pts_count:1})
    }

    #[tokio::test(flavor="current_thread")]
    async fn account_edit_receipt_precedes_persist_without_regressing_delivery_checkpoint() {
        let (_dir,guard)=owner();
        let binding=Binding::account(&guard,"telegram:123","18093","unused").unwrap();
        let log=Rc::new(RefCell::new(Vec::new()));
        let mut stream=Scripted{log:log.clone(),batches:VecDeque::from(vec![
            Ok(vec![text_update(9,user(1),11)]),
            Ok(vec![edit_update(5,user(1),12,100,150)]),
            Ok(vec![edit_update(5,user(1),13,100,150)]),
        ])};
        let delivery=|payload:&Value| {
            let id=payload["message"]["message_id"].as_str().unwrap();
            if id.ends_with(":5"){
                assert_eq!(payload["message"]["received_at"],100);
                assert_eq!(payload["message"]["edited_at"],150);
                assert_eq!(payload["message"]["body"],"Edited synthetic");
            }
            log.borrow_mut().push(id.into());
            Ok(Posted::Delivered(ValidatedDelivery{message_id:id.into(),conversation:"room".into()}))
        };
        assert_eq!(receive_account(&binding,&mut stream,delivery,|_|Duration::ZERO).await,Ok(()));
        assert_eq!(*log.borrow(),["telegram:123|1:9","persist","telegram:123|1:5","persist","telegram:123|1:5","persist"]);
        assert_eq!(delivery_checkpoint(binding.owner,"telegram:123","room").unwrap().as_deref(),Some("telegram:123|1:9"));
        let failed=Rc::new(RefCell::new(Vec::new()));
        let mut stream=Scripted{log:failed.clone(),batches:VecDeque::from(vec![Ok(vec![edit_update(5,user(1),14,100,151)])])};
        assert_eq!(receive_account(&binding,&mut stream,|_|{failed.borrow_mut().push("edit attempted".into());Err("refused")},|_|Duration::ZERO).await,Err("refused"));
        assert_eq!(*failed.borrow(),["edit attempted"]);
        assert_eq!(delivery_checkpoint(binding.owner,"telegram:123","room").unwrap().as_deref(),Some("telegram:123|1:9"));
        assert!(map_update("telegram:123",Some("1"),&edit_update(5,user(1),15,100,152)).is_none());
        let e::Update::EditMessage(channel_edit)=edit_update(6,channel(42),16,100,153) else {panic!()};
        let channel_edit=e::Update::EditChannelMessage(t::UpdateEditChannelMessage{message:channel_edit.message,pts:channel_edit.pts,pts_count:channel_edit.pts_count});
        let mapped=map_account_edit("telegram:123",&channel_edit).unwrap().unwrap();
        assert_eq!(mapped["message"]["message_id"],"telegram:123|-1000000000042:6");
        assert_eq!(mapped["message"]["edited_at"],153);
        let invalid=Rc::new(RefCell::new(Vec::new()));
        let mut stream=Scripted{log:invalid.clone(),batches:VecDeque::from(vec![Ok(vec![edit_update(5,user(1),17,100,99)])])};
        assert_eq!(receive_account(&binding,&mut stream,|_|panic!("invalid edit must not post"),|_|Duration::ZERO).await,Err("edit version unavailable"));
        assert!(invalid.borrow().is_empty());
        let mut stream=Scripted{log:invalid.clone(),batches:VecDeque::from(vec![Ok(vec![edit_update(5,user(1),18,100,154)])])};
        assert_eq!(receive_account(&binding,&mut stream,|_|Ok(Posted::Unscoped),|_|Duration::ZERO).await,Err("unconfirmed edit"));
        assert!(invalid.borrow().is_empty());
    }
    #[tokio::test(flavor="current_thread")]
    async fn account_outbox_read_uses_global_pts_and_exact_control_receipt_before_persist(){
        let (_dir,guard)=owner();
        let binding=Binding::account(&guard,"telegram:123","18093","unused").unwrap();
        let read=||e::Update::ReadHistoryOutbox(t::UpdateReadHistoryOutbox{peer:user(1),max_id:8,pts:12,pts_count:1});
        let log=Rc::new(RefCell::new(Vec::new()));
        let mut stream=Scripted{log:log.clone(),batches:VecDeque::from(vec![Ok(vec![text_update(9,user(1),11)]),Ok(vec![read()]),Ok(vec![read()])])};
        let delivery=|payload:&Value|{
            if payload["event"]["event_type"]=="message_read"{
                assert_eq!(payload["event"],json!({"event_type":"message_read","cursor":"12","inbox":false,"peer_id":"1","max_id":8}));
                log.borrow_mut().push("read".into());
                interpret(202,br#"{"account_id":"telegram:123","cursor":"12"}"#,payload,None)
            }else{
                log.borrow_mut().push("message".into());
                Ok(Posted::Delivered(ValidatedDelivery{message_id:"telegram:123|1:9".into(),conversation:"room".into()}))
            }
        };
        assert_eq!(receive_account(&binding,&mut stream,delivery,|_|Duration::ZERO).await,Ok(()));
        assert_eq!(*log.borrow(),["message","persist","read","persist","read","persist"]);
        assert_eq!(delivery_checkpoint(binding.owner,"telegram:123","room").unwrap().as_deref(),Some("telegram:123|1:9"));
        let failed=Rc::new(RefCell::new(Vec::new()));
        let mut stream=Scripted{log:failed.clone(),batches:VecDeque::from(vec![Ok(vec![read()])])};
        assert_eq!(receive_account(&binding,&mut stream,|payload|interpret(202,br#"{"account_id":"telegram:foreign","cursor":"12"}"#,payload,None),|_|Duration::ZERO).await,Err("unconfirmed"));
        assert!(failed.borrow().is_empty());
        let mut stream=Scripted{log:failed.clone(),batches:VecDeque::from(vec![Ok(vec![read()])])};
        assert_eq!(receive_account(&binding,&mut stream,|payload|interpret(202,br#"{"account_id":"telegram:123","cursor":"11"}"#,payload,None),|_|Duration::ZERO).await,Err("unconfirmed"));
        assert!(failed.borrow().is_empty());
        assert!(map_update("telegram:123",Some("1"),&read()).is_none());
        let channel=e::Update::ReadChannelOutbox(t::UpdateReadChannelOutbox{channel_id:42,max_id:8});
        assert!(map_account_outbox_read("telegram:123",&channel).unwrap().is_none());
    }
    fn provider_user(id:i64,extra_flags:i32)->e::User {
        let mut bytes=Vec::new();
        0xb1b8cc83u32.serialize(&mut bytes);
        ((1i32<<1)|(1i32<<2)|(1i32<<3)|(1i32<<4)|extra_flags).serialize(&mut bytes);
        0i32.serialize(&mut bytes);
        id.serialize(&mut bytes);
        for value in ["Fictional","Writer","fixture_handle",""]{value.to_string().serialize(&mut bytes);}
        e::User::from_bytes(&bytes).unwrap()
    }
    #[tokio::test(flavor="current_thread")]
    async fn actual_batch_full_user_profile_attaches_only_to_matching_direct_peer(){
        let profiles=observe_batch_profiles(&[provider_user(1,0),provider_user(2,1<<20),provider_user(3,1<<13),provider_user(4,0),provider_user(4,0)]);
        assert_eq!(profiles.len(),1);
        assert!(observe_batch_profiles(&[]).is_empty());
        struct ProfileScript{base:Scripted,profiles:std::collections::HashMap<String,ObservedPeerProfile>}
        impl Batches for ProfileScript {
            async fn next(&mut self)->Option<Result<Vec<e::Update>,&'static str>>{self.base.next().await}
            async fn persist(&self)->Result<(),&'static str>{self.base.persist().await}
            fn label(&self,peer:&str)->Option<&str>{self.profiles.get(peer).map(|p|p.sender_name.as_str())}
            fn profile(&self,peer:&str)->Option<&ObservedPeerProfile>{self.profiles.get(peer)}
        }
        let (_dir,guard)=owner();
        let binding=Binding::account(&guard,"telegram:123","18093","unused").unwrap();
        let log=Rc::new(RefCell::new(Vec::new()));
        let mut stream=ProfileScript{base:Scripted{log:log.clone(),batches:VecDeque::from(vec![Ok(vec![text_update(5,user(1),11),text_update(6,user(2),12)])])},profiles};
        let delivery=|payload:&Value|{
            let peer=payload["message"]["peer_id"].as_str().unwrap();
            if peer=="1"{
                assert_eq!(payload["message"]["sender_name"],"Fictional Writer");
                assert_eq!(payload["message"]["peer_profile"],json!({"username":"fixture_handle","first_name":"Fictional","last_name":"Writer","phone":""}));
            }else{
                assert!(payload["message"].get("peer_profile").is_none());
                assert!(payload["message"].get("sender_name").is_none());
            }
            log.borrow_mut().push(peer.into());
            let receipt=json!({"account_id":"telegram:123","message_id":payload["message"]["message_id"],"conversation_id":format!("room-{peer}"),"accepted":true,"draft":null}).to_string();
            interpret(202,receipt.as_bytes(),payload,None)
        };
        assert_eq!(receive_account(&binding,&mut stream,delivery,|_|Duration::ZERO).await,Ok(()));
        assert_eq!(*log.borrow(),["1","2","persist"]);
    }
    #[tokio::test(flavor = "current_thread")]
    async fn whole_batch_is_delivered_before_state_is_persisted() {
        let (dir, binding) = owner();
        let binding = Binding::account(&binding, "telegram:123", "18093", "unused").unwrap();
        let log = Rc::new(RefCell::new(Vec::new()));
        let mut stream = Scripted { batches: VecDeque::from(vec![
            Ok(vec![text_update(5, user(1), 11), text_update(6, channel(42), 11)]),
            Ok(vec![text_update(7, user(9), 12)])]), log: log.clone() };
        let deliver = |payload: &Value| {
            let id = payload["message"]["message_id"].as_str().unwrap().to_owned();
            log.borrow_mut().push(id.clone());
            if id.ends_with("|9:7") { Ok(Posted::Unscoped) } else { Ok(Posted::Delivered(ValidatedDelivery { message_id: id.clone(), conversation: format!("room-{id}") })) }
        };
        assert_eq!(receive_account(&binding, &mut stream, deliver, |_| Duration::ZERO).await, Ok(()));
        assert_eq!(*log.borrow(), ["telegram:123|1:5", "telegram:123|-1000000000042:6", "persist", "telegram:123|9:7", "persist"]);
        assert_eq!(delivery_checkpoint(binding.owner, "telegram:123", "room-telegram:123|1:5").unwrap(), Some("telegram:123|1:5".into()));
        assert!(checkpoint_path(dir.path(), "telegram:123", "room-telegram:123|9:7").exists() == false);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn uses_chat_name_from_updates_when_available() {
        let (_dir, guard) = owner();
        let binding = Binding::account(&guard, "telegram:123", "18093", "unused").unwrap();
        let mut stream = Scripted { batches: VecDeque::from(vec![Ok(vec![text_update(7, user(9), 12)])]), log: Rc::new(RefCell::new(Vec::new())) };
        receive_account(&binding, &mut stream, |payload| {
            assert_eq!(payload["message"]["sender"], "Synthetic chat");
            assert_eq!(payload["message"]["peer_id"], "9");
            Ok(Posted::Unscoped)
        }, |_| Duration::ZERO).await.unwrap();
    }

    #[tokio::test(flavor = "current_thread")]
    async fn failed_delivery_returns_before_persist_and_retries_transiently() {
        let (_dir, guard) = owner();
        let binding = Binding::account(&guard, "telegram:123", "18093", "unused").unwrap();
        let log = Rc::new(RefCell::new(Vec::new()));
        let mut stream = Scripted { batches: VecDeque::from(vec![Ok(vec![text_update(5, user(1), 11), text_update(6, user(2), 11)])]), log: log.clone() };
        let deliver = |payload: &Value| {
            let id = payload["message"]["message_id"].as_str().unwrap().to_owned();
            log.borrow_mut().push(id);
            Err("refused")
        };
        assert_eq!(receive_account(&binding, &mut stream, deliver, |_| Duration::ZERO).await, Err("refused"));
        assert_eq!(*log.borrow(), ["telegram:123|1:5"]);
        let mut stream = Scripted { batches: VecDeque::from(vec![Ok(vec![text_update(5, user(1), 11)])]), log: log.clone() };
        let attempts = Rc::new(std::cell::Cell::new(0));
        let deliver = |_: &Value| {
            attempts.set(attempts.get() + 1);
            if attempts.get() == 1 { Err("unavailable") } else { Ok(Posted::Delivered(ValidatedDelivery { message_id: "telegram:123|1:5".into(), conversation: "room".into() })) }
        };
        assert_eq!(receive_account(&binding, &mut stream, deliver, |attempt| if attempt == 1 { Duration::from_millis(1) } else { Duration::ZERO }).await, Ok(()));
        assert_eq!(attempts.get(), 2);
        assert_eq!(*log.borrow(), ["telegram:123|1:5", "persist"]);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn stream_errors_wait_the_same_budget_and_give_up_without_persisting() {
        let (_dir, guard) = owner();
        let binding = Binding::account(&guard, "telegram:123", "18093", "unused").unwrap();
        let log = Rc::new(RefCell::new(Vec::new()));
        let mut stream = Scripted { log: log.clone(), batches: VecDeque::from(vec![
            Err("update stream failed"), Ok(vec![text_update(5, user(1), 11)]), Err("update stream failed"), Err("update stream failed"), Err("update stream failed")]) };
        let deliver = |_: &Value| Ok(Posted::Unscoped);
        let retry = |attempt| if attempt <= 2 { Duration::from_millis(1) } else { Duration::ZERO };
        assert_eq!(receive_account(&binding, &mut stream, deliver, retry).await, Err("update stream failed"));
        assert_eq!(*log.borrow(), ["persist"]);
    }

    #[test]
    fn production_retry_outlasts_a_transient_outage_without_flapping() {
        assert_eq!(retry_policy(1), Duration::from_secs(1));
        assert_eq!(retry_policy(599), Duration::from_secs(1));
        assert!(retry_policy(600).is_zero());
    }
}
