//! Explicit human read receipt; not passive channels.read/history.refresh.
//! Existing QR /read semantics through the account-owned native actor.
use crate::{provider::{self,Scope},store::{Config,ScopedMessage}};
use grammers_session::types::PeerId;
use grammers_tl_types::{enums as e,functions as f,types as t};
use opentele2_grammers::client::Invoker;
use rusqlite::{params,Connection,OpenFlags};
use serde_json::{json,Value};
use std::future::Future;

type Result<T>=std::result::Result<T,&'static str>;
pub(crate) struct Intent{
    pub(crate) reference:ScopedMessage,
    account:String,
    maximum:i32,
}
impl Intent {
    pub(crate) fn load(config:&Config,input:&Value)->Result<Self>{
        if !input.as_object().is_some_and(|o|o.len()==4){return Err("invalid_request")}
        let id=input["message_id"].as_str().ok_or("invalid_request")?;
        let maximum=input["max_id"].as_i64().and_then(|v|i32::try_from(v).ok())
            .filter(|v|*v>0).ok_or("invalid_request")?;
        let reference=config.scoped_message(id).map_err(|_|"unavailable")?.ok_or("forbidden")?;
        if input["conversation_id"]!=reference.conversation_id || input["peer_ref"]!=reference.peer_id {
            return Err("forbidden")
        }
        let prefix=format!("{}|{}:",config.account,reference.peer_id);
        let legacy=format!("{}:",reference.peer_id);
        let raw=id.strip_prefix(&prefix).or_else(||id.strip_prefix(&legacy)).unwrap_or(id);
        if raw!=maximum.to_string(){return Err("forbidden")}
        let db=Connection::open_with_flags(&config.db,OpenFlags::SQLITE_OPEN_READ_ONLY).map_err(|_|"unavailable")?;
        // Same exact stored non-outgoing cursor used by service.read_conversation.
        let allowed:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM messages m
            JOIN conversations c ON c.user_id=m.user_id AND c.id=m.conversation_id
            JOIN provider_accounts a ON a.user_id=c.user_id AND a.id=c.account_ref
            WHERE m.user_id=?1 AND m.message_id=?2 AND c.id=?3 AND c.account_ref=?4 AND c.peer_id=?5
            AND m.source='telegram' AND c.source='telegram' AND m.deleted_at IS NULL AND m.direction!='outgoing'
            AND a.provider='telegram' AND a.enabled=1 AND a.can_read=1)",
            params![config.user,id,reference.conversation_id,config.account,reference.peer_id],|r|r.get(0))
            .map_err(|_|"unavailable")?;
        if !allowed{return Err("forbidden")}
        Ok(Self{reference,account:config.account.clone(),maximum})
    }
    pub(crate) async fn execute<I:Invoker>(&self,invoker:&I,scope:&Scope)->Result<Value>{
        if !provider::valid_scope(scope,&self.account){return Err("forbidden")}
        let peer=match &scope.peer {
            e::Peer::User(v)=>PeerId::user(v.user_id),
            e::Peer::Chat(v)=>PeerId::chat(v.chat_id),
            e::Peer::Channel(v)=>PeerId::channel(v.channel_id),
        }.and_then(|id|id.bot_api_dialog_id()).map(|id|id.to_string()).ok_or("forbidden")?;
        if peer!=self.reference.peer_id{return Err("forbidden")}
        let observed=reach(self.maximum,||watermark(invoker,scope),||submit(invoker,scope,self.maximum)).await?;
        Ok(json!({"account_ref":self.account,"peer_ref":self.reference.peer_id,
            "max_id":self.maximum,"read_inbox_max_id":observed,"provider_read_acknowledged":true}))
    }
}

// Read watermark before mutation, and verify afterward even if its response
// is dropped. Already reached is genuinely confirmed, not a fabricated ACK.
// Never infer absence from failed readback or retry a native request blindly.
async fn reach<R,W,RF,WF>(maximum:i32,mut read:R,write:W)->Result<i32>
where R:FnMut()->RF,W:FnOnce()->WF,RF:Future<Output=Result<i32>>,WF:Future<Output=Result<()>> {
    let before=read().await?;
    if before>=maximum{return Ok(before)}
    let _=write().await;
    let after=read().await.map_err(|_|"unknown")?;
    if after>=maximum{Ok(after)}else{Err("unknown")}
}
fn exact_watermark(dialogs:&[e::Dialog],peer:&e::Peer)->Result<i32>{
    let mut found=dialogs.iter().filter_map(|d|match d {
        e::Dialog::Dialog(row) if &row.peer==peer && row.read_inbox_max_id>=0=>Some(row.read_inbox_max_id),
        _=>None,
    });
    let value=found.next().ok_or("unavailable")?;
    if found.next().is_some(){return Err("unavailable")}
    Ok(value)
}
async fn watermark<I:Invoker>(invoker:&I,scope:&Scope)->Result<i32>{
    let e::messages::PeerDialogs::Dialogs(response)=invoker.invoke(&f::messages::GetPeerDialogs {
        peers:vec![e::InputDialogPeer::Peer(t::InputDialogPeer{peer:scope.input_peer.clone()})],
    }).await.map_err(|_|"unavailable")?;
    exact_watermark(&response.dialogs,&scope.peer)
}
async fn submit<I:Invoker>(invoker:&I,scope:&Scope,maximum:i32)->Result<()>{
    match &scope.input_peer {
        e::InputPeer::Channel(c)=>{
            let accepted=invoker.invoke(&f::channels::ReadHistory {
                channel:e::InputChannel::Channel(t::InputChannel{channel_id:c.channel_id,access_hash:c.access_hash}),
                max_id:maximum}).await.map_err(|_|"unknown")?;
            if !accepted{return Err("unknown")}
        }
        _=>{invoker.invoke(&f::messages::ReadHistory {peer:scope.input_peer.clone(),max_id:maximum})
            .await.map_err(|_|"unknown")?;}
    }
    Ok(())
}

#[cfg(test)]
mod tests{
    use super::*;
    use std::{cell::Cell,future::ready};
    #[tokio::test]
    async fn monotonic_counter_read_recovers_lost_ack_without_repeat(){
        for (before,after,ack,expected,count) in [
            (80,80,Ok(()),Ok(80),0),(10,77,Ok(()),Ok(77),1),
            (10,80,Err("unknown"),Ok(80),1),(10,12,Err("unknown"),Err("unknown"),1)]{
            let reads=Cell::new(0);let writes=Cell::new(0);
            let result=reach(77,||{let n=reads.get();reads.set(n+1);ready(Ok(if n==0{before}else{after}))},
                ||{writes.set(writes.get()+1);ready(ack)}).await;
            assert_eq!(result,expected);assert_eq!(writes.get(),count);
        }
        let called=Cell::new(false);
        let result=reach(77,||ready(Err("unavailable")),||{called.set(true);ready(Ok(()))}).await;
        assert_eq!(result,Err("unavailable"));
        assert!(!called.get());
    }
    // Actual pinned native RPC byte fixtures, separate from the pure
    // monotonic reducer above. No provider/client is started.
    use grammers_tl_types::{Deserializable,Serializable,RemoteCall};
    use std::sync::atomic::{AtomicUsize,Ordering};
    fn native_scope(channel:bool)->Scope {
        if channel {Scope {account_ref:"telegram:123".into(),
            peer:e::Peer::Channel(t::PeerChannel{channel_id:51}),
            input_peer:e::InputPeer::Channel(t::InputPeerChannel{channel_id:51,access_hash:42})}}
        else {Scope {account_ref:"telegram:123".into(),peer:e::Peer::User(t::PeerUser{user_id:12}),
            input_peer:e::InputPeer::User(t::InputPeerUser{user_id:12,access_hash:42})}}
    }
    fn dialog(peer:&e::Peer,watermark:i32)->e::Dialog {
        let mut bytes=Vec::new();
        0xfc89f7f3u32.serialize(&mut bytes);0i32.serialize(&mut bytes);
        peer.serialize(&mut bytes);
        for v in [100,watermark,0,0,0,0,0] {v.serialize(&mut bytes)}
        0x99622c0cu32.serialize(&mut bytes);0i32.serialize(&mut bytes);
        e::Dialog::from_bytes(&bytes).unwrap()
    }
    fn peer_dialogs(peer:&e::Peer,watermark:i32)->Vec<u8>{
        e::messages::PeerDialogs::Dialogs(t::messages::PeerDialogs {
            dialogs:vec![dialog(peer,watermark)],messages:vec![],chats:vec![],users:vec![],
            state:e::updates::State::State(t::updates::State{pts:1,qts:2,date:3,seq:4,unread_count:0})
        }).to_bytes()
    }
    struct NativeFixture {calls:AtomicUsize,channel:bool,wrong_peer:bool}
    impl Invoker for NativeFixture{
        async fn invoke<R:RemoteCall+Sync>(&self,req:&R)->std::result::Result<R::Return,grammers_mtsender::InvocationError>{
            let scope=native_scope(self.channel);
            let step=self.calls.fetch_add(1,Ordering::SeqCst);
            let bytes=if step==1 {
                assert!(!self.wrong_peer);
                if self.channel {
                    assert_eq!(req.to_bytes(),f::channels::ReadHistory {channel:e::InputChannel::Channel(
                        t::InputChannel{channel_id:51,access_hash:42}),max_id:77}.to_bytes());
                    true.to_bytes()
                } else {
                    assert_eq!(req.to_bytes(),f::messages::ReadHistory{peer:scope.input_peer,max_id:77}.to_bytes());
                    let mut affected=Vec::new();
                    0x84d19185u32.serialize(&mut affected);1i32.serialize(&mut affected);1i32.serialize(&mut affected);
                    affected
                }
            } else {
                assert!(step==0 || step==2);
                assert_eq!(req.to_bytes(),f::messages::GetPeerDialogs {peers:vec![e::InputDialogPeer::Peer(
                    t::InputDialogPeer{peer:scope.input_peer})]}.to_bytes());
                let peer=if self.wrong_peer {e::Peer::User(t::PeerUser{user_id:999})}else{scope.peer};
                peer_dialogs(&peer,if step==0{10}else{77})
            };
            Ok(R::Return::from_bytes(&bytes).unwrap())
        }
    }
    #[tokio::test]
    async fn native_direct_and_channel_watermark_match_exact_wire(){
        for channel in [false,true] {
            let scope=native_scope(channel);
            let peer=(if channel {PeerId::channel(51)}else{PeerId::user(12)}).unwrap()
                .bot_api_dialog_id().unwrap().to_string();
            let intent=Intent{reference:ScopedMessage{conversation_id:"room".into(),peer_id:peer.clone(),
                message_id:"fixture".into(),provider_reply_to:None,provider_thread_id:None},account:"telegram:123".into(),maximum:77};
            let invoker=NativeFixture{calls:AtomicUsize::new(0),channel,wrong_peer:false};
            let receipt=intent.execute(&invoker,&scope).await.unwrap();
            assert_eq!(receipt["peer_ref"],peer);
            assert_eq!(receipt["read_inbox_max_id"],77);
            assert_eq!(receipt["provider_read_acknowledged"],true);
            assert_eq!(invoker.calls.load(Ordering::SeqCst),3);
            let other=NativeFixture{calls:AtomicUsize::new(0),channel,wrong_peer:true};
            assert_eq!(intent.execute(&other,&scope).await,Err("unavailable"));
            assert_eq!(other.calls.load(Ordering::SeqCst),1);
        }
    }

    #[test]
    fn exact_stored_cursor_without_reply_grant(){
        let root=tempfile::tempdir().unwrap();let path=root.path().join("db.sqlite");
        let db=Connection::open(&path).unwrap();
        db.execute_batch("CREATE TABLE conversations(user_id TEXT,id TEXT,account_ref TEXT,source TEXT,peer_id TEXT);
            CREATE TABLE provider_accounts(user_id TEXT,id TEXT,provider TEXT,can_read INTEGER,can_reply INTEGER,enabled INTEGER);
            CREATE TABLE messages(user_id TEXT,conversation_id TEXT,source TEXT,message_id TEXT,deleted_at TEXT,direction TEXT,provider_reply_to TEXT,provider_thread_id TEXT);
            INSERT INTO conversations VALUES('u','room','telegram:123','telegram','12');
            INSERT INTO provider_accounts VALUES('u','telegram:123','telegram',1,0,1);
            INSERT INTO messages VALUES('u','room','telegram','telegram:123|12:77',NULL,'incoming',NULL,NULL);").unwrap();
        let config=Config{user:"u".into(),account:"telegram:123".into(),db:path.to_string_lossy().into_owned(),token_file:String::new()};
        let target=json!({"conversation_id":"room","peer_ref":"12","message_id":"telegram:123|12:77","max_id":77});
        assert!(Intent::load(&config,&target).is_ok());
        let mut wrong=target.clone();wrong["max_id"]=json!(78);
        assert!(Intent::load(&config,&wrong).is_err());
        db.execute("UPDATE messages SET direction='outgoing'",[]).unwrap();
        assert!(Intent::load(&config,&target).is_err());
    }
}
