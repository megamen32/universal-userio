//! Explicit loopback-only process bootstrap, not a production listener.

use std::{
    io::{self, Write},
    net::{Ipv4Addr, SocketAddrV4},
};
use tiny_http::{Header, Response, Server};
use userio_native_server::{local_host, parse_port, route, Reply};

fn header(name: &'static [u8], value: &'static [u8]) -> Header {
    Header::from_bytes(name, value).expect("constant valid header")
}

fn run() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let args: Vec<_> = args.iter().map(String::as_str).collect();
    let port = parse_port(&args).map_err(io::Error::other)?;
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
            route(request.method().as_str(), request.url())
        };
        let response = Response::from_string(reply.body.to_string())
            .with_status_code(reply.status)
            .with_header(header(b"Content-Type", b"application/json"))
            .with_header(header(b"Cache-Control", b"no-store"))
            .with_header(header(b"X-Content-Type-Options", b"nosniff"));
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
