use std::{path::{Path,PathBuf},sync::Arc,os::unix::fs::{OpenOptionsExt,MetadataExt,PermissionsExt}};
use grammers_client::Client;
use grammers_mtsender::SenderPool;
use std::sync::Mutex;
use opentele2_core::api::ApiProfile;
use grammers_session::storages::SqliteSession;
use crate::key_session::KeySession;
use sha2::{Digest,Sha256};
use crate::native::CandidateGuard;
#[cfg(test)]
thread_local! { static PUBLISHED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }

trait AuthBackend {
    async fn preflight(&self)->Result<(), &'static str>;
    fn key_owned(&self)->bool;
    async fn sign_in(&self)->Result<(), &'static str>;
    async fn verify(&self)->Result<(), &'static str>;
}
async fn authorize<B:AuthBackend>(backend:&B)->Result<(), &'static str> {
    backend.preflight().await?;
    if !backend.key_owned() { return Err("key ownership unavailable"); }
    backend.sign_in().await?;
    if !backend.key_owned() { return Err("key ownership unavailable"); }
    backend.verify().await
}

async fn run_until_shutdown<F, R, Q>(action:F, runner:R, mut cancel:tokio::sync::oneshot::Receiver<()>, quit:Q)->Result<(), &'static str>
where F:std::future::Future<Output=Result<(), &'static str>>, R:std::future::Future<Output=()>, Q:FnOnce() {
    tokio::pin!(runner);
    let stopped=std::future::poll_fn(|cx| std::task::Poll::Ready(runner.as_mut().poll(cx).is_ready())).await;
    if stopped { return Err("runner stopped"); }
    let result=tokio::select! { biased; _=&mut cancel=>Err("cancelled"), result=action=>result, _=&mut runner=>return Err("runner stopped") };
    quit();
    runner.await;
    match cancel.try_recv() { Err(tokio::sync::oneshot::error::TryRecvError::Empty)=>result, _=>Err("cancelled") }
}

async fn guarded_entry<F, Fut>(worker:F)->Result<(), &'static str>
where F:FnOnce(tokio::sync::oneshot::Receiver<()>) -> Fut + Send + 'static,
      Fut:std::future::Future<Output=Result<(), &'static str>> + Send + 'static {
    let (cancel_tx,cancel_rx)=tokio::sync::oneshot::channel();
    let (done_tx,done_rx)=tokio::sync::oneshot::channel();
    tokio::spawn(async move { let _=done_tx.send(worker(cancel_rx).await); });
    let result=done_rx.await.map_err(|_| "candidate stopped")?;
    drop(cancel_tx);
    result
}

struct ConcreteBackend<'a> { client:&'a Client, session:&'a KeySession, api_hash:&'a str, token:&'a str, expected:i64 }
impl AuthBackend for ConcreteBackend<'_> {
    async fn preflight(&self)->Result<(), &'static str> {
        use grammers_session::Session;
        let dc=self.session.home_dc_id().map_err(|_| "candidate unavailable")?;
        if self.session.dc_option(dc).map_err(|_| "candidate unavailable")?.and_then(|v| v.auth_key).is_some() { return Err("candidate is not fresh"); }
        self.client.invoke(&grammers_tl_types::functions::help::GetConfig {}).await.map_err(|_| "preflight failed")?;
        Ok(())
    }
    fn key_owned(&self)->bool {
        use grammers_session::Session;
        self.session.home_dc_id().ok().and_then(|dc| self.session.dc_option(dc).ok().flatten()).and_then(|v| v.auth_key).is_some_and(|key| self.session.owns(&key))
    }
    async fn sign_in(&self)->Result<(), &'static str> {
        let user=self.client.bot_sign_in(self.token,self.api_hash).await.map_err(|_| "authentication failed")?;
        if user.id().bare_id()!=Some(self.expected) || !user.is_bot() { return Err("identity mismatch"); }
        Ok(())
    }
    async fn verify(&self)->Result<(), &'static str> { crate::verify::remote(self.client,self.expected).await }
}

/// Fresh private candidate. No login or promotion operation is exposed yet.
pub struct Candidate {
    session:Option<Arc<KeySession>>,
    file:CandidateFile,
    _guard:Arc<CandidateGuard>,
    _keys:crate::key_session::KeyLeases,
    expected:i64,
    verified:bool,
    old:Option<OldState>,
}

struct OldState { inode:(u64,u64), digest:[u8;32], _key:std::fs::File }
// A concurrent fork can retain an open file description until exec. The
// previous-key lease belongs to this old snapshot, not to an inherited fd.
impl Drop for OldState { fn drop(&mut self) { let _=self._key.unlock(); } }


fn no_sidecars(path:&Path)->Result<(), &'static str> {
    for suffix in ["-wal","-shm","-journal"] {
        let mut sidecar=path.as_os_str().to_os_string(); sidecar.push(suffix);
        match std::fs::symlink_metadata(sidecar) { Err(e) if e.kind()==std::io::ErrorKind::NotFound=>(), _=>return Err("unsafe sqlite sidecar") }
    }
    Ok(())
}

fn safe_state(path:&Path,expected:i64)->Result<((u64,u64),[u8;32],Vec<u8>), &'static str> {
    no_sidecars(path)?;
    let m=std::fs::symlink_metadata(path).map_err(|_| "confirmed state unavailable")?;
    if !m.is_file() || m.nlink()!=1 || m.permissions().mode()&0o077!=0 { return Err("confirmed state unsafe"); }
    let db=rusqlite::Connection::open_with_flags(path,rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX).map_err(|_| "confirmed state unavailable")?;
    let identity:(i64,Option<i64>)=db.query_row("SELECT count(*),min(peer_id) FROM peer_info WHERE (subtype & 1)!=0",[],|r| Ok((r.get(0)?,r.get(1)?))).map_err(|_| "confirmed state invalid")?;
    if identity!=(1,Some(expected)) { return Err("confirmed state identity mismatch"); }
    let key:Vec<u8>=db.query_row("SELECT auth_key FROM dc_option WHERE dc_id=COALESCE((SELECT dc_id FROM dc_home LIMIT 1),2) AND auth_key IS NOT NULL",[],|r| r.get(0)).map_err(|_| "confirmed state invalid")?;
    if key.len()!=256 { return Err("confirmed state invalid"); }
    drop(db);
    let bytes=std::fs::read(path).map_err(|_| "confirmed state unavailable")?;
    let current=std::fs::symlink_metadata(path).map_err(|_| "confirmed state unavailable")?;
    if (m.dev(),m.ino())!=(current.dev(),current.ino()) { return Err("confirmed state changed"); }
    Ok(((m.dev(),m.ino()),Sha256::digest(&bytes).into(),key))
}

struct CandidateFile { path:PathBuf, inode:(u64,u64) }

/// Synthetic identity source used only by `Candidate::commit_fixture`.
struct FixtureIdentity(i64);
impl opentele2_grammers::client::Invoker for FixtureIdentity {
    async fn invoke<R:grammers_tl_types::RemoteCall+Sync>(&self,request:&R)->Result<R::Return,grammers_mtsender::InvocationError> {
        use grammers_tl_types::{enums as e,functions as f,types as t,Serializable,Deserializable,Identifiable};
        let bytes=request.to_bytes();
        let id=u32::from_le_bytes(bytes[..4].try_into().unwrap());
        let reply=if id==f::updates::GetState::CONSTRUCTOR_ID {
            e::updates::State::State(t::updates::State { pts:1,qts:2,date:3,seq:4,unread_count:0 }).to_bytes()
        } else if id==f::users::GetUsers::CONSTRUCTOR_ID {
            let mut user=Vec::new(); 0xb1b8cc83u32.serialize(&mut user);
            (1i32<<10).serialize(&mut user); 0i32.serialize(&mut user); self.0.serialize(&mut user);
            vec![e::User::from_bytes(&user).unwrap()].to_bytes()
        } else { return Err(grammers_mtsender::InvocationError::from(std::io::Error::other("unexpected fixture request"))) };
        R::Return::from_bytes(&reply).map_err(Into::into)
    }
}

impl Drop for CandidateFile {
    fn drop(&mut self) {
        if let Ok(metadata)=std::fs::symlink_metadata(&self.path) {
            if metadata.is_file() && (metadata.dev(),metadata.ino())==self.inode { let _=std::fs::remove_file(&self.path); }
        }
    }
}

impl Candidate {
    pub(crate) fn commit_verified(mut self)->Result<PathBuf, &'static str> {
        self.close_writer()?;
        self.promote()
    }
    /// Completes an answered enrollment without network for the HTTP fixture mode
    /// (USERIO_TEST_ENROLLMENT=1). Writes a synthetic identity through the normal
    /// session APIs and promotes by the guarded commit. Production release
    /// configuration forbids USERIO_TEST_* variables, so this cannot run there.
    pub(crate) async fn commit_fixture(mut self)->Result<PathBuf, &'static str> {
        use grammers_session::{Session,SessionData,types::PeerInfo};
        let expected=self.expected;
        {
            let session=self.session.as_ref().ok_or("candidate unavailable")?;
            let data=SessionData::default();
            let mut dc=data.dc_options.get(&data.home_dc).ok_or("candidate unavailable")?.clone();
            dc.auth_key=Some([42u8;256]);
            session.set_home_dc_id(data.home_dc).await.map_err(|_| "candidate unavailable")?;
            session.set_dc_option(&dc).await.map_err(|_| "candidate unavailable")?;
            session.cache_peer(PeerInfo::User { id:expected,auth:None,bot:Some(false),is_self:Some(true) }).await.map_err(|_| "candidate unavailable")?;
        }
        self.verify_owned(&FixtureIdentity(expected)).await?;
        self.commit_verified()
    }
    async fn verify_owned<I:opentele2_grammers::client::Invoker>(&mut self, invoker:&I)->Result<(), &'static str> {
        use grammers_session::{Session,types::{PeerId,PeerInfo}};
        let session=self.session.as_ref().ok_or("candidate unavailable")?;
        let dc=session.home_dc_id().map_err(|_| "candidate unavailable")?;
        let key=session.dc_option(dc).map_err(|_| "candidate unavailable")?.and_then(|v| v.auth_key).ok_or("key ownership unavailable")?;
        if !session.owns(&key) { return Err("key ownership unavailable"); }
        match session.peer(PeerId::self_user()).await.map_err(|_| "candidate unavailable")? {
            Some(PeerInfo::User { id,is_self:Some(true),.. }) if id==self.expected=>(),
            _=>return Err("candidate identity mismatch"),
        }
        crate::verify::remote(invoker,self.expected).await?;
        if !session.owns(&key) { return Err("key ownership unavailable"); }
        self.verified=true;
        Ok(())
    }
    pub async fn create(directory:&Path, account:&str)->Result<Self,&'static str> {
        crate::native::init_sqlite().await?;
        let metadata=std::fs::symlink_metadata(directory).map_err(|_| "directory unavailable")?;
        if !metadata.is_dir() || metadata.permissions().mode()&0o077!=0 { return Err("directory permissions unsafe"); }
        let guard=Arc::new(CandidateGuard::acquire(directory,account).map_err(|_| "ownership unavailable")?);
        let name:String=Sha256::digest(account.as_bytes()).iter().map(|b| format!("{b:02x}")).collect();
        let expected=account.strip_prefix("telegram:").and_then(|v| v.parse::<i64>().ok()).filter(|v| *v>0).ok_or("invalid account")?;
        let target=directory.join(format!("confirmed-{name}.sqlite"));
        let old=match std::fs::symlink_metadata(&target) {
            Err(e) if e.kind()==std::io::ErrorKind::NotFound=>None,
            Err(_)=>return Err("confirmed state unavailable"),
            Ok(_)=>{ let (inode,digest,key)=safe_state(&target,expected)?;
                let lease=crate::native::lock_file(directory,&format!("{}.lock",crate::native::hash(&key)),false).map_err(|_| "ownership unavailable")?;
                Some(OldState { inode,digest,_key:lease }) }
        };
        let path=directory.join(format!("candidate-{name}.sqlite"));
        let file=std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).custom_flags(0x20000).open(&path).map_err(|_| "candidate unavailable")?;
        let metadata=file.metadata().map_err(|_| "candidate unavailable")?;
        let inode=(metadata.dev(),metadata.ino());
        drop(file);
        let file=CandidateFile { path,inode };
        let session=SqliteSession::open(&file.path).await.map_err(|_| "candidate unavailable")?;
        let current=std::fs::symlink_metadata(&file.path).map_err(|_| "candidate unavailable")?;
        if !current.is_file() || (current.dev(),current.ino())!=inode || current.nlink()!=1 || current.permissions().mode()&0o077!=0 { return Err("candidate changed"); }
        let keys=Default::default();
        Ok(Self { file,session:Some(Arc::new(KeySession::new(session,directory.to_path_buf(),Arc::clone(&keys),Some(Arc::clone(&guard))))),_guard:guard,_keys:keys,expected,verified:false,old })
    }

    /// Builds a client from this candidate only; it does not start the runner.
    pub fn bind(self,profile:ApiProfile)->Result<BoundCandidate,&'static str> {
        if profile.api_id<=0 || profile.api_hash.is_empty() { return Err("own application configuration required"); }
        let session=self.session.as_ref().ok_or("candidate unavailable")?.clone();
        let pool=SenderPool::with_configuration(session,profile.api_id,opentele2_grammers::connection_params(&profile));
        let client=Client::new(pool.handle.clone());
        Ok(BoundCandidate { candidate:self, client, pool, profile, #[cfg(test)] probe:None })
    }
    fn close_writer(&mut self)->Result<(), &'static str> {
        let session=self.session.take().ok_or("candidate unavailable")?;
        match Arc::try_unwrap(session) {
            Ok(session)=> { drop(session); Ok(()) },
            Err(session)=> { self.session=Some(session); Err("candidate writer still in use") },
        }
    }
    fn promote(&mut self)->Result<PathBuf, &'static str> {
        if !self.verified { return Err("candidate unverified"); }
        if self.session.is_some() { return Err("candidate writer still in use"); }
        let source=&self.file.path;
        let parent=source.parent().ok_or("candidate unavailable")?;
        let target=parent.join(format!("confirmed-{}.sqlite",crate::native::hash(format!("telegram:{}",self.expected).as_bytes())));
        let metadata=std::fs::symlink_metadata(source).map_err(|_| "candidate unavailable")?;
        if !metadata.is_file() || (metadata.dev(),metadata.ino())!=self.file.inode || metadata.nlink()!=1 || metadata.permissions().mode()&0o077!=0 { return Err("candidate changed"); }
        for path in [source,&target] {
            for suffix in ["-wal","-shm","-journal"] {
                let mut sidecar=path.as_os_str().to_os_string(); sidecar.push(suffix);
                match std::fs::symlink_metadata(sidecar) { Err(e) if e.kind()==std::io::ErrorKind::NotFound=>(), _=>return Err("unsafe sqlite sidecar") }
            }
        }
        match &self.old {
            Some(old)=>{ let (inode,digest,_)=safe_state(&target,self.expected)?; if inode!=old.inode || digest!=old.digest { return Err("confirmed state changed"); } },
            None=>match std::fs::symlink_metadata(&target) { Err(e) if e.kind()==std::io::ErrorKind::NotFound=>(), _=>return Err("confirmed state already exists") },
        }
        let db=rusqlite::Connection::open_with_flags(source,rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX).map_err(|_| "candidate unavailable")?;
        let identity:(i64,Option<i64>)=db.query_row("SELECT count(*),min(peer_id) FROM peer_info WHERE (subtype & 1)!=0",[],|r| Ok((r.get(0)?,r.get(1)?))).map_err(|_| "candidate unverified")?;
        if identity!=(1,Some(self.expected)) { return Err("candidate identity mismatch"); }
        let key:Vec<u8>=db.query_row("SELECT auth_key FROM dc_option WHERE dc_id=COALESCE((SELECT dc_id FROM dc_home LIMIT 1),2) AND auth_key IS NOT NULL",[],|r| r.get(0)).map_err(|_| "candidate unverified")?;
        if !self._keys.lock().map_err(|_| "key ownership unavailable")?.keys().any(|k| k.as_slice()==key.as_slice()) { return Err("key ownership unavailable"); }
        drop(db);
        std::fs::File::open(source).and_then(|f| f.sync_all()).map_err(|_| "candidate sync failed")?;
        if self.old.is_some() { std::fs::rename(source,&target).map_err(|_| "promotion failed")?; }
        else { std::fs::hard_link(source,&target).map_err(|_| "promotion failed")?; std::fs::remove_file(source).map_err(|_| "promotion committed; durability uncertain")?; }
        #[cfg(test)]
        PUBLISHED.with(|count| count.set(count.get()+1));
        std::fs::File::open(parent).and_then(|f| f.sync_all()).map_err(|_| "promotion committed; durability uncertain")?;
        Ok(target)
    }
}

/// Internal staging object: no API exposes the client, runner or credentials.
pub struct BoundCandidate { candidate:Candidate, client:Client, pool:SenderPool, profile:ApiProfile, #[cfg(test)] probe:Option<VerifyProbe> }
#[cfg(test)]
struct VerifyProbe { ready:tokio::sync::oneshot::Sender<()>, cleanup:tokio::sync::oneshot::Sender<()>, count:Arc<std::sync::atomic::AtomicUsize> }

impl BoundCandidate {
    pub(crate) async fn verify_identity(self)->Result<Candidate, &'static str> {
        self.validate()?;
        let (cancel_tx,cancel_rx)=tokio::sync::oneshot::channel();
        let (done_tx,done_rx)=tokio::sync::oneshot::channel();
        tokio::spawn(async move {
            let BoundCandidate { mut candidate,client,pool,profile:_, #[cfg(test)] probe }=self;
            let SenderPool { runner,handle,updates }=pool;
            #[cfg(test)]
            let (ready,cleanup,count)=match probe { Some(probe)=>(Some(probe.ready),Some(probe.cleanup),Some(probe.count)), None=>(None,None,None) };
            let action=async {
                #[cfg(test)]
                if let Some(ready)=ready { let _=ready.send(()); std::future::pending::<()>().await; }
                #[cfg(test)]
                if let Some(count)=count { count.fetch_add(1,std::sync::atomic::Ordering::SeqCst); }
                candidate.verify_owned(&client).await
            };
            let result=run_until_shutdown(action,runner.run(),cancel_rx,|| { handle.quit(); }).await;
            drop(client); drop(handle); drop(updates);
            let _=done_tx.send(result.map(|()| candidate));
            #[cfg(test)]
            if let Some(cleanup)=cleanup { let _=cleanup.send(()); }
        });
        let result=done_rx.await.map_err(|_| "candidate stopped")?;
        drop(cancel_tx);
        result
    }
    /// Performs no network activity; validates the original candidate binding.
    pub fn validate(&self)->Result<(), &'static str> {
        let current=std::fs::symlink_metadata(&self.candidate.file.path).map_err(|_| "candidate unavailable")?;
        if !current.is_file() || (current.dev(),current.ino())!=self.candidate.file.inode || current.nlink()!=1 || current.permissions().mode()&0o077!=0 { return Err("candidate changed"); }
        if self.profile.api_id<=0 || self.profile.api_hash.is_empty() { return Err("own application configuration required"); }
        let _=(&self.client,&self.pool);
        Ok(())
    }

    /// Internal guarded flow; never called by the offline executable.
    pub(crate) async fn authenticate_bot(self,token:String)->Result<(), &'static str> {        self.validate()?;
        guarded_entry(move |cancel_rx| async move {
            let BoundCandidate { mut candidate,client,pool,profile, .. }=self;
            let SenderPool { runner,handle,updates }=pool;
            let session=candidate.session.as_ref().unwrap().clone();
            let backend=ConcreteBackend { client:&client,session:&session,api_hash:&profile.api_hash,token:&token,expected:candidate.expected };
            let action=authorize(&backend);
            let result=run_until_shutdown(action,runner.run(),cancel_rx,|| { handle.quit(); }).await;
            drop(client); drop(handle); drop(updates); drop(session);
            let result=result.and_then(|()| { candidate.verified=true; candidate.close_writer()?; candidate.promote().map(|_| ()) });
            drop(candidate);
            result
        }).await
    }

    /// Guarded QR login: runs the official export loop, then promotes by the
    /// same guarded commit as the bot flow.
    pub(crate) async fn authenticate_qr(self,published:Arc<Mutex<Option<String>>>,cancelled:Arc<std::sync::atomic::AtomicBool>)->Result<(), &'static str> {
        self.validate()?;
        guarded_entry(move |cancel_rx| async move {
            let BoundCandidate { mut candidate,client,pool,profile, .. }=self;
            let SenderPool { runner,handle,updates }=pool;
            let expected=candidate.expected;
            let exporter=ClientExporter { client:&client };
            let action=crate::qr_login::login(&exporter,profile.api_id,&profile.api_hash,expected,Arc::clone(&published),Arc::clone(&cancelled));
            let result=run_until_shutdown(action,runner.run(),cancel_rx,|| { handle.quit(); }).await;
            drop(client); drop(handle); drop(updates);
            let result=result.and_then(|()| { candidate.verified=true; candidate.close_writer()?; candidate.promote().map(|_| ()) });
            drop(candidate);
            result
        }).await
    }
}

/// Runs the export/import calls on the candidate's own client.
struct ClientExporter<'a> { client:&'a Client }
impl crate::qr_login::Exporter for ClientExporter<'_> {
    async fn export(&self,api_id:i32,api_hash:&str)->Result<grammers_tl_types::enums::auth::LoginToken, &'static str> {
        self.client.invoke(&grammers_tl_types::functions::auth::ExportLoginToken { api_id,api_hash:api_hash.to_string(),except_ids:vec![] }).await.map_err(|_| "export unavailable")
    }
    async fn import(&self,dc_id:i32,token:Vec<u8>)->Result<grammers_tl_types::enums::auth::LoginToken, &'static str> {
        self.client.invoke_in_dc(dc_id,&grammers_tl_types::functions::auth::ImportLoginToken { token }).await.map_err(|_| "import unavailable")
    }
}

impl Drop for Candidate {
    fn drop(&mut self) {
        drop(self.session.take());
        let _=&self.file;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_state_releases_key_even_when_fork_inherits_descriptor() {
        let directory=tempfile::tempdir().unwrap();
        let lease=crate::native::lock_file(directory.path(),"key.lock",false).unwrap();
        let inherited=lease.try_clone().unwrap();
        let state=OldState { inode:(0,0),digest:[0;32],_key:lease };
        assert!(crate::native::lock_file(directory.path(),"key.lock",false).is_err());
        drop(state);
        assert!(crate::native::lock_file(directory.path(),"key.lock",false).is_ok());
        drop(inherited);
    }
    use std::{cell::RefCell,rc::Rc};
    use grammers_session::Session;
    struct IdentityReply(i64);
    #[tokio::test(flavor="current_thread")]
    async fn offline_enrollment_fixture() {
        use grammers_session::{SessionData,types::{PeerId,PeerInfo}};
        let root=tempfile::tempdir().unwrap();
        std::fs::set_permissions(root.path(),std::fs::Permissions::from_mode(0o700)).unwrap();
        let account="telegram:123";
        PUBLISHED.with(|count| count.set(0));
        let mut pending=crate::enrollment::GuardedEnrollment::begin(root.path(),account,0,60).await.unwrap();
        let challenge=pending.challenge();
        let answer=pending.answer(account,&challenge,1).unwrap();
        assert!(pending.answer(account,&challenge,2).is_err());
        let mut candidate=answer.into_test_candidate();
        let session=candidate.session.as_ref().unwrap();
        let data=SessionData::default();
        let mut dc=data.dc_options.get(&data.home_dc).unwrap().clone();
        dc.auth_key=Some([42;256]);
        session.set_home_dc_id(data.home_dc).await.unwrap();
        session.set_dc_option(&dc).await.unwrap();
        session.cache_peer(PeerInfo::User { id:123,auth:None,bot:Some(false),is_self:Some(true) }).await.unwrap();
        candidate.verify_owned(&IdentityReply(123)).await.unwrap();
        let path=candidate.commit_verified().unwrap();
        assert_eq!(PUBLISHED.with(|count| count.get()),1);
        let reopened=SqliteSession::open(&path).await.unwrap();
        assert!(matches!(reopened.peer(PeerId::self_user()).await.unwrap(),Some(PeerInfo::User { id:123,is_self:Some(true),.. })));
        let peer=reopened.peer(PeerId::self_user()).await.unwrap().unwrap();
        if let PeerInfo::User { id,.. }=peer { println!("reopened account: {id}"); }
        drop(reopened);
        let before=std::fs::read(&path).unwrap();
        let other=crate::enrollment::Enrollment::begin(account,0,60).unwrap().challenge();
        let mut pending=crate::enrollment::GuardedEnrollment::begin(root.path(),account,0,60).await.unwrap();
        let challenge=pending.challenge();
        assert!(pending.answer(account,&other,1).is_err());
        assert!(pending.answer("telegram:124",&challenge,1).is_err());
        drop(pending);
        assert_eq!(std::fs::read(&path).unwrap(),before);
        assert_eq!(PUBLISHED.with(|count| count.get()),1);
        let mut expired=crate::enrollment::GuardedEnrollment::begin(root.path(),account,0,60).await.unwrap();
        let challenge=expired.challenge();
        assert!(expired.answer(account,&challenge,60).is_err());
        drop(expired);
        assert_eq!(std::fs::read(&path).unwrap(),before);
        assert_eq!(PUBLISHED.with(|count| count.get()),1);
        let mut cancelled=crate::enrollment::GuardedEnrollment::begin(root.path(),account,0,60).await.unwrap();
        let challenge=cancelled.challenge();
        cancelled.cancel();
        assert!(cancelled.answer(account,&challenge,1).is_err());
        drop(cancelled);
        assert_eq!(std::fs::read(&path).unwrap(),before);
        assert_eq!(PUBLISHED.with(|count| count.get()),1);
        let mut pending=crate::enrollment::GuardedEnrollment::begin(root.path(),account,0,60).await.unwrap();
        let challenge=pending.challenge();
        let answer=pending.answer(account,&challenge,1).unwrap();
        assert!(pending.answer(account,&challenge,2).is_err());
        assert_eq!(PUBLISHED.with(|count| count.get()),1);
        let mut candidate=answer.into_test_candidate();
        let session=candidate.session.as_ref().unwrap();
        let mut dc=data.dc_options.get(&data.home_dc).unwrap().clone();
        dc.auth_key=Some([43;256]);
        session.set_home_dc_id(data.home_dc).await.unwrap();
        session.set_dc_option(&dc).await.unwrap();
        session.cache_peer(PeerInfo::User { id:123,auth:None,bot:Some(false),is_self:Some(true) }).await.unwrap();
        assert_eq!(candidate.verify_owned(&IdentityReply(124)).await,Err("identity mismatch"));
        assert!(candidate.commit_verified().is_err());
        assert_eq!(std::fs::read(&path).unwrap(),before);
        assert_eq!(PUBLISHED.with(|count| count.get()),1);
        let files=std::fs::read_dir(root.path()).unwrap().filter_map(Result::ok).filter(|e| e.file_name().to_string_lossy().starts_with("confirmed-")).count();
        assert_eq!(files,1);
        println!("confirmed sessions: {files}; refusal bytes unchanged: {}",std::fs::read(&path).unwrap()==before);
        let mut candidate=Candidate::create(root.path(),account).await.unwrap();
        let session=candidate.session.as_ref().unwrap();
        let mut dc=data.dc_options.get(&data.home_dc).unwrap().clone();
        dc.auth_key=Some([44;256]);
        session.set_home_dc_id(data.home_dc).await.unwrap();
        session.set_dc_option(&dc).await.unwrap();
        session.cache_peer(PeerInfo::User { id:123,auth:None,bot:Some(false),is_self:Some(true) }).await.unwrap();
        candidate.verify_owned(&IdentityReply(123)).await.unwrap();
        candidate.commit_verified().unwrap();
        let count=PUBLISHED.with(|value| value.get());
        assert_eq!(count,2);
        println!("successful publication effects: {count}; refusal delta: 0; replay effects: 1");
    }
    impl opentele2_grammers::client::Invoker for IdentityReply {
        async fn invoke<R:grammers_tl_types::RemoteCall+Sync>(&self,request:&R)->Result<R::Return,grammers_mtsender::InvocationError> {
            use grammers_tl_types::{enums as e,functions as f,types as t,Serializable,Deserializable,Identifiable};
            let bytes=request.to_bytes();
            let id=u32::from_le_bytes(bytes[..4].try_into().unwrap());
            let reply=if id==f::updates::GetState::CONSTRUCTOR_ID {
                e::updates::State::State(t::updates::State { pts:1,qts:2,date:3,seq:4,unread_count:0 }).to_bytes()
            } else if id==f::users::GetUsers::CONSTRUCTOR_ID {
                let mut user=Vec::new(); 0xb1b8cc83u32.serialize(&mut user);
                (1i32<<10).serialize(&mut user); 0i32.serialize(&mut user); self.0.serialize(&mut user);
                vec![e::User::from_bytes(&user).unwrap()].to_bytes()
            } else { panic!("unexpected request") };
            R::Return::from_bytes(&reply).map_err(Into::into)
        }
    }
    #[tokio::test(flavor="current_thread")]
    async fn owned_identity_transition_requires_matching_remote_and_key() {
        use grammers_session::types::{PeerId,PeerInfo};
        let (root,backend)=fixture().await;
        let mut candidate=backend.candidate;
        assert_eq!(candidate.verify_owned(&IdentityReply(123)).await,Err("key ownership unavailable"));
        let session=candidate.session.as_ref().unwrap();
        let dc=session.home_dc_id().unwrap();
        let mut option=session.dc_option(dc).unwrap().unwrap();
        option.auth_key=Some([42;256]);
        session.set_dc_option(&option).await.unwrap();
        session.cache_peer(PeerInfo::User { id:123,auth:None,bot:Some(false),is_self:Some(true) }).await.unwrap();
        assert_eq!(candidate.verify_owned(&IdentityReply(124)).await,Err("identity mismatch"));
        assert!(!candidate.verified);
        assert_eq!(candidate.verify_owned(&IdentityReply(123)).await,Ok(()));
        assert!(candidate.verified);
        let path=candidate.commit_verified().unwrap();
        let reopened=SqliteSession::open(&path).await.unwrap();
        assert!(matches!(reopened.peer(PeerId::self_user()).await.unwrap(),Some(PeerInfo::User { id:123,is_self:Some(true),.. })));
        assert_eq!(reopened.dc_option(reopened.home_dc_id().unwrap()).unwrap().unwrap().auth_key,Some([42;256]));
        drop(reopened);
        assert!(Candidate::create(root.path(),"telegram:123").await.is_ok());
        let before=std::fs::read(&path).unwrap();
        let mut replacement=Candidate::create(root.path(),"telegram:123").await.unwrap();
        let session=replacement.session.as_ref().unwrap();
        let dc=session.home_dc_id().unwrap();
        let mut option=session.dc_option(dc).unwrap().unwrap();
        option.auth_key=Some([43;256]);
        session.set_dc_option(&option).await.unwrap();
        session.cache_peer(PeerInfo::User { id:123,auth:None,bot:Some(false),is_self:Some(true) }).await.unwrap();
        assert_eq!(replacement.verify_owned(&IdentityReply(124)).await,Err("identity mismatch"));
        assert_eq!(std::fs::read(&path).unwrap(),before);
        replacement.verify_owned(&IdentityReply(123)).await.unwrap();
        let extra=replacement.session.as_ref().unwrap().clone();
        assert_eq!(replacement.commit_verified(),Err("candidate writer still in use"));
        drop(extra);
        assert_eq!(std::fs::read(&path).unwrap(),before);
    }
    async fn counted_verify<F:std::future::Future<Output=Result<(), &'static str>>>(count:&std::sync::atomic::AtomicUsize, verification:F)->Result<(), &'static str> {
        count.fetch_add(1,std::sync::atomic::Ordering::SeqCst);
        verification.await
    }
    #[tokio::test(flavor="current_thread")]
    async fn verifier_counter_positive_control() {
        let count=std::sync::atomic::AtomicUsize::new(0);
        assert_eq!(counted_verify(&count,async { Ok(()) }).await,Ok(()));
        assert_eq!(count.load(std::sync::atomic::Ordering::SeqCst),1);
    }
    #[tokio::test(flavor="current_thread")]
    async fn actual_runner_is_polled_before_cancelled_probe() {
        runner_cancel_probe(false).await;
        runner_cancel_probe(true).await;
    }
    async fn runner_cancel_probe(abort_outer:bool) {
        use grammers_session::{SessionData, types::PeerInfo};
        let root=tempfile::tempdir().unwrap();
        std::fs::set_permissions(root.path(),std::fs::Permissions::from_mode(0o700)).unwrap();
        let account="telegram:123";
        let path=root.path().join(format!("confirmed-{}.sqlite",crate::native::hash(account.as_bytes())));
        let session=SqliteSession::open(&path).await.unwrap();
        let data=SessionData::default();
        let mut dc=data.dc_options.get(&data.home_dc).unwrap().clone();
        dc.auth_key=Some([42;256]);
        session.set_home_dc_id(data.home_dc).await.unwrap();
        session.set_dc_option(&dc).await.unwrap();
        session.cache_peer(PeerInfo::User { id:123,auth:None,bot:Some(false),is_self:Some(true) }).await.unwrap();
        drop(session);
        std::fs::set_permissions(&path,std::fs::Permissions::from_mode(0o600)).unwrap();
        let before=std::fs::read(&path).unwrap();
        let candidate=Candidate::create(root.path(),account).await.unwrap();
        let profile=ApiProfile { api_id:1,api_hash:"synthetic".into(),device_model:"test".into(),system_version:"test".into(),app_version:"test".into(),lang_code:"en".into(),system_lang_code:"en".into(),lang_pack:String::new() };
        let mut bound=candidate.bind(profile).unwrap();
        let (ready_tx,ready_rx)=tokio::sync::oneshot::channel();
        let (clean_tx,clean_rx)=tokio::sync::oneshot::channel();
        let count=std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        bound.probe=Some(VerifyProbe { ready:ready_tx,cleanup:clean_tx,count:count.clone() });
        let (stop_tx,stop_rx)=tokio::sync::oneshot::channel::<()>();
        let task=tokio::spawn(async move {
            let result=tokio::select! { result=bound.verify_identity()=>Some(result), _=stop_rx=>None };
            let _=result;
        });
        ready_rx.await.unwrap();
        assert!(Candidate::create(root.path(),account).await.is_err());
        if abort_outer {
            task.abort();
            assert!(task.await.unwrap_err().is_cancelled());
        } else {
            stop_tx.send(()).unwrap();
            task.await.unwrap();
        }
        clean_rx.await.unwrap();
        assert_eq!(count.load(std::sync::atomic::Ordering::SeqCst),0);
        let candidate=Candidate::create(root.path(),account).await.unwrap();
        assert_eq!(std::fs::read(&path).unwrap(),before);
        drop(candidate);
    }

    struct OwnedRecording {
        candidate:Candidate,
        calls:std::sync::Mutex<Vec<&'static str>>,
        key:[u8;256],
        actual:i64,
        bot:bool,
    }
    impl Candidate {
        fn recording(self,key:[u8;256],actual:i64,bot:bool)->OwnedRecording {
            OwnedRecording { candidate:self,calls:std::sync::Mutex::new(Vec::new()),key,actual,bot }
        }
    }
    impl AuthBackend for OwnedRecording {
        async fn preflight(&self)->Result<(), &'static str> {
            self.calls.lock().unwrap().push("preflight");
            let session=self.candidate.session.as_ref().unwrap();
            let dc=session.home_dc_id().map_err(|_| "candidate unavailable")?;
            let mut option=session.dc_option(dc).map_err(|_| "candidate unavailable")?.ok_or("candidate unavailable")?;
            if option.auth_key.is_some() { return Err("candidate is not fresh"); }
            option.auth_key=Some(self.key);
            session.set_dc_option(&option).await.map_err(|_| "preflight failed")
        }
        fn key_owned(&self)->bool {
            self.calls.lock().unwrap().push("key");
            let session=self.candidate.session.as_ref().unwrap();
            session.home_dc_id().ok().and_then(|id| session.dc_option(id).ok().flatten()).and_then(|dc| dc.auth_key).is_some_and(|key| session.owns(&key))
        }
        async fn sign_in(&self)->Result<(), &'static str> {
            self.calls.lock().unwrap().push("signin");
            if self.actual==self.candidate.expected && self.bot { Ok(()) } else { Err("identity mismatch") }
        }
        async fn verify(&self)->Result<(), &'static str> {
            self.calls.lock().unwrap().push("verify");
            if self.actual==self.candidate.expected && self.bot { Ok(()) } else { Err("identity mismatch") }
        }
    }
    async fn fixture()->(tempfile::TempDir,OwnedRecording) {
        let root=tempfile::tempdir().unwrap();
        std::fs::set_permissions(root.path(),std::fs::Permissions::from_mode(0o700)).unwrap();
        let candidate=Candidate::create(root.path(),"telegram:123").await.unwrap();
        (root,candidate.recording([42;256],123,true))
    }
    #[tokio::test(flavor="current_thread")]
    async fn verified_renewal_survives_restart() {
        use grammers_session::types::{PeerId,PeerInfo};
        let (root,mut first)=fixture().await;
        authorize(&first).await.unwrap();
        first.candidate.session.as_ref().unwrap().cache_peer(PeerInfo::User { id:123,auth:None,bot:Some(true),is_self:Some(true) }).await.unwrap();
        first.candidate.verified=true;
        first.candidate.close_writer().unwrap();
        let path=first.candidate.promote().unwrap();
        drop(first);
        let mut next=Candidate::create(root.path(),"telegram:123").await.unwrap().recording([43;256],123,true);
        authorize(&next).await.unwrap();
        next.candidate.session.as_ref().unwrap().cache_peer(PeerInfo::User { id:123,auth:None,bot:Some(true),is_self:Some(true) }).await.unwrap();
        next.candidate.verified=true;
        next.candidate.close_writer().unwrap();
        assert_eq!(next.candidate.promote().unwrap(),path);
        drop(next);
        let session=SqliteSession::open(path).await.unwrap();
        assert!(matches!(session.peer(PeerId::self_user()).await.unwrap(),Some(PeerInfo::User { id:123,.. })));
        assert_eq!(session.dc_option(session.home_dc_id().unwrap()).unwrap().unwrap().auth_key,Some([43;256]));
    }
    #[tokio::test(flavor="current_thread")]
    async fn stale_confirmed_state_and_competing_owner_are_refused() {
        use grammers_session::types::PeerInfo;
        let (root,mut first)=fixture().await;
        authorize(&first).await.unwrap();
        first.candidate.session.as_ref().unwrap().cache_peer(PeerInfo::User { id:123,auth:None,bot:Some(true),is_self:Some(true) }).await.unwrap();
        first.candidate.verified=true; first.candidate.close_writer().unwrap();
        let path=first.candidate.promote().unwrap(); drop(first);
        let guard=crate::native::OwnershipGuard::live(root.path(),"telegram:123",&[42;256]).unwrap();
        assert!(Candidate::create(root.path(),"telegram:123").await.is_err());
        drop(guard);
        let before=std::fs::read(&path).unwrap();
        let cancelled=Candidate::create(root.path(),"telegram:123").await.unwrap().recording([43;256],123,true);
        authorize(&cancelled).await.unwrap();
        drop(cancelled);
        assert_eq!(std::fs::read(&path).unwrap(),before);
        let mut next=Candidate::create(root.path(),"telegram:123").await.unwrap().recording([43;256],123,true);
        authorize(&next).await.unwrap(); next.candidate.verified=true; next.candidate.close_writer().unwrap();
        let db=rusqlite::Connection::open(&path).unwrap(); db.execute("UPDATE peer_info SET hash=99",[]).unwrap(); drop(db);
        let changed=std::fs::read(&path).unwrap();
        assert_eq!(next.candidate.promote(),Err("confirmed state changed"));
        assert_eq!(std::fs::read(path).unwrap(),changed);
    }
    #[tokio::test(flavor="current_thread")]
    async fn cancellation_during_shutdown_prevents_success() {
        let (cancel_tx,cancel_rx)=tokio::sync::oneshot::channel();
        let (quit_tx,quit_rx)=tokio::sync::oneshot::channel::<()>();
        let (done_tx,done_rx)=tokio::sync::oneshot::channel::<()>();
        let runner=async { quit_rx.await.unwrap(); drop(cancel_tx); done_tx.send(()).unwrap(); };
        let result=run_until_shutdown(async { Ok(()) },runner,cancel_rx,|| { quit_tx.send(()).unwrap(); }).await;
        done_rx.await.unwrap();
        assert_eq!(result,Err("cancelled"));
    }
    #[tokio::test(flavor="current_thread")]
    async fn verified_candidate_survives_restart() {
        use grammers_session::types::{PeerId,PeerInfo};
        let (root,mut backend)=fixture().await;
        authorize(&backend).await.unwrap();
        backend.candidate.verified=true;
        backend.candidate.session.as_ref().unwrap().cache_peer(PeerInfo::User { id:123,auth:None,bot:Some(true),is_self:Some(true) }).await.unwrap();
        backend.candidate.close_writer().unwrap();
        let path=backend.candidate.promote().unwrap();
        drop(backend);
        let session=SqliteSession::open(path).await.unwrap();
        assert!(matches!(session.peer(PeerId::self_user()).await.unwrap(),Some(PeerInfo::User { id:123, is_self:Some(true), .. })));
        assert_eq!(session.dc_option(session.home_dc_id().unwrap()).unwrap().unwrap().auth_key,Some([42;256]));
        drop(session);
        let profile=opentele2_core::api::ApiProfile { api_id:1,api_hash:"test".into(),device_model:"test".into(),system_version:"test".into(),app_version:"test".into(),lang_code:"en".into(),system_lang_code:"en".into(),lang_pack:String::new() };
        assert!(crate::native::PreparedClient::resume(&profile,root.path(),"telegram:123",&root.path().join(format!("confirmed-{}.sqlite",crate::native::hash(b"telegram:123")))).await.is_ok());
        drop(root);
    }
    #[tokio::test(flavor="current_thread")]
    async fn promotion_refuses_unverified_open_swapped_and_sidecars() {
        let (root,mut backend)=fixture().await;
        assert_eq!(backend.candidate.promote(),Err("candidate unverified"));
        authorize(&backend).await.unwrap();
        backend.candidate.verified=true;
        assert_eq!(backend.candidate.promote(),Err("candidate writer still in use"));
        backend.candidate.close_writer().unwrap();
        let source=backend.candidate.file.path.clone();
        let target=root.path().join(format!("confirmed-{}.sqlite",crate::native::hash(b"telegram:123")));
        std::fs::write(&target,b"previous").unwrap();
        std::fs::set_permissions(&target,std::fs::Permissions::from_mode(0o600)).unwrap();
        let sidecar=PathBuf::from(format!("{}-wal",target.display()));
        std::fs::write(&sidecar,b"unsafe").unwrap();
        assert_eq!(backend.candidate.promote(),Err("unsafe sqlite sidecar"));
        assert_eq!(std::fs::read(&target).unwrap(),b"previous");
        std::fs::remove_file(sidecar).unwrap();
        std::fs::rename(&source,root.path().join("moved")).unwrap();
        std::fs::write(&source,b"swapped").unwrap();
        assert_eq!(backend.candidate.promote(),Err("candidate changed"));
        assert_eq!(std::fs::read(&target).unwrap(),b"previous");
    }
    #[tokio::test(flavor="current_thread")]
    async fn closed_writer_retains_candidate_leases_until_owner_drop() {
        let (root,mut backend)=fixture().await;
        let confirmed=root.path().join("confirmed.sqlite");
        std::fs::write(&confirmed,b"last good").unwrap();
        backend.preflight().await.unwrap();
        let extra=backend.candidate.session.as_ref().unwrap().clone();
        assert_eq!(backend.candidate.close_writer(),Err("candidate writer still in use"));
        drop(extra);
        let key=backend.key;
        let path=backend.candidate.file.path.clone();
        let writer=Arc::downgrade(backend.candidate.session.as_ref().unwrap());
        let (_cancel_tx,cancel)=tokio::sync::oneshot::channel();
        let (stop_tx,stop_rx)=tokio::sync::oneshot::channel::<()>();
        let (quit_tx,quit_rx)=tokio::sync::oneshot::channel::<()>();
        let stopper=async { quit_rx.await.unwrap(); stop_tx.send(()).unwrap(); };
        let (result,())=tokio::join!(run_until_shutdown(async { Ok(()) },async { let _=stop_rx.await; },cancel,|| { let _=quit_tx.send(()); }),stopper);
        assert_eq!(result,Ok(()));
        backend.candidate.close_writer().unwrap();
        assert!(writer.upgrade().is_none());
        let reopened=SqliteSession::open(&path).await.unwrap();
        assert_eq!(reopened.dc_option(reopened.home_dc_id().unwrap()).unwrap().unwrap().auth_key,Some(key));
        drop(reopened);
        assert!(Candidate::create(root.path(),"telegram:123").await.is_err());
        assert!(crate::native::OwnershipGuard::live(root.path(),"telegram:456",&key).is_err());
        assert_eq!(std::fs::read(&confirmed).unwrap(),b"last good");
        drop(backend);
        assert!(Candidate::create(root.path(),"telegram:123").await.is_ok());
        assert!(crate::native::OwnershipGuard::live(root.path(),"telegram:456",&key).is_ok());
        assert_eq!(std::fs::read(&confirmed).unwrap(),b"last good");
    }
    struct Paused { backend:OwnedRecording, phase:&'static str, entered:std::sync::Arc<tokio::sync::Notify> }
    impl Paused {
        async fn pause(&self,phase:&str) { if self.phase==phase { self.entered.notify_one(); std::future::pending::<()>().await; } }
    }
    impl AuthBackend for Paused {
        async fn preflight(&self)->Result<(), &'static str> { self.backend.preflight().await?; self.pause("preflight").await; Ok(()) }
        fn key_owned(&self)->bool { self.backend.key_owned() }
        async fn sign_in(&self)->Result<(), &'static str> { self.pause("signin").await; self.backend.sign_in().await }
        async fn verify(&self)->Result<(), &'static str> { self.pause("verify").await; self.backend.verify().await }
    }
    #[tokio::test(flavor="current_thread")]
    async fn caller_abort_keeps_candidate_leases_until_worker_shutdown() {
        for phase in ["preflight","signin","verify"] {
            let (root,backend)=fixture().await;
            let confirmed=root.path().join("confirmed.sqlite");
            std::fs::write(&confirmed,b"previous confirmed state").unwrap();
            let key=backend.key;
            let entered=std::sync::Arc::new(tokio::sync::Notify::new());
            let paused=Paused { backend,phase,entered:entered.clone() };
            let (stop_tx,stop_rx)=tokio::sync::oneshot::channel::<()>();
            let (quit_tx,quit_rx)=tokio::sync::oneshot::channel::<()>();
            let (finished_tx,finished_rx)=tokio::sync::oneshot::channel::<()>();
            let caller=tokio::spawn(guarded_entry(move |cancel| async move {
                let result=run_until_shutdown(authorize(&paused),async { let _=stop_rx.await; },cancel,|| { let _=quit_tx.send(()); }).await;
                drop(paused);
                let _=finished_tx.send(());
                result
            }));
            entered.notified().await;
            caller.abort();
            assert!(caller.await.unwrap_err().is_cancelled());
            quit_rx.await.unwrap();
            assert!(Candidate::create(root.path(),"telegram:123").await.is_err());
            assert!(crate::native::OwnershipGuard::live(root.path(),"telegram:456",&key).is_err());
            assert_eq!(std::fs::read(&confirmed).unwrap(),b"previous confirmed state");
            stop_tx.send(()).unwrap();
            finished_rx.await.unwrap();
            assert!(Candidate::create(root.path(),"telegram:123").await.is_ok());
            assert!(crate::native::OwnershipGuard::live(root.path(),"telegram:456",&key).is_ok());
            assert_eq!(std::fs::read(&confirmed).unwrap(),b"previous confirmed state");
        }
    }
    impl OwnedRecording {
        async fn lifecycle(&self,cancel:tokio::sync::oneshot::Receiver<()>,stop:tokio::sync::oneshot::Receiver<()>,quit:tokio::sync::oneshot::Sender<()>)->Result<(), &'static str> {
            run_until_shutdown(authorize(self),async { let _=stop.await; },cancel,|| { let _=quit.send(()); }).await
        }
    }
    #[tokio::test(flavor="current_thread")]
    async fn candidate_owned_success_verifies_expected_bot() {
        let (_root,backend)=fixture().await;
        let (_cancel_tx,cancel)=tokio::sync::oneshot::channel();
        let (stop_tx,stop)=tokio::sync::oneshot::channel();
        let (quit,quit_rx)=tokio::sync::oneshot::channel();
        let stopper=async { quit_rx.await.unwrap(); stop_tx.send(()).unwrap(); };
        let (result,())=tokio::join!(backend.lifecycle(cancel,stop,quit),stopper);
        assert_eq!(result,Ok(()));
        assert_eq!(*backend.calls.lock().unwrap(),["preflight","key","signin","key","verify"]);
        let session=backend.candidate.session.as_ref().unwrap();
        assert!(session.owns(&backend.key));
        assert_eq!(session.dc_option(session.home_dc_id().unwrap()).unwrap().unwrap().auth_key,Some(backend.key));
    }
    #[tokio::test(flavor="current_thread")]
    async fn candidate_owned_key_contention_prevents_signin() {
        let (root,backend)=fixture().await;
        let guard=crate::native::OwnershipGuard::live(root.path(),"telegram:456",&backend.key).unwrap();
        let (_cancel_tx,cancel)=tokio::sync::oneshot::channel();
        let (stop_tx,stop)=tokio::sync::oneshot::channel();
        let (quit,quit_rx)=tokio::sync::oneshot::channel();
        let stopper=async { quit_rx.await.unwrap(); stop_tx.send(()).unwrap(); };
        let (result,())=tokio::join!(backend.lifecycle(cancel,stop,quit),stopper);
        assert_eq!(result,Err("preflight failed"));
        assert_eq!(*backend.calls.lock().unwrap(),["preflight"]);
        let session=backend.candidate.session.as_ref().unwrap();
        assert!(session.dc_option(session.home_dc_id().unwrap()).unwrap().unwrap().auth_key.is_none());
        drop(guard);
    }
    #[tokio::test(flavor="current_thread")]
    async fn candidate_owned_cancellation_holds_leases_until_shutdown() {
        let (root,backend)=fixture().await;
        assert!(backend.preflight().await.is_ok());
        let key=backend.key;
        let (cancel_tx,cancel)=tokio::sync::oneshot::channel();
        let (stop_tx,stop)=tokio::sync::oneshot::channel();
        let (quit,quit_rx)=tokio::sync::oneshot::channel();
        let task=tokio::spawn(async move {
            let result=backend.lifecycle(cancel,stop,quit).await;
            drop(backend);
            result
        });
        drop(cancel_tx);
        quit_rx.await.unwrap();
        assert!(Candidate::create(root.path(),"telegram:123").await.is_err());
        assert!(crate::native::OwnershipGuard::live(root.path(),"telegram:456",&key).is_err());
        stop_tx.send(()).unwrap();
        assert_eq!(task.await.unwrap(),Err("cancelled"));
        assert!(Candidate::create(root.path(),"telegram:123").await.is_ok());
        assert!(crate::native::OwnershipGuard::live(root.path(),"telegram:456",&key).is_ok());
    }
    #[tokio::test(flavor="current_thread")]
    async fn cancellation_keeps_candidate_guard_until_runner_stops() {
        use std::os::unix::fs::PermissionsExt;
        let root=tempfile::tempdir().unwrap();
        std::fs::set_permissions(root.path(),std::fs::Permissions::from_mode(0o700)).unwrap();
        let candidate=Candidate::create(root.path(),"telegram:123").await.unwrap();
        let (cancel_tx,cancel_rx)=tokio::sync::oneshot::channel();
        let (stopped_tx,stopped_rx)=tokio::sync::oneshot::channel::<()>();
        let (quit_tx,quit_rx)=tokio::sync::oneshot::channel::<()>();
        let task=tokio::spawn(async move {
            let result=run_until_shutdown(std::future::pending(),async { let _=stopped_rx.await; },cancel_rx,|| { let _=quit_tx.send(()); }).await;
            drop(candidate);
            result
        });
        drop(cancel_tx);
        quit_rx.await.unwrap();
        assert!(Candidate::create(root.path(),"telegram:123").await.is_err());
        stopped_tx.send(()).unwrap();
        assert_eq!(task.await.unwrap(),Err("cancelled"));
        assert!(Candidate::create(root.path(),"telegram:123").await.is_ok());
    }
    struct Recording { calls:Rc<RefCell<Vec<&'static str>>>, fail:bool, owned:bool }
    impl AuthBackend for Recording {
        async fn preflight(&self)->Result<(), &'static str> { self.calls.borrow_mut().push("preflight"); if self.fail { Err("preflight failed") } else { Ok(()) } }
        fn key_owned(&self)->bool { self.calls.borrow_mut().push("key"); self.owned }
        async fn sign_in(&self)->Result<(), &'static str> { self.calls.borrow_mut().push("signin"); Ok(()) }
        async fn verify(&self)->Result<(), &'static str> { self.calls.borrow_mut().push("verify"); Ok(()) }
    }
    #[tokio::test(flavor="current_thread")]
    async fn preflight_and_key_ownership_gate_signin() {
        for (fail,owned,expected) in [(true,true,vec!["preflight"]),(false,false,vec!["preflight","key"]),(false,true,vec!["preflight","key","signin","key","verify"])] {
            let calls=Rc::new(RefCell::new(Vec::new()));
            let result=authorize(&Recording { calls:calls.clone(),fail,owned }).await;
            assert_eq!(result.is_ok(),!fail&&owned);
            assert_eq!(*calls.borrow(),expected);
        }
    }

    #[tokio::test(flavor="current_thread")]
    async fn identity_is_checked_on_the_same_candidate_backend() {
        struct CandidateBackend { calls:RefCell<Vec<(&'static str,u64)>>, candidate:u64, expected:i64, actual:i64, bot:bool }
        impl AuthBackend for CandidateBackend {
            async fn preflight(&self)->Result<(), &'static str> { self.calls.borrow_mut().push(("preflight",self.candidate)); Ok(()) }
            fn key_owned(&self)->bool { self.calls.borrow_mut().push(("key",self.candidate)); true }
            async fn sign_in(&self)->Result<(), &'static str> { self.calls.borrow_mut().push(("signin",self.candidate)); if self.actual!=self.expected || !self.bot { Err("identity mismatch") } else { Ok(()) } }
            async fn verify(&self)->Result<(), &'static str> { self.calls.borrow_mut().push(("verify",self.candidate)); if self.actual!=self.expected || !self.bot { Err("identity mismatch") } else { Ok(()) } }
        }
        for (actual,bot,success) in [(123,true,true),(124,true,false),(123,false,false)] {
            let backend=CandidateBackend { calls:RefCell::new(Vec::new()),candidate:7,expected:123,actual,bot };
            assert_eq!(authorize(&backend).await.is_ok(),success);
            let calls=backend.calls.borrow();
            assert!(calls.iter().all(|(_,candidate)| *candidate==7));
            assert_eq!(calls.iter().any(|(call,_)| *call=="verify"),success);
        }
    }
}
