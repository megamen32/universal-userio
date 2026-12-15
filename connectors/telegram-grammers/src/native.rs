use grammers_client::Client;
use grammers_mtsender::SenderPool;
use grammers_session::storages::MemorySession;
use opentele2_core::api::ApiProfile;
use std::sync::Arc;

/// An unstarted pool: constructing it does not read a session or run networking.
pub struct PreparedClient {
    pub client: Client,
    pub pool: SenderPool,
}

impl PreparedClient {
    pub fn own_application(profile: &ApiProfile) -> Result<Self, &'static str> {
        if profile.api_id <= 0 || profile.api_hash.is_empty() {
            return Err("own application configuration required");
        }
        let pool = SenderPool::with_configuration(Arc::new(MemorySession::default()),
            profile.api_id, opentele2_grammers::connection_params(profile));
        let client = Client::new(pool.handle.clone());
        Ok(Self { client, pool })
    }
}
