use serde_json::{json, Value};
use rusqlite::{params, Connection, OpenFlags, OptionalExtension, types::ValueRef};
use grammers_session::types::PeerId;

#[cfg(test)]
mod scoped_lookup_tests {
    use super::*;

    #[tokio::test(flavor="current_thread")]
    async fn stored_channel_resolves_only_with_matching_cached_authority() {
        use grammers_session::{Session,storages::MemorySession,types::{PeerId,PeerInfo,PeerAuth}};
        let session=MemorySession::default();
        let reference=ScopedMessage { conversation_id:"room".into(),peer_id:"-1000000000042".into(),message_id:"77".into(),provider_reply_to:None,provider_thread_id:None };
        assert!(resolve_channel(&session,&reference).await.is_err());
        session.cache_peer(PeerInfo::Channel { id:42,auth:None,kind:None }).await.unwrap();
        assert!(resolve_channel(&session,&reference).await.is_err());
        session.cache_peer(PeerInfo::Channel { id:42,auth:Some(PeerAuth::from_hash(123)),kind:None }).await.unwrap();
        let resolved=resolve_channel(&session,&reference).await.unwrap();
        assert_eq!(resolved.id,PeerId::channel(42).unwrap());
        let wrong=ScopedMessage { peer_id:"42".into(),..reference };
        assert!(resolve_channel(&session,&wrong).await.is_err());
    }

    #[tokio::test(flavor="current_thread")]
    async fn scoped_message_reference_requires_exact_persisted_account_and_room() {
        crate::native::init_sqlite().await.unwrap();
        let dir=tempfile::tempdir().unwrap();
        let path=dir.path().join("store.sqlite");
        let db=Connection::open(&path).unwrap();
        db.execute_batch("CREATE TABLE provider_accounts(user_id TEXT,id TEXT,provider TEXT,can_read INTEGER,enabled INTEGER); CREATE TABLE conversations(user_id TEXT,id TEXT,account_ref TEXT,source TEXT,peer_id TEXT,conversation_kind TEXT); CREATE TABLE messages(user_id TEXT,conversation_id TEXT,source TEXT,message_id TEXT,deleted_at TEXT,provider_reply_to TEXT,provider_thread_id TEXT); INSERT INTO provider_accounts VALUES('u','a','telegram',1,1),('u','b','telegram',1,1); INSERT INTO conversations VALUES('u','room','a','telegram','-10042','channel'),('other','foreign','a','telegram','-10099','channel'); INSERT INTO messages VALUES('u','room','telegram','77',NULL,NULL,NULL),('u','foreign','telegram','88',NULL,NULL,NULL),('u','room','telegram','99','deleted',NULL,NULL);").unwrap();
        let config=Config { user:"u".into(),account:"a".into(),db:path.to_string_lossy().into(),token_file:String::new() };
        let reference=config.scoped_message("77").unwrap().unwrap();
        assert_eq!((reference.conversation_id.as_str(),reference.peer_id.as_str(),reference.message_id.as_str()),("room","-10042","77"));
        assert!(config.scoped_message("88").unwrap().is_none());
        assert!(config.scoped_message("99").unwrap().is_none());
        assert!(config.scoped_message("missing").unwrap().is_none());
        let other=Config { account:"b".into(),..config };
        assert!(other.scoped_message("77").unwrap().is_none());
    }
}

pub struct Config {
    pub user: String,
    pub account: String,
    pub db: String,
    pub token_file: String,
}

#[derive(Debug,PartialEq,Eq)]
pub(crate) struct ScopedMessage { pub conversation_id:String, pub peer_id:String, pub message_id:String, pub provider_reply_to:Option<String>, pub provider_thread_id:Option<String> }

/// Resolves a channel peer by its Bot API id, warming the session cache with
/// `channels.getChannels` (official TL: `channels.getChannels#a7f6bbb`,
/// tdesktop `api.tl`) when the session has not seen the channel yet —
/// converted sessions start with an empty peer cache. Read-only probing:
/// no messages are sent and nothing is marked as read.
/// `Client::resolve_peer` (grammers 0.11 chats.rs) does the same wire dance;
/// this helper exists because the lifecycle invoker is the `Invoker` trait,
/// not the concrete client.
pub async fn warm_channel<S:grammers_session::Session,I:opentele2_grammers::client::Invoker>(
    session:&S,invoker:&I,peer_id:&str,
)->Result<grammers_session::types::PeerRef,()> {
    use grammers_session::types::{PeerAuth,PeerInfo};
    let id=peer_id.parse::<i64>().ok().and_then(PeerId::from_bot_api_dialog_id).ok_or(())?;
    let reference=ScopedMessage { conversation_id:String::new(),peer_id:peer_id.to_string(),message_id:String::new(),provider_reply_to:None,provider_thread_id:None };
    if let Ok(peer)=resolve_channel(session,&reference).await { return Ok(peer); }
    let bare=id.bare_id().ok_or(())?;
    let response=invoker.invoke(&grammers_tl_types::functions::channels::GetChannels {
        id:vec![grammers_tl_types::enums::InputChannel::Channel(grammers_tl_types::types::InputChannel { channel_id:bare,access_hash:0 })],
    }).await.map_err(|_| ())?;
    let grammers_tl_types::enums::messages::Chats::Chats(chats)=response else { return Err(()) };
    let channel=chats.chats.iter().find_map(|chat| match chat {
        grammers_tl_types::enums::Chat::Channel(c) if c.id==bare => Some(c), _=>None,
    }).ok_or(())?;
    let hash=channel.access_hash.ok_or(())?;
    session.cache_peer(PeerInfo::Channel { id:bare,auth:Some(PeerAuth::from_hash(hash)),kind:None }).await.map_err(|_| ())?;
    resolve_channel(session,&reference).await
}

pub(crate) async fn resolve_channel<S:grammers_session::Session>(session:&S,reference:&ScopedMessage)->Result<grammers_session::types::PeerRef,()> {
    use grammers_session::types::{PeerId,PeerInfo};
    let id=reference.peer_id.parse::<i64>().ok().and_then(PeerId::from_bot_api_dialog_id).ok_or(())?;
    match session.peer(id).await.map_err(|_| ())? {
        Some(PeerInfo::Channel { id:actual,auth:Some(auth),.. }) if PeerId::channel(actual)==Some(id) => Ok(grammers_session::types::PeerRef { id,auth }),
        _=>Err(()),
    }
}

impl Config {
    pub(crate) fn scoped_conversation(&self,id:&str)->rusqlite::Result<Option<ScopedMessage>> {
        let conn=Connection::open_with_flags(&self.db,OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        conn.query_row("SELECT c.id,c.peer_id FROM conversations c JOIN provider_accounts a ON a.user_id=c.user_id AND a.id=c.account_ref WHERE c.user_id=?1 AND c.account_ref=?2 AND c.id=?3 AND c.source='telegram' AND a.provider='telegram' AND a.can_read=1 AND a.enabled=1 AND c.peer_id IS NOT NULL AND c.peer_id<>''",params![self.user,self.account,id],|r| Ok(ScopedMessage { conversation_id:r.get(0)?,peer_id:r.get(1)?,message_id:String::new(),provider_reply_to:None,provider_thread_id:None })).optional()
    }
    pub(crate) fn scoped_message(&self,id:&str)->rusqlite::Result<Option<ScopedMessage>> {
        let conn=Connection::open_with_flags(&self.db,OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        let mut stmt=conn.prepare("SELECT c.id,c.peer_id,m.message_id,m.provider_reply_to,m.provider_thread_id FROM messages m JOIN conversations c ON c.user_id=m.user_id AND c.id=m.conversation_id JOIN provider_accounts a ON a.user_id=c.user_id AND a.id=c.account_ref WHERE m.user_id=?1 AND c.account_ref=?2 AND a.provider='telegram' AND a.can_read=1 AND a.enabled=1 AND c.source='telegram' AND m.source='telegram' AND m.message_id=?3 AND m.deleted_at IS NULL AND c.peer_id IS NOT NULL AND c.peer_id<>'' LIMIT 2")?;
        let found=stmt.query_map(params![self.user,self.account,id],|r| Ok(ScopedMessage { conversation_id:r.get(0)?,peer_id:r.get(1)?,message_id:r.get(2)?,provider_reply_to:r.get(3)?,provider_thread_id:r.get(4)? }))?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(if found.len()==1 { found.into_iter().next() } else { None })
    }
    pub fn from_environment() -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        let required = |name| -> Result<String, Box<dyn std::error::Error + Send + Sync>> {
            let value = std::env::var(name)?;
            if value.trim().is_empty() { return Err(format!("{name} is empty").into()); }
            Ok(value)
        };
        Ok(Self {
            user: required("USERIO_CONNECTOR_USER")?, account: required("USERIO_CONNECTOR_ACCOUNT")?,
            db: required("USERIO_CONNECTOR_DB")?, token_file: required("USERIO_CONNECTOR_TOKEN_FILE")?,
        })
    }

    pub fn read(&self, target: &Value) -> Result<Value, ()> {
        self.read_inner(target).map_err(|_| ())
    }
}

pub(crate) fn rows(conn: &Connection, sql: &str, args: &[&dyn rusqlite::ToSql]) -> rusqlite::Result<Vec<Value>> {
    let mut statement = conn.prepare(sql)?;
    let names: Vec<String> = statement.column_names().iter().map(|s| s.to_string()).collect();
    let result = statement.query_map(args, |row| {
        let mut object = serde_json::Map::new();
        for (index, name) in names.iter().enumerate() {
            let value = match row.get_ref(index)? {
                ValueRef::Null => Value::Null,
                ValueRef::Integer(v) => json!(v), ValueRef::Real(v) => json!(v),
                ValueRef::Text(v) => json!(String::from_utf8_lossy(v)),
                ValueRef::Blob(_) => return Err(rusqlite::Error::InvalidQuery),
            };
            object.insert(name.clone(), value);
        }
        Ok(Value::Object(object))
    })?.collect();
    result
}

impl Config {
    fn read_inner(&self, target: &Value) -> rusqlite::Result<Value> {
        let conn = Connection::open_with_flags(&self.db, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        conn.execute_batch("PRAGMA query_only=ON; BEGIN")?;
        let valid: bool = conn.query_row("SELECT EXISTS(SELECT 1 FROM provider_accounts WHERE user_id=?1 AND id=?2 AND provider='telegram' AND can_read=1 AND enabled=1)", params![self.user,self.account], |r| r.get(0))?;
        if !valid { return Ok(json!({"error":"forbidden"})); }
        if let Some(id) = target.get("message_id").and_then(Value::as_str) {
            let mut result = rows(&conn, "SELECT m.source,m.message_id,m.conversation_id,m.sender,m.body,m.direction,m.received_at,m.seen_at,m.edited_at,m.provider_read,m.provider_reply_to,m.provider_thread_id FROM messages m JOIN conversations c ON c.user_id=m.user_id AND c.id=m.conversation_id WHERE m.user_id=?1 AND c.account_ref=?2 AND c.source='telegram' AND m.source='telegram' AND m.message_id=?3 AND m.deleted_at IS NULL LIMIT 2", &[&self.user,&self.account,&id])?;
            if result.len()!=1 { return Ok(json!({"error":"not_found"})); }
            let mut message = result.remove(0);
            self.attach(&conn, &mut message)?;
            return Ok(json!({"message":message}));
        }
        let id = target["chat_id"].as_str().ok_or(rusqlite::Error::InvalidQuery)?;
        let chat = rows(&conn, "SELECT id,route_id,response_mode,identity_id,source,sender,coalesce(account_ref,'') account_ref,coalesce(peer_id,'') peer_id,coalesce(nullif(conversation_kind,''),'unknown') conversation_kind FROM conversations WHERE user_id=?1 AND account_ref=?2 AND id=?3 AND source='telegram'", &[&self.user,&self.account,&id])?;
        if chat.is_empty() { return Ok(json!({"error":"not_found"})); }
        let mut chat = chat.into_iter().next().unwrap();
        let mut messages = rows(&conn, "SELECT * FROM (SELECT source,message_id,sender,body,direction,received_at,seen_at,edited_at,provider_read FROM messages WHERE user_id=?1 AND conversation_id=?2 AND deleted_at IS NULL ORDER BY received_at DESC,rowid DESC LIMIT 200) ORDER BY received_at,message_id", &[&self.user,&id])?;
        for message in &mut messages { self.attach(&conn, message)?; }
        let sender = chat["sender"].as_str().unwrap_or("");
        let name: Option<(String,i64)> = conn.query_row("SELECT name,is_explicit FROM contact_names WHERE user_id=?1 AND source='telegram' AND sender=?2", params![self.user,sender], |r| Ok((r.get(0)?,r.get(1)?))).optional()?;
        let profile: Option<(String,String,String,String)> = conn.query_row("SELECT coalesce(username,''),coalesce(first_name,''),coalesce(last_name,''),coalesce(phone,'') FROM search_profiles WHERE user_id=?1 AND conversation_id=?2", params![self.user,id], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).optional()?;
        let display = name.as_ref().filter(|n| n.1!=0).map(|n| n.0.clone()).filter(|s| !s.is_empty()).or_else(|| profile.map(|(u,f,l,p)| { let n = [f.trim(),l.trim()].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" "); if !n.is_empty() { n } else if !u.trim().is_empty() { format!("@{}",u.trim().trim_start_matches('@')) } else { p.trim().into() } }).filter(|s| !s.is_empty())).unwrap_or_else(|| name.map(|n| n.0).unwrap_or_default());
        let history = rows(&conn, "SELECT oldest_id,complete,fetched_count FROM telegram_history_state WHERE user_id=?1 AND account_ref=?2 AND peer_id=?3", &[&self.user,&self.account,&chat["peer_id"].as_str().unwrap_or("")])?;
        let history = history.first().map(|h| json!({"status":if h["complete"]==0 {"partial"} else {"complete"},"oldest_id":h["oldest_id"],"fetched_count":h["fetched_count"]})).unwrap_or(json!({"status":"unverified"}));
        chat["display_name"] = json!(display); chat["history"] = history; chat["messages"] = json!(messages); chat["drafts"] = json!(crate::drafts::read(&conn,&self.user,id)?);
        Ok(json!({"chat":chat}))
    }

    fn attach(&self, conn: &Connection, message: &mut Value) -> rusqlite::Result<()> {
        if let Some(body) = message["body"].as_str() { message["body"] = json!(body.chars().take(65536).collect::<String>()); }
        let id = message["message_id"].as_str().ok_or(rusqlite::Error::InvalidQuery)?;
        let attachments = rows(conn,"SELECT idx,kind,content_type,filename,size,src,attachment_id,provider_ref,transcript,transcription_status,transcription_model FROM message_attachments WHERE user_id=?1 AND source='telegram' AND message_id=?2 ORDER BY idx", &[&self.user,&id])?;
        if !attachments.is_empty() { message["attachments"] = json!(attachments); }
        Ok(())
    }
}
