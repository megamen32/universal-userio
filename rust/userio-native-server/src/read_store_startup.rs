//! Actual process configuration selection through the existing read-store.
//! This retains the selected opaque config, never creates a verified service.
use super::{route, unavailable_readiness, Reply};
use userio_core::read_startup_paths::ReadStartupPathError;
use userio_read_store::{read_current_process_startup, ProcessSelectedReadStartup};

/// Actual process bootstrap selection. These data are deliberately incapable
/// of proving an opened store, trusted origin, owner admission or readiness.
pub struct BootstrapRuntime {
    selection: Result<ProcessSelectedReadStartup, ReadStartupPathError>,
}

impl BootstrapRuntime {
    pub fn from_process() -> Self {
        Self {
            selection: read_current_process_startup(),
        }
    }

    /// Safe fixed diagnostic; never serialize the configured paths.
    pub fn startup_status(&self) -> &'static str {
        match &self.selection {
            Ok(_) => "selected_unverified",
            Err(ReadStartupPathError::DatabasePathRequired) => "database_config_missing",
            Err(ReadStartupPathError::InvalidDatabasePath) => "database_config_invalid",
        }
    }

    pub fn route(&self, method: &str, path: &str) -> Reply {
        if (method, path) == ("GET", "/readyz") {
            // Neither successful path selection nor any configuration failure
            // can produce a readiness proof. A later trusted composition must
            // add the actual verified dependency/authority state explicitly.
            return match &self.selection {
                Ok(_) | Err(_) => unavailable_readiness(),
            };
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
            let runtime = BootstrapRuntime {
                selection: Err(error),
            };
            assert_eq!(runtime.startup_status(), expected);
            assert_eq!(runtime.route("GET", "/healthz").status, 200);
            assert_eq!(runtime.route("GET", "/readyz").status, 503);
            assert_eq!(runtime.route("GET", "/v1/accounts").status, 404);
            assert_eq!(runtime.route("POST", "/mcp").status, 405);
        }
    }
}
