//! Explicit compile-feature + CLI raw loopback transport only.
//! The default tiny_http bootstrap and probes remain unchanged.
use super::{STOP, STOP_POLL};
use std::{
    io::{self, Write},
    net::{Ipv4Addr, SocketAddrV4, TcpListener, TcpStream},
    sync::atomic::Ordering,
    thread,
    time::Duration,
};
use userio_native_server::{InFlightRequests, Reply};
use userio_read_store::{NativeConfiguredMetadataTransport, NativeReadReply};

fn reply_from_read(reply: NativeReadReply) -> Reply {
    Reply {
        status: reply.status,
        body: reply.body,
    }
}

fn raw_response(reply: Reply, allow_get: bool) -> Vec<u8> {
    let (status, reason, body) = match reply.status {
        200 => (200, "OK", reply.body),
        400 => (400, "Bad Request", reply.body),
        403 => (403, "Forbidden", reply.body),
        404 => (404, "Not Found", reply.body),
        405 => (405, "Method Not Allowed", reply.body),
        408 => (408, "Request Timeout", reply.body),
        503 => (503, "Service Unavailable", reply.body),
        _ => (
            500,
            "Internal Server Error",
            serde_json::json!({"error":"request_unavailable"}),
        ),
    };
    let body = body.to_string();
    let allow = if status == 405 {
        if allow_get {
            "Allow: GET\r\n"
        } else {
            "Allow: \r\n"
        }
    } else {
        ""
    };
    let mut result = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\nContent-Length: {}\r\n{allow}\r\n",
        body.len(),
    ).into_bytes();
    result.extend_from_slice(body.as_bytes());
    result
}

fn serve_one(runtime: &NativeConfiguredMetadataTransport, mut stream: TcpStream) {
    if stream.set_nonblocking(false).is_err() {
        return;
    }
    let (reply, allow_get) = match runtime.receive_dispatch_request(&mut stream) {
        Ok(request) => {
            if STOP.load(Ordering::Relaxed) {
                return;
            }
            let allow_get = matches!(request.raw_target(), "/healthz" | "/readyz");
            let fallback = userio_native_server::route(request.method(), request.raw_target());
            let reply = runtime
                .serve_dispatch_received(request)
                .map(reply_from_read)
                .unwrap_or(fallback);
            (reply, allow_get)
        }
        Err(reply) => (reply_from_read(reply), false),
    };
    // One bounded raw request and one JSON response; only the private exact
    // primary POST may read its retained body after admission checks. Never
    // reuse or pipeline the connection.
    // The existing owner list bounds row count and previews for GET.
    if stream
        .set_write_timeout(Some(Duration::from_secs(2)))
        .is_ok()
    {
        let _ = stream.write_all(&raw_response(reply, allow_get));
        let _ = stream.flush();
    }
}

pub(super) fn run(port: u16) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    // Invalid explicit selection refuses to start, no fallback to another
    // policy/store. No writable owner, provider or full readiness signal.
    let runtime =
        NativeConfiguredMetadataTransport::from_current_process().map_err(io::Error::other)?;
    if STOP.load(Ordering::Relaxed) {
        return Ok(());
    }
    let listener = TcpListener::bind(SocketAddrV4::new(Ipv4Addr::LOCALHOST, port))?;
    let std::net::SocketAddr::V4(bound) = listener.local_addr()? else {
        return Err(io::Error::other("listener is not IPv4 loopback").into());
    };
    if *bound.ip() != Ipv4Addr::LOCALHOST || bound.port() == 0 {
        return Err(io::Error::other("listener is not IPv4 loopback").into());
    }
    listener.set_nonblocking(true)?;
    if STOP.load(Ordering::Relaxed) {
        return Ok(());
    }
    eprintln!("userio-native-server: read_startup=configured_metadata_unverified");
    {
        let mut stdout = io::stdout().lock();
        writeln!(stdout, "USERIO_NATIVE_LISTEN={bound}")?;
        stdout.flush()?;
    }
    let inflight = InFlightRequests::new();
    while !STOP.load(Ordering::Relaxed) {
        match listener.accept() {
            Ok((stream, _)) if !STOP.load(Ordering::Relaxed) => {
                let _request = inflight
                    .track()
                    .map_err(|_| io::Error::other("request lifecycle unavailable"))?;
                serve_one(&runtime, stream);
            }
            Ok(_) => break,
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => thread::sleep(STOP_POLL),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error.into()),
        }
    }
    // Accept loop is finished. This receiver is still synchronous; the
    // retained guard tracks the real request and does not claim concurrency.
    let abandoned = inflight
        .drain_current_process_shutdown()
        .map_err(|_| io::Error::other("request drain unavailable"))?;
    if abandoned != 0 {
        eprintln!("userio-native-server: {abandoned} requests remain after drain");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_probe_and_method_response_framing_without_socket() {
        for (method, target, status, allow) in [
            ("GET", "/healthz", 200, None),
            ("GET", "/readyz", 503, None),
            ("GET", "/v1/accounts", 404, None),
            ("POST", "/healthz", 405, Some("Allow: GET")),
            ("POST", "/unknown", 405, Some("Allow: ")),
        ] {
            let response = raw_response(
                userio_native_server::route(method, target),
                matches!(target, "/healthz" | "/readyz"),
            );
            let text = std::str::from_utf8(&response).unwrap();
            let (head, body) = text.split_once("\r\n\r\n").unwrap();
            assert!(head.starts_with(&format!("HTTP/1.1 {status} ")));
            assert!(head.contains("\r\nConnection: close"));
            assert!(head.contains(&format!("\r\nContent-Length: {}", body.len())));
            match allow {
                Some(allow) => assert!(head.contains(&format!("\r\n{allow}"))),
                None => assert!(!head.contains("\r\nAllow:")),
            }
        }
    }
}
