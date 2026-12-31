use super::{file_digest, id, no_sidecars, stable, Directory, DurableSnapshotError, Identity};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::Read,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};
use DurableSnapshotError::*;

// Operator rehearsal only: make a new protected byte-for-byte stage from an
// already selected closed backup and independently observed digest. This
// does not create an activation/drain receipt or change any deployment path.
const RESTORE_NAME: &str = "native-writer-restore.sqlite3";

pub(in super::super) struct RestoredStage {
    directory: Directory,
    identity: Identity,
    bytes: u64,
    digest: String,
}
impl RestoredStage {
    pub(in super::super) fn path(&self) -> PathBuf {
        self.directory.path.join(RESTORE_NAME)
    }
    pub(in super::super) fn verify_closed(&self) -> Result<(), DurableSnapshotError> {
        no_sidecars(&self.directory, RESTORE_NAME)?;
        if file_digest(
            &self.directory,
            RESTORE_NAME,
            self.identity,
            self.bytes,
            false,
        )? != self.digest
        {
            return Err(Readback);
        }
        Ok(())
    }
    pub(in super::super) fn verify_opened_path(&self) -> Result<(), DurableSnapshotError> {
        self.directory.recheck()?;
        let actual = fs::symlink_metadata(self.path()).map_err(|_| UnsafeFile)?;
        if id(&actual) != self.identity
            || !actual.is_file()
            || actual.nlink() != 1
            || actual.len() != self.bytes
        {
            return Err(UnsafeFile);
        }
        no_sidecars(&self.directory, RESTORE_NAME)
    }
}

pub(in super::super) fn restore_closed_stage(
    backup: &Path,
    expected_digest: &str,
    stage_directory: &Path,
    evidence_directory: &Path,
) -> Result<RestoredStage, DurableSnapshotError> {
    use std::io::{Seek, SeekFrom};
    if expected_digest.len() != 64
        || !expected_digest
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(Readback);
    }
    let source = Directory::open(backup.parent().ok_or(UnsafeDirectory)?)?;
    let name = backup
        .file_name()
        .and_then(|v| v.to_str())
        .ok_or(UnsafeFile)?;
    let stage = Directory::open(stage_directory)?;
    let evidence = Directory::open(evidence_directory)?;
    let identities = [
        source.chain.last(),
        stage.chain.last(),
        evidence.chain.last(),
    ];
    if identities[0] == identities[1]
        || identities[0] == identities[2]
        || identities[1] == identities[2]
    {
        return Err(UnsafeDirectory);
    }
    no_sidecars(&source, name)?;
    stage.absent(RESTORE_NAME)?;
    no_sidecars(&stage, RESTORE_NAME)?;
    // The operator must supply independent empty stage evidence storage;
    // a duplicate or partially attempted prior stage is never overwritten.
    for entry in [
        "backup-1.sqlite3",
        "backup-1.sqlite3.partial",
        "receipt-1.json",
        "receipt-1.json.partial",
    ] {
        evidence.absent(entry)?;
    }
    let mut input = source.child(name, libc::O_RDONLY)?;
    let observed = source.check_file(name, &input, None)?;
    let bytes = observed.len();
    if bytes == 0 || bytes > super::super::MAX_SNAPSHOT_BYTES {
        return Err(Readback);
    }
    // Read through the same held FD before creating anything. Bound both
    // passes and check exact metadata/sidecars around them.
    let mut hash = Sha256::new();
    let mut buffer = [0u8; 65536];
    let mut remaining = bytes;
    while remaining > 0 {
        let take = remaining.min(buffer.len() as u64) as usize;
        let n = input.read(&mut buffer[..take]).map_err(|_| Io)?;
        if n == 0 {
            return Err(Readback);
        }
        remaining -= n as u64;
        hash.update(&buffer[..n]);
    }
    if input.read(&mut buffer[..1]).map_err(|_| Io)? != 0
        || format!("{:x}", hash.finalize()) != expected_digest
        || stable(&source.check_file(name, &input, Some(id(&observed)))?) != stable(&observed)
    {
        return Err(Readback);
    }
    no_sidecars(&source, name)?;
    input.seek(SeekFrom::Start(0)).map_err(|_| Io)?;
    let mut output = stage.child(RESTORE_NAME, libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL)?;
    let created = stage.check_file(RESTORE_NAME, &output, None)?;
    let identity = id(&created);
    if created.len() != 0 {
        return Err(UnsafeFile);
    }
    if std::io::copy(&mut (&mut input).take(bytes), &mut output).map_err(|_| Io)? != bytes
        || input.read(&mut buffer[..1]).map_err(|_| Io)? != 0
        || stable(&source.check_file(name, &input, Some(id(&observed)))?) != stable(&observed)
    {
        return Err(Readback);
    }
    no_sidecars(&source, name)?;
    output.sync_all().map_err(|_| Io)?;
    if stage
        .check_file(RESTORE_NAME, &output, Some(identity))?
        .len()
        != bytes
    {
        return Err(Readback);
    }
    drop(output);
    stage.file.sync_all().map_err(|_| Io)?;
    let restored = RestoredStage {
        directory: stage,
        identity,
        bytes,
        digest: expected_digest.to_owned(),
    };
    restored.verify_closed()?;
    Ok(restored)
}
