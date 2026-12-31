//! Bound record decoding, identity comparison and process route selection.
use super::super::super::configured_connected_vault::ROOT;
use super::{CustodyError, Error, MaxRow, ProtectedVault};
use serde::Deserialize;
use std::ffi::OsString;
use subtle::ConstantTimeEq;
use userio_max_adapter::max_session::SelectedIdentity;

pub(super) fn read_record(vault: &ProtectedVault, row: &MaxRow) -> Result<VaultRecord, Error> {
    vault
        .read_record(|bytes| decode_record(bytes, row).map_err(|_| CustodyError::Incompatible))
        .map_err(Into::into)
}
#[derive(Deserialize)]
pub(super) struct VaultRecord {
    provider: String,
    kind: String,
    user_id: String,
    account_id: String,
    max_user_id: String,
    token: String,
    device_id: String,
}
impl VaultRecord {
    pub(super) fn same(&self, other: &Self) -> bool {
        self.provider == other.provider
            && self.kind == other.kind
            && self.user_id == other.user_id
            && self.account_id == other.account_id
            && self.max_user_id == other.max_user_id
            && bool::from(self.token.as_bytes().ct_eq(other.token.as_bytes()))
            && bool::from(self.device_id.as_bytes().ct_eq(other.device_id.as_bytes()))
    }
    pub(super) fn identity(&self) -> SelectedIdentity<'_> {
        SelectedIdentity {
            token: &self.token,
            device_id: &self.device_id,
            expected_user_id: &self.max_user_id,
            app_version: "26.12.10",
        }
    }
}
pub(super) fn decode_record(bytes: &[u8], row: &MaxRow) -> Result<VaultRecord, Error> {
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
pub(super) enum Route {
    Direct,
    Socks5 { host: String, port: u16 },
}
pub(super) fn select_process_source(
    mut get: impl FnMut(&str) -> Option<OsString>,
) -> Result<Route, Error> {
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
