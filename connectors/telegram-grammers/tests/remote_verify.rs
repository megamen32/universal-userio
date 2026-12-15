use grammers_mtsender::InvocationError;
use grammers_tl_types::{enums as e, functions as f, types as t, Deserializable, Identifiable, RemoteCall, Serializable};
use opentele2_grammers::client::Invoker;
use userio_telegram_grammers::verify;
use userio_telegram_grammers::lifecycle::launch;
mod fixtures;

struct Fake { id:i64, self_flag:bool, fail:bool }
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
