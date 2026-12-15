//! Disposable lifecycle-to-loopback fixture; never creates a Telegram client.
mod fixtures;
use grammers_mtsender::InvocationError;
use grammers_session::{storages::MemorySession, updates::UpdatesLike};
use grammers_tl_types::{enums as e, functions as f, types as t, Deserializable, Identifiable, RemoteCall, Serializable};
use opentele2_grammers::client::Invoker;
use tokio::sync::{mpsc, oneshot};
use userio_telegram_grammers::{incoming::{consume, Binding}, lifecycle::{serve, Command, UpdateEvent}, native::OwnershipGuard};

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
    let binding = Binding::new("telegram:123", "1", &args[1], &args[2]).unwrap();
    let root = tempfile::tempdir().unwrap();
    let guard = OwnershipGuard::live(root.path(), "telegram:123", &[42u8;256]).unwrap();
    let (updates, rx) = mpsc::channel(1);
    let (events, mut received) = mpsc::channel(1);
    let (commands, requests) = mpsc::channel(1);
    let (ready, verified) = oneshot::channel();
    let update = e::Update::NewMessage(t::UpdateNewMessage { message: fixtures::raw_message_id(None,2), pts:1, pts_count:1 });
    updates.send(UpdatesLike::Updates(e::Updates::Updates(t::Updates { updates:vec![update], users:vec![], chats:vec![], date:1, seq:1 }))).await.unwrap();
    let task = tokio::spawn(async move {
        serve(Fake,123,&guard,None::<std::sync::Arc<MemorySession>>,requests,ready,rx,Some(events)).await;
    });
    verified.await.unwrap().unwrap();
    let Some(UpdateEvent::Batch(e::Updates::Updates(batch))) = received.recv().await else { panic!("missing batch") };
    let mut stream = batch.updates.into_iter().map(|update| ("telegram:123".to_string(),update));
    assert_eq!(consume(&binding, &mut stream, || false).unwrap(),1);
    let (done, stopped) = oneshot::channel();
    commands.send(Command::Stop(done)).await.unwrap(); stopped.await.unwrap(); task.await.unwrap();
    assert!(updates.is_closed());
}
