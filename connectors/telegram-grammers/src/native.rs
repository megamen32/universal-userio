use grammers_client::Client;
use grammers_mtsender::{SenderPool, SenderPoolHandle};
use grammers_session::storages::MemorySession;
use opentele2_core::api::ApiProfile;
use std::sync::Arc;
use sha2::{Digest, Sha256};
use std::os::unix::fs::OpenOptionsExt;
use grammers_session::{Session, types::{PeerId, PeerInfo}, storages::SqliteSession};
use rusqlite::{Connection, OpenFlags};
pub(crate) async fn init_sqlite() -> Result<(), &'static str> {
    static INIT:tokio::sync::OnceCell<()>=tokio::sync::OnceCell::const_new();
    INIT.get_or_try_init(|| async {
        SqliteSession::open(":memory:").await.map_err(|_| "sqlite unavailable")?;
        Ok(())
    }).await.map(|_| ())
}

pub struct OwnershipGuard { files:Vec<std::fs::File>, account:String, directory:std::path::PathBuf }

pub(crate) fn lock_file(directory: &std::path::Path, name: &str, shared: bool) -> std::io::Result<std::fs::File> {
    use std::os::unix::fs::DirBuilderExt;
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(directory)?;
    let file = std::fs::OpenOptions::new().read(true).write(true).create(true).truncate(false)
        .mode(0o600).custom_flags(0x20000).open(directory.join(name))?;
    if !file.metadata()?.is_file() { return Err(std::io::Error::other("ownership_lock_not_regular")); }
    if shared { file.try_lock_shared()?; } else { file.try_lock()?; }
    Ok(file)
}

/// Owners of one directory start together; the admission mutex is held for
/// microseconds, so wait instead of spending a supervisor restart.
fn wait_lock(directory: &std::path::Path, name: &str) -> std::io::Result<std::fs::File> {
    for _ in 0..200 {
        match lock_file(directory, name, false) {
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            other => return other,
        }
    }
    lock_file(directory, name, false)
}

fn release_admission(mutex: std::fs::File, opposing: std::fs::File) -> std::io::Result<()> {
    // A concurrent fork can retain the open descriptions until exec.
    opposing.unlock()?;
    mutex.unlock()?;
    Ok(())
}

#[cfg(test)]
mod admission_tests {
    use super::*;
    #[tokio::test]
    async fn closed_actor_is_finished_even_while_transport_teardown_is_pending() {
        // No provider or running sender pool: explicit channels distinguish
        // ordinary active admission from a receiver that has ended while the
        // outer transport task is still waiting on its teardown.
        let pool=SenderPool::with_configuration(Arc::new(MemorySession::default()),1,Default::default());
        let (requests, receiver)=tokio::sync::mpsc::channel(1);
        let (close_actor, close_rx)=tokio::sync::oneshot::channel::<()>();
        let (closed, closed_rx)=tokio::sync::oneshot::channel::<()>();
        let (finish, finish_rx)=tokio::sync::oneshot::channel::<()>();
        let task=tokio::spawn(async move {
            close_rx.await.unwrap();
            drop(receiver);
            closed.send(()).unwrap();
            let _=finish_rx.await;
            Ok(())
        });
        let mut client=RunningClient { quit:pool.handle.thin.clone(), task:Some(task), result:None, requests };
        assert!(!client.actor_finished(), "a live command receiver is not a failure");
        close_actor.send(()).unwrap();
        closed_rx.await.unwrap();
        assert!(client.requests.is_closed());
        assert!(!client.task.as_ref().unwrap().is_finished(), "the transport teardown must still be pending");
        assert!(client.actor_finished(), "a closed command receiver is proven actor death, even before transport teardown completes");
        finish.send(()).unwrap();
        client.task.take().unwrap().await.unwrap().unwrap();
    }
    #[tokio::test]
    async fn shutdown_returns_worker_outcome() {
        let success=tokio::spawn(async { Ok(()) });
        assert_eq!(wait_shutdown(success).await,Ok(()));
        let failed=tokio::spawn(async { Err("gap persistence failed") });
        assert_eq!(wait_shutdown(failed).await,Err("gap persistence failed"));
    }
    #[test]
    fn admission_waits_for_a_concurrent_owner_of_the_same_directory() {
        let directory=tempfile::tempdir().unwrap();
        let mutex=lock_file(directory.path(),"admission-mutex.lock",false).unwrap();
        let releaser=mutex.try_clone().unwrap();
        std::thread::spawn(move || { std::thread::sleep(std::time::Duration::from_millis(150)); let _=releaser.unlock(); });
        let started=std::time::Instant::now();
        let owner=OwnershipGuard::live(directory.path(),"telegram:1",&[42;256]).unwrap();
        assert!(started.elapsed()>=std::time::Duration::from_millis(100) && owner.matches(1));
    }
    #[test]
    fn release_unlocks_even_when_a_fork_inherits_descriptors() {
        let directory=tempfile::tempdir().unwrap();
        let mutex=lock_file(directory.path(),"admission-mutex.lock",false).unwrap();
        let opposing=lock_file(directory.path(),"unknown-admission.lock",false).unwrap();
        let inherited=(mutex.try_clone().unwrap(),opposing.try_clone().unwrap());
        release_admission(mutex,opposing).unwrap();
        assert!(lock_file(directory.path(),"admission-mutex.lock",false).is_ok());
        assert!(lock_file(directory.path(),"unknown-admission.lock",false).is_ok());
        drop(inherited);
    }
}

pub(crate) fn hash(bytes: &[u8]) -> String { Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect() }

pub(crate) struct CandidateGuard(Vec<std::fs::File>);
impl CandidateGuard {
    pub(crate) fn acquire(directory:&std::path::Path,account:&str)->std::io::Result<Self> {
        let digits=account.strip_prefix("telegram:").unwrap_or("");
        if digits.is_empty() || digits.starts_with('0') || !digits.bytes().all(|b| b.is_ascii_digit()) {
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput,"invalid account"));
        }
        let mutex=lock_file(directory,"admission-mutex.lock",false)?;
        let opposing=lock_file(directory,"unknown-admission.lock",false)?;
        let admission=lock_file(directory,"rust-admission.lock",true)?;
        release_admission(mutex,opposing)?;
        let account=lock_file(directory,&format!("account-{}.lock",hash(account.as_bytes())),false)?;
        Ok(Self(vec![admission,account]))
    }
}
impl Drop for CandidateGuard { fn drop(&mut self) { for file in &self.0 { let _=file.unlock(); } } }

impl OwnershipGuard {
    pub fn live(directory: &std::path::Path, account: &str, key: &[u8]) -> std::io::Result<Self> {
        Self::live_with_lock(directory, account, key, lock_file)
    }

    // Acquisition seam: production still uses the identical ordered lock calls.
    fn live_with_lock(
        directory: &std::path::Path, account: &str, key: &[u8],
        mut acquire: impl FnMut(&std::path::Path, &str, bool) -> std::io::Result<std::fs::File>,
    ) -> std::io::Result<Self> {
        let digits = account.strip_prefix("telegram:").unwrap_or("");
        if digits.is_empty() || digits.starts_with('0') || !digits.bytes().all(|b| b.is_ascii_digit()) || key.len() != 256 {
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "invalid account or key"));
        }
        let mutex = wait_lock(directory, "admission-mutex.lock")?;
        let opposing = acquire(directory, "unknown-admission.lock", false)?;
        let admission = acquire(directory, "rust-admission.lock", true)?;
        // Own each acquired descriptor immediately: a fork can retain an open
        // description past close, so failures must run the explicit unlock in Drop.
        let mut guard = Self { files:vec![admission], account:account.into(), directory:directory.to_path_buf() };
        release_admission(mutex,opposing)?;
        guard.files.push(acquire(directory, &format!("account-{}.lock", hash(account.as_bytes())), false)?);
        guard.files.push(acquire(directory, &format!("{}.lock", hash(key)), false)?);
        Ok(guard)
    }
    pub(crate) fn matches(&self,id:i64)->bool { self.account == format!("telegram:{id}") }
    pub(crate) fn directory(&self)->&std::path::Path { &self.directory }
}

#[cfg(test)]
#[test]
fn failed_final_key_acquisition_releases_partial_ownership_with_inherited_descriptors() {
    let root = tempfile::tempdir().unwrap();
    let account = "telegram:456";
    let key = [42u8; 256];
    let account_name = format!("account-{}.lock", hash(account.as_bytes()));
    let key_name = format!("{}.lock", hash(&key));
    let competing_key = lock_file(root.path(), &key_name, false).unwrap();
    let mut inherited = Vec::new();

    let result = OwnershipGuard::live_with_lock(root.path(), account, &key, |directory, name, shared| {
        let file = lock_file(directory, name, shared)?;
        if name == account_name || name == "rust-admission.lock" {
            // dup shares the same open-file description, as a fork would.
            inherited.push(file.try_clone()?);
        }
        Ok(file)
    });

    assert_eq!(result.err().unwrap().kind(), std::io::ErrorKind::WouldBlock);
    assert_eq!(inherited.len(), 2);
    // The failed constructor must release its own partial acquisitions; the
    // unrelated key contender still holds the key and must not be unlocked.
    assert!(lock_file(root.path(), &key_name, false).is_err());
    let account_after_failure = lock_file(root.path(), &account_name, false);
    let admission_after_failure = lock_file(root.path(), "rust-admission.lock", false);
    assert!(account_after_failure.is_ok() && admission_after_failure.is_ok(),
        "partial ownership not released: account={:?}, admission={:?}",
        account_after_failure.err().map(|e| e.kind()),
        admission_after_failure.err().map(|e| e.kind()));
    drop(inherited);
    drop(competing_key);
}

impl Drop for OwnershipGuard {
    fn drop(&mut self) { for file in &self.files { let _ = file.unlock(); } }
}

pub struct AccountGuard(std::fs::File);

impl AccountGuard {
    pub fn acquire(path: &std::path::Path) -> std::io::Result<Self> {
        let file = std::fs::OpenOptions::new().read(true).write(true).create(true).truncate(false).open(path)?;
        file.try_lock()?;
        Ok(Self(file))
    }
}

impl Drop for AccountGuard {
    fn drop(&mut self) { let _ = self.0.unlock(); }
}

/// An unstarted pool: constructing it does not read a session or run networking.
pub struct PreparedClient {
    pool: SenderPool,
    guard: Arc<OwnershipGuard>,
    expected: Option<i64>,
    session: Option<Arc<SqliteSession>>,
}

enum StartupSource {
    Native(Option<IncomingTarget>),
    #[cfg(feature="offline-fixture")]
    Offline {
        updates:tokio::sync::mpsc::Receiver<grammers_session::updates::UpdatesLike>,
        peer:String, port:String, token_file:String, conversation:String,
        received:tokio::sync::oneshot::Sender<()>,
        join:tokio::sync::oneshot::Sender<tokio::task::JoinHandle<()>>,
    },
}

pub(crate) struct VerifiedIncomingOwner<'a> {
    guard: &'a OwnershipGuard,
    session: &'a SqliteSession,
    expected: i64,
}
impl VerifiedIncomingOwner<'_> {
    pub(crate) fn guard(&self) -> &OwnershipGuard { self.guard }
    pub(crate) fn session(&self) -> &SqliteSession { self.session }
    pub(crate) fn account(&self) -> String { format!("telegram:{}", self.expected) }
}

async fn guarded_receive<I:opentele2_grammers::client::Invoker>(owner:&VerifiedIncomingOwner<'_>, invoker:&I, peer:&str, conversation:&str, port:&str, token_file:&str, mut events:tokio::sync::mpsc::Receiver<crate::lifecycle::UpdateEvent>, started:tokio::sync::oneshot::Sender<()>, received:tokio::sync::oneshot::Sender<()>) -> Result<(), &'static str> {
    let _binding=crate::incoming::Binding::new(owner.guard(),&owner.account(),peer,conversation,port,token_file).map_err(|_| "binding invalid")?;
    let _=started.send(());
    let mut received=Some(received);
    while let Some(event)=events.recv().await {
        let crate::lifecycle::UpdateEvent::Batch(batch)=event else { return Err("update gap") };
        if let Some(received)=received.take() { let _=received.send(()); }
        let update=grammers_session::updates::UpdatesLike::Updates(batch.clone());
        match crate::incoming::consume_ordered(owner,peer,conversation,port,token_file,update).await {
            Err("incomplete") => crate::incoming::recover_ordered(owner,invoker,peer,conversation,port,token_file,grammers_session::updates::UpdatesLike::Updates(batch)).await?,
            result => result?,
        }
    }
    Ok(())
}

async fn guarded_start<I:opentele2_grammers::client::Invoker + Clone + Send + 'static>(invoker:I,id:i64,guard:Arc<OwnershipGuard>,session:Option<Arc<SqliteSession>>,requests:tokio::sync::mpsc::Receiver<crate::lifecycle::Command>,ready:tokio::sync::oneshot::Sender<Result<(), &'static str>>,updates:tokio::sync::mpsc::Receiver<grammers_session::updates::UpdatesLike>,target:Option<IncomingTarget>,join:Option<tokio::sync::oneshot::Sender<tokio::task::JoinHandle<()>>>,library:Option<grammers_client::Client>,pool:Option<grammers_mtsender::SenderPoolFatHandle>) -> Result<(), &'static str> {
    let (mut sink,mut consumer)=(None,None);
    let updates=if let Some(target)=target {
        let Some(session)=session.clone() else { let _=ready.send(Err("session unavailable")); return Err("session unavailable") };
        if let (Some(_),Some(_))=(&target.peer,&target.conversation) {
            let (room_sink,room_consumer,started,worker)=assemble_consumer(invoker.clone(),id,guard.clone(),session,target);
            if let Some(join)=join { let _=join.send(worker); }
            if started.await.is_err() { let _=ready.send(Err("consumer startup failed")); return Err("consumer startup failed"); }
            sink=Some(room_sink); consumer=Some(room_consumer);
            updates
        } else {
            let (Some(pool),Some(library))=(pool,library.clone()) else { let _=ready.send(Err("session unavailable")); return Err("session unavailable") };
            let (account,_worker)=assemble_account(id,guard.clone(),pool,library,target,updates);
            consumer=Some(account);
            tokio::sync::mpsc::channel::<grammers_session::updates::UpdatesLike>(1).1
        }
    } else { updates };
    crate::lifecycle::serve_inner(invoker,id,&guard,session,requests,ready,updates,sink,consumer,library).await
}

/// `peer`/`conversation` are `Some` only for the single-room binding; `None` is the whole account.
pub(crate) struct IncomingTarget { peer:Option<String>, port:String, token_file:String, conversation:Option<String>, received:tokio::sync::oneshot::Sender<()> }
impl IncomingTarget {
    pub(crate) fn new(peer:Option<&str>,conversation:Option<&str>,port:&str,token_file:&str)->Self {
        let (received,_)=tokio::sync::oneshot::channel();
        Self { peer:peer.map(str::to_owned),port:port.into(),token_file:token_file.into(),conversation:conversation.map(str::to_owned),received }
    }
}

async fn guarded_account(id:i64,guard:Arc<OwnershipGuard>,pool:grammers_mtsender::SenderPoolFatHandle,library:grammers_client::Client,port:String,token_file:String,updates:tokio::sync::mpsc::Receiver<grammers_session::updates::UpdatesLike>)->Result<(), &'static str> {
    let binding=crate::incoming::Binding::account(&guard,&format!("telegram:{id}"),&port,&token_file).map_err(|_| "binding invalid")?;
    let receiver=grammers_mtsender::UpdatesReceiver::create(pool.thin,pool.session.clone(),updates,grammers_mtsender::UpdatesConfiguration { catch_up:true }).await.map_err(|_| "update stream unavailable")?;
    // A converted session has no update state and no cached access hashes; the standard
    // dialogs pass (read-only) warms them once so channel gaps can be fetched.
    if pool.session.updates_state().await.map(|state| state.pts==0).unwrap_or(true) {
        let mut dialogs=library.iter_dialogs();
        while let Ok(Some(_))=dialogs.next().await {}
    }
    let mut receiver=crate::incoming::AccountUpdates { receiver, labels:Default::default(), session:pool.session, client:library };
    crate::incoming::receive_account(&binding,&mut receiver,|payload| crate::incoming::post(&binding,payload,None),crate::incoming::retry_policy).await
}

/// The account consumer owns the raw update stream; state is persisted only after delivery.
fn assemble_account(id:i64,guard:Arc<OwnershipGuard>,pool:grammers_mtsender::SenderPoolFatHandle,library:grammers_client::Client,target:IncomingTarget,updates:tokio::sync::mpsc::Receiver<grammers_session::updates::UpdatesLike>)->(tokio::sync::oneshot::Receiver<Result<(), &'static str>>,tokio::task::JoinHandle<()>) {
    let (done,consumer)=tokio::sync::oneshot::channel();
    let runtime=tokio::runtime::Handle::current();
    let worker=tokio::task::spawn_blocking(move || { let outcome=runtime.block_on(async move {
        let IncomingTarget { port,token_file,.. }=target;
        guarded_account(id,guard,pool,library,port,token_file,updates).await
    }); let _=done.send(outcome); });
    (consumer,worker)
}

fn assemble_consumer<I:opentele2_grammers::client::Invoker + Send + 'static>(invoker:I,id:i64,guard:Arc<OwnershipGuard>,session:Arc<SqliteSession>,target:IncomingTarget) -> (tokio::sync::mpsc::Sender<crate::lifecycle::UpdateEvent>,tokio::sync::oneshot::Receiver<Result<(), &'static str>>,tokio::sync::oneshot::Receiver<()>,tokio::task::JoinHandle<()>) {
    let (sink,events)=tokio::sync::mpsc::channel(1);
    let (done,consumer)=tokio::sync::oneshot::channel();
    let (started,consumer_started)=tokio::sync::oneshot::channel();
    let runtime=tokio::runtime::Handle::current();
    let worker=tokio::task::spawn_blocking(move || { let outcome=runtime.block_on(async move {
        let owner=VerifiedIncomingOwner { guard:&guard,session:&session,expected:id };
        guarded_receive(&owner,&invoker,&target.peer.as_deref().unwrap_or_default(),&target.conversation.as_deref().unwrap_or_default(),&target.port,&target.token_file,events,started,target.received).await
    }); let _=done.send(outcome); });
    (sink,consumer,consumer_started,worker)
}

impl PreparedClient {
    /// Retain the account/auth-key ownership fence across listener and actor teardown.
    pub(crate) fn generation_fence(&self)->Arc<OwnershipGuard> { self.guard.clone() }
    #[cfg(feature="offline-fixture")]
    pub async fn offline_fixture_guarded(self, port:&str, token_file:&str, conversation:&str, mode:&str)->Result<(), &'static str> {
        use grammers_tl_types::{enums as e,types as t,Deserializable,Serializable};
        use std::io::Write;
        let expected=self.expected.ok_or("confirmed session required")?;
        let session=self.session.clone().ok_or("session unavailable")?;
        let dc=session.home_dc_id().map_err(|_| "session unavailable")?;
        if expected!=123 || session.dc_option(dc).map_err(|_| "session unavailable")?.and_then(|v|v.auth_key)!=Some([42;256]) { return Err("synthetic session required"); }
        let target=if mode=="guarded-config" {
            let config=crate::store::Config::from_environment().map_err(|_| "fixture config invalid")?;
            Some(crate::server::inbound_binding(&config).map_err(|_| "fixture binding invalid")?.ok_or("fixture binding omitted")?)
        } else { None };
        let (peer,port,token_file,conversation)=match target {
            Some(target)=>(target.peer.expect("single conversation binding"),target.port,target.token_file,target.conversation.expect("single conversation binding")),
            None=>("1".into(),port.into(),token_file.into(),conversation.into()),
        };
        let (updates_tx,updates)=tokio::sync::mpsc::channel(1);
        let (received,consumer_received)=tokio::sync::oneshot::channel();
        let (join_tx,join_rx)=tokio::sync::oneshot::channel();
        let mut running=self.start_inner(true,StartupSource::Offline { updates,peer,port,token_file,conversation,received,join:join_tx });
        running.verify().await?;
        let worker=join_rx.await.map_err(|_| "worker unavailable")?;
        let task=running.task.take().ok_or("runner unavailable")?;
        if mode!="guarded-idle" {
        let mut bytes=Vec::new(); 0x7600b9d3u32.serialize(&mut bytes); 0i32.serialize(&mut bytes); 0i32.serialize(&mut bytes);
        (if mode=="guarded-failed" { 50i32 } else if mode=="guarded-recover" {33} else if mode=="guarded-replay" {61} else if mode=="guarded-cancel" {60} else { 2i32 }).serialize(&mut bytes); e::Peer::User(t::PeerUser { user_id:1 }).serialize(&mut bytes);
        0i32.serialize(&mut bytes); "Synthetic message".to_string().serialize(&mut bytes);
        let message=e::Message::from_bytes(&bytes).map_err(|_| "invalid fixture")?;
        let batch=e::Updates::Updates(t::Updates { updates:vec![e::Update::NewMessage(t::UpdateNewMessage {message,pts:if mode=="guarded-recover" {14} else if mode=="guarded-failed" {13} else if mode=="guarded-replay" {12} else {11},pts_count:1})],users:vec![],chats:vec![],date:101,seq:if mode=="guarded-failed" {4} else if mode=="guarded-recover" || mode=="guarded-replay" {3} else {2} });
        updates_tx.send(grammers_session::updates::UpdatesLike::Updates(batch)).await.map_err(|_| "intake closed")?;
        consumer_received.await.map_err(|_| "missing fixture batch")?;
        if mode=="guarded-handover" { println!("child_received=true"); std::io::stdout().flush().map_err(|_| "output unavailable")?; }
        if mode=="guarded-stop" || mode=="guarded-cancel" {
            let mut bytes=Vec::new(); 0x7600b9d3u32.serialize(&mut bytes); 0i32.serialize(&mut bytes); 0i32.serialize(&mut bytes);
            (if mode=="guarded-cancel" {61i32} else {51i32}).serialize(&mut bytes); e::Peer::User(t::PeerUser { user_id:1 }).serialize(&mut bytes);
            0i32.serialize(&mut bytes); "Synthetic message".to_string().serialize(&mut bytes);
            let message=e::Message::from_bytes(&bytes).map_err(|_| "invalid fixture")?;
            let batch=e::Updates::Updates(t::Updates { updates:vec![e::Update::NewMessage(t::UpdateNewMessage {message,pts:12,pts_count:1})],users:vec![],chats:vec![],date:102,seq:3 });
            updates_tx.send(grammers_session::updates::UpdatesLike::Updates(batch)).await.map_err(|_| "intake closed")?;
            println!("second_accepted=true"); std::io::stdout().flush().map_err(|_| "output unavailable")?;
        }
        if mode=="guarded-cancel" {
            task.abort();
            let _=task.await;
            println!("lifecycle_cancelled=true"); std::io::stdout().flush().map_err(|_| "output unavailable")?;
            worker.await.map_err(|_| "worker failed")?;
            println!("consumer_exited=true"); std::io::stdout().flush().map_err(|_| "output unavailable")?;
            return Ok(());
        }
        }
        // red-check branch: the startup test on this branch has the receipt wait taken out
        if mode=="guarded-handover" {
            let input=tokio::task::spawn_blocking(|| { use std::io::BufRead; let mut line=String::new(); std::io::stdin().read_line(&mut line).map(|_| line) }).await.map_err(|_| "control failed")?.map_err(|_| "control failed")?;
            if input.trim()!="stop" { return Err("control invalid"); }
        }
        println!("stop_requested=true"); std::io::stdout().flush().map_err(|_| "output unavailable")?;
        let (reply,stopped)=tokio::sync::oneshot::channel();
        running.requests.send(crate::lifecycle::Command::Stop(reply)).await.map_err(|_| "stop unavailable")?;
        let stopped=stopped.await;
        if mode=="guarded-failed" {
            if stopped.is_ok() || task.await.map_err(|_| "runner failed")?.is_ok() { return Err("failure reported as success"); }
            println!("guarded_case_passed"); return Ok(());
        }
        stopped.map_err(|_| "stop failed")?;
        println!("stop_completed=true"); std::io::stdout().flush().map_err(|_| "output unavailable")?;
        task.await.map_err(|_| "runner failed")??;
        worker.await.map_err(|_| "worker failed")?;
        println!("stop_drained=true");
        println!("guarded_case_passed");
        Ok(())
    }
    #[cfg(feature="offline-fixture")]
    pub async fn offline_fixture_consume(self, peer:&str, conversation:&str, port:&str, token_file:&str, update:grammers_session::updates::UpdatesLike)->Result<(), &'static str> {
        let expected=self.expected.ok_or("confirmed session required")?;
        let session=self.session.as_ref().ok_or("session unavailable")?;
        let dc=session.home_dc_id().map_err(|_| "session unavailable")?;
        if expected!=123 || session.dc_option(dc).map_err(|_| "session unavailable")?.and_then(|v|v.auth_key)!=Some([42;256]) { return Err("synthetic session required"); }
        crate::verify::remote(&FixtureVerifier("recover"),expected).await?;
        let owner=VerifiedIncomingOwner { guard:&self.guard, session:self.session.as_ref().ok_or("session unavailable")?.as_ref(), expected };
        crate::incoming::record_gap(owner.guard().directory(), &owner.account()).map_err(|_| "gap persistence failed")?;
        crate::incoming::consume_ordered(&owner,peer,conversation,port,token_file,update).await
    }
    #[cfg(feature="offline-fixture")]
    pub async fn offline_fixture_recover(self, conversation:&str, port:&str, token_file:&str, update:grammers_session::updates::UpdatesLike, mode:&str)->Result<(), &'static str> {
        let expected=self.expected.ok_or("confirmed session required")?;
        let session=self.session.as_ref().ok_or("session unavailable")?;
        let dc=session.home_dc_id().map_err(|_| "session unavailable")?;
        if expected!=123 || session.dc_option(dc).map_err(|_| "session unavailable")?.and_then(|v|v.auth_key)!=Some([42;256]) { return Err("synthetic session required"); }
        crate::verify::remote(&FixtureVerifier(mode),expected).await?;
        let owner=VerifiedIncomingOwner { guard:&self.guard, session:session.as_ref(), expected };
        crate::incoming::record_gap(owner.guard().directory(), &owner.account()).map_err(|_| "gap persistence failed")?;
        crate::incoming::recover_ordered(&owner,&FixtureVerifier(mode),"1",conversation,port,token_file,update).await
    }
    pub async fn resume(profile: &ApiProfile, locks: &std::path::Path, account: &str, path: &std::path::Path) -> Result<Self, &'static str> {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        if profile.api_id <= 0 || profile.api_hash.is_empty() { return Err("own application configuration required"); }
        init_sqlite().await?;
        let metadata = std::fs::symlink_metadata(path).map_err(|_| "session unavailable")?;
        if !metadata.file_type().is_file() || metadata.permissions().mode() & 0o077 != 0 || metadata.nlink()!=1 { return Err("session permissions unsafe"); }
        let id: i64 = account.strip_prefix("telegram:").and_then(|s| s.parse().ok()).filter(|v| *v>0).ok_or("invalid account")?;
        let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX).map_err(|_| "session unavailable")?;
        let identity: (i64,Option<i64>) = db.query_row("SELECT count(*),min(peer_id) FROM peer_info WHERE (subtype & 1)!=0", [], |r| Ok((r.get(0)?,r.get(1)?))).map_err(|_| "session unavailable")?;
        if identity != (1,Some(id)) { return Err("session identity mismatch"); }
        let key: Vec<u8> = db.query_row("SELECT auth_key FROM dc_option WHERE dc_id=COALESCE((SELECT dc_id FROM dc_home LIMIT 1),2) AND auth_key IS NOT NULL", [], |r| r.get(0)).map_err(|_| "unconfirmed session")?;
        let guard = OwnershipGuard::live(locks,account,&key).map_err(|_| "ownership unavailable")?;
        drop(db);
        let session = Arc::new(SqliteSession::open(path).await.map_err(|_| "session unavailable")?);
        match session.peer(PeerId::self_user()).await.map_err(|_| "session unavailable")? {
            Some(PeerInfo::User { id:actual, is_self:Some(true), .. }) if actual == id => (),
            _ => return Err("session identity mismatch"),
        }
        let dc = session.home_dc_id().map_err(|_| "session unavailable")?;
        let option = session.dc_option(dc).map_err(|_| "session unavailable")?.ok_or("unconfirmed session")?;
        if option.auth_key.as_ref().map(|k| k.as_slice()) != Some(key.as_slice()) { return Err("session changed"); }
        let pool = SenderPool::with_configuration(session.clone(),profile.api_id,opentele2_grammers::connection_params(profile));
        Ok(Self { pool, guard:Arc::new(guard), expected:Some(id), session:Some(session) })
    }
    pub fn own_application(profile: &ApiProfile, guard: OwnershipGuard) -> Result<Self, &'static str> {
        if profile.api_id <= 0 || profile.api_hash.is_empty() {
            return Err("own application configuration required");
        }
        if tokio::runtime::Handle::try_current().is_err() {
            return Err("tokio runtime required");
        }
        let pool = SenderPool::with_configuration(Arc::new(MemorySession::default()),
            profile.api_id, opentele2_grammers::connection_params(profile));
        Ok(Self { pool, guard:Arc::new(guard), expected:None, session:None })
    }

    pub fn start(self) -> RunningClient {
        self.start_inner(false,StartupSource::Native(None))
    }
    pub async fn start_verified(self) -> Result<RunningClient, &'static str> {
        self.start_verified_inbound(None).await
    }
    pub(crate) async fn start_verified_inbound(self,target:Option<IncomingTarget>) -> Result<RunningClient, &'static str> {
        self.start_verified_inbound_with_failure(target, || {}).await
    }
    pub(crate) async fn start_verified_inbound_with_failure(self,target:Option<IncomingTarget>,on_failure:impl FnOnce()) -> Result<RunningClient, &'static str> {
        if self.expected.is_none() { return Err("confirmed session required"); }
        let running = self.start_inner(true,StartupSource::Native(target));
        confirm_verified_start(running, on_failure).await
    }
    fn start_inner(self, verify_remote: bool, source:StartupSource) -> RunningClient {
        let Self { pool, guard, expected, session } = self;
        let SenderPool { runner, handle, updates } = pool;
        let quit = handle.thin.clone();
        let task_quit = quit.clone();
        let (verified, result) = tokio::sync::oneshot::channel();
        let (requests, receiver) = tokio::sync::mpsc::channel(8);
        #[cfg(feature="offline-fixture")]
        if let StartupSource::Offline { updates, peer, port, token_file, conversation, received, join }=source {
            let task=tokio::spawn(async move {
                let id=expected.filter(|_| verify_remote).ok_or("identity unavailable")?;
                guarded_start(FixtureVerifier("recover-pages"),id,guard,session,receiver,verified,updates,Some(IncomingTarget { peer:Some(peer),port,token_file,conversation:Some(conversation),received }),Some(join),None,None).await
            });
            return RunningClient { quit,task:Some(task),result:Some(result),requests };
        }
        let StartupSource::Native(target)=source else { unreachable!() };
        let client = Client::new(handle.clone());
        let task = tokio::spawn(async move {
            let guard = guard;
            let runner_future = runner.run();
            tokio::pin!(runner_future);
            if let Some(id) = expected.filter(|_| verify_remote) {
                tokio::select! {
                    result = guarded_start(client.clone(),id,guard,session,receiver,verified,updates,target,None,Some(client.clone()),Some(handle)) => { task_quit.quit(); runner_future.await; result },
                    _ = &mut runner_future => Err("runner stopped"),
                }
            } else {
                let _ = verified.send(Err("identity unavailable"));
                runner_future.await;
                Ok(())
            }
        });
        RunningClient { quit, task: Some(task), result:Some(result), requests }
    }
}

#[cfg(feature="offline-fixture")]
#[derive(Clone)]
struct FixtureVerifier<'a>(&'a str);
#[cfg(feature="offline-fixture")]
impl opentele2_grammers::client::Invoker for FixtureVerifier<'_> {
    async fn invoke<R:grammers_tl_types::RemoteCall+Sync>(&self, req:&R)->Result<R::Return,grammers_mtsender::InvocationError> {
        use grammers_tl_types::{Deserializable,Identifiable,Serializable,enums as e,functions as f,types as t};
        let bytes=req.to_bytes();
        let id=u32::from_le_bytes(bytes[..4].try_into().unwrap());
        let response=if id==f::updates::GetState::CONSTRUCTOR_ID {
            e::updates::State::State(t::updates::State { pts:1,qts:2,date:3,seq:4,unread_count:0 }).to_bytes()
        } else if id==f::users::GetUsers::CONSTRUCTOR_ID {
            let mut user=Vec::new(); 0xb1b8cc83u32.serialize(&mut user);
            (1i32<<10).serialize(&mut user); 0i32.serialize(&mut user); 123i64.serialize(&mut user);
            vec![e::User::from_bytes(&user).unwrap()].to_bytes()
        } else if id==f::updates::GetDifference::CONSTRUCTOR_ID {
            if self.0.starts_with("recover-pages") {
                let request=f::updates::GetDifference::from_bytes(&bytes[4..]).map_err(grammers_mtsender::InvocationError::from)?;
                let first=request.pts==10;
                if !first && (request.pts!=12 || request.date!=101 || request.qts!=1) { return Err(grammers_mtsender::InvocationError::Dropped("unexpected continuation")); }
                let ids=if first { vec![30i32,31] } else { vec![32] };
                let new_messages=ids.into_iter().map(|id| {
                    let mut bytes=Vec::new(); 0x7600b9d3u32.serialize(&mut bytes); 0i32.serialize(&mut bytes); 0i32.serialize(&mut bytes);
                    id.serialize(&mut bytes); e::Peer::User(t::PeerUser { user_id:if !first && self.0=="recover-pages-unrelated" {99} else {1} }).serialize(&mut bytes);
                    0i32.serialize(&mut bytes); "Synthetic message".to_string().serialize(&mut bytes); e::Message::from_bytes(&bytes).unwrap()
                }).collect();
                let state=e::updates::State::State(t::updates::State { pts:if first && self.0=="recover-pages-stall" {10} else if first {12} else {13},qts:1,date:101,seq:2,unread_count:0 });
                let response=if first { e::updates::Difference::Slice(t::updates::DifferenceSlice { new_messages,new_encrypted_messages:vec![],other_updates:vec![],chats:vec![],users:vec![],intermediate_state:state }) }
                    else if self.0=="recover-pages-unsupported" { e::updates::Difference::TooLong(t::updates::DifferenceTooLong { pts:99 }) }
                    else { e::updates::Difference::Difference(t::updates::Difference { new_messages,new_encrypted_messages:vec![],other_updates:vec![],chats:vec![],users:vec![],state }) };
                return R::Return::from_bytes(&response.to_bytes()).map_err(Into::into);
            }
            let multi=self.0.starts_with("recover-multi");
            let ids:Vec<i32>=if multi { vec![20,21,22] } else { vec![3] };
            let new_messages=ids.into_iter().map(|id| {
                let mut bytes=Vec::new(); 0x7600b9d3u32.serialize(&mut bytes); 0i32.serialize(&mut bytes); 0i32.serialize(&mut bytes);
                id.serialize(&mut bytes); e::Peer::User(t::PeerUser { user_id:if self.0=="recover-scope" || (self.0=="recover-multi-invalid" && id==22) {99} else {1} }).serialize(&mut bytes);
                0i32.serialize(&mut bytes); "Synthetic message".to_string().serialize(&mut bytes);
                e::Message::from_bytes(&bytes).unwrap()
            }).collect();
            let state=e::updates::State::State(t::updates::State { pts:if multi {13} else {11},qts:if self.0=="recover-state" {2} else {1},date:101,seq:2,unread_count:0 });
            match self.0 {
                "recover-partial" => e::updates::Difference::Slice(t::updates::DifferenceSlice { new_messages,new_encrypted_messages:vec![],other_updates:vec![],chats:vec![],users:vec![],intermediate_state:state }),
                "recover-too-long" => e::updates::Difference::TooLong(t::updates::DifferenceTooLong { pts:99 }),
                "recover-unsupported" => e::updates::Difference::Difference(t::updates::Difference { new_messages:vec![],new_encrypted_messages:vec![],other_updates:vec![],chats:vec![],users:vec![],state }),
                _ => e::updates::Difference::Difference(t::updates::Difference { new_messages,new_encrypted_messages:vec![],other_updates:vec![],chats:vec![],users:vec![],state }),
            }.to_bytes()
        } else { return Err(grammers_mtsender::InvocationError::Dropped("unsupported fixture request")); };
        R::Return::from_bytes(&response).map_err(Into::into)
    }
}

pub struct RunningClient {
    quit: SenderPoolHandle,
    task: Option<tokio::task::JoinHandle<Result<(), &'static str>>>,
    result: Option<tokio::sync::oneshot::Receiver<Result<(), &'static str>>>,
    pub(crate) requests: tokio::sync::mpsc::Sender<crate::lifecycle::Command>,
}
impl RunningClient {
    pub(crate) fn actor_finished(&self)->bool { self.requests.is_closed() || self.task.as_ref().is_some_and(|task|task.is_finished()) }
    pub async fn draft_stored(&self,db:&std::path::Path,user:&str,account:&str,chat:&str,text:&str,random:i64,anchor:serde_json::Value)->Result<String,&'static str> {
        crate::lifecycle::request_draft(&self.requests,db,user,account,chat,text,random,anchor).await
    }
    pub async fn react_stored(&self,db:&std::path::Path,user:&str,account:&str,id:&str,emoji:&str)->Result<(),&'static str> {
        crate::lifecycle::request_react(&self.requests,db,user,account,id,emoji).await
    }
    pub async fn button_prepare_stored(&self,db:&std::path::Path,user:&str,account:&str,id:&str,row:u32,column:u32,text:&str)->Result<Vec<u8>,&'static str> {
        crate::lifecycle::request_button_prepare(&self.requests,db,user,account,id,row,column,text).await
    }
    pub async fn button_click_stored(&self,db:&std::path::Path,user:&str,account:&str,id:&str,row:u32,column:u32,text:&str,data:Vec<u8>)->Result<String,&'static str> {
        crate::lifecycle::request_button_click(&self.requests,db,user,account,id,row,column,text,data).await
    }
    pub async fn download_stored(&self,db:&std::path::Path,user:&str,account:&str,id:&str,index:usize)->Result<serde_json::Value,&'static str> {
        crate::lifecycle::request_download_stored(&self.requests,db,user,account,id,index).await
    }
    pub async fn history_stored(&self,db:&std::path::Path,user:&str,account:&str,id:&str)->Result<serde_json::Value,&'static str> {
        crate::lifecycle::request_history_stored(&self.requests,db,user,account,id).await
    }
    pub(crate) async fn resolve_username(&self,account:&str,name:&str)->Result<serde_json::Value,&'static str> {
        crate::lifecycle::request_resolve_username(&self.requests,account,name).await
    }
    pub(crate) async fn history_page(&self, db:&std::path::Path, user:&str, request:crate::history_page::PageRequest)->Result<serde_json::Value,&'static str> {
        crate::lifecycle::request_history_page(&self.requests, db, user, request).await
    }
    pub async fn read_stored(&self,db:&std::path::Path,user:&str,account:&str,id:&str)->Result<serde_json::Value,&'static str> {
        crate::lifecycle::request_stored(&self.requests,db,user,account,id).await
    }
    pub async fn read(&self,scope:crate::provider::Scope,id:i32)->Result<serde_json::Value,&'static str> {
        crate::lifecycle::request_read(&self.requests,scope,id).await
    }
    pub async fn history(&self,scope:crate::provider::Scope,limit:i32)->Result<serde_json::Value,&'static str> {
        crate::lifecycle::request_history(&self.requests,scope,limit).await
    }
    pub async fn verify(&mut self) -> Result<(), &'static str> {
        self.result.take().ok_or("verification already consumed")?.await.map_err(|_| "verification unavailable")?
    }
    pub async fn shutdown(mut self) -> Result<(), &'static str> {
        self.quit.quit();
        wait_shutdown(self.task.take().unwrap()).await
    }
}
// Same startup confirmation boundary used by the native executable. Only
// after a confirmed verification error do we close any prebound listener and
// bound teardown; a timeout never becomes successful verification or retry.
async fn confirm_verified_start(mut running:RunningClient,on_failure:impl FnOnce())->Result<RunningClient,&'static str> {
    match running.verify().await {
        Ok(())=>Ok(running),
        Err(error)=>{
            on_failure();
            let _=tokio::time::timeout(std::time::Duration::from_secs(3),running.shutdown()).await;
            Err(error)
        },
    }
}
#[cfg(test)]
#[path = "native/startup_teardown_tests.rs"]
mod startup_teardown_tests;

async fn wait_shutdown(task:tokio::task::JoinHandle<Result<(), &'static str>>)->Result<(), &'static str> {
    task.await.map_err(|_| "runner task failed")?
}
impl Drop for RunningClient {
    fn drop(&mut self) { self.quit.quit(); }
}
#[cfg(all(test, feature="offline-fixture"))]
mod verified_send_regression;
