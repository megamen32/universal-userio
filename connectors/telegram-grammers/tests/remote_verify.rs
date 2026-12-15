use grammers_mtsender::InvocationError;
use grammers_tl_types::{enums as e, functions as f, types as t, Deserializable, Identifiable, RemoteCall, Serializable};
use opentele2_grammers::client::Invoker;
use userio_telegram_grammers::verify;
use userio_telegram_grammers::lifecycle::launch;
mod fixtures;

struct Fake { id:i64, self_flag:bool, fail:bool }

#[tokio::test(flavor="current_thread")]
async fn verified_owner_reads_scoped_stored_channel_poll() {
    use grammers_session::{Session,storages::MemorySession,types::{PeerAuth,PeerInfo}};
    use std::sync::Arc;
    let root=tempfile::tempdir().unwrap();
    let db=root.path().join("store.sqlite");
    let conn=rusqlite::Connection::open(&db).unwrap();
    conn.execute_batch("CREATE TABLE provider_accounts(user_id TEXT,id TEXT,provider TEXT,can_read INTEGER,enabled INTEGER); CREATE TABLE conversations(user_id TEXT,id TEXT,account_ref TEXT,source TEXT,peer_id TEXT); CREATE TABLE messages(user_id TEXT,conversation_id TEXT,source TEXT,message_id TEXT,deleted_at TEXT); INSERT INTO provider_accounts VALUES('u','telegram:123','telegram',1,1); INSERT INTO conversations VALUES('u','room','telegram:123','telegram','-1000000000042'); INSERT INTO messages VALUES('u','room','telegram','1',NULL);").unwrap();
    let session=Arc::new(MemorySession::default());
    session.cache_peer(PeerInfo::Channel { id:42,auth:Some(PeerAuth::from_hash(123)),kind:None }).await.unwrap();
    let guard=userio_telegram_grammers::native::OwnershipGuard::live(root.path(),"telegram:123",&[42u8;256]).unwrap();
    let runner=userio_telegram_grammers::lifecycle::launch_with_session(Fake{id:123,self_flag:true,fail:false},123,guard,session).await.unwrap();
    let poll=runner.read_stored(&db,"u","telegram:123","1").await.unwrap();
    assert_eq!(poll["poll"]["total_voters"],4);
    assert_eq!(poll["poll"]["options"][0]["votes"],3);
    assert!(runner.read_stored(&db,"u","telegram:456","1").await.is_err());
    runner.shutdown().await.unwrap();
}
impl Invoker for Fake {
    async fn invoke<R:RemoteCall+Sync>(&self, request:&R)->Result<R::Return,InvocationError> {
        if self.fail { return Err(InvocationError::Dropped("synthetic")); }
        let bytes=request.to_bytes();
        let id=u32::from_le_bytes(bytes[..4].try_into().unwrap());
        let result=if id==f::updates::GetState::CONSTRUCTOR_ID {
            e::updates::State::State(t::updates::State { pts:1,qts:2,date:3,seq:4,unread_count:0 }).to_bytes()
        } else if id==f::users::GetUsers::CONSTRUCTOR_ID {
            let mut user=Vec::new(); 0xb1b8cc83u32.serialize(&mut user);
            (if self.self_flag {1i32<<10} else {0}).serialize(&mut user);
            0i32.serialize(&mut user); self.id.serialize(&mut user);
            let u=e::User::from_bytes(&user).unwrap(); vec![u].to_bytes()
        } else if id==f::messages::GetHistory::CONSTRUCTOR_ID {
            e::messages::Messages::Messages(t::messages::Messages { messages:vec![], topics:vec![], chats:vec![], users:vec![] }).to_bytes()
        } else if id==f::messages::GetMessages::CONSTRUCTOR_ID {
            e::messages::Messages::Messages(t::messages::Messages { messages:vec![fixtures::raw_message(Some(fixtures::poll()))], topics:vec![], chats:vec![], users:vec![] }).to_bytes()
        } else if id==f::channels::GetMessages::CONSTRUCTOR_ID {
            let request=f::channels::GetMessages::from_bytes(&bytes[4..]).unwrap();
            assert!(matches!(request.channel,e::InputChannel::Channel(t::InputChannel { channel_id:42,access_hash:123 })));
            let e::Message::Message(mut message)=fixtures::raw_message(Some(fixtures::poll())) else { unreachable!() };
            message.peer_id=e::Peer::Channel(t::PeerChannel { channel_id:42 });
            e::messages::Messages::Messages(t::messages::Messages { messages:vec![e::Message::Message(message)], topics:vec![], chats:vec![], users:vec![] }).to_bytes()
        } else { panic!("unexpected request") };
        R::Return::from_bytes(&result).map_err(Into::into)
    }
}

#[tokio::test(flavor="current_thread")]
async fn verified_owner_reads_only_exact_scoped_poll() {
    let root=tempfile::tempdir().unwrap();
    let guard=userio_telegram_grammers::native::OwnershipGuard::live(root.path(),"telegram:123",&[42u8;256]).unwrap();
    let runner=launch(Fake{id:123,self_flag:true,fail:false},123,guard).await.unwrap();
    let scope=|| userio_telegram_grammers::provider::Scope { account_ref:"telegram:123".into(),peer:e::Peer::User(t::PeerUser { user_id:1 }), input_peer:e::InputPeer::User(t::InputPeerUser { user_id:1,access_hash:0 }) };
    assert!(runner.read(scope(),1).await.unwrap().get("poll").is_some());
    assert!(runner.read(scope(),999).await.is_err());
    let mut wrong=scope(); wrong.peer=e::Peer::User(t::PeerUser { user_id:2 });
    assert!(runner.read(wrong,1).await.is_err());
    let mut wrong=scope(); wrong.account_ref="telegram:456".into();
    assert!(runner.read(wrong,1).await.is_err());
    runner.shutdown().await.unwrap();
}

#[tokio::test(flavor="current_thread")]
async fn lifecycle_refuses_before_read_and_allows_only_verified() {
    let root=tempfile::tempdir().unwrap();
    let guard=userio_telegram_grammers::native::OwnershipGuard::live(root.path(),"telegram:123",&[42u8;256]).unwrap();
    let bad = launch(Fake{id:456,self_flag:true,fail:false},123,guard).await;
    assert!(bad.is_err());
    let guard=userio_telegram_grammers::native::OwnershipGuard::live(root.path(),"telegram:123",&[42u8;256]).unwrap();
    let good = launch(Fake{id:123,self_flag:true,fail:false},123,guard).await.unwrap();
    let scope = || userio_telegram_grammers::provider::Scope { account_ref:"telegram:123".into(),peer:e::Peer::User(t::PeerUser { user_id:1 }), input_peer:e::InputPeer::User(t::InputPeerUser { user_id:1,access_hash:0 }) };
    assert!(good.history(scope(),1).await.is_ok());
    good.shutdown().await.unwrap();
    assert!(good.history(scope(),1).await.is_err());
}

#[tokio::test(flavor="current_thread")]
async fn server_identity_gate_fails_closed() {
    assert!(verify::remote(&Fake{id:123,self_flag:true,fail:false},123).await.is_ok());
    assert!(verify::remote(&Fake{id:456,self_flag:true,fail:false},123).await.is_err());
    assert!(verify::remote(&Fake{id:123,self_flag:false,fail:false},123).await.is_err());
    assert!(verify::remote(&Fake{id:123,self_flag:true,fail:true},123).await.is_err());
}
