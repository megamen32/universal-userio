//! Native equivalent of existing QR /typing for registered Messenger actions.
//! The effect is ephemeral provider acceptance, not message read or delivery.
//! No HTTP dispatch or capability advertisement is enabled by this slice.
use crate::{provider::{self,Scope},store::{Config,ScopedMessage}};
use grammers_session::types::PeerId;
use grammers_tl_types::{enums as e,functions as f,types as t};
use opentele2_grammers::client::Invoker;
use rusqlite::{params,Connection,OpenFlags,OptionalExtension};
use serde_json::{json,Value};

type Result<T>=std::result::Result<T,&'static str>;

pub(crate) struct Intent {
    pub(crate) reference:ScopedMessage,
    account:String,
    active:bool,
    thread:Option<i32>,
}
fn positive(value:&str)->Option<i32> {
    value.parse::<i32>().ok().filter(|v|*v>0 && v.to_string()==value)
}
fn thread(value:&str)->Result<Option<i32>> {
    if value.is_empty(){Ok(None)} else {positive(value).map(Some).ok_or("invalid_request")}
}
/// The registered connector receives the existing core action, not a new
/// independent permission. The exact persisted envelope is the authority;
/// an accepted row may only replay its existing connector receipt.
pub(crate) fn core_claim(config:&Config,request_id:&str,input:&Value)->Result<bool>{
    if !(16..=128).contains(&request_id.len()) || !request_id.bytes().all(|b|
        b.is_ascii_alphanumeric() || b":_-".contains(&b)) {return Err("invalid_request")}
    let action_id=format!("action_{}",crate::native::hash(format!("{}\0{}",config.user,request_id).as_bytes()));
    if input["action_id"]!=action_id {return Err("forbidden")}
    let db=Connection::open_with_flags(&config.db,OpenFlags::SQLITE_OPEN_READ_ONLY).map_err(|_|"unavailable")?;
    let row:Option<(String,String)>=db.query_row(
        "SELECT envelope,status FROM messenger_actions WHERE user_id=?1 AND id=?2 AND request_id=?3",
        params![config.user,action_id,request_id],|r|Ok((r.get(0)?,r.get(1)?)))
        .optional().map_err(|_|"unavailable")?;
    let Some((stored,status))=row else {return Err("forbidden")};
    let stored:Value=serde_json::from_str(&stored).map_err(|_|"unavailable")?;
    if stored!=*input || !matches!(status.as_str(),"sending"|"accepted") {return Err("forbidden")}
    Ok(status=="sending")
}

impl Intent {
    /// The core has already validated the immutable Messenger claim.
    /// Reuse the connector's exact owned message and enabled account read/reply scope.
    pub(crate) fn load(config:&Config,request_id:&str,input:&Value)->Result<Self> {
        if input["schema"]!="userio.messenger.v1" || input["action"]!="typing"
            || input["channel"]!="telegram" || input["user_id"]!=config.user
            || input["account_ref"]!=config.account || input["request_id"]!=request_id {
            return Err("forbidden");
        }
        let payload=input["payload"].as_object().filter(|v|v.len()==1).ok_or("invalid_request")?;
        let active=payload.get("active").and_then(Value::as_bool).ok_or("invalid_request")?;
        let source=input["source_message_id"].as_str().ok_or("invalid_request")?;
        let reference=config.scoped_message(source).map_err(|_|"unavailable")?.ok_or("forbidden")?;
        if input["conversation_id"]!=reference.conversation_id || input["peer_id"]!=reference.peer_id {
            return Err("forbidden");
        }
        let prefix=format!("{}|{}:",config.account,reference.peer_id);
        let legacy=format!("{}:",reference.peer_id);
        let raw=source.strip_prefix(&prefix).or_else(||source.strip_prefix(&legacy)).unwrap_or(source);
        if positive(raw).is_none() || input["source_provider_message_id"]!=raw {return Err("forbidden")}
        let db=Connection::open_with_flags(&config.db,OpenFlags::SQLITE_OPEN_READ_ONLY).map_err(|_|"unavailable")?;
        let stored:Option<String>=db.query_row("SELECT COALESCE(m.provider_thread_id,'') FROM messages m
            JOIN conversations c ON c.user_id=m.user_id AND c.id=m.conversation_id
            JOIN provider_accounts a ON a.user_id=c.user_id AND a.id=c.account_ref
            WHERE m.user_id=?1 AND m.message_id=?2 AND c.id=?3 AND c.account_ref=?4
            AND c.peer_id=?5 AND m.source='telegram' AND c.source='telegram'
            AND m.deleted_at IS NULL AND a.provider='telegram' AND a.enabled=1 AND a.can_read=1 AND a.can_reply=1",
            params![config.user,source,reference.conversation_id,config.account,reference.peer_id],|r|r.get(0))
            .optional().map_err(|_|"unavailable")?;
        let stored=stored.ok_or("forbidden")?;
        let requested=input["thread_id"].as_str().ok_or("invalid_request")?;
        if requested!=stored {return Err("forbidden")}
        Ok(Self {reference,account:config.account.clone(),active,thread:thread(requested)?})
    }

    fn request(&self,scope:&Scope)->Result<f::messages::SetTyping> {
        if !provider::valid_scope(scope,&self.account) {return Err("forbidden")}
        let peer=match &scope.peer {
            e::Peer::User(v)=>PeerId::user(v.user_id),
            e::Peer::Chat(v)=>PeerId::chat(v.chat_id),
            e::Peer::Channel(v)=>PeerId::channel(v.channel_id),
        }.and_then(|id|id.bot_api_dialog_id()).map(|id|id.to_string()).ok_or("forbidden")?;
        if peer!=self.reference.peer_id {return Err("forbidden")}
        Ok(f::messages::SetTyping {peer:scope.input_peer.clone(),top_msg_id:self.thread,
            action:if self.active {e::SendMessageAction::SendMessageTypingAction}
                else {e::SendMessageAction::SendMessageCancelAction}})
    }

    /// Existing QR behavior: users, basic groups and megagroups only; no broadcast.
    /// Check actual channel kind from account-bound native peer before SetTyping.
    pub(crate) async fn execute<I:Invoker>(&self,invoker:&I,scope:&Scope)->Result<Value> {
        let request=self.request(scope)?;
        if let e::InputPeer::Channel(channel)=&request.peer {
            let response=invoker.invoke(&f::channels::GetChannels {id:vec![e::InputChannel::Channel(
                t::InputChannel {channel_id:channel.channel_id,access_hash:channel.access_hash})]})
                .await.map_err(|_|"unavailable")?;
            let chats=match response {
                e::messages::Chats::Chats(rows)=>rows.chats,
                e::messages::Chats::Slice(rows)=>rows.chats,
            };
            let eligible=chats.iter().any(|row|matches!(row,e::Chat::Channel(c)
                if c.id==channel.channel_id && c.megagroup && !c.broadcast));
            if !eligible {return Err("forbidden")}
        }
        let accepted=invoker.invoke(&request).await.map_err(|_|"unknown")?;
        self.receipt(accepted)
    }

    fn receipt(&self,accepted:bool)->Result<Value>{
        if !accepted {return Err("unknown")}
        Ok(json!({"account_ref":self.account,"peer_id":self.reference.peer_id,
            "receipt":{"ok":true,"account_id":self.account,"peer_id":self.reference.peer_id,
                "thread_id":self.thread.map(|v|v.to_string()).unwrap_or_default(),
                "active":self.active,"provider_read_acknowledged":false}}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use grammers_tl_types::{Deserializable,Serializable,RemoteCall};
    use std::sync::atomic::{AtomicUsize,Ordering};

    fn fixture(thread:&str)->(tempfile::TempDir,Config,Connection){
        let root=tempfile::tempdir().unwrap();
        let path=root.path().join("store.sqlite");
        let db=Connection::open(&path).unwrap();
        db.execute_batch("CREATE TABLE conversations(user_id TEXT,id TEXT,account_ref TEXT,source TEXT,peer_id TEXT);
            CREATE TABLE provider_accounts(user_id TEXT,id TEXT,provider TEXT,can_read INTEGER,can_reply INTEGER,enabled INTEGER);
            CREATE TABLE messages(user_id TEXT,conversation_id TEXT,source TEXT,message_id TEXT,deleted_at TEXT,provider_thread_id TEXT,provider_reply_to TEXT);
            INSERT INTO conversations VALUES('u','room','telegram:123','telegram','12');
            INSERT INTO provider_accounts VALUES('u','telegram:123','telegram',1,1,1);").unwrap();
        db.execute("INSERT INTO messages VALUES('u','room','telegram','telegram:123|12:77',NULL,?,NULL)",params![thread]).unwrap();
        (root,Config {user:"u".into(),account:"telegram:123".into(),db:path.to_string_lossy().into_owned(),token_file:String::new()},db)
    }
    fn input(active:bool,thread:&str)->Value {json!({"schema":"userio.messenger.v1","action":"typing","channel":"telegram",
        "user_id":"u","account_ref":"telegram:123","request_id":"synthetic-typing-01","conversation_id":"room","peer_id":"12",
        "source_message_id":"telegram:123|12:77","source_provider_message_id":"77","thread_id":thread,"payload":{"active":active}})}
    fn scope()->Scope {Scope {account_ref:"telegram:123".into(),peer:e::Peer::User(t::PeerUser{user_id:12}),
        input_peer:e::InputPeer::User(t::InputPeerUser{user_id:12,access_hash:44})}}
    struct Fixture {calls:AtomicUsize,accepted:bool,active:bool}
    impl Invoker for Fixture {
        async fn invoke<R:RemoteCall+Sync>(&self,request:&R)->std::result::Result<R::Return,grammers_mtsender::InvocationError>{
            self.calls.fetch_add(1,Ordering::SeqCst);
            let expected=f::messages::SetTyping {peer:scope().input_peer,top_msg_id:None,
                action:if self.active {e::SendMessageAction::SendMessageTypingAction}
                       else {e::SendMessageAction::SendMessageCancelAction}};
            assert_eq!(request.to_bytes(),expected.to_bytes());
            Ok(R::Return::from_bytes(&self.accepted.to_bytes()).unwrap())
        }
    }
    #[tokio::test]
    async fn start_cancel_acceptance_matches_existing_receipt_and_no_retry(){
        let (_root,c,_db)=fixture("");
        for active in [true,false] {
            let intent=Intent::load(&c,"synthetic-typing-01",&input(active,"")).unwrap();
            let invoker=Fixture {calls:AtomicUsize::new(0),accepted:true,active};
            let receipt=intent.execute(&invoker,&scope()).await.unwrap();
            assert_eq!(receipt["receipt"]["active"],active);
            assert_eq!(receipt["receipt"]["provider_read_acknowledged"],false);
            assert_eq!(invoker.calls.load(Ordering::SeqCst),1);
            let failed=Fixture {calls:AtomicUsize::new(0),accepted:false,active};
            assert_eq!(intent.execute(&failed,&scope()).await,Err("unknown"));
            assert_eq!(failed.calls.load(Ordering::SeqCst),1);
        }
    }
    fn group_scope()->Scope{
        Scope {account_ref:"telegram:123".into(),peer:e::Peer::Channel(t::PeerChannel{channel_id:51}),
            input_peer:e::InputPeer::Channel(t::InputPeerChannel{channel_id:51,access_hash:44})}
    }
    struct ChannelFixture {calls:AtomicUsize,broadcast:bool}
    impl Invoker for ChannelFixture {
        async fn invoke<R:RemoteCall+Sync>(&self,request:&R)->std::result::Result<R::Return,grammers_mtsender::InvocationError>{
            let step=self.calls.fetch_add(1,Ordering::SeqCst);
            let response=if step==0 {
                assert_eq!(request.to_bytes(),f::channels::GetChannels {id:vec![e::InputChannel::Channel(
                    t::InputChannel{channel_id:51,access_hash:44})]}.to_bytes());
                let mut bytes=Vec::new();
                0xd49f34c6u32.serialize(&mut bytes);
                let flags:i32=if self.broadcast{1<<5}else{1<<8};
                flags.serialize(&mut bytes);0i32.serialize(&mut bytes);51i64.serialize(&mut bytes);
                "fixture".to_string().serialize(&mut bytes);0x37c1011cu32.serialize(&mut bytes);0i32.serialize(&mut bytes);
                e::messages::Chats::Chats(t::messages::Chats{chats:vec![e::Chat::from_bytes(&bytes).unwrap()]}).to_bytes()
            } else {
                assert_eq!(step,1);assert!(!self.broadcast);
                assert_eq!(request.to_bytes(),f::messages::SetTyping{peer:group_scope().input_peer,
                    top_msg_id:Some(70),action:e::SendMessageAction::SendMessageTypingAction}.to_bytes());
                true.to_bytes()
            };
            Ok(R::Return::from_bytes(&response).unwrap())
        }
    }
    #[tokio::test]
    async fn megagroup_topic_typing_and_broadcast_refusal_match_node_reference(){
        let peer=PeerId::channel(51).unwrap().bot_api_dialog_id().unwrap().to_string();
        let intent=Intent{reference:ScopedMessage{conversation_id:"room".into(),peer_id:peer,message_id:"fixture".into(),provider_reply_to:None,provider_thread_id:None},
            account:"telegram:123".into(),active:true,thread:Some(70)};
        let group=ChannelFixture{calls:AtomicUsize::new(0),broadcast:false};
        let result=intent.execute(&group,&group_scope()).await.unwrap();
        assert_eq!(result["receipt"]["thread_id"],"70");
        assert_eq!(group.calls.load(Ordering::SeqCst),2);
        let broadcast=ChannelFixture{calls:AtomicUsize::new(0),broadcast:true};
        assert_eq!(intent.execute(&broadcast,&group_scope()).await,Err("forbidden"));
        assert_eq!(broadcast.calls.load(Ordering::SeqCst),1);
    }
    #[test]
    fn exact_thread_scope_before_effect(){
        let (_root,c,db)=fixture("70");
        let intent=Intent::load(&c,"synthetic-typing-01",&input(true,"70")).unwrap();
        assert_eq!(intent.request(&scope()).unwrap().top_msg_id,Some(70));
        assert!(Intent::load(&c,"synthetic-typing-01",&input(true,"71")).is_err());
        let mut wrong=scope();wrong.account_ref="telegram:999".into();
        assert!(intent.request(&wrong).is_err());
        db.execute("UPDATE provider_accounts SET can_reply=0",[]).unwrap();
        assert!(Intent::load(&c,"synthetic-typing-01",&input(true,"70")).is_err());
    }
}
