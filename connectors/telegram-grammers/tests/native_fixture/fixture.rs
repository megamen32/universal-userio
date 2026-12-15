#[path = "../fixtures.rs"] mod fixtures;
use grammers_mtsender::InvocationError;
use grammers_tl_types::{enums as e, functions as f, types as t, Deserializable, Identifiable, RemoteCall, Serializable};
use opentele2_grammers::client::Invoker;
use serde_json::{json, Value};
use std::io::Read;
use tiny_http::{Response,Server,StatusCode};
use userio_telegram_grammers::{native_http::{NativeHttp, StoredProjection}, provider::Scope};

struct SyntheticStore { chat:Value, message:Value }
impl StoredProjection for SyntheticStore {
    fn chat(&self,id:&str)->Option<Value> { (self.chat["id"]==id).then(|| self.chat.clone()) }
    fn message(&self,id:&str)->Option<Value> { (self.message["message_id"]==id).then(|| self.message.clone()) }
}

struct Mock;
impl Invoker for Mock {
    async fn invoke<R: RemoteCall + Sync>(&self, request: &R) -> Result<R::Return, InvocationError> {
        let bytes = request.to_bytes();
        let id = u32::from_le_bytes(bytes[..4].try_into().unwrap());
        let response = if id == f::messages::GetHistory::CONSTRUCTOR_ID {
            e::messages::Messages::Messages(t::messages::Messages { messages:vec![fixtures::raw_message(Some(fixtures::poll())),fixtures::raw_message_id(Some(fixtures::document()),2)], topics:vec![], chats:vec![], users:vec![] }).to_bytes()
        } else if id == f::messages::GetMessages::CONSTRUCTOR_ID {
            e::messages::Messages::Messages(t::messages::Messages { messages:vec![fixtures::raw_message(Some(fixtures::poll())),fixtures::raw_message_id(Some(fixtures::document()),2)], topics:vec![], chats:vec![], users:vec![] }).to_bytes()
        } else if id == f::upload::GetFile::CONSTRUCTOR_ID {
            e::upload::File::File(t::upload::File { r#type:e::storage::FileType::FileUnknown, mtime:0, bytes:b"example".to_vec() }).to_bytes()
        } else { panic!("unexpected synthetic request") };
        R::Return::from_bytes(&response).map_err(Into::into)
    }
}

fn main() {
    let account = std::env::var("USERIO_TEST_ACCOUNT").unwrap();
    let stored = SyntheticStore { chat:serde_json::from_str(&std::env::var("USERIO_TEST_CHAT_PROJECTION").unwrap()).unwrap(), message:serde_json::from_str(&std::env::var("USERIO_TEST_MESSAGE_PROJECTION").unwrap()).unwrap() };
    let native = NativeHttp { invoker:Mock, scope:Scope { account_ref:account, peer:e::Peer::User(t::PeerUser { user_id:1 }), input_peer:e::InputPeer::User(t::InputPeerUser { user_id:1,access_hash:0 }) }, chat_id:std::env::var("USERIO_TEST_CHAT").unwrap(), peer_id:"1".into(), stored };
    let runtime = tokio::runtime::Builder::new_current_thread().build().unwrap();
    let server = Server::http("127.0.0.1:0").unwrap();
    println!("{}",server.server_addr());
    for mut req in server.incoming_requests() {
        let allowed = req.headers().iter().any(|h| h.field.equiv("Authorization") && h.value.as_str()=="Bearer synthetic-token");
        let (status,body) = if !allowed { (401,json!({})) } else if req.url()=="/v1/capabilities" && req.method().as_str()=="GET" { (200,json!({"version":1,"capabilities":["channels.read","download"]})) } else if req.url()=="/v1/execute" && req.method().as_str()=="POST" {
            let mut data=Vec::new(); let _=req.as_reader().take(65537).read_to_end(&mut data);
            let value:Value=serde_json::from_slice(&data).unwrap_or(Value::Null);
            (200,runtime.block_on(native.execute(&value)))
        } else { (404,json!({})) };
        let _=req.respond(Response::from_string(body.to_string()).with_status_code(StatusCode(status)));
    }
}
