use std::{path::{Path,PathBuf},sync::Arc,os::unix::fs::{OpenOptionsExt,MetadataExt,PermissionsExt}};
use grammers_client::Client;
use grammers_mtsender::SenderPool;
use opentele2_core::api::ApiProfile;
use grammers_session::storages::SqliteSession;
use crate::key_session::KeySession;
use sha2::{Digest,Sha256};
use crate::native::CandidateGuard;

/// Fresh private candidate. No login or promotion operation is exposed yet.
pub struct Candidate {
    session:Option<Arc<KeySession>>,
    file:CandidateFile,
    _guard:CandidateGuard,
}

struct CandidateFile { path:PathBuf, inode:(u64,u64) }
impl Drop for CandidateFile {
    fn drop(&mut self) {
        if let Ok(metadata)=std::fs::symlink_metadata(&self.path) {
            if metadata.is_file() && (metadata.dev(),metadata.ino())==self.inode { let _=std::fs::remove_file(&self.path); }
        }
    }
}

impl Candidate {
    pub async fn create(directory:&Path, account:&str)->Result<Self,&'static str> {
        let metadata=std::fs::symlink_metadata(directory).map_err(|_| "directory unavailable")?;
        if !metadata.is_dir() || metadata.permissions().mode()&0o077!=0 { return Err("directory permissions unsafe"); }
        let guard=CandidateGuard::acquire(directory,account).map_err(|_| "ownership unavailable")?;
        let name:String=Sha256::digest(account.as_bytes()).iter().map(|b| format!("{b:02x}")).collect();
        let path=directory.join(format!("candidate-{name}.sqlite"));
        let file=std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).custom_flags(0x20000).open(&path).map_err(|_| "candidate unavailable")?;
        let metadata=file.metadata().map_err(|_| "candidate unavailable")?;
        let inode=(metadata.dev(),metadata.ino());
        drop(file);
        let file=CandidateFile { path,inode };
        let session=SqliteSession::open(&file.path).await.map_err(|_| "candidate unavailable")?;
        let current=std::fs::symlink_metadata(&file.path).map_err(|_| "candidate unavailable")?;
        if !current.is_file() || (current.dev(),current.ino())!=inode || current.nlink()!=1 || current.permissions().mode()&0o077!=0 { return Err("candidate changed"); }
        Ok(Self { file,session:Some(Arc::new(KeySession::new(session,directory.to_path_buf()))),_guard:guard })
    }

    /// Builds a client from this candidate only; it does not start the runner.
    pub fn bind(self,profile:ApiProfile)->Result<BoundCandidate,&'static str> {
        if profile.api_id<=0 || profile.api_hash.is_empty() { return Err("own application configuration required"); }
        let session=self.session.as_ref().ok_or("candidate unavailable")?.clone();
        let pool=SenderPool::with_configuration(session,profile.api_id,opentele2_grammers::connection_params(&profile));
        let client=Client::new(pool.handle.clone());
        Ok(BoundCandidate { candidate:self, client, pool, profile })
    }
}

/// Internal staging object: no API exposes the client, runner or credentials.
pub struct BoundCandidate { candidate:Candidate, client:Client, pool:SenderPool, profile:ApiProfile }

impl BoundCandidate {
    /// Performs no network activity; validates the original candidate binding.
    pub fn validate(&self)->Result<(), &'static str> {
        let current=std::fs::symlink_metadata(&self.candidate.file.path).map_err(|_| "candidate unavailable")?;
        if !current.is_file() || (current.dev(),current.ino())!=self.candidate.file.inode || current.nlink()!=1 || current.permissions().mode()&0o077!=0 { return Err("candidate changed"); }
        if self.profile.api_id<=0 || self.profile.api_hash.is_empty() { return Err("own application configuration required"); }
        let _=(&self.client,&self.pool);
        Ok(())
    }

}

impl Drop for Candidate {
    fn drop(&mut self) {
        drop(self.session.take());
        let _=&self.file;
    }
}
