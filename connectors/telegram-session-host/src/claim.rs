//! A local reader fence held until the last in-flight use of the account ends.
use anyhow::Result;
use sha2::{Digest, Sha256};
use std::fs::{File, OpenOptions};
use std::path::Path;

pub(super) fn take(database: &Path, kind: &str, account: &str) -> Result<File> {
    let path = database.canonicalize()?;
    let mut name = path.into_os_string();
    name.push(format!(".reader-{kind}-{:x}", Sha256::digest(account)));
    // Never unlink the lock file: a second process could lock a different inode.
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(name)?;
    lock.try_lock()?;
    Ok(lock)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, time::SystemTime};

    #[test]
    fn reader_fence_is_exclusive_independent_and_released_on_close() {
        let path = std::env::temp_dir().join(format!(
            "tsh-lock-{}-{:?}",
            std::process::id(),
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap()
        ));
        fs::create_dir(&path).unwrap();
        let db = path.join("claims");
        File::create(&db).unwrap();
        let first = take(&db, "identity", "telegram:42").unwrap();
        assert!(take(&db, "identity", "telegram:42").is_err());
        assert!(take(&db, "identity", "telegram:43").is_ok());
        drop(first);
        assert!(take(&db, "identity", "telegram:42").is_ok());
        fs::remove_dir_all(path).unwrap();
    }
}
