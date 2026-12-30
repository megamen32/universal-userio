//! Disposable lifecycle-to-loopback fixture; never creates a Telegram client.
mod fixtures;
use grammers_mtsender::InvocationError;
use grammers_session::{storages::MemorySession, updates::UpdatesLike};
use grammers_tl_types::{enums as e, functions as f, types as t, Deserializable, Identifiable, RemoteCall, Serializable};
use opentele2_grammers::client::Invoker;
use tokio::sync::{mpsc, oneshot};
use userio_telegram_grammers::{incoming::{consume, Binding}, lifecycle::{serve_with_gap, Command, UpdateEvent}, native::OwnershipGuard};

struct Fake;
impl Invoker for Fake {
    async fn invoke<R: RemoteCall + Sync>(&self, req: &R) -> Result<R::Return, InvocationError> {
        let bytes = req.to_bytes();
        let id = u32::from_le_bytes(bytes[..4].try_into().unwrap());
        let result = if id == f::updates::GetState::CONSTRUCTOR_ID {
            e::updates::State::State(t::updates::State { pts:1,qts:2,date:3,seq:4,unread_count:0 }).to_bytes()
        } else if id == f::users::GetUsers::CONSTRUCTOR_ID {
            let mut user = Vec::new(); 0xb1b8cc83u32.serialize(&mut user);
            (1i32 << 10).serialize(&mut user); 0i32.serialize(&mut user); 123i64.serialize(&mut user);
            vec![e::User::from_bytes(&user).unwrap()].to_bytes()
        } else { panic!("unexpected synthetic request") };
        R::Return::from_bytes(&result).map_err(Into::into)
    }
}

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let args: Vec<String> = std::env::args().collect();
    if matches!(args.get(3).map(String::as_str), Some("map-document"|"map-service")) {
        let message = if args[3] == "map-document" {
            fixtures::raw_message_id(Some(fixtures::document()),78)
        } else {
            e::Message::Service(t::MessageService { out:false,mentioned:false,media_unread:false,reactions_are_possible:false,
                silent:false,post:false,legacy:false,id:79,from_id:None,peer_id:e::Peer::User(t::PeerUser {user_id:1}),saved_peer_id:None,
                reply_to:None,date:100,action:e::MessageAction::ChatEditTitle(t::MessageActionChatEditTitle {title:"New title".into()}),reactions:None,ttl_period:None })
        };
        let update=e::Update::NewMessage(t::UpdateNewMessage {message,pts:1,pts_count:1});
        println!("{}",userio_telegram_grammers::incoming::map_update("telegram:123",None,&update).unwrap());
        return;
    }
    if let Some(root)=args.get(4) {
        match userio_telegram_grammers::incoming::gap_state(std::path::Path::new(root),"telegram:123").unwrap() {
            userio_telegram_grammers::incoming::GapState::Uninitialized=>println!("gap_state=uninitialized"),
            userio_telegram_grammers::incoming::GapState::Incomplete=>println!("gap_incomplete=true"),
        }
    }
    let root = tempfile::tempdir().unwrap();
    let owner_root=args.get(4).map(std::path::Path::new).unwrap_or(root.path());
    let conversation=args.get(5).map(String::as_str).unwrap_or("");
    #[cfg(feature="offline-fixture")]
    if matches!(args.get(3).map(String::as_str),Some("sequence"|"sequence-gap"|"sequence-other"|"sequence-seed"|"guarded-stop"|"guarded-idle"|"guarded-failed"|"guarded-recover"|"guarded-cancel"|"guarded-replay"|"guarded-refuse"|"guarded-config"|"guarded-handover")) || args.get(3).is_some_and(|v|v.starts_with("recover")) {
        use grammers_session::{Session,SessionData,storages::SqliteSession,types::{ChannelState,PeerInfo,UpdateState,UpdatesState}};
        use std::os::unix::fs::PermissionsExt;
        let path=owner_root.join("fixture-stream.sqlite");
        let fresh=!path.exists();
        if fresh {
            let session=SqliteSession::open(&path).await.unwrap();
            let data=SessionData::default();
            let mut dc=data.dc_options.get(&data.home_dc).unwrap().clone(); dc.auth_key=Some([42;256]);
            session.set_home_dc_id(data.home_dc).await.unwrap(); session.set_dc_option(&dc).await.unwrap();
            session.cache_peer(PeerInfo::User { id:123,auth:None,bot:Some(false),is_self:Some(true) }).await.unwrap();
            session.set_update_state(UpdateState::All(UpdatesState { pts:10,qts:1,date:100,seq:1,channels:vec![ChannelState { id:77,pts:9 }] })).await.unwrap();
            drop(session); std::fs::set_permissions(&path,std::fs::Permissions::from_mode(0o600)).unwrap();
        }
        if args[3]=="sequence-seed" { return; }
        let profile=opentele2_core::api::ApiProfile { api_id:1,api_hash:"synthetic".into(),device_model:"test".into(),system_version:"test".into(),app_version:"test".into(),lang_code:"en".into(),system_lang_code:"en".into(),lang_pack:String::new() };
        let owner=userio_telegram_grammers::native::PreparedClient::resume(&profile,owner_root,"telegram:123",&path).await.unwrap();
        let mode=args[3].as_str();
        if mode=="guarded-refuse" { assert!(owner.offline_fixture_guarded("invalid",&args[2],conversation,mode).await.is_err()); println!("startup_refused=true"); return; }
        if mode.starts_with("guarded-") { owner.offline_fixture_guarded(&args[1],&args[2],conversation,mode).await.unwrap(); return; }
        let recovery=mode.starts_with("recover");
        let multi=mode.starts_with("recover-multi") || mode.starts_with("recover-pages");
        let update=e::Update::NewMessage(t::UpdateNewMessage { message:fixtures::raw_message_id(None,if mode.starts_with("recover-pages") {33} else if multi {23} else if recovery {4} else {2}),pts:if multi {14} else if mode=="sequence-gap" {13} else if recovery {12} else {11},pts_count:1 });
        let batch=UpdatesLike::Updates(e::Updates::Updates(t::Updates { updates:vec![update],users:vec![],chats:vec![],date:101,seq:if recovery {3} else {2} }));
        if recovery {
            let result=owner.offline_fixture_recover(conversation,&args[1],&args[2],batch,mode).await;
            if mode!="recover" && mode!="recover-multi" && mode!="recover-pages" { assert!(result.is_err(),"expected rejection"); eprintln!("fixture rejection confirmed"); std::process::exit(1); }
            result.unwrap();
        }
        else { owner.offline_fixture_consume(if mode=="sequence-other" {"2"} else {"1"},conversation,&args[1],&args[2],batch).await.unwrap(); }
        return;
    }
    if args.get(3).map(String::as_str)==Some("sequence-inspect") {
        use grammers_session::{Session,storages::SqliteSession};
        let session=SqliteSession::open(owner_root.join("fixture-stream.sqlite")).await.unwrap();
        let state=session.updates_state().await.unwrap();
        println!("stream_pts={} stream_qts={}",state.pts,state.qts);
        println!("channel_77_pts={}",state.channels.iter().find(|v|v.id==77).map(|v|v.pts).unwrap_or_default());
        return;
    }
    if !matches!(args.get(3).map(String::as_str),Some("normal"|"inspect"|"fail-initial"|"abrupt"|"next"|"gap")) { panic!("unknown fixture mode"); }
    let guard = std::sync::Arc::new(OwnershipGuard::live(owner_root, "telegram:123", &[42u8;256]).unwrap());
    if let Some(value)=userio_telegram_grammers::incoming::delivery_checkpoint(&guard,"telegram:123",conversation).unwrap() { println!("delivery_checkpoint={value}"); }
    let binding = Binding::new(&guard,"telegram:123", "1", conversation, &args[1], &args[2]).unwrap();
    if args.get(3).map(String::as_str)==Some("inspect") { return; }
    if args.get(3).map(String::as_str)==Some("fail-initial") {
        use sha2::{Digest,Sha256};
        let name:String=Sha256::digest(b"telegram:123").iter().map(|b| format!("{b:02x}")).collect();
        std::fs::create_dir(owner_root.join(format!("incoming-gap-{name}"))).unwrap();
    }
    let (updates, rx) = mpsc::channel(1);
    let (events, mut received) = mpsc::channel(1);
    let (commands, requests) = mpsc::channel(1);
    let (ready, verified) = oneshot::channel();
    let message_id=if args.get(3).map(String::as_str)==Some("next") {3} else {2};
    let update = e::Update::NewMessage(t::UpdateNewMessage { message: fixtures::raw_message_id(None,message_id), pts:1, pts_count:1 });
    updates.send(UpdatesLike::Updates(e::Updates::Updates(t::Updates { updates:vec![update], users:vec![], chats:vec![], date:1, seq:1 }))).await.unwrap();
    let task_guard=guard.clone();
    let task = tokio::spawn(async move {
        serve_with_gap(Fake,123,&task_guard,None::<std::sync::Arc<MemorySession>>,requests,ready,rx,Some(events),None).await
    });
    let readiness=verified.await.unwrap();
    if args.get(3).map(String::as_str)==Some("fail-initial") {
        assert_eq!(readiness,Err("gap persistence failed"));
        assert_eq!(task.await.unwrap(),Err("gap persistence failed"));
        assert!(received.try_recv().is_err());
        drop(binding); drop(guard);
        assert!(OwnershipGuard::live(owner_root,"telegram:123",&[42u8;256]).is_ok());
        println!("initial failure observed; owner reacquired");
        return;
    }
    readiness.unwrap();
    if args.get(3).map(String::as_str)==Some("abrupt") { std::process::exit(17); }
    let Some(UpdateEvent::Batch(e::Updates::Updates(batch))) = received.recv().await else { panic!("missing batch") };
    let mut stream = batch.updates.into_iter().map(|update| ("telegram:123".to_string(),update));
    assert_eq!(consume(&binding, &mut stream, || false).unwrap(),1);
    if args.get(3).map(String::as_str)==Some("gap") {
        updates.send(UpdatesLike::MalformedUpdates).await.unwrap();
        assert!(matches!(received.recv().await,Some(UpdateEvent::Gap)));
        assert_eq!(task.await.unwrap(),Err("update gap"));
        return;
    }
    let (done, stopped) = oneshot::channel();
    commands.send(Command::Stop(done)).await.unwrap(); stopped.await.unwrap(); assert_eq!(task.await.unwrap(),Ok(()));
    assert!(updates.is_closed());
}
