use grammers_client::Client;
use grammers_mtsender::SenderPool;
use grammers_session::storages::MemorySession;
use opentele2_core::api::ApiProfile;
use std::sync::Arc;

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
