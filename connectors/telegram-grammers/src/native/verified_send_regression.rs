use super::*;
use grammers_session::types::{PeerAuth,PeerInfo};
use grammers_tl_types::{enums as e,functions as f,types as t,Deserializable,Identifiable,RemoteCall,Serializable};
use opentele2_grammers::client::Invoker;
use std::sync::atomic::{AtomicUsize,Ordering};

#[derive(Clone)]
struct Fake(Arc<AtomicUsize>, bool);
impl Invoker for Fake {
    async fn invoke<R:RemoteCall+Sync>(&self, request:&R)->Result<R::Return,grammers_mtsender::InvocationError> {
        let bytes=request.to_bytes();
        let id=u32::from_le_bytes(bytes[..4].try_into().unwrap());
        let response=if id==f::updates::GetState::CONSTRUCTOR_ID {
            e::updates::State::State(t::updates::State { pts:1,qts:1,date:1,seq:1,unread_count:0 }).to_bytes()
        } else if id==f::users::GetUsers::CONSTRUCTOR_ID {
            let mut user=Vec::new(); 0xb1b8cc83u32.serialize(&mut user); (1i32<<10).serialize(&mut user);
            0i32.serialize(&mut user); 123i64.serialize(&mut user);
            vec![e::User::from_bytes(&user).unwrap()].to_bytes()
        } else if id==f::messages::SendMessage::CONSTRUCTOR_ID {
            let request=f::messages::SendMessage::from_bytes(&bytes[4..]).unwrap();
            self.0.fetch_add(1,Ordering::SeqCst);
            if self.1 { return Err(grammers_mtsender::InvocationError::Dropped("synthetic receipt lost")); }
            e::Updates::Updates(t::Updates { updates:vec![e::Update::MessageId(t::UpdateMessageId { id:77,random_id:request.random_id })],users:vec![],chats:vec![],date:0,seq:0 }).to_bytes()
        } else { panic!("unexpected fixture operation") };
        R::Return::from_bytes(&response).map_err(Into::into)
    }
}

#[test]
fn approved_reply_reaches_verified_client_once() {
    let root=tempfile::tempdir().unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(root.path(),std::fs::Permissions::from_mode(0o700)).unwrap();
    unsafe { std::env::set_var("USERIO_CONNECTOR_REACT_JOURNAL_DIR",root.path()); }
    let db=root.path().join("store.sqlite");
    let runtime=tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
    runtime.block_on(init_sqlite()).unwrap();
    let conn=rusqlite::Connection::open(&db).unwrap();
    conn.execute_batch("CREATE TABLE provider_accounts(user_id TEXT,id TEXT,provider TEXT,can_read INTEGER,can_reply INTEGER,enabled INTEGER); CREATE TABLE conversations(user_id TEXT,id TEXT,account_ref TEXT,source TEXT,peer_id TEXT); CREATE TABLE drafts(user_id TEXT,id TEXT,conversation_id TEXT,body TEXT,status TEXT,delivery_state TEXT,delivery_attempt_generation INTEGER); INSERT INTO provider_accounts VALUES('u','telegram:123','telegram',1,1,1); INSERT INTO conversations VALUES('u','room','telegram:123','telegram','-1000000000042'); INSERT INTO drafts VALUES('u','draft','room','hello','sending','claimed',1);").unwrap();
    let session=runtime.block_on(SqliteSession::open(root.path().join("session.sqlite"))).unwrap();
    runtime.block_on(session.cache_peer(PeerInfo::Channel { id:42,auth:Some(PeerAuth::from_hash(123)),kind:None })).unwrap();
    let guard=Arc::new(OwnershipGuard::live(root.path(),"telegram:123",&[42;256]).unwrap());
    let pool=SenderPool::with_configuration(Arc::new(MemorySession::default()),1,Default::default());
    let quit=pool.handle.thin.clone();
    let (tx,rx)=tokio::sync::mpsc::channel(8); let (ready,verified)=tokio::sync::oneshot::channel();
    let (_updates_tx,updates)=tokio::sync::mpsc::channel(1);
    let count=Arc::new(AtomicUsize::new(0)); let fake=Fake(count.clone(),false);
    let task=runtime.spawn(async move { guarded_start(fake,123,guard,Some(Arc::new(session)),rx,ready,updates,None,None,None,None).await });
    assert_eq!(runtime.block_on(verified).unwrap(),Ok(()));
    let owner=crate::server::VerifiedOwner::Client(RunningClient { quit,task:Some(task),result:None,requests:tx });
    let token=root.path().join("token"); std::fs::write(&token,"fixture-token").unwrap();
    let config=crate::store::Config { user:"u".into(),account:"telegram:123".into(),db:db.to_string_lossy().into(),token_file:token.to_string_lossy().into_owned() };
    let server=tiny_http::Server::http("127.0.0.1:0").unwrap();
    let address=server.server_addr().to_string();
    let capability=|| std::thread::scope(|scope| {
        scope.spawn(|| { let request=server.recv().unwrap(); crate::server::handle_request(request,&config,Some((&owner,&runtime))); });
        use std::io::{Read,Write};
        let mut stream=std::net::TcpStream::connect(&address).unwrap();
        write!(stream,"GET /v1/capabilities HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer fixture-token\r\nConnection: close\r\n\r\n").unwrap();
        let mut response=String::new(); stream.read_to_string(&mut response).unwrap();
        let body=response.split_once("\r\n\r\n").unwrap().1;
        serde_json::from_str::<serde_json::Value>(body).unwrap()
    });
    assert!(capability()["capabilities"].as_array().unwrap().iter().any(|v|v=="schedule"));
    assert!(capability()["capabilities"].as_array().unwrap().iter().any(|v|v=="reply"));
    conn.execute("UPDATE provider_accounts SET can_reply=0",[]).unwrap();
    assert!(!capability()["capabilities"].as_array().unwrap().iter().any(|v|v=="reply"));
    let request=serde_json::json!({"version":1,"request_id":"draft:1","account_ref":"telegram:123","operation":"reply","input":{"kind":"draft","conversation_id":"room","peer_ref":"-1000000000042","text":"hello","reply_to":null,"attachments":[]}});
    assert_eq!(crate::server::execute(&config,&request,Some((&owner,&runtime)))["error"]["code"],"forbidden");
    assert_eq!(count.load(Ordering::SeqCst),0);
    conn.execute("UPDATE provider_accounts SET can_reply=1",[]).unwrap();
    unsafe { std::env::remove_var("USERIO_CONNECTOR_REACT_JOURNAL_DIR"); }
    assert!(!capability()["capabilities"].as_array().unwrap().iter().any(|v|v=="reply"));
    assert_eq!(crate::server::execute(&config,&request,Some((&owner,&runtime)))["error"]["code"],"forbidden");
    assert_eq!(count.load(Ordering::SeqCst),0);
    unsafe { std::env::set_var("USERIO_CONNECTOR_REACT_JOURNAL_DIR",root.path()); }
    let result=crate::server::execute(&config,&request,Some((&owner,&runtime)));
    assert_eq!(result["ok"],true,"{result}");
    assert_eq!(count.load(Ordering::SeqCst),1);
}

#[test]
fn public_consumer_reaches_verified_client() {
    let root=tempfile::tempdir().unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(root.path(),std::fs::Permissions::from_mode(0o700)).unwrap();
    unsafe { std::env::set_var("USERIO_CONNECTOR_REACT_JOURNAL_DIR",root.path()); }
    let runtime=tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
    runtime.block_on(init_sqlite()).unwrap();
    let session=runtime.block_on(SqliteSession::open(root.path().join("session.sqlite"))).unwrap();
    runtime.block_on(session.cache_peer(PeerInfo::Channel { id:42,auth:Some(PeerAuth::from_hash(123)),kind:None })).unwrap();
    let guard=Arc::new(OwnershipGuard::live(root.path(),"telegram:123",&[42;256]).unwrap());
    let pool=SenderPool::with_configuration(Arc::new(MemorySession::default()),1,Default::default());
    let quit=pool.handle.thin.clone();
    let (tx,rx)=tokio::sync::mpsc::channel(8); let (ready,verified)=tokio::sync::oneshot::channel();
    let (_updates_tx,updates)=tokio::sync::mpsc::channel(1);
    let count=Arc::new(AtomicUsize::new(0)); let fake=Fake(count.clone(),false);
    let task=runtime.spawn(async move { guarded_start(fake,123,guard,Some(Arc::new(session)),rx,ready,updates,None,None,None,None).await });
    assert_eq!(runtime.block_on(verified).unwrap(),Ok(()));
    let owner=crate::server::VerifiedOwner::Client(RunningClient { quit,task:Some(task),result:None,requests:tx });
    let db=root.path().join("public.sqlite"); let token=root.path().join("token");
    std::fs::write(&token,"fixture-token").unwrap();
    let config=crate::store::Config { user:"user_owner".into(),account:"telegram:123".into(),db:db.to_string_lossy().into(),token_file:token.to_string_lossy().into_owned() };
    let server=tiny_http::Server::http("127.0.0.1:0").unwrap();
    let address=server.server_addr().to_string();
    std::thread::scope(|scope| {
        let child=scope.spawn(|| {
            let python=std::env::var("USERIO_TEST_PYTHON").unwrap();
            std::process::Command::new(python).arg("tests/verified_send_consumer.py")
                .env("USERIO_FIXTURE_ADDRESS",&address).env("USERIO_FIXTURE_DB",&db)
                .env("PYTHONDONTWRITEBYTECODE","1").output().unwrap()
        });
        while !child.is_finished() {
            if let Some(request)=server.recv_timeout(std::time::Duration::from_millis(200)).unwrap() {
                crate::server::handle_request(request,&config,Some((&owner,&runtime)));
            }
        }
        let result=child.join().unwrap();
        eprintln!("{}",String::from_utf8_lossy(&result.stdout));
        assert!(result.status.success(),"stdout={} stderr={}",String::from_utf8_lossy(&result.stdout),String::from_utf8_lossy(&result.stderr));
    });
    assert_eq!(count.load(Ordering::SeqCst),1);
}

#[test]
fn public_lost_receipt_survives_verified_restart() {
    use std::os::unix::fs::PermissionsExt;
    let root=tempfile::tempdir().unwrap();
    std::fs::set_permissions(root.path(),std::fs::Permissions::from_mode(0o700)).unwrap();
    unsafe { std::env::set_var("USERIO_CONNECTOR_REACT_JOURNAL_DIR",root.path()); }
    let runtime=tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
    runtime.block_on(init_sqlite()).unwrap();
    let token=root.path().join("token"); std::fs::write(&token,"fixture-token").unwrap();
    let db=root.path().join("public.sqlite");
    let config=crate::store::Config { user:"user_owner".into(),account:"telegram:123".into(),db:db.to_string_lossy().into(),token_file:token.to_string_lossy().into_owned() };
    let count=Arc::new(AtomicUsize::new(0));
    for phase in ["first","second"] {
        let session=runtime.block_on(SqliteSession::open(root.path().join("session.sqlite"))).unwrap();
        runtime.block_on(session.cache_peer(PeerInfo::Channel { id:42,auth:Some(PeerAuth::from_hash(123)),kind:None })).unwrap();
        let guard=Arc::new(OwnershipGuard::live(root.path(),"telegram:123",&[42;256]).unwrap());
        let pool=SenderPool::with_configuration(Arc::new(MemorySession::default()),1,Default::default());
        let quit=pool.handle.thin.clone();
        let (tx,rx)=tokio::sync::mpsc::channel(8); let (ready,verified)=tokio::sync::oneshot::channel();
        let (updates_tx,updates)=tokio::sync::mpsc::channel(1);
        let fake=Fake(count.clone(),true);
        let task=runtime.spawn(async move { guarded_start(fake,123,guard,Some(Arc::new(session)),rx,ready,updates,None,None,None,None).await });
        assert_eq!(runtime.block_on(verified).unwrap(),Ok(()));
        let owner=crate::server::VerifiedOwner::Client(RunningClient { quit,task:Some(task),result:None,requests:tx });
        let server=tiny_http::Server::http("127.0.0.1:0").unwrap();
        let address=server.server_addr().to_string();
        std::thread::scope(|scope| {
            let child=scope.spawn(|| {
                std::process::Command::new(std::env::var("USERIO_TEST_PYTHON").unwrap())
                    .arg("tests/verified_send_consumer.py").env("USERIO_FIXTURE_PHASE",phase)
                    .env("USERIO_FIXTURE_ROOT",root.path()).env("USERIO_FIXTURE_ADDRESS",&address)
                    .env("PYTHONDONTWRITEBYTECODE","1").output().unwrap()
            });
            while !child.is_finished() {
                if let Some(request)=server.recv_timeout(std::time::Duration::from_millis(200)).unwrap() {
                    crate::server::handle_request(request,&config,Some((&owner,&runtime)));
                }
            }
            let output=child.join().unwrap();
            eprintln!("{}",String::from_utf8_lossy(&output.stdout));
            assert!(output.status.success(),"{}",String::from_utf8_lossy(&output.stderr));
        });
        assert_eq!(count.load(Ordering::SeqCst),1,"phase {phase}");
        drop(server);
        if let crate::server::VerifiedOwner::Client(client)=owner {
            let (reply,done)=tokio::sync::oneshot::channel();
            runtime.block_on(client.requests.send(crate::lifecycle::Command::Stop(reply))).unwrap();
            runtime.block_on(done).unwrap();
            runtime.block_on(client.shutdown()).unwrap();
        } else { unreachable!() }
        drop(updates_tx);
    }
}
