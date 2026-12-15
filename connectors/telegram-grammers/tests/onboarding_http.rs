use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::process::{Command, Stdio};

#[test]
fn onboarding_page_is_exposed_by_rust_connector() {
    let dir = tempfile::tempdir().unwrap();
    let token = dir.path().join("token");
    std::fs::write(&token, "fixture-token").unwrap();
    let backend = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let port = backend.server_addr().to_ip().unwrap().port();
    let db = dir.path().join("fixture.sqlite");
    rusqlite::Connection::open(&db).unwrap().execute_batch("CREATE TABLE provider_accounts(user_id,id,provider,display_name,enabled);
        INSERT INTO provider_accounts VALUES ('fixture','telegram:123','telegram','dot <test>',1),('other','telegram:123','telegram','Private',1);").unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_userio-telegram-grammers"))
        .env_clear()
        .env("USERIO_CONNECTOR_BACKEND_PORT", port.to_string())
        .env("USERIO_CONNECTOR_USER", "fixture")
        .env("USERIO_CONNECTOR_ACCOUNT", "telegram:123")
        .env("USERIO_CONNECTOR_DB", dir.path().join("fixture.sqlite"))
        .env("USERIO_CONNECTOR_TOKEN_FILE", token)
        .env("USERIO_CONNECTOR_ADDR", "127.0.0.1:0")
        .stdout(Stdio::piped()).spawn().unwrap();
    let mut address = String::new();
    BufReader::new(child.stdout.take().unwrap()).read_line(&mut address).unwrap();
    let principal = std::thread::spawn(move || {
        for (user, allowed) in [("fixture",true),("fixture",true),("other",true),("fixture",false)] {
            let request = backend.recv_timeout(std::time::Duration::from_secs(5)).unwrap().unwrap();
            assert_eq!(request.url(), "/v1/connection-principal");
            assert!(!request.headers().iter().any(|h|h.field.equiv("Authorization")));
            assert_eq!(request.headers().iter().find(|h|h.field.equiv("Cookie")).unwrap().value.as_str(),"userio_web_session=fixture");
            request.respond(tiny_http::Response::from_string(serde_json::json!({"user_id":user,"can_manage":allowed}).to_string())).unwrap();
        }
    });
    let get = |path: &str, headers: &str| {
    let mut stream = TcpStream::connect(address.trim()).unwrap();
    stream.set_read_timeout(Some(std::time::Duration::from_secs(5))).unwrap();
    write!(stream, "GET {path} HTTP/1.1\r\nHost: localhost\r\n{headers}\r\nConnection: close\r\n\r\n").unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).unwrap();
    response
    };
    let browser = "Cookie: unrelated=ignore; userio_web_session=fixture";
    let pages = [get("/telegram-qr/",browser),get("/",browser)];
    let denied = [get("/",browser),get("/",browser),get("/","Authorization: Bearer fixture-token"),get("/v1/capabilities",browser)];
    child.kill().unwrap();
    child.wait().unwrap();
    for response in pages {
        assert!(response.starts_with("HTTP/1.1 200"), "Rust onboarding route unavailable: {}", response.lines().next().unwrap_or(""));
        assert!(response.contains("dot &lt;test&gt;") && response.contains("Не подключён"));
        assert!(!response.contains("Private") && !response.contains("fixture-token"));
        assert!(response.contains("Cache-Control: no-store"));
    }
    for response in denied {
        assert!(response.starts_with("HTTP/1.1 403") || response.starts_with("HTTP/1.1 401"));
        assert!(!response.contains("dot"));
    }
    principal.join().unwrap();
}
