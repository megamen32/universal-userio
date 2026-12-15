use std::{path::{Path,PathBuf},os::unix::fs::{OpenOptionsExt,MetadataExt,PermissionsExt}};
use grammers_session::storages::SqliteSession;
use sha2::{Digest,Sha256};
use crate::native::CandidateGuard;

/// Fresh private candidate. No login or promotion operation is exposed yet.
pub struct Candidate {
    session:Option<SqliteSession>,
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
        Ok(Self { file,session:Some(session),_guard:guard })
    }
}

impl Drop for Candidate {
    fn drop(&mut self) {
        drop(self.session.take());
        let _=&self.file;
    }
}
