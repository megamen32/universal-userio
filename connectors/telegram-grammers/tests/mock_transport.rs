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
    document.size = 1_048_577;
    assert!(matches!(provider::download(&Never,&scope,"qa",&doc,0).await,Err(provider::Error::Unsupported)));
}
