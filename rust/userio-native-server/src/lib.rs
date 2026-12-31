//! Pure bootstrap policy. No data route, principal, connection or write effect.

use serde_json::{json, Value};
use std::ffi::{OsStr, OsString};
mod read_store_startup;
#[cfg(target_os = "linux")]
#[allow(dead_code)]
mod backend_process_config_custody;
mod voice_runtime_selection;
// Actual nonsecret selection for future full constructor only.
#[allow(dead_code)]
mod process_bootstrap_selection;
#[allow(dead_code)]
mod request_inflight;
#[cfg(feature = "configured-metadata-transport")]
pub use request_inflight::{InFlightError, InFlightRequests, RequestInFlight};
pub use read_store_startup::BootstrapRuntime;

#[cfg(target_os = "linux")]
pub mod owned_child;
#[cfg(target_os = "linux")]
mod startup_effects;
pub mod worker_lifecycle;
mod connected_poll_schedule;
mod connected_poll_retry;
#[allow(dead_code)]
mod summary_maintenance_schedule;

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

/// Keep the existing explicit CLI by default. An operator can select the
/// ordinary legacy core's port configuration explicitly, but the only
/// accepted host is still the native transport's exact IPv4 loopback.
pub fn parse_startup_port(
    args: &[&str],
    mut legacy_env: impl FnMut(&str) -> Option<OsString>,
) -> Result<u16, &'static str> {
    if args != ["--legacy-loopback-env"] {
        return parse_port(args);
    }
    if legacy_env("USERIO_HOST")
        .as_deref()
        .is_some_and(|host| host != OsStr::new("127.0.0.1"))
    {
        return Err("invalid legacy loopback host");
    }
    let Some(port) = legacy_env("USERIO_PORT") else {
        return Ok(18093);
    };
    let port = port.to_str().ok_or("invalid legacy port")?;
    parse_port(&["--port", port]).map_err(|_| "invalid legacy port")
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
    use super::local_host;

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
