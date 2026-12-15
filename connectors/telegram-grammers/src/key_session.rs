use std::{path::PathBuf,sync::{Arc,Mutex}};
use grammers_session::{BoxFuture,Session,storages::SqliteSession,types::{DcOption,PeerId,PeerInfo,UpdateState,UpdatesState}};

#[derive(Default)]
pub(crate) struct LeaseMap(std::collections::HashMap<[u8;256],std::fs::File>);
impl std::ops::Deref for LeaseMap { type Target=std::collections::HashMap<[u8;256],std::fs::File>; fn deref(&self)->&Self::Target { &self.0 } }
impl std::ops::DerefMut for LeaseMap { fn deref_mut(&mut self)->&mut Self::Target { &mut self.0 } }
impl Drop for LeaseMap { fn drop(&mut self) { for file in self.0.values() { let _=file.unlock(); } } }
pub(crate) type KeyLeases = Arc<Mutex<LeaseMap>>;
pub(crate) struct KeySession { pub inner:SqliteSession, pub directory:PathBuf, keys:KeyLeases, _guard:Option<Arc<crate::native::CandidateGuard>> }

impl KeySession {
    pub fn new(inner:SqliteSession,directory:PathBuf,keys:KeyLeases,guard:Option<Arc<crate::native::CandidateGuard>>)->Self { Self { inner,directory,keys,_guard:guard } }
    pub fn owns(&self,key:&[u8;256])->bool { self.keys.lock().map(|m| m.contains_key(key)).unwrap_or(false) }
}
impl Session for KeySession {
    type Error=std::io::Error;
    fn home_dc_id(&self)->Result<i32,Self::Error> { self.inner.home_dc_id().map_err(std::io::Error::other) }
    fn set_home_dc_id(&self,id:i32)->BoxFuture<'_,Result<(),Self::Error>> { Box::pin(async move { self.inner.set_home_dc_id(id).await.map_err(std::io::Error::other) }) }
    fn dc_option(&self,id:i32)->Result<Option<DcOption>,Self::Error> { self.inner.dc_option(id).map_err(std::io::Error::other) }
    fn set_dc_option(&self,option:&DcOption)->BoxFuture<'_,Result<(),Self::Error>> {
        let option=option.clone();
        Box::pin(async move {
            if let Some(key)=option.auth_key {
                let mut keys=self.keys.lock().map_err(|_| std::io::Error::other("key lock unavailable"))?;
                if !keys.contains_key(&key) {
                    let file=crate::native::lock_file(&self.directory,&format!("{}.lock",crate::native::hash(&key)),false)?;
                    keys.insert(key,file);
                }
            }
            self.inner.set_dc_option(&option).await.map_err(std::io::Error::other)
        })
    }
    fn peer(&self,id:PeerId)->BoxFuture<'_,Result<Option<PeerInfo>,Self::Error>> { Box::pin(async move { self.inner.peer(id).await.map_err(std::io::Error::other) }) }
    fn cache_peer(&self,peer:PeerInfo)->BoxFuture<'_,Result<(),Self::Error>> { Box::pin(async move { self.inner.cache_peer(peer).await.map_err(std::io::Error::other) }) }
    fn updates_state(&self)->BoxFuture<'_,Result<UpdatesState,Self::Error>> { Box::pin(async move { self.inner.updates_state().await.map_err(std::io::Error::other) }) }
    fn set_update_state(&self,state:UpdateState)->BoxFuture<'_,Result<(),Self::Error>> { Box::pin(async move { self.inner.set_update_state(state).await.map_err(std::io::Error::other) }) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use grammers_session::SessionData;
    #[tokio::test(flavor="current_thread")]
    async fn last_owner_releases_key_even_if_fork_inherited_descriptor() {
        crate::native::init_sqlite().await.unwrap();
        let root=tempfile::tempdir().unwrap();
        let key=[42u8;256];
        let keys:KeyLeases=Default::default();
        let session=KeySession::new(SqliteSession::open(root.path().join("session.sqlite")).await.unwrap(),root.path().to_path_buf(),keys.clone(),None);
        let data=SessionData::default();
        let mut dc=data.dc_options.get(&data.home_dc).unwrap().clone();
        dc.auth_key=Some(key);
        session.set_dc_option(&dc).await.unwrap();
        let inherited=keys.lock().unwrap().get(&key).unwrap().try_clone().unwrap();
        assert!(crate::native::OwnershipGuard::live(root.path(),"telegram:456",&key).is_err());
        drop(session);
        drop(keys);
        let reacquired=crate::native::OwnershipGuard::live(root.path(),"telegram:456",&key);
        assert!(reacquired.is_ok(),"key reacquisition failed: {:?}",reacquired.err().map(|e| e.kind()));
        drop(inherited);
    }
    #[tokio::test(flavor="current_thread")]
    async fn contention_refuses_before_key_persistence() {
        crate::native::init_sqlite().await.unwrap();
        let root=tempfile::tempdir().unwrap();
        let key=[42u8;256];
        let guard=crate::native::OwnershipGuard::live(root.path(),"telegram:456",&key).unwrap();
        let session=KeySession::new(SqliteSession::open(root.path().join("session.sqlite")).await.unwrap(),root.path().to_path_buf(),Default::default(),None);
        let data=SessionData::default();
        let mut dc=data.dc_options.get(&data.home_dc).unwrap().clone(); dc.auth_key=Some(key);
        assert!(session.set_dc_option(&dc).await.is_err());
        assert!(session.dc_option(dc.id).unwrap().unwrap().auth_key.is_none());
        drop(guard);
        session.set_dc_option(&dc).await.unwrap();
        assert!(session.owns(&key));
        assert!(crate::native::OwnershipGuard::live(root.path(),"telegram:456",&key).is_err());
    }
}
