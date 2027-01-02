//! Actual private staged operator intent and post-commit evidence only.
//! A local receipt can never grant production activation or switch ingress.
use super::{id, stable, Directory, DurableSnapshotError, Identity};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom, Write},
    path::Path,
};
use DurableSnapshotError::*;

const INTENT: &str = "activation-intent.json";
const RECEIPT: &str = "activated-stage-receipt.json";
fn hex(raw: &str, len: usize) -> bool {
    raw.len() == len
        && raw
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Intent {
    status: String,
    runtime_activation: String,
    revision: String,
    backend_id: String,
    voice_id: String,
    binary_sha256: String,
    source_backup_sha256: String,
    prior_stage_backup_sha256: String,
    rehearsal_sha256: String,
    original_schema_marker: i64,
    #[serde(default)]
    sms_acceptance_endpoint: Option<String>,
}
pub(in super::super) struct SelectedActivationIntent {
    directory: Directory,
    identity: Identity,
    digest: String,
    intent: Intent,
}
fn read_intent(
    directory: &Directory,
    expected: Option<Identity>,
) -> Result<(Identity, Vec<u8>), DurableSnapshotError> {
    let mut file = directory.child(INTENT, libc::O_RDONLY)?;
    let before = directory.check_file(INTENT, &file, expected)?;
    if before.len() == 0 || before.len() > 8192 {
        return Err(Readback);
    }
    let mut bytes = Vec::new();
    (&mut file)
        .take(8193)
        .read_to_end(&mut bytes)
        .map_err(|_| Io)?;
    if bytes.len() as u64 != before.len()
        || stable(&directory.check_file(INTENT, &file, Some(id(&before)))?) != stable(&before)
    {
        return Err(Readback);
    }
    Ok((id(&before), bytes))
}
fn executable_digest() -> Result<String, DurableSnapshotError> {
    // The running process was checked against the protected procfs/process
    // model before this actual executable descriptor is opened.
    let mut file = File::open("/proc/self/exe").map_err(|_| Io)?;
    let before = file.metadata().map_err(|_| Io)?;
    if !before.is_file() || before.len() == 0 || before.len() > 512 * 1024 * 1024 {
        return Err(UnsafeFile);
    }
    let mut hash = Sha256::new();
    let mut buffer = [0u8; 65536];
    let mut remaining = before.len();
    while remaining > 0 {
        let n = file
            .read(&mut buffer[..remaining.min(65536) as usize])
            .map_err(|_| Io)?;
        if n == 0 {
            return Err(Readback);
        }
        hash.update(&buffer[..n]);
        remaining -= n as u64;
    }
    if file.read(&mut buffer[..1]).map_err(|_| Io)? != 0
        || stable(&file.metadata().map_err(|_| Io)?) != stable(&before)
    {
        return Err(Readback);
    }
    Ok(format!("{:x}", hash.finalize()))
}

pub(in super::super) fn read_activation_intent(
    directory: &Path,
    expected_digest: &str,
    source_digest: &str,
) -> Result<SelectedActivationIntent, DurableSnapshotError> {
    if !hex(expected_digest, 64) || !hex(source_digest, 64) {
        return Err(Readback);
    }
    let directory = Directory::open(directory)?;
    directory.absent(RECEIPT)?;
    let (identity, bytes) = read_intent(&directory, None)?;
    let digest = format!("{:x}", Sha256::digest(&bytes));
    if digest != expected_digest {
        return Err(Readback);
    }
    let intent: Intent = serde_json::from_slice(&bytes).map_err(|_| Readback)?;
    if intent.sms_acceptance_endpoint.as_ref().is_some_and(|endpoint| {
        !cfg!(feature="sms-native-provider-config") ||
        endpoint.strip_prefix("http://127.0.0.1:").and_then(|port|port.parse::<u16>().ok().filter(|n|*n>0&&n.to_string()==port)).is_none()
    }) || intent.status != "staged_activation_intent"
        || intent.runtime_activation != "stage_only"
        || !hex(&intent.revision, 40)
        || !hex(&intent.backend_id, 64)
        || !hex(&intent.voice_id, 64)
        || intent.backend_id == intent.voice_id
        || !hex(&intent.binary_sha256, 64)
        || intent.source_backup_sha256 != source_digest
        || !hex(&intent.prior_stage_backup_sha256, 64)
        || !hex(&intent.rehearsal_sha256, 64)
        || executable_digest()? != intent.binary_sha256
    {
        return Err(Readback);
    }
    Ok(SelectedActivationIntent {
        directory,
        identity,
        digest,
        intent,
    })
}
impl SelectedActivationIntent {
    pub(in super::super) fn sms_acceptance_endpoint(&self)->Option<&str>{
        self.intent.sms_acceptance_endpoint.as_deref()
    }
    pub(in super::super) fn publish(
        self,
        marker: i64,
        staged_backup_sha256: &str,
    ) -> Result<(), DurableSnapshotError> {
        if marker != self.intent.original_schema_marker.max(1) || !hex(staged_backup_sha256, 64) {
            return Err(Readback);
        }
        let (_, bytes) = read_intent(&self.directory, Some(self.identity))?;
        if format!("{:x}", Sha256::digest(&bytes)) != self.digest {
            return Err(Readback);
        }
        let mut value = serde_json::json!({
            "status":"staged_writer_activated","runtime_activation":"stage_only","production_ready":false,
            "revision":self.intent.revision,"backend_id":self.intent.backend_id,"voice_id":self.intent.voice_id,
            "binary_sha256":self.intent.binary_sha256,"source_backup_sha256":self.intent.source_backup_sha256,
            "activation_intent_sha256":self.digest,"rehearsal_sha256":self.intent.rehearsal_sha256,
            "staged_backup_sha256":staged_backup_sha256,"schema_marker":marker,
        });
        if let Some(endpoint)=self.intent.sms_acceptance_endpoint.as_ref(){
            value["sms_acceptance_endpoint"]=serde_json::json!(endpoint);
        }
        let mut bytes = serde_json::to_vec(&value).map_err(|_| Readback)?;
        bytes.push(b'\n');
        let mut output = self
            .directory
            .child(RECEIPT, libc::O_RDWR | libc::O_CREAT | libc::O_EXCL)?;
        let before = self.directory.check_file(RECEIPT, &output, None)?;
        if before.len() != 0 {
            return Err(UnsafeFile);
        }
        output.write_all(&bytes).map_err(|_| Io)?;
        output.sync_all().map_err(|_| Io)?;
        output.seek(SeekFrom::Start(0)).map_err(|_| Io)?;
        let mut check = Vec::new();
        (&mut output)
            .take(8193)
            .read_to_end(&mut check)
            .map_err(|_| Io)?;
        if check != bytes
            || self
                .directory
                .check_file(RECEIPT, &output, Some(id(&before)))?
                .len()
                != bytes.len() as u64
        {
            return Err(Readback);
        }
        self.directory.file.sync_all().map_err(|_| Io)?;
        self.directory.recheck()
    }
}
