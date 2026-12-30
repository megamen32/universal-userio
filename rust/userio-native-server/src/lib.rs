//! Pure bootstrap policy. No data route, principal, connection or write effect.

use serde_json::{json, Value};
use userio_core::read_startup_paths::{
    select_current_process_read_paths, ReadStartupPathError, ReadStartupPaths,
};

pub mod worker_lifecycle;
#[cfg(target_os = "linux")]
pub mod owned_child;

#[derive(Debug, PartialEq)]
pub struct Reply {
    pub status: u16,
    pub body: Value,
}

pub fn parse_port(args: &[&str]) -> Result<u16, &'static str> {
    match args {
        ["--port", port] if !port.is_empty() && port.bytes().all(|byte| byte.is_ascii_digit()) => {
            port.parse().map_err(|_| "invalid port")
        }
        _ => Err("usage: userio-native-server --port <0..65535>"),
    }
}

/// Actual process bootstrap selection. These data are deliberately incapable
/// of proving an opened store, trusted origin, owner admission or readiness.
pub struct BootstrapRuntime {
    selection: Result<ReadStartupPaths, ReadStartupPathError>,
}

impl BootstrapRuntime {
    pub fn from_process() -> Self {
        Self {
            selection: select_current_process_read_paths(),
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

fn unavailable_readiness() -> Reply {
    Reply {
        status: 503,
        body: json!({"status":"unavailable","error":"dependencies_unavailable"}),
    }
}

pub fn route(method: &str, path: &str) -> Reply {
    let (status, body) = match (method, path) {
        ("GET", "/healthz") => (200, json!({"status":"ok","service":"userio-native-server"})),
        ("GET", "/readyz") => return unavailable_readiness(),
        ("GET", _) => (404, json!({"error":"route_not_available"})),
        _ => (405, json!({"error":"method_not_allowed"})),
    };
    Reply { status, body }
}

pub fn local_host(hosts: &[&str], expected: &str) -> bool {
    hosts == [expected]
}

#[cfg(test)]
mod tests {
    use super::{local_host, BootstrapRuntime};
    use userio_core::read_startup_paths::{ReadStartupPathError, ReadStartupPaths};

    #[test]
    fn selected_missing_and_invalid_startup_never_open_readiness_or_data() {
        for (selection, expected_status) in [
            (
                ReadStartupPaths::parse(Some("fictional/missing.sqlite"), None),
                "selected_unverified",
            ),
            (
                ReadStartupPaths::parse(None, None),
                "database_config_missing",
            ),
            (
                Err(ReadStartupPathError::InvalidDatabasePath),
                "database_config_invalid",
            ),
        ] {
            let runtime = BootstrapRuntime { selection };
            assert_eq!(runtime.startup_status(), expected_status);
            assert_eq!(runtime.route("GET", "/healthz").status, 200);
            assert_eq!(runtime.route("GET", "/readyz").status, 503);
            assert_eq!(runtime.route("GET", "/v1/accounts").status, 404);
            assert_eq!(runtime.route("POST", "/mcp").status, 405);
        }
    }

    #[test]
    fn exact_single_host_required() {
        let expected = "127.0.0.1:8123";
        assert!(local_host(&[expected], expected));
        assert!(!local_host(&[], expected));
        assert!(!local_host(&[expected, expected], expected));
        assert!(!local_host(&["other.invalid:8123"], expected));
        assert!(!local_host(&["127.0.0.1:8124"], expected));
    }
}
