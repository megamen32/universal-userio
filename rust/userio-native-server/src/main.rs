//! Explicit loopback-only process bootstrap, not a production listener.

use std::{
    io::{self, Cursor, Write},
    net::{Ipv4Addr, SocketAddrV4},
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};
use tiny_http::{Header, Response, Server};
#[cfg(test)]
use userio_native_server::route;
use userio_native_server::{local_host, parse_startup_port, BootstrapRuntime, Reply};

// Private parser observation for a future receiver, currently uncalled.
#[allow(dead_code)]
mod private_request_context;
// Explicit review-gated raw transport feature; default build stays probes only.
#[cfg(all(unix, feature = "configured-metadata-transport"))]
mod configured_raw_listener;

// A signal requests normal shutdown; the handler never performs I/O or
// touches a listener/resource handle. Linux AtomicBool is lock-free.
static STOP: AtomicBool = AtomicBool::new(false);
const STOP_POLL: Duration = Duration::from_millis(100);

#[cfg(target_os = "linux")]
extern "C" fn request_stop(_: libc::c_int) {
    STOP.store(true, Ordering::Relaxed);
}

#[cfg(target_os = "linux")]
fn install_shutdown_signals() -> io::Result<()> {
    // SAFETY: initialize the C sigaction, set an empty mask and install a
    // C ABI handler that performs only a signal-safe atomic store.
    unsafe {
        let mut action: libc::sigaction = std::mem::zeroed();
        action.sa_sigaction = request_stop as *const () as libc::sighandler_t;
        if libc::sigemptyset(&mut action.sa_mask) != 0 {
            return Err(io::Error::last_os_error());
        }
        for signal in [libc::SIGTERM, libc::SIGINT] {
            if libc::sigaction(signal, &action, std::ptr::null_mut()) != 0 {
                return Err(io::Error::last_os_error());
            }
        }
    }
    Ok(())
}

#[cfg(not(target_os = "linux"))]
fn install_shutdown_signals() -> io::Result<()> {
    Err(io::Error::new(io::ErrorKind::Unsupported, "native listener lifecycle requires Linux"))
}

fn header(name: &'static [u8], value: &'static [u8]) -> Header {
    Header::from_bytes(name, value).expect("constant valid header")
}

fn response_for(reply: Reply, target: &str) -> Response<Cursor<Vec<u8>>> {
    let mut response = Response::from_string(reply.body.to_string())
        .with_status_code(reply.status)
        .with_header(header(b"Content-Type", b"application/json"))
        .with_header(header(b"Cache-Control", b"no-store"))
        .with_header(header(b"X-Content-Type-Options", b"nosniff"));
    // A 405 must describe the methods currently supported by this exact
    // target. No route, CORS or admission is added by reporting Allow.
    // Unknown targets have no available methods (empty Allow).
    if reply.status == 405 {
        let allow: &'static [u8] = match target {
            "/healthz" | "/readyz" => b"GET",
            _ => b"",
        };
        response.add_header(header(b"Allow", allow));
    }
    response
}

fn run() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let args: Vec<_> = args.iter().map(String::as_str).collect();
    // Build/provenance-only diagnostic of this exact executable. Never
    // starts paths, environment-configured admission, DB or listener.
    #[cfg(all(
        target_os = "linux",
        target_pointer_width = "64",
        any(target_env = "gnu", target_env = "musl"),
        feature = "audited-writer-sqlite"
    ))]
    if args.as_slice() == ["--check-audited-writer-sqlite"] {
        if !userio_read_store::audited_writer_sqlite_compiled_check() {
            return Err(io::Error::other("audited SQLite metadata incompatible").into());
        }
        println!("AUDITED_WRITER_SQLITE=compatible");
        return Ok(());
    }

    #[cfg(all(
        target_os = "linux",
        target_pointer_width = "64",
        any(target_env = "gnu", target_env = "musl"),
        feature = "audited-writer-sqlite"
    ))]
    if let ["--rehearse-staged-writer", backup, digest, stage, evidence] = args.as_slice() {
        let receipt = userio_read_store::rehearse_restored_writer_stage(
            std::path::Path::new(backup),
            digest,
            std::path::Path::new(stage),
            std::path::Path::new(evidence),
        )
        .map_err(io::Error::other)?;
        println!("{receipt}");
        return Ok(());
    }

    #[cfg(all(
        target_os = "linux", target_pointer_width = "64", any(target_env = "gnu", target_env = "musl"),
        feature = "audited-writer-sqlite", feature = "configured-metadata-transport"
    ))]
    if let ["--serve-staged-writer", backup, digest, stage, evidence, intent_digest, "--port", port] = args.as_slice() {
        let port = userio_native_server::parse_port(&["--port", port]).map_err(io::Error::other)?;
        install_shutdown_signals()?;
        return configured_raw_listener::run_staged(
            port, std::path::Path::new(backup), digest, std::path::Path::new(stage), std::path::Path::new(evidence), intent_digest,
        );
    }

    #[cfg(all(unix, feature = "configured-metadata-transport"))]
    if matches!(
        args.as_slice(),
        ["--configured-metadata", "--port", _]
            | ["--configured-metadata", "--legacy-loopback-env"]
    ) {
        // Explicit configured transport can use the existing ordinary
        // loopback selection, with no different bind address or default
        // activation. The literal --port mode still ignores the environment.
        let port = parse_startup_port(&args[1..], |name| std::env::var_os(name))
            .map_err(io::Error::other)?;
        install_shutdown_signals()?;
        return configured_raw_listener::run(port);
    }
    let port = parse_startup_port(&args, |name| std::env::var_os(name)).map_err(io::Error::other)?;
    install_shutdown_signals()?;
    if STOP.load(Ordering::Relaxed) {
        return Ok(());
    }
    let runtime = BootstrapRuntime::from_process();
    eprintln!(
        "userio-native-server: read_startup={}",
        runtime.startup_status()
    );
    let server = Server::http(SocketAddrV4::new(Ipv4Addr::LOCALHOST, port))?;
    let bound = server
        .server_addr()
        .to_ip()
        .ok_or_else(|| io::Error::other("expected TCP listener"))?;
    if bound.ip() != std::net::IpAddr::V4(Ipv4Addr::LOCALHOST) || bound.port() == 0 {
        return Err(io::Error::other("listener is not IPv4 loopback").into());
    }
    if STOP.load(Ordering::Relaxed) { return Ok(()); }
    let expected_host = bound.to_string();
    {
        let mut stdout = io::stdout().lock();
        writeln!(stdout, "USERIO_NATIVE_LISTEN={bound}")?;
        stdout.flush()?;
    }
    while !STOP.load(Ordering::Relaxed) {
        let received = match server.recv_timeout(STOP_POLL) {
            Ok(value) => value,
            Err(_) if STOP.load(Ordering::Relaxed) => break,
            Err(error) => return Err(error.into()),
        };
        let Some(request) = received else { continue };
        // If a shutdown raced the poll, do not admit this new request.
        if STOP.load(Ordering::Relaxed) { break; }
        let hosts: Vec<_> = request
            .headers()
            .iter()
            .filter(|header| header.field.equiv("Host"))
            .map(|header| header.value.as_str())
            .collect();
        let reply = if !request
            .remote_addr()
            .is_some_and(|peer| peer.ip().is_loopback())
            || !local_host(&hosts, &expected_host)
        {
            Reply {
                status: 400,
                body: serde_json::json!({"error":"local_request_required"}),
            }
        } else {
            runtime.route(request.method().as_str(), request.url())
        };
        let response = response_for(reply, request.url());
        // A disconnected local health probe is not a service state transition.
        let _ = request.respond(response);
    }
    // An in-flight synchronous probe finished; stop accepting and release
    // the only owned runtime handle. Store/providers are not yet composed.
    drop(server);
    Ok(())
}

fn main() {
    if run().is_err() {
        // Do not echo arguments, request headers, or environment into logs.
        #[cfg(target_os = "linux")]
        eprintln!("userio-native-server: startup or transport failed");
        #[cfg(not(target_os = "linux"))]
        eprintln!("userio-native-server: native listener lifecycle requires Linux");
        std::process::exit(2);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(not(target_os = "linux"))]
    #[test]
    fn unsupported_platform_refuses_native_lifecycle() {
        assert_eq!(install_shutdown_signals().unwrap_err().kind(), io::ErrorKind::Unsupported);
    }

    fn allow_values(response: &Response<Cursor<Vec<u8>>>) -> Vec<&str> {
        response
            .headers()
            .iter()
            .filter(|header| header.field.equiv("Allow"))
            .map(|header| header.value.as_str())
            .collect()
    }

    #[test]
    fn actual_response_405_allow_is_exact_without_new_routes() {
        for method in ["POST", "HEAD", "OPTIONS"] {
            for target in ["/healthz", "/readyz"] {
                let response = response_for(route(method, target), target);
                assert_eq!(response.status_code().0, 405);
                assert_eq!(allow_values(&response), ["GET"]);
            }
            for target in ["/v1/accounts", "/healthz?x=1", "/healthz/"] {
                let response = response_for(route(method, target), target);
                assert_eq!(response.status_code().0, 405);
                assert_eq!(allow_values(&response), [""]);
            }
        }
        for (target, status) in [("/healthz", 200), ("/readyz", 503), ("/v1/accounts", 404)] {
            let response = response_for(route("GET", target), target);
            assert_eq!(response.status_code().0, status);
            assert!(allow_values(&response).is_empty());
        }
        let response = response_for(
            Reply {
                status: 400,
                body: serde_json::json!({"error":"local_request_required"}),
            },
            "/healthz",
        );
        assert!(allow_values(&response).is_empty());
    }
}
