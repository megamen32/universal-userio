use grammers_mtsender::InvocationError;
use grammers_tl_types::{enums as e, functions as f, types as t, Deserializable, Identifiable, RemoteCall, Serializable};
use opentele2_grammers::client::Invoker;
use userio_telegram_grammers::operations;

struct Mock;

impl Invoker for Mock {
    async fn invoke<R: RemoteCall + Sync>(&self, request: &R) -> Result<R::Return, InvocationError> {
        let bytes = request.to_bytes();
        let id = u32::from_le_bytes(bytes[..4].try_into().unwrap());
        let response = if id == f::messages::GetHistory::CONSTRUCTOR_ID || id == f::messages::GetMessages::CONSTRUCTOR_ID {
            e::messages::Messages::Messages(t::messages::Messages { messages: vec![e::Message::Empty(t::MessageEmpty { id: 1, peer_id: None })], topics: vec![], chats: vec![], users: vec![] }).to_bytes()
        } else if id == f::upload::GetFile::CONSTRUCTOR_ID {
            e::upload::File::File(t::upload::File { r#type: e::storage::FileType::FileUnknown, mtime: 0, bytes: b"synthetic".to_vec() }).to_bytes()
        } else { panic!("unexpected TL request") };
        R::Return::from_bytes(&response).map_err(Into::into)
    }
}

#[tokio::test(flavor = "current_thread")]
async fn tl_requests_use_mocked_transport() {
    let history = operations::history(&Mock, e::InputPeer::PeerSelf, 10).await.unwrap();
    assert!(matches!(history, e::messages::Messages::Messages(m) if m.messages.len() == 1));
    let message = operations::message(&Mock, 1).await.unwrap();
    assert!(matches!(message, e::messages::Messages::Messages(m) if m.messages.len() == 1));
    let location = e::InputFileLocation::InputDocumentFileLocation(t::InputDocumentFileLocation { id:1, access_hash:0, file_reference:vec![], thumb_size:String::new() });
    let file = operations::media(&Mock, location, 0, 4096).await.unwrap();
    assert!(matches!(file, e::upload::File::File(f) if f.bytes == b"synthetic"));
}
