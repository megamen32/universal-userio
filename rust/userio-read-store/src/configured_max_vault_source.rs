//! Same-open protected ConnectorSecrets source for exact retained MAX account.
//! No production TLS publisher, no network/ingress activation.
use super::super::configured_connected_vault::{Error as CustodyError, ProtectedVault, ROOT};
use super::{MaxPollError, MaxRow, RetainedMaxPoll};
use serde::Deserialize;
use std::ffi::OsString;
#[path = "configured_max_tls_source.rs"]
mod configured_max_tls_source;
use configured_max_tls_source::RetainedTlsPolicy;
use subtle::ConstantTimeEq;
use userio_max_adapter::max_session::{
    ConnectSocket, MaxSession, ObservedPersonalPeer, PersonalPoll, SelectedIdentity, SessionError,
};
use userio_max_adapter::max_web_socket::MaxWebConnector;

type Error = MaxPollError;
impl From<CustodyError> for MaxPollError {
    fn from(error: CustodyError) -> Self {
        match error {
            CustodyError::MissingBinding => Self::MissingBinding,
            CustodyError::Incompatible => Self::Incompatible,
            CustodyError::Changed => Self::Changed,
        }
    }
}
fn read_record(vault: &ProtectedVault, row: &MaxRow) -> Result<VaultRecord, Error> {
    vault
        .read_record(|bytes| decode_record(bytes, row).map_err(|_| CustodyError::Incompatible))
        .map_err(Into::into)
}
#[derive(Deserialize)]
struct VaultRecord {
    provider: String,
    kind: String,
    user_id: String,
    account_id: String,
    max_user_id: String,
    token: String,
    device_id: String,
}
impl VaultRecord {
    fn same(&self, other: &Self) -> bool {
        self.provider == other.provider
            && self.kind == other.kind
            && self.user_id == other.user_id
            && self.account_id == other.account_id
            && self.max_user_id == other.max_user_id
            && bool::from(self.token.as_bytes().ct_eq(other.token.as_bytes()))
            && bool::from(self.device_id.as_bytes().ct_eq(other.device_id.as_bytes()))
    }
    fn identity(&self) -> SelectedIdentity<'_> {
        SelectedIdentity {
            token: &self.token,
            device_id: &self.device_id,
            expected_user_id: &self.max_user_id,
            app_version: "26.12.10",
        }
    }
}
fn decode_record(bytes: &[u8], row: &MaxRow) -> Result<VaultRecord, Error> {
    let v: VaultRecord = serde_json::from_slice(bytes).map_err(|_| Error::Incompatible)?;
    let value_valid = |v: &str| {
        !v.is_empty()
            && v.len() <= 16_384
            && !v.chars().any(|c| c.is_control() || c.is_whitespace())
    };
    if v.provider != "max"
        || v.kind != "personal"
        || v.user_id != row.user_id
        || v.account_id != row.account_id
        || v.max_user_id != row.max_user_id
        || !value_valid(&v.token)
        || !value_valid(&v.device_id)
    {
        return Err(Error::Incompatible);
    }
    Ok(v)
}
#[derive(Eq, PartialEq)]
enum Route {
    Direct,
    Socks5 { host: String, port: u16 },
}
fn select_process_source(mut get: impl FnMut(&str) -> Option<OsString>) -> Result<Route, Error> {
    if get("USERIO_CONNECTION_SECRETS_DIR").is_some_and(|s| s.to_str() != Some(ROOT)) {
        return Err(Error::MissingBinding);
    }
    let proxy = get("USERIO_MAX_SOCKS").unwrap_or_default();
    let proxy = proxy.to_str().ok_or(Error::Incompatible)?.trim();
    if proxy.is_empty() {
        return Ok(Route::Direct);
    }
    let (host, port) = proxy.rsplit_once(':').ok_or(Error::Incompatible)?;
    let port = port
        .parse::<u16>()
        .ok()
        .filter(|n| *n != 0)
        .ok_or(Error::Incompatible)?;
    if host.is_empty()
        || host.chars().any(|c| c.is_control() || c.is_whitespace())
        || host.contains(['/', '@'])
    {
        return Err(Error::Incompatible);
    }
    Ok(Route::Socks5 {
        host: host.to_owned(),
        port,
    })
}
struct PreparedMaxPoll<'p, 'a, 'owner, 'store> {
    source: &'p RetainedMaxPoll<'a, 'owner, 'store>,
    vault: ProtectedVault,
    record: VaultRecord,
    route: Route,
    tls: RetainedTlsPolicy,
}
impl<'p, 'a, 'owner, 'store> PreparedMaxPoll<'p, 'a, 'owner, 'store> {
    fn prepare(source: &'p RetainedMaxPoll<'a, 'owner, 'store>) -> Result<Self, Error> {
        source.recheck()?;
        let route = select_process_source(|k| std::env::var_os(k))?;
        let tls = RetainedTlsPolicy::select(&route)?;
        let vault = ProtectedVault::select(&source.row.reference)?;
        let record = read_record(&vault, &source.row)?;
        let prepared = Self {
            source,
            vault,
            record,
            route,
            tls,
        };
        prepared.recheck()?;
        Ok(prepared)
    }
    fn recheck(&self) -> Result<(), Error> {
        self.source.recheck()?;
        if self.route != select_process_source(|k| std::env::var_os(k))?
            || !self
                .record
                .same(&read_record(&self.vault, &self.source.row)?)
        {
            return Err(Error::Changed);
        }
        self.tls.recheck(&self.route)?;
        self.source.recheck()
    }
    // Actual fixed native WSS constructor, private until an admitted
    // worker and durable readback/ingress are bound. No arbitrary TLS,
    // route or transport is accepted from a caller.
    fn selected_session(&self) -> Result<MaxSession<'_, MaxWebConnector>, Error> {
        self.recheck()?;
        let connector = self.tls.connector(&self.route)?;
        self.recheck()?;
        make_session(&self.record, connector)
    }

    /// Actual selected native read source, still no production worker or
    /// durable ingress receipt. The handle can observe one catalog peer at
    /// a time, never an arbitrary peer/cursor supplied by its caller.
    fn begin_personal_poll<'s>(
        &'s self,
    ) -> Result<SelectedMaxPersonalPoll<'s, 'p, 'a, 'owner, 'store>, Error> {
        let mut verify = || self.recheck().map_err(|_| SessionError::Configuration);
        let poll = self
            .selected_session()?
            .start_personal_poll(unix_ms, &mut verify)
            .map_err(|_| Error::MissingBinding)?;
        Ok(SelectedMaxPersonalPoll {
            prepared: self,
            poll,
        })
    }
}
fn unix_ms() -> Result<i64, SessionError> {
    let elapsed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|_| SessionError::Configuration)?;
    i64::try_from(elapsed.as_millis()).map_err(|_| SessionError::Configuration)
}
struct SelectedMaxPersonalPoll<'s, 'p, 'a, 'owner, 'store> {
    prepared: &'s PreparedMaxPoll<'p, 'a, 'owner, 'store>,
    poll: PersonalPoll<'s, MaxWebConnector>,
}
impl SelectedMaxPersonalPoll<'_, '_, '_, '_, '_> {
    fn next(&mut self) -> Result<Option<ObservedPersonalPeer>, Error> {
        let prepared = self.prepared;
        let mut verify = || prepared.recheck().map_err(|_| SessionError::Configuration);
        let mut cursor = |peer| {
            prepared
                .source
                .read_personal_cursor(peer)
                .map_err(|_| SessionError::Configuration)
        };
        self.poll
            .next(unix_ms, &mut verify, &mut cursor)
            .map_err(|_| Error::MissingBinding)
    }
}

fn make_session<C: ConnectSocket>(
    record: &VaultRecord,
    connector: C,
) -> Result<MaxSession<'_, C>, Error> {
    MaxSession::new(connector, record.identity()).map_err(|_| Error::Incompatible)
}

#[cfg(test)]
#[path = "configured_max_vault_source_tests.rs"]
mod tests;
