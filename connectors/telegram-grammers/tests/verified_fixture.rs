#[path="fixtures.rs"] mod fixtures;
mod group_create_transport;
mod forum_topics_transport;
use grammers_mtsender::InvocationError;
use grammers_tl_types::{enums as e,functions as f,types as t,Deserializable,Identifiable,RemoteCall,Serializable};
use grammers_session::{Session,storages::MemorySession,types::{PeerAuth,PeerInfo}};
use opentele2_grammers::client::Invoker;
use std::sync::Arc;

struct Synthetic(std::sync::atomic::AtomicBool);

fn history_poll() -> e::MessageMedia {
    let e::MessageMedia::Poll(mut poll) = fixtures::acceptance_poll(false) else {
        unreachable!()
    };
    let e::Poll::Poll(native) = &poll.poll;
    let e::PollAnswer::Answer(spring) = &native.answers[0] else { unreachable!() };
    let e::PollResults::Results(results) = &mut poll.results;
    results.recent_voters = Some(vec![e::Peer::User(t::PeerUser { user_id: 314159 })]);
    let updated = std::env::var_os("USERIO_TEST_HISTORY_UPDATED")
        .is_some_and(|path| std::path::Path::new(&path).is_file());
    if !updated {
        results.results.as_mut().unwrap().retain_mut(|row| {
            let e::PollAnswerVoters::Voters(row) = row;
            if row.option != spring.option {
                return false;
            }
            row.voters = Some(0);
            true
        });
        results.total_voters = None;
    }
    e::MessageMedia::Poll(poll)
}
impl Invoker for Synthetic {
    async fn invoke<R:RemoteCall+Sync>(&self,request:&R)->Result<R::Return,InvocationError> {
        let bytes=request.to_bytes();
        let id=u32::from_le_bytes(bytes[..4].try_into().unwrap());
        if std::env::var_os("USERIO_TEST_POLL_READ_ONLY").is_some()
            && ![f::updates::GetState::CONSTRUCTOR_ID, f::users::GetUsers::CONSTRUCTOR_ID, f::channels::GetMessages::CONSTRUCTOR_ID].contains(&id) {
            panic!("unexpected poll fixture operation");
        }
        if std::env::var_os("USERIO_TEST_HISTORY_PAGE").is_some()
            && ![f::updates::GetState::CONSTRUCTOR_ID, f::users::GetUsers::CONSTRUCTOR_ID, f::messages::GetDialogs::CONSTRUCTOR_ID, f::messages::GetHistory::CONSTRUCTOR_ID].contains(&id) {
            panic!("unexpected history fixture operation (including ACK or send)");
        }
        if std::env::var_os("USERIO_TEST_CONTACT_RESOLVE").is_some()
            && ![f::updates::GetState::CONSTRUCTOR_ID, f::users::GetUsers::CONSTRUCTOR_ID, f::contacts::ResolveUsername::CONSTRUCTOR_ID].contains(&id) {
            panic!("unexpected contact fixture operation (including send or contact import)");
        }
        if let Ok(path)=std::env::var("USERIO_TEST_INVOCATIONS") {
            use std::io::Write;
            let mut log=std::fs::OpenOptions::new().create(true).append(true).open(path).unwrap();
            writeln!(log,"{id:08x}").unwrap();
        }
        if std::env::var_os("USERIO_TEST_FORUM_TOPICS").is_some() {
            if let Some(response) = forum_topics_transport::invoke(id, &bytes[4..]) {
                return response.and_then(|body| R::Return::from_bytes(&body).map_err(Into::into));
            }
        }
        if std::env::var_os("USERIO_TEST_GROUP_CREATE").is_some() {
            if let Some(response) = group_create_transport::invoke(id, &bytes[4..], &self.0) {
                return response.and_then(|body| R::Return::from_bytes(&body).map_err(Into::into));
            }
        }
        if let Ok(path)=std::env::var("USERIO_TEST_WATCH_STATE") {
            let mode=std::fs::read_to_string(&path).unwrap();
            let health=[f::updates::GetState::CONSTRUCTOR_ID, f::users::GetUsers::CONSTRUCTOR_ID].contains(&id);
            if mode=="dead" && (health || id==f::messages::GetHistory::CONSTRUCTOR_ID) {
                panic!("synthetic actor ended after verified startup");
            }
            if health && mode=="startup_fail" {
                std::fs::write(&path,"startup_failed").unwrap();
                return Err(InvocationError::Dropped("synthetic initial connection failed"));
            }
            if health && mode=="one_timeout" {
                std::fs::write(&path,"up").unwrap();
                return std::future::pending().await;
            }
            if health && mode=="silent" {
                return std::future::pending().await;
            }
            if id==f::messages::GetHistory::CONSTRUCTOR_ID && mode=="silent" {
                return Err(InvocationError::Dropped("synthetic disconnected provider"));
            }
        }
        let result=if id==f::updates::GetState::CONSTRUCTOR_ID {
            e::updates::State::State(t::updates::State { pts:1,qts:2,date:3,seq:4,unread_count:0 }).to_bytes()
        } else if id==f::users::GetUsers::CONSTRUCTOR_ID {
            let mut user=Vec::new(); 0xb1b8cc83u32.serialize(&mut user); (1i32<<10).serialize(&mut user);
            0i32.serialize(&mut user); 123i64.serialize(&mut user);
            vec![e::User::from_bytes(&user).unwrap()].to_bytes()
        } else if id==f::contacts::ResolveUsername::CONSTRUCTOR_ID {
            assert!(std::env::var_os("USERIO_TEST_CONTACT_RESOLVE").is_some());
            let request=f::contacts::ResolveUsername::from_bytes(&bytes[4..]).unwrap();
            assert!(request.referer.is_none());
            let error=match request.username.as_str() {
                "nonexistent_peer"=>Some((400,"USERNAME_NOT_OCCUPIED")),
                "invalid_peer"=>Some((400,"USERNAME_INVALID")),
                "provider_failure"=>Some((500,"INTERNAL")),
                "synthetic_peer"=>None,
                _=>panic!("unexpected username"),
            };
            if let Some((code,name))=error {
                return Err(InvocationError::Rpc(grammers_mtsender::RpcError {
                    code,name:name.into(),value:None,caused_by:None,
                }));
            }
            let mut user=Vec::new();
            0xb1b8cc83u32.serialize(&mut user);
            15i32.serialize(&mut user); 0i32.serialize(&mut user);
            99i64.serialize(&mut user); 456i64.serialize(&mut user);
            "Synthetic".to_string().serialize(&mut user);
            "Contact".to_string().serialize(&mut user);
            "synthetic_peer".to_string().serialize(&mut user);
            e::contacts::ResolvedPeer::Peer(t::contacts::ResolvedPeer {
                peer:e::Peer::User(t::PeerUser { user_id:99 }),
                chats:vec![],users:vec![e::User::from_bytes(&user).unwrap()],
            }).to_bytes()
        } else if id==f::messages::GetDialogs::CONSTRUCTOR_ID {
            assert!(std::env::var_os("USERIO_TEST_HISTORY_PAGE").is_some());
            let request=f::messages::GetDialogs::from_bytes(&bytes[4..]).unwrap();
            assert!(request.limit > 0 && request.limit <= 100 && request.hash==0);
            let mut user=Vec::new(); 0xb1b8cc83u32.serialize(&mut user); (1i32<<0).serialize(&mut user);
            0i32.serialize(&mut user); 99i64.serialize(&mut user); 456i64.serialize(&mut user);
            let mut unrelated=Vec::new(); 0xb1b8cc83u32.serialize(&mut unrelated); (1i32<<0).serialize(&mut unrelated);
            0i32.serialize(&mut unrelated); 177i64.serialize(&mut unrelated); 999i64.serialize(&mut unrelated);
            let e::Message::Message(mut private_summary)=fixtures::raw_message_id(None,900) else { unreachable!() };
            private_summary.peer_id=e::Peer::User(t::PeerUser {user_id:177});
            private_summary.message="synthetic-unrelated-dialog-never-exposed".into();
            e::messages::Dialogs::Dialogs(t::messages::Dialogs {
                dialogs:vec![],messages:vec![e::Message::Message(private_summary)],chats:vec![],
                users:vec![e::User::from_bytes(&unrelated).unwrap(),e::User::from_bytes(&user).unwrap()]
            }).to_bytes()
        } else if id==f::messages::GetHistory::CONSTRUCTOR_ID {
            let request=f::messages::GetHistory::from_bytes(&bytes[4..]).unwrap();
            if std::env::var_os("USERIO_TEST_HISTORY_PAGE").is_some() && request.limit==50 {
                assert!(matches!(request.peer,e::InputPeer::User(t::InputPeerUser { user_id:99,access_hash:456 })));
                let e::Message::Message(mut message)=fixtures::raw_message_id(None,8) else { unreachable!() };
                message.date=1700000008;
                message.message="latest native message".into();
                message.peer_id=e::Peer::User(t::PeerUser {user_id:99});
                e::messages::Messages::Messages(t::messages::Messages { messages:vec![e::Message::Message(message)],topics:vec![],chats:vec![],users:vec![] }).to_bytes()
            } else if std::env::var_os("USERIO_TEST_HISTORY_PAGE").is_some() {
                assert_eq!(request.limit,1);
                assert!(matches!(request.peer,e::InputPeer::User(t::InputPeerUser { user_id:99,access_hash:456 })));
                let messages=match request.offset_id {
                    0|8=> {
                        let id=if request.offset_id==0 {8} else {7};
                        let media = (id == 8).then(history_poll);
                        let e::Message::Message(mut message)=fixtures::raw_message_id(media,id) else { unreachable!() };
                        message.out=id==7;
                        message.from_id=if id==7 && std::env::var_os("USERIO_TEST_HISTORY_SEND_AS").is_some() {Some(e::Peer::Channel(t::PeerChannel {channel_id:42}))} else {None};
                        message.date=1700000000+id;
                        message.message=if id==8 {"latest native message".into()} else {"previous native message".into()};
                        message.peer_id=e::Peer::User(t::PeerUser { user_id:99 });
                        vec![e::Message::Message(message)]
                    },
                    7=>vec![],
                    _=>panic!("invalid native history cursor"),
                };
                e::messages::Messages::Messages(t::messages::Messages { messages,topics:vec![],chats:vec![],users:vec![] }).to_bytes()
            } else if matches!(request.peer,e::InputPeer::User(t::InputPeerUser { user_id:99,.. })) {
                assert_eq!(request.limit,50);
                let e::Message::Message(mut message)=fixtures::raw_message(None) else { unreachable!() };
                message.id=7; message.out=true; message.message="synthetic reply".into();
                message.peer_id=e::Peer::User(t::PeerUser { user_id:99 });
                e::messages::Messages::Messages(t::messages::Messages { messages:vec![e::Message::Message(message)],topics:vec![],chats:vec![],users:vec![] }).to_bytes()
            } else {
                assert_eq!(request.limit,50);
                assert!(matches!(request.peer,e::InputPeer::Channel(t::InputPeerChannel { channel_id:42,access_hash:123 })), "unexpected history peer: {:?}", request.peer);
                let e::Message::Message(mut message)=fixtures::raw_message(Some(fixtures::poll())) else { unreachable!() };
                message.peer_id=e::Peer::Channel(t::PeerChannel { channel_id:42 });
                e::messages::Messages::Messages(t::messages::Messages { messages:vec![e::Message::Message(message)],topics:vec![],chats:vec![],users:vec![] }).to_bytes()
            }
        } else if id==f::messages::SendMessage::CONSTRUCTOR_ID {
            let request=f::messages::SendMessage::from_bytes(&bytes[4..]).unwrap();
            assert_eq!(request.message,"synthetic reply");
            // Each send records its own anchor, so one process serves ordinary and anchored sends.
            if let Some(reply_to)=request.reply_to.as_ref() {
                let e::InputReplyTo::Message(anchor)=reply_to else { panic!("message reply expected") };
                let path=std::env::var("USERIO_TEST_REPLY_EFFECTS").unwrap_or_else(|_| panic!("unexpected reply_to: {anchor:?}"));
                use std::io::Write;
                writeln!(std::fs::OpenOptions::new().create(true).append(true).open(path).unwrap(),"{}/{:?}",anchor.reply_to_msg_id,anchor.top_msg_id).unwrap();
            }
            assert!(matches!(request.peer,e::InputPeer::Channel(t::InputPeerChannel { channel_id:42,access_hash:123 }) | e::InputPeer::User(t::InputPeerUser { user_id:99,access_hash:456 })));
            if std::env::var("USERIO_TEST_DRAFT_EXIT").ok().as_deref()==Some("before") { std::process::exit(73); }
            if let Ok(path)=std::env::var("USERIO_TEST_DRAFT_EFFECTS") { use std::io::Write; writeln!(std::fs::OpenOptions::new().create(true).append(true).open(path).unwrap(),"effect").unwrap(); }
            if let Ok(path)=std::env::var("USERIO_TEST_WATCH_STATE") {
                if std::fs::read_to_string(&path).unwrap()=="blocked_write" {
                    loop {
                        match std::fs::read_to_string(&path).unwrap().as_str() {
                            "blocked_write"=>tokio::time::sleep(std::time::Duration::from_millis(10)).await,
                            "release_unknown"=>panic!("synthetic actor ended after exactly one admission"),
                            _=>panic!("unexpected fixture write state"),
                        }
                    }
                }
            }
            if std::env::var("USERIO_TEST_DRAFT_EXIT").ok().as_deref()==Some("after") { std::process::exit(74); }
            if matches!(request.peer,e::InputPeer::User(_)) {
                e::Updates::UpdateShortSentMessage(t::UpdateShortSentMessage { out:true,id:77,pts:1,pts_count:1,date:1,media:None,entities:None,ttl_period:None }).to_bytes()
            } else {
                e::Updates::Updates(t::Updates { updates:vec![e::Update::MessageId(t::UpdateMessageId { id:77,random_id:request.random_id })], users:vec![],chats:vec![],date:0,seq:0 }).to_bytes()
            }
        } else if id==f::messages::SendReaction::CONSTRUCTOR_ID {
            let request=f::messages::SendReaction::from_bytes(&bytes[4..]).unwrap();
            assert_eq!(request.msg_id,1);
            assert_eq!(request.reaction,Some(vec![e::Reaction::Emoji(t::ReactionEmoji { emoticon:"❤️".into() }),e::Reaction::Emoji(t::ReactionEmoji { emoticon:"👍".into() })]));
            if std::env::var("USERIO_TEST_REACTION_EXIT").ok().as_deref()==Some("before") { std::process::exit(71); }
            if let Ok(path)=std::env::var("USERIO_TEST_EFFECTS") {
                use std::io::Write;
                writeln!(std::fs::OpenOptions::new().create(true).append(true).open(path).unwrap(),"effect").unwrap();
            }
            if std::env::var("USERIO_TEST_REACTION_EXIT").ok().as_deref()==Some("after") { std::process::exit(72); }
            if std::env::var("USERIO_TEST_NO_READBACK").is_err() { self.0.store(true,std::sync::atomic::Ordering::SeqCst); }
            e::Updates::TooLong.to_bytes()
        } else if id==f::upload::GetFile::CONSTRUCTOR_ID {
            e::upload::File::File(t::upload::File { r#type:e::storage::FileType::FileUnknown,mtime:0,bytes:b"example".to_vec() }).to_bytes()
        } else if id==f::channels::GetMessages::CONSTRUCTOR_ID {
            let request=f::channels::GetMessages::from_bytes(&bytes[4..]).unwrap();
            assert!(matches!(request.channel,e::InputChannel::Channel(t::InputChannel { channel_id:42,access_hash:123 })));
            let document_id=match request.id.as_slice() { [e::InputMessage::Id(t::InputMessageId { id:2|4 })]=>if let e::InputMessage::Id(t::InputMessageId { id })=&request.id[0] { *id } else { unreachable!() }, _=>0 };
            let poll_read = if std::env::var_os("USERIO_TEST_POLL_READ_ONLY").is_some() {
                match request.id.as_slice() { [e::InputMessage::Id(t::InputMessageId { id: 10|11 })] => Some(if let e::InputMessage::Id(t::InputMessageId { id })=&request.id[0] {*id} else {unreachable!()}), _=>panic!("unexpected poll id") }
            } else { None };
            let e::Message::Message(mut message)=(if let Some(id)=poll_read { fixtures::raw_message_id(Some(fixtures::acceptance_poll(id==11)),id) } else if document_id>0 { fixtures::raw_message_id(Some(fixtures::document()),document_id) } else { fixtures::raw_message(Some(fixtures::poll())) }) else { unreachable!() };
            message.peer_id=e::Peer::Channel(t::PeerChannel { channel_id:42 });
            if std::env::var_os("USERIO_TEST_REPLY_ANCHOR").is_some()
                && matches!(request.id.as_slice(),[e::InputMessage::Id(t::InputMessageId {id:1})]) {
                message.id=1;
                message.message="anchor text".into();
                message.reply_markup=Some(e::ReplyMarkup::ReplyInlineMarkup(t::ReplyInlineMarkup {
                    force_reply:false,
                    rows:vec![e::KeyboardInlineButtonRow::Row(t::KeyboardInlineButtonRow {buttons:vec![e::KeyboardInlineButton::Button(t::KeyboardInlineButton {
                        style:None,text:"Open".into(),r#type:e::InlineButtonType::Callback(t::InlineButtonTypeCallback {requires_password:false,data:b"open".to_vec()}),
                    })]})],
                }));
            }
            if document_id==0 {
                let reaction=|emoji:&str,order:i32| e::ReactionCount::Count(t::ReactionCount { chosen_order:Some(order),reaction:e::Reaction::Emoji(t::ReactionEmoji { emoticon:emoji.into() }),count:1 });
                let mut results=vec![reaction("❤️",0)];
                if self.0.load(std::sync::atomic::Ordering::SeqCst) { results.push(reaction("👍",1)); }
                message.reactions=Some(e::MessageReactions::Reactions(t::MessageReactions { min:std::env::var("USERIO_TEST_INCOMPLETE").is_ok(),can_see_list:false,reactions_as_tags:false,results,recent_reactions:None,top_reactors:None }));
            }
            e::messages::Messages::Messages(t::messages::Messages { messages:vec![e::Message::Message(message)],topics:vec![],chats:vec![],users:vec![] }).to_bytes()
        } else if id==f::messages::GetBotCallbackAnswer::CONSTRUCTOR_ID {
            let request=f::messages::GetBotCallbackAnswer::from_bytes(&bytes[4..]).unwrap();
            assert_eq!(request.msg_id,1);
            assert_eq!(request.data.as_deref(),Some(&b"open"[..]));
            if let Ok(path)=std::env::var("USERIO_TEST_BUTTON_EFFECTS") {use std::io::Write;writeln!(std::fs::OpenOptions::new().create(true).append(true).open(path).unwrap(),"effect").unwrap();}
            e::messages::BotCallbackAnswer::Answer(t::messages::BotCallbackAnswer {alert:false,has_url:false,native_ui:false,message:Some("ok".into()),url:None,cache_time:0}).to_bytes()
        } else { panic!("unexpected request: no vote or read mark allowed") };
        R::Return::from_bytes(&result).map_err(Into::into)
    }
}
fn main() {
    let started=std::time::Instant::now();
    let watch_fixture=std::env::var_os("USERIO_TEST_WATCH_STATE").is_some();
    let minimum=if watch_fixture { std::time::Duration::from_secs(2) } else { std::time::Duration::ZERO };
    let runtime=tokio::runtime::Builder::new_current_thread().enable_time().build().unwrap();
    let session=Arc::new(MemorySession::default());
    runtime.block_on(session.cache_peer(PeerInfo::Channel { id:42,auth:Some(PeerAuth::from_hash(123)),kind:None })).unwrap();
    if std::env::var_os("USERIO_TEST_HISTORY_COLD").is_none() {
    runtime.block_on(session.cache_peer(PeerInfo::User { id:99,auth:Some(PeerAuth::from_hash(456)),bot:Some(false),is_self:Some(false) })).unwrap();
    }
    let config=userio_telegram_grammers::store::Config::from_environment().unwrap();
    let locks=std::path::Path::new(&config.db).parent().unwrap();
    let generation_fence=Arc::new(userio_telegram_grammers::native::OwnershipGuard::live(locks,&config.account,&[42u8;256]).unwrap());
    // Mirror the native executable's pre-bound socket in this one offline
    // fixture. Report its address through private scratch, never stdout
    // until verification succeeds.
    let prebound=if watch_fixture {
        let server=tiny_http::Server::http("127.0.0.1:0").unwrap();
        let path=std::env::var("USERIO_TEST_WATCH_BOUND_ADDR").unwrap();
        std::fs::write(path,server.server_addr().to_string()).unwrap();
        Some(server)
    } else {None};
    let runner=match runtime.block_on(userio_telegram_grammers::lifecycle::launch_with_fence(Synthetic(std::sync::atomic::AtomicBool::new(false)),123,generation_fence.clone(),session)) {
        Ok(value)=>value,
        Err(_) if watch_fixture=>{
            drop(prebound);
            userio_telegram_grammers::server::retire_failed_generation(Some(runtime),Some(generation_fence),started,minimum,"verified_initial_connection_failed")
        },
        Err(error)=>panic!("synthetic verification failed: {error}"),
    };
    let owner=userio_telegram_grammers::server::VerifiedOwner::Synthetic(runner);
    let server=prebound.unwrap_or_else(||tiny_http::Server::http("127.0.0.1:0").unwrap());
    let result=userio_telegram_grammers::server::serve_composed(server,config,&runtime,owner);
    userio_telegram_grammers::server::finish_verified_runtime(result,runtime,generation_fence,started,minimum).unwrap();
}
