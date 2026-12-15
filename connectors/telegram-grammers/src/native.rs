use grammers_client::Client;
use grammers_mtsender::SenderPool;
use grammers_session::storages::MemorySession;
use opentele2_core::api::ApiProfile;
use std::sync::Arc;
use sha2::{Digest, Sha256};
use std::os::unix::fs::OpenOptionsExt;

pub struct OwnershipGuard(Vec<std::fs::File>);

fn lock_file(directory: &std::path::Path, name: &str, shared: bool) -> std::io::Result<std::fs::File> {
    use std::os::unix::fs::DirBuilderExt;
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(directory)?;
    let file = std::fs::OpenOptions::new().read(true).write(true).create(true).truncate(false)
        .mode(0o600).custom_flags(0x20000).open(directory.join(name))?;
    if !file.metadata()?.is_file() { return Err(std::io::Error::other("ownership_lock_not_regular")); }
    if shared { file.try_lock_shared()?; } else { file.try_lock()?; }
    Ok(file)
}

fn hash(bytes: &[u8]) -> String { Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect() }

impl OwnershipGuard {
    pub fn unknown(directory: &std::path::Path) -> std::io::Result<Self> {
        Ok(Self(vec![lock_file(directory, "migration-admission.lock", false)?]))
    }
    pub fn rust_admission(directory: &std::path::Path) -> std::io::Result<Self> {
        Ok(Self(vec![lock_file(directory, "migration-admission.lock", true)?]))
    }
    pub fn account(directory: &std::path::Path, account: &str, key: &[u8]) -> std::io::Result<Self> {
        let digits = account.strip_prefix("telegram:").unwrap_or("");
        if digits.is_empty() || digits.starts_with('0') || !digits.bytes().all(|b| b.is_ascii_digit()) || key.len() != 256 {
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "invalid account or key"));
        }
        Ok(Self(vec![lock_file(directory, &format!("account-{}.lock", hash(account.as_bytes())), false)?,
            lock_file(directory, &format!("{}.lock", hash(key)), false)?]))
    }
}

impl Drop for OwnershipGuard {
    fn drop(&mut self) { for file in &self.0 { let _ = file.unlock(); } }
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
    client: Client,
    pool: SenderPool,
    _guard: AccountGuard,
}

impl PreparedClient {
    pub fn own_application(profile: &ApiProfile, guard: AccountGuard) -> Result<Self, &'static str> {
        if profile.api_id <= 0 || profile.api_hash.is_empty() {
            return Err("own application configuration required");
        }
        let pool = SenderPool::with_configuration(Arc::new(MemorySession::default()),
            profile.api_id, opentele2_grammers::connection_params(profile));
        let client = Client::new(pool.handle.clone());
        Ok(Self { client, pool, _guard: guard })
    }

    pub fn client(&self) -> &Client { &self.client }
    pub fn pool(&mut self) -> &mut SenderPool { &mut self.pool }
}
