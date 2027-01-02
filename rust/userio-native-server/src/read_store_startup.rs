//! Actual process configuration selection through the existing read-store.
//! Retain the opened read-only store, never infer authority or readiness.
use super::{route, unavailable_readiness, Reply};
use userio_core::read_startup_paths::ReadStartupPathError;
#[cfg(unix)]
use userio_read_store::NativeReadRuntimeHandle;
use userio_read_store::{read_current_process_startup, ProcessSelectedReadStartup};

/// Actual read-only process startup. This owns the selected store for the
/// listener lifetime; neither an open nor a schema check can admit an owner.
pub struct BootstrapRuntime {
    status: &'static str,
    #[cfg(unix)]
    _store: Option<NativeReadRuntimeHandle>,
}

impl BootstrapRuntime {
    pub fn from_process() -> Self {
        Self::from_selection(read_current_process_startup())
    }

    fn from_selection(selection: Result<ProcessSelectedReadStartup, ReadStartupPathError>) -> Self {
        match selection {
            #[cfg(unix)]
            Ok(selection) => match selection.open_read_runtime() {
                Ok(store) => Self {
                    status: "store_open_unverified",
                    _store: Some(store),
                },
                Err(_) => Self {
                    status: "read_store_unavailable",
                    _store: None,
                },
            },
            #[cfg(not(unix))]
            Ok(_) => Self {
                status: "read_store_unavailable",
            },
            Err(error) => Self {
                status: match error {
                    ReadStartupPathError::DatabasePathRequired => "database_config_missing",
                    ReadStartupPathError::InvalidDatabasePath => "database_config_invalid",
                },
                #[cfg(unix)]
                _store: None,
            },
        }
    }

    /// Safe fixed diagnostic; never serialize configured path or SQLite error.
    pub fn startup_status(&self) -> &'static str {
        self.status
    }

    pub fn route(&self, method: &str, path: &str) -> Reply {
        if (method, path) == ("GET", "/readyz") {
            // Neither successful path selection nor any configuration failure
            // can produce a readiness proof. A later trusted composition must
            // add the actual verified dependency/authority state explicitly.
            return unavailable_readiness();
        }
        route(method, path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn invalid_or_missing_config_stays_unavailable() {
        for (error, expected) in [
            (
                ReadStartupPathError::DatabasePathRequired,
                "database_config_missing",
            ),
            (
                ReadStartupPathError::InvalidDatabasePath,
                "database_config_invalid",
            ),
        ] {
            let runtime = BootstrapRuntime::from_selection(Err(error));
            assert_eq!(runtime.startup_status(), expected);
            assert_eq!(runtime.route("GET", "/healthz").status, 200);
            assert_eq!(runtime.route("GET", "/readyz").status, 503);
            assert_eq!(runtime.route("GET", "/v1/accounts").status, 404);
            assert_eq!(runtime.route("POST", "/mcp").status, 405);
        }
    }
}
