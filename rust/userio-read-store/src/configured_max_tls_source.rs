//! Restrictive existing-environment MAX TLS producer.
//! Default OpenSSL paths/direct directory bundles are deliberately unbound:
//! deployment must explicitly select an equivalent certificate-only file.
//! No fallback, real file read in tests, network or activation.
use super::super::super::configured_explicit_ca_source::{
    select_openssl_policy, selected_path, Policy, RetainedCaSource,
};
use super::{Error, Route};
use std::ffi::OsString;
#[cfg(test)]
use std::path::PathBuf;
use userio_max_adapter::max_web_socket::{MaxWebConnector, SelectedRoute};
fn select_policy(
    route: &Route,
    mut get: impl FnMut(&str) -> Option<OsString>,
) -> Result<Policy, Error> {
    match route {
        Route::Direct => {
            // Existing websocket-client may use implicit HTTP(S) proxy.
            // No unknown proxy bypass policy is silently downgraded.
            if [
                "HTTPS_PROXY",
                "https_proxy",
                "HTTP_PROXY",
                "http_proxy",
                "ALL_PROXY",
                "all_proxy",
            ]
            .into_iter()
            .any(|k| get(k).is_some_and(|s| !s.is_empty()))
            {
                return Err(Error::MissingBinding);
            }
            Ok(Policy {
                ca: selected_path(get("WEBSOCKET_CLIENT_CA_BUNDLE"))?,
                empty_dir: None,
            })
        }
        Route::Socks5 { .. } => {
            // OpenSSL load_default_certs includes BOTH configured file and
            // hashed CA directories. To match exactly, require a protected
            // empty directory rather than ignore another trust source.
            Ok(select_openssl_policy(get)?)
        }
    }
}
pub(super) struct RetainedTlsPolicy {
    policy: Policy,
    ca: RetainedCaSource,
}
impl RetainedTlsPolicy {
    pub(super) fn select(route: &Route) -> Result<Self, Error> {
        let policy = select_policy(route, |k| std::env::var_os(k))?;
        let ca = RetainedCaSource::select(&policy)?;
        let selected = Self { policy, ca };
        selected.recheck(route)?;
        Ok(selected)
    }
    pub(super) fn recheck(&self, route: &Route) -> Result<(), Error> {
        if select_policy(route, |k| std::env::var_os(k))? != self.policy {
            return Err(Error::Changed);
        }
        Ok(self.ca.recheck()?)
    }
    pub(super) fn connector(&self, route: &Route) -> Result<MaxWebConnector, Error> {
        self.recheck(route)?;
        let bytes = self.ca.read_ca()?;
        let selected = match route {
            Route::Direct => SelectedRoute::Direct,
            Route::Socks5 { host, port } => SelectedRoute::Socks5 {
                host: host.clone(),
                port: *port,
            },
        };
        let connector = MaxWebConnector::from_selected_ca_pem(selected, &bytes)
            .map_err(|_| Error::Incompatible)?;
        self.recheck(route)?;
        Ok(connector)
    }
}
#[cfg(test)]
#[path = "configured_max_tls_source_tests.rs"]
mod tests;
