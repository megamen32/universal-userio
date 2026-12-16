//! The connector process itself serves enrollment: browser-bound, single slot,
//! and confirmed through the guarded commit. No second process may claim the session.
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Stdio};

fn spawn(dir: &Path, backend: u16) -> (std::process::Child, String) {
    let token = dir.join("token");
    std::fs::write(&token, "fixture-token").unwrap();
    let sessions = dir.join("sessions");
    std::fs::create_dir(&sessions).unwrap();
    std::fs::set_permissions(&sessions, std::fs::Permissions::from_mode(0o700)).unwrap();
    let hash = dir.join("api_hash");
    std::fs::write(&hash, "synthetic-api-hash").unwrap();
    std::fs::set_permissions(&hash, std::fs::Permissions::from_mode(0o600)).unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_userio-telegram-grammers"))
        .env_clear()
        .env("USERIO_CONNECTOR_BACKEND_PORT", backend.to_string())
        .env("USERIO_CONNECTOR_USER", "fixture")
        .env("USERIO_CONNECTOR_ACCOUNT", "telegram:123")
        .env("USERIO_CONNECTOR_DB", dir.join("fixture.sqlite"))
        .env("USERIO_CONNECTOR_TOKEN_FILE", &token)
        .env("USERIO_CONNECTOR_ADDR", "127.0.0.1:0")
        .env("USERIO_CONNECTOR_SESSION_DIR", &sessions)
        .env("USERIO_CONNECTOR_API_ID", "1")
        .env("USERIO_CONNECTOR_API_HASH_FILE", &hash)
        .env("USERIO_TEST_ENROLLMENT", "1")
        .stdout(Stdio::piped()).spawn().unwrap();
    let mut address = String::new();
    BufReader::new(child.stdout.take().unwrap()).read_line(&mut address).unwrap();
    (child, address.trim().to_string())
}

fn request(address: &str, method: &str, path: &str, headers: &str) -> String {
    let mut stream = TcpStream::connect(address).unwrap();
    stream.set_read_timeout(Some(std::time::Duration::from_secs(10))).unwrap();
    write!(stream, "{method} {path} HTTP/1.1\r\nHost: localhost\r\n{headers}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).unwrap();
    response
}

fn body(response: &str) -> serde_json::Value {
    serde_json::from_str(response.split("\r\n\r\n").nth(1).unwrap()).unwrap()
}

fn code(response: &str) -> u16 {
    response.split_whitespace().nth(1).unwrap().parse().unwrap()
}

#[test]
fn enrollment_is_browser_bound_single_slot_and_commits_confirmed_session() {
    let dir = tempfile::tempdir().unwrap();
    let backend = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let (mut child, address) = spawn(dir.path(), backend.server_addr().to_ip().unwrap().port());
    let principal = std::thread::spawn(move || {
        // Every enrollment request is checked against the real browser session backend.
        for (user, allowed) in [("other",true),("fixture",true),("fixture",true),("fixture",true),
                                ("other",true),("fixture",true),("fixture",true),("other",true)] {            let request = backend.recv_timeout(std::time::Duration::from_secs(10)).unwrap().unwrap();
            assert!(!request.headers().iter().any(|h| h.field.equiv("Authorization")));
            request.respond(tiny_http::Response::from_string(
                serde_json::json!({"user_id":user,"can_manage":allowed}).to_string())).unwrap();
        }
    });
    let owner = "Cookie: userio_web_session=fixture";
    let stranger = "Cookie: userio_web_session=other";
    let denied = request(&address, "POST", "/telegram-qr/new", stranger);
    assert_eq!(code(&denied), 403, "{denied}");
    let begin = body(&request(&address, "POST", "/telegram-qr/new", owner));
    assert_eq!(begin["status"], "pending", "{begin}");
    let again = body(&request(&address, "POST", "/telegram-qr/new", owner));
    assert_eq!(again["status"], "pending");
    assert_eq!(begin["expires_at"], again["expires_at"], "second begin must reuse the same slot");
    let status = body(&request(&address, "GET", "/telegram-qr/status", owner));
    assert_eq!(status["status"], "pending");
    let foreign = request(&address, "GET", "/telegram-qr/status", stranger);
    assert_eq!(code(&foreign), 403);
    let confirm = body(&request(&address, "POST", "/telegram-qr/confirm", owner));
    assert_eq!(confirm["status"], "connected", "{confirm}");
    let sessions = dir.path().join("sessions");
    let confirmed = std::fs::read_dir(&sessions).unwrap()
        .filter_map(Result::ok).find(|e| e.file_name().to_string_lossy().starts_with("confirmed-")).unwrap();
    assert!(confirmed.metadata().unwrap().permissions().mode() & 0o077 == 0, "confirmed session must be private");
    let after = body(&request(&address, "GET", "/telegram-qr/status", owner));
    assert_eq!(after["status"], "connected");
    let foreign = request(&address, "GET", "/telegram-qr/status", stranger);
    assert_eq!(code(&foreign), 403);
    child.kill().unwrap();
    child.wait().unwrap();
    principal.join().unwrap();
}

#[test]
fn cancel_returns_to_idle_and_begin_never_confirms_without_a_slot() {
    let dir = tempfile::tempdir().unwrap();
    let backend = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let (mut child, address) = spawn(dir.path(), backend.server_addr().to_ip().unwrap().port());
    let principal = std::thread::spawn(move || {
        for user in ["fixture"; 5] {
            let request = backend.recv_timeout(std::time::Duration::from_secs(10)).unwrap().unwrap();
            request.respond(tiny_http::Response::from_string(
                serde_json::json!({"user_id":user,"can_manage":true}).to_string())).unwrap();
        }
    });
    let owner = "Cookie: userio_web_session=fixture";
    assert_eq!(body(&request(&address, "GET", "/state", owner))["status"], "idle");
    assert_eq!(body(&request(&address, "POST", "/new", owner))["status"], "pending");
    assert_eq!(body(&request(&address, "POST", "/telegram-qr/cancel", owner))["status"], "idle");
    assert_eq!(body(&request(&address, "GET", "/telegram-qr/status", owner))["status"], "idle");
    let response = request(&address, "POST", "/confirm", owner);
    assert_eq!(code(&response), 409, "{response}");
    child.kill().unwrap();
    child.wait().unwrap();
    principal.join().unwrap();
}
