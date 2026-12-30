//! Pure bootstrap policy. No data route, principal, connection or write effect.

use serde_json::{json, Value};
mod read_store_startup;
pub use read_store_startup::BootstrapRuntime;

#[cfg(target_os = "linux")]
pub mod owned_child;
#[cfg(target_os = "linux")]
mod startup_effects;
pub mod worker_lifecycle;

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
