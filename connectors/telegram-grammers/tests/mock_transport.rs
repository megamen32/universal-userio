use grammers_mtsender::InvocationError;
use grammers_tl_types::{enums as e, functions as f, types as t, Deserializable, Identifiable, RemoteCall, Serializable};
use opentele2_grammers::client::Invoker;
use userio_telegram_grammers::operations;
use userio_telegram_grammers::provider::{self, Scope};
mod fixtures;
mod normalize;

struct Mock;

impl Invoker for Mock {
    async fn invoke<R: RemoteCall + Sync>(&self, request: &R) -> Result<R::Return, InvocationError> {
        let bytes = request.to_bytes();
        let id = u32::from_le_bytes(bytes[..4].try_into().unwrap());
        let response = if id == f::messages::GetHistory::CONSTRUCTOR_ID || id == f::messages::GetMessages::CONSTRUCTOR_ID {
            e::messages::Messages::Messages(t::messages::Messages { messages: vec![fixtures::raw_message(Some(fixtures::poll())), fixtures::raw_message(Some(fixtures::document()))], topics: vec![], chats: vec![], users: vec![] }).to_bytes()
        } else if id == f::upload::GetFile::CONSTRUCTOR_ID {
            e::upload::File::File(t::upload::File { r#type: e::storage::FileType::FileUnknown, mtime: 0, bytes: b"example".to_vec() }).to_bytes()
        } else { panic!("unexpected TL request") };
        R::Return::from_bytes(&response).map_err(Into::into)
    }
}

#[tokio::test(flavor = "current_thread")]
async fn tl_requests_use_mocked_transport() {
    let history = operations::history(&Mock, e::InputPeer::PeerSelf, 10).await.unwrap();
    let e::messages::Messages::Messages(history) = history else { panic!("unexpected response") };
    let e::Message::Message(poll_message) = &history.messages[0] else { panic!("missing poll") };
    assert_eq!(normalize::media(poll_message.media.as_ref().unwrap())["options"][0]["votes"],3);
    let e::Message::Message(file_message) = &history.messages[1] else { panic!("missing document") };
    assert_eq!(normalize::media(file_message.media.as_ref().unwrap())["filename"],"synthetic.txt");
    let message = operations::message(&Mock, 1).await.unwrap();
    assert!(matches!(message, e::messages::Messages::Messages(m) if m.messages.len() == 2));
    let location = e::InputFileLocation::InputDocumentFileLocation(t::InputDocumentFileLocation { id:1, access_hash:0, file_reference:vec![], thumb_size:String::new() });
    let file = operations::media(&Mock, location, 0, 4096).await.unwrap();
    assert!(matches!(file, e::upload::File::File(f) if f.bytes == b"example"));
}

#[tokio::test(flavor = "current_thread")]
async fn real_client_reports_dropped_pool_without_network() {
    use grammers_client::Client;
    use grammers_mtsender::SenderPool;
    use grammers_session::storages::MemorySession;
    use std::sync::Arc;
    let pool = SenderPool::new(Arc::new(MemorySession::default()), 1);
    let client = Client::new(pool.handle.clone());
    drop(pool);
    let request = f::messages::GetHistory { peer:e::InputPeer::PeerSelf, offset_id:0,
        offset_date:0, add_offset:0, limit:1, max_id:0, min_id:0, hash:0 };
    let result = client.invoke_in_dc(1, &request).await;
    assert!(matches!(result, Err(InvocationError::Dropped(_))));
}

#[tokio::test(flavor = "current_thread")]
async fn uncached_channel_resolves_through_get_channels_warmup() {
    use grammers_session::storages::MemorySession;
    use std::sync::Arc;
    use userio_telegram_grammers::store;
    let session = Arc::new(MemorySession::default());
    let channel = e::Chat::Channel(t::Channel {
        creator: false, left: false, broadcast: true, verified: false, megagroup: true,
        restricted: false, signatures: false, min: false, scam: false, has_link: false,
        has_geo: false, slowmode_enabled: false, call_active: false, call_not_empty: false,
        fake: false, gigagroup: false, noforwards: false, join_to_send: false, join_request: false,
        forum: false, stories_hidden: false, stories_hidden_min: false, stories_unavailable: false,
        signature_profiles: false, autotranslation: false, broadcast_messages_allowed: false,
        monoforum: false, forum_tabs: false,
        id: 5820283897, access_hash: Some(4242), title: "Synthetic".into(),
        username: None, photo: e::ChatPhoto::Empty, date: 0, restriction_reason: None,
        admin_rights: None, banned_rights: None, default_banned_rights: None,
        participants_count: None, usernames: None, stories_max_id: None, color: None,
        profile_color: None, emoji_status: None, level: None, subscription_until_date: None,
        bot_verification_icon: None, send_paid_messages_stars: None, linked_monoforum_id: None,
        linked_community_id: None,
    });
    let mock = WarmMock(channel);
    struct WarmMock(e::Chat);
    impl Invoker for WarmMock {
        async fn invoke<R: RemoteCall + Sync>(&self, request: &R) -> Result<R::Return, InvocationError> {
            let bytes = request.to_bytes();
            let id = u32::from_le_bytes(bytes[..4].try_into().unwrap());
            let response = if id == f::channels::GetChannels::CONSTRUCTOR_ID {
                e::messages::Chats::Chats(t::messages::Chats { chats: vec![self.0.clone()] }).to_bytes()
            } else if id == f::channels::GetMessages::CONSTRUCTOR_ID {
                e::messages::Messages::ChannelMessages(t::messages::ChannelMessages {
                    messages: vec![fixtures::channel_message_id(Some(fixtures::poll()), 1, 5820283897)],
                    topics: vec![], chats: vec![], users: vec![], count: 1,
                    inexact: false, offset_id_offset: None, pts: 0,
                }).to_bytes()
            } else { panic!("unexpected TL request") };
            R::Return::from_bytes(&response).map_err(Into::into)
        }
    }
    let resolved = store::warm_channel(session.as_ref(), &mock, "-1005820283897").await;
    assert!(resolved.is_ok(), "warmup must resolve the channel");
    let scope = Scope {
        account_ref: "qa".into(),
        peer: e::Peer::Channel(t::PeerChannel { channel_id: 5820283897 }),
        input_peer: resolved.unwrap().into(),
    };
    let message = provider::read(&mock, &scope, "qa", 1).await.unwrap();
    assert_eq!(message["poll"]["question"], "Synthetic question?");
}

#[tokio::test(flavor = "current_thread")]
async fn provider_handles_scoped_poll_and_bytes_without_receipts() {
    let scope = Scope { account_ref:"qa".into(), peer:e::Peer::User(t::PeerUser { user_id:1 }), input_peer:e::InputPeer::User(t::InputPeerUser { user_id:1, access_hash:0 }) };
    let result = provider::history(&Mock, &scope, "qa", 10).await.unwrap();
    assert_eq!(result["messages"][0]["poll"]["question"],"Synthetic question?");
    assert_eq!(result["messages"][0]["poll"]["options"][0]["votes"],3);
    assert!(!result.to_string().contains("recent_voters"));
    assert_eq!(provider::read(&Mock,&scope,"qa",1).await.unwrap()["poll"]["question"],"Synthetic question?");
    let wrong = Scope { account_ref:"qa".into(), peer:e::Peer::User(t::PeerUser { user_id:2 }), input_peer:e::InputPeer::User(t::InputPeerUser { user_id:2, access_hash:0 }) };
    assert!(provider::history(&Mock,&wrong,"qa",10).await.is_err());
    assert!(provider::history(&Mock,&scope,"wrong",10).await.is_err());
    let file = provider::download(&Mock, &scope, "qa", &fixtures::raw_message(Some(fixtures::document())),0).await.unwrap();
    assert_eq!(file["dataBase64"],"ZXhhbXBsZQ==");
    assert!(provider::download(&Mock,&wrong,"qa",&fixtures::raw_message(Some(fixtures::document())),0).await.is_err());
}

#[tokio::test(flavor = "current_thread")]
async fn incoming_photo_is_downloadable_from_its_original_message() {
    let scope = Scope { account_ref:"qa".into(), peer:e::Peer::User(t::PeerUser { user_id:1 }), input_peer:e::InputPeer::User(t::InputPeerUser { user_id:1, access_hash:0 }) };
    let photo = e::MessageMedia::Photo(t::MessageMediaPhoto {
        spoiler:false, live_photo:false, ttl_seconds:None, video:None,
        photo:Some(e::Photo::Photo(t::Photo {has_stickers:false,id:10,access_hash:20,file_reference:vec![],date:1,
            sizes:vec![e::PhotoSize::Size(t::PhotoSize {r#type:"m".into(),w:100,h:100,size:7})],video_sizes:None,dc_id:2})),
    });
    let file = provider::download(&Mock, &scope, "qa", &fixtures::raw_message(Some(photo)), 0).await.unwrap();
    assert_eq!(file["dataBase64"], "ZXhhbXBsZQ==");
    assert_eq!(file["mimeType"], "image/jpeg");
}

#[tokio::test(flavor = "current_thread")]
async fn documents_larger_than_one_chunk_download_without_truncation() {
    use std::sync::Mutex;
    struct Large(Mutex<Vec<i64>>);
    impl Invoker for Large {
        async fn invoke<R: RemoteCall + Sync>(&self, request: &R) -> Result<R::Return, InvocationError> {
            let bytes=request.to_bytes();
            assert_eq!(u32::from_le_bytes(bytes[..4].try_into().unwrap()),f::upload::GetFile::CONSTRUCTOR_ID);
            let request=f::upload::GetFile::from_bytes(&bytes[4..]).unwrap();
            self.0.lock().unwrap().push(request.offset);
            let size=(1_048_576i64+123-request.offset).min(request.limit as i64) as usize;
            let response=e::upload::File::File(t::upload::File {r#type:e::storage::FileType::FileUnknown,mtime:0,bytes:vec![42;size]});
            R::Return::from_bytes(&response.to_bytes()).map_err(Into::into)
        }
    }
    let scope=Scope { account_ref:"qa".into(),peer:e::Peer::User(t::PeerUser {user_id:1}),input_peer:e::InputPeer::User(t::InputPeerUser {user_id:1,access_hash:0}) };
    let mut message=fixtures::raw_message(Some(fixtures::document()));
    let e::Message::Message(m)=&mut message else { panic!() };
    let Some(e::MessageMedia::Document(media))=&mut m.media else { panic!() };
    let Some(e::Document::Document(doc))=&mut media.document else { panic!() };
    doc.size=1_048_576+123;
    let mock=Large(Mutex::new(Vec::new()));
    let file=provider::download(&mock,&scope,"qa",&message,0).await.unwrap();
    assert_eq!(file["bytes"],1_048_576+123);
    assert_eq!(*mock.0.lock().unwrap(),vec![0,1_048_576]);
}

#[tokio::test(flavor = "current_thread")]
async fn service_message_remains_readable_through_the_provider() {
    struct ServiceMock;
    impl Invoker for ServiceMock {
        async fn invoke<R: RemoteCall + Sync>(&self, _: &R) -> Result<R::Return, InvocationError> {
            let service=e::Message::Service(t::MessageService { out:false,mentioned:false,media_unread:false,reactions_are_possible:false,
                silent:false,post:false,legacy:false,id:77,from_id:None,peer_id:e::Peer::User(t::PeerUser {user_id:1}),saved_peer_id:None,
                reply_to:None,date:100,action:e::MessageAction::ChatEditTitle(t::MessageActionChatEditTitle {title:"New title".into()}),reactions:None,ttl_period:None });
            let response=e::messages::Messages::Messages(t::messages::Messages {messages:vec![service],topics:vec![],chats:vec![],users:vec![]});
            R::Return::from_bytes(&response.to_bytes()).map_err(Into::into)
        }
    }
    let scope=Scope { account_ref:"qa".into(),peer:e::Peer::User(t::PeerUser {user_id:1}),input_peer:e::InputPeer::User(t::InputPeerUser {user_id:1,access_hash:0}) };
    assert!(provider::read(&ServiceMock,&scope,"qa",77).await.unwrap()["body"].as_str().unwrap().contains("New title"));
    assert_eq!(provider::history(&ServiceMock,&scope,"qa",10).await.unwrap()["messages"].as_array().unwrap().len(),1);
}

#[tokio::test(flavor = "current_thread")]
async fn oversized_document_is_refused_before_invocation() {
    struct Never;
    impl Invoker for Never {
        async fn invoke<R: RemoteCall + Sync>(&self, _: &R) -> Result<R::Return, InvocationError> { panic!("must not invoke transport") }
    }
    let scope = Scope { account_ref:"qa".into(), peer:e::Peer::User(t::PeerUser { user_id:1 }), input_peer:e::InputPeer::User(t::InputPeerUser { user_id:1,access_hash:0 }) };
    let mut doc = fixtures::raw_message(Some(fixtures::document()));
    let e::Message::Message(m) = &mut doc else { unreachable!() };
    let Some(e::MessageMedia::Document(media)) = &mut m.media else { unreachable!() };
    let Some(e::Document::Document(document)) = &mut media.document else { unreachable!() };
    document.size = 20 * 1_048_576 + 1;
    assert!(matches!(provider::download(&Never,&scope,"qa",&doc,0).await,Err(provider::Error::Unsupported)));
}
