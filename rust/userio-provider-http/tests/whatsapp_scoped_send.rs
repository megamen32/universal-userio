use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{Shutdown, TcpListener},
    time::{Duration, Instant},
};
use userio_provider_http::whatsapp_text_send::{send_original_text, TextSendError};

const SCOPE: [&str; 4] = [
    "123456@s.whatsapp.net",
    "fixture owner",
    "whatsapp:fixture",
    "draft:2",
];
const TOKEN: &str = "synthetic-token";
const TEXT: &str = "fictional draft";
const TIMEOUT: Duration = Duration::from_secs(2);

fn fixture(
    status: &str,
    body: &str,
    redirect: bool,
) -> (String, std::thread::JoinHandle<(String, serde_json::Value)>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    listener.set_nonblocking(true).unwrap();
    let status = status.to_owned();
    let body = body.to_owned();
    let handle = std::thread::spawn(move || {
        let deadline = Instant::now() + TIMEOUT;
        let (mut stream, _) = loop {
            match listener.accept() {
                Ok(pair) => break pair,
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    assert!(Instant::now() < deadline, "no fixture request");
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(error) => panic!("fixture accept: {error}"),
            }
        };
        stream.set_nonblocking(false).unwrap();
        stream.set_read_timeout(Some(TIMEOUT)).unwrap();
        let mut reader = BufReader::new(&stream);
        let mut headers = String::new();
        loop {
            let mut line = String::new();
            assert!(reader.read_line(&mut line).unwrap() > 0);
            headers.push_str(&line);
            if line == "\r\n" {
                break;
            }
        }
        let length: usize = headers
            .lines()
            .find_map(|line| {
                let (name, value) = line.split_once(':')?;
                name.eq_ignore_ascii_case("content-length")
                    .then(|| value.trim().parse().unwrap())
            })
            .unwrap();
        let mut buffer = vec![0; length];
        reader.read_exact(&mut buffer).unwrap();
        drop(reader);
        let extra = if redirect {
            "Location: /wrong-target\r\n"
        } else {
            ""
        };
        write!(stream, "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n{extra}\r\n{body}", body.len()).unwrap();
        assert_eq!(headers.lines().next(), Some("POST /bridge/send HTTP/1.1"));
        assert!(headers.to_ascii_lowercase().contains("host: 127.0.0.1\r\n"));
        assert!(headers.contains("Bearer synthetic-token"));
        let value = serde_json::from_slice(&buffer).unwrap();
        let _ = stream.shutdown(Shutdown::Both);
        let limit = Instant::now() + Duration::from_millis(150);
        while Instant::now() < limit {
            match listener.accept() {
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(5));
                }
                other => panic!("unexpected second request: {other:?}"),
            }
        }
        (headers, value)
    });
    (format!("http://{address}/bridge"), handle)
}

#[test]
fn sends_one_existing_exact_original_payload_and_accepts_qr_receipt() {
    for attempt in ["draft", "draft:2"] {
        let receipt = r#"{"ok":true,"duplicate":true,"messageId":"fixture-message-123","chat_id":"123456@s.whatsapp.net"}"#;
        let (base, observed) = fixture("200 OK", receipt, false);
        let scope = [SCOPE[0], SCOPE[1], SCOPE[2], attempt];
        assert_eq!(
            send_original_text(&base, TOKEN, TIMEOUT, scope, TEXT).unwrap(),
            "fixture-message-123"
        );
        let (_, payload) = observed.join().unwrap();
        assert_eq!(
            payload,
            serde_json::json!({"chatId":scope[0],"message":TEXT,"user_id":scope[1],
                                                "account_ref":scope[2],"attempt_id":scope[3]})
        );
    }
}

#[test]
fn uncertain_status_and_foreign_receipts_never_become_success() {
    for (status, body, redirect) in [
        ("409 Conflict", "{}", false),
        ("502 Bad Gateway", "{}", false),
        ("302 Found", "{}", true),
        ("200 OK", "{}", false),
        (
            "200 OK",
            r#"{"ok":true,"messageId":"fixture-message-123","chat_id":"foreign"}"#,
            false,
        ),
        (
            "200 OK",
            r#"{"ok":true,"messageId":"bad","chat_id":"123456@s.whatsapp.net"}"#,
            false,
        ),
        ("200 OK", "not-json", false),
    ] {
        let (base, observed) = fixture(status, body, redirect);
        assert!(send_original_text(&base, TOKEN, TIMEOUT, SCOPE, TEXT).is_err());
        let _ = observed.join().unwrap();
    }
}

#[test]
fn invalid_local_inputs_do_not_submit() {
    let base = "http://127.0.0.1:1/bridge";
    for (base, token, scope, text) in [
        ("http://user:password@fixture.invalid/", TOKEN, SCOPE, TEXT),
        (base, "", SCOPE, TEXT),
        (base, "bad\r\ntoken", SCOPE, TEXT),
        (
            base,
            TOKEN,
            ["foreign ", SCOPE[1], SCOPE[2], SCOPE[3]],
            TEXT,
        ),
        (base, TOKEN, [SCOPE[0], "", SCOPE[2], SCOPE[3]], TEXT),
        (base, TOKEN, SCOPE, " "),
    ] {
        assert_eq!(
            send_original_text(base, token, TIMEOUT, scope, text),
            Err(TextSendError::Configuration)
        );
    }
}
