//! Explicit loopback-only process bootstrap, not a production listener.

use std::{
    io::{self, Cursor, Write},
    net::{Ipv4Addr, SocketAddrV4},
};
use tiny_http::{Header, Response, Server};
#[cfg(test)]
use userio_native_server::route;
use userio_native_server::{local_host, parse_port, BootstrapRuntime, Reply};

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
    let port = parse_port(&args).map_err(io::Error::other)?;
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
    let expected_host = bound.to_string();
    {
        let mut stdout = io::stdout().lock();
        writeln!(stdout, "USERIO_NATIVE_LISTEN={bound}")?;
        stdout.flush()?;
    }
    loop {
        let request = server.recv()?;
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
}

fn main() {
    if run().is_err() {
        // Do not echo arguments, request headers, or environment into logs.
        eprintln!("userio-native-server: startup or transport failed");
        std::process::exit(2);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
