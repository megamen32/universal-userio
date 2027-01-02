use super::*;
use std::io::Cursor;

const HOST: &str = "127.0.0.1:8123";
fn wire(extra: &str) -> Vec<u8> {
    format!("GET /v1/preferences/reading HTTP/1.1\r\nHost: {HOST}\r\n{extra}\r\n").into_bytes()
}
fn authorization(head: &RawRequestHead) -> Option<&str> {
    head.header_pairs()
        .find_map(|(name, value)| name.eq_ignore_ascii_case("authorization").then_some(value))
}

#[test]
fn raw_auth_keeps_legacy_trailing_whitespace_that_httparse_trims() {
    for (header, expected, matched) in [
        (
            "Authorization: Bearer fictional\r\n",
            "Bearer fictional",
            true,
        ),
        (
            "Authorization:   Bearer fictional\r\n",
            "Bearer fictional",
            true,
        ),
        (
            "Authorization:\tBearer fictional\r\n",
            "Bearer fictional",
            true,
        ),
        (
            "Authorization: Bearer fictional \r\n",
            "Bearer fictional ",
            false,
        ),
        (
            "Authorization: Bearer fictional\t\r\n",
            "Bearer fictional\t",
            false,
        ),
        (
            "Authorization: Bearer fictional  \r\n",
            "Bearer fictional  ",
            false,
        ),
    ] {
        let head = parse_head(wire(header), HOST).unwrap();
        assert_eq!(authorization(&head), Some(expected));
        assert_eq!(authorization(&head) == Some("Bearer fictional"), matched);
        assert_eq!(head.method(), "GET");
        assert_eq!(head.raw_target(), "/v1/preferences/reading");
    }
}

#[test]
fn exact_header_order_and_raw_target() {
    let raw=format!("GET /fictional%2Ftarget?toy=1&toy=2 HTTP/1.1\r\nHost: {HOST}\r\nX-Fixture: first \r\nx-fixture: second\t\r\n\r\n");
    let head = parse_head(raw.into_bytes(), HOST).unwrap();
    assert_eq!(head.raw_target(), "/fictional%2Ftarget?toy=1&toy=2");
    assert_eq!(
        head.header_pairs().collect::<Vec<_>>(),
        [
            ("Host", HOST),
            ("X-Fixture", "first "),
            ("x-fixture", "second\t")
        ]
    );
}

#[test]
fn duplicate_authority_malformed_and_unsupported_framing_refused() {
    for (extra, error) in [
        (
            "Authorization: Bearer fictional\r\nauthorization: Bearer other\r\n",
            RawHeadError::AmbiguousAuthorization,
        ),
        ("Host: 127.0.0.1:8123\r\n", RawHeadError::NotLocal),
        ("Content-Length: 1\r\n", RawHeadError::UnsupportedBody),
        (
            "Content-Length: 0\r\nContent-Length: 0\r\n",
            RawHeadError::UnsupportedBody,
        ),
        (
            "Transfer-Encoding: chunked\r\n",
            RawHeadError::UnsupportedBody,
        ),
        ("Expect: 100-continue\r\n", RawHeadError::UnsupportedBody),
        ("Upgrade: fictional\r\n", RawHeadError::UnsupportedBody),
        ("X-Fixture: first\r\n folded\r\n", RawHeadError::Malformed),
        ("X-Fixture: first\n", RawHeadError::Malformed),
    ] {
        assert!(matches!(parse_head(wire(extra),HOST),Err(found) if found==error));
    }
    let mut trailing = wire("");
    trailing.extend_from_slice(b"fictional");
    assert!(matches!(
        parse_head(trailing, HOST),
        Err(RawHeadError::TrailingBytes)
    ));
    assert!(matches!(
        parse_head(wire(""), "127.0.0.1:8124"),
        Err(RawHeadError::NotLocal)
    ));
    assert!(parse_head(wire("Content-Length: 0\r\n"), HOST).is_ok());
    let mut nonascii = wire("X-Fixture: x\r\n");
    let pos = nonascii.iter().position(|b| *b == b'x').unwrap();
    nonascii[pos] = 0xff;
    assert!(matches!(
        parse_head(nonascii, HOST),
        Err(RawHeadError::Malformed)
    ));
}

#[test]
fn fragmented_reader_deadline_eof_and_aggregate_bound() {
    let original = wire("Authorization: Bearer fictional \r\n");
    let mut cursor = Cursor::new(original.clone());
    let head = read_head(|buf| {
        let n = buf.len().min(3);
        cursor.read(&mut buf[..n])
    })
    .unwrap();
    assert_eq!(head, original);
    assert_eq!(
        authorization(&parse_head(head, HOST).unwrap()),
        Some("Bearer fictional ")
    );
    let mut extra = wire("");
    extra.extend_from_slice(b"fictional");
    let mut cursor = Cursor::new(extra);
    assert!(matches!(
        read_head(|buf| cursor.read(buf)),
        Err(RawHeadError::TrailingBytes)
    ));
    let mut cursor = Cursor::new(vec![b'x'; MAX_HEAD_BYTES + 1]);
    assert!(matches!(
        read_head(|buf| cursor.read(buf)),
        Err(RawHeadError::TooLarge)
    ));
    assert!(matches!(read_head(|_| Ok(0)), Err(RawHeadError::Malformed)));
    assert!(matches!(
        read_head(|_| Err(io::Error::from(io::ErrorKind::TimedOut))),
        Err(RawHeadError::Deadline)
    ));
}

fn post_wire(target: &str, body: &[u8], extra: &str) -> Vec<u8> {
    let mut wire = format!(
        "POST {target} HTTP/1.1\r\nHost: {HOST}\r\nContent-Length: {}\r\n{extra}\r\n",
        body.len()
    )
    .into_bytes();
    wire.extend_from_slice(body);
    wire
}

#[test]
fn primary_post_owns_one_exact_framed_body_without_changing_get() {
    let body = br#"{"jsonrpc":"2.0","id":9,"method":"tools/call","params":{"name":"userio.accounts.list"}}"#;
    let wire = post_wire(
        "/mcp",
        body,
        "Authorization: Bearer fictional \r\nMcp-Method: tools/call\r\n",
    );
    for width in [1, 3, 4096] {
        let mut cursor = Cursor::new(wire.clone());
        let received = read_primary_mcp(
            |buf| {
                let count = buf.len().min(width);
                cursor.read(&mut buf[..count])
            },
            HOST,
        )
        .unwrap();
        assert_eq!(received.head().method(), "POST");
        assert_eq!(received.head().raw_target(), "/mcp");
        assert_eq!(authorization(received.head()), Some("Bearer fictional "));
        assert_eq!(received.body(), body);
        assert!(received
            .head()
            .header_pairs()
            .any(|(name, value)| name.eq_ignore_ascii_case("Mcp-Method") && value == "tools/call"));
    }
    // The full existing metadata receiver remains bodyless.
    let mut cursor = Cursor::new(wire);
    assert!(read_head(|buf| cursor.read(buf)).is_err());
    let mut cursor = Cursor::new(wire_get());
    assert!(read_primary_mcp(|buf| cursor.read(buf), HOST).is_err());
}

fn wire_get() -> Vec<u8> {
    wire("")
}

#[test]
fn primary_post_rejects_wrong_target_bad_length_duplicates_and_trailing_bytes() {
    let payload = br#"{"id":1}"#;
    for target in ["/mcp?x=1", "/mcp/", "/MCP", "/other"] {
        let mut cursor = Cursor::new(post_wire(target, payload, ""));
        assert!(read_primary_mcp(|buf| cursor.read(buf), HOST).is_err());
    }
    let valid = post_wire("/mcp", payload, "");
    let prefix = format!("POST /mcp HTTP/1.1\r\nHost: {HOST}\r\n");
    for fields in [
        "", "Content-Length: 0\r\n", "Content-Length: -1\r\n",
        "Content-Length: +8\r\n", "Content-Length: 1048577\r\n",
        "Content-Length: 8\r\nContent-Length: 8\r\n",
        "Content-Length: 8\r\nTransfer-Encoding: chunked\r\n",
        "Content-Length: 8\r\nExpect: 100-continue\r\n",
        "Content-Length: 8\r\nAuthorization: a\r\nAuthorization: a\r\n",
        "Content-Length: 8\r\nOrigin: a\r\norigin: a\r\n",
        "Content-Length: 8\r\nMcp-Method: tools/call\r\nmcp-method: tools/list\r\n",
        "Content-Length: 8\r\nMcp-Protocol-Version: 2026-07-28\r\nmcp-protocol-version: 2025-06-18\r\n",
        "Content-Length: 8\r\nContent-Type: application/json\r\ncontent-type: text/plain\r\n",
        "Content-Length: 8\r\nMcp-Name: a\r\nmcp-name: b\r\n",
        "Content-Length: 8\r\nAccept: a\r\naccept: b\r\n",
        "Content-Length: 8\r\nSec-Fetch-Site: same-origin\r\nsec-fetch-site: none\r\n",
    ] {
        let mut raw = format!("{prefix}{fields}\r\n").into_bytes();
        raw.extend_from_slice(payload);
        let mut cursor = Cursor::new(raw);
        assert!(read_primary_mcp(|buf| cursor.read(buf), HOST).is_err(), "{fields}");
    }
    let mut short = Cursor::new(valid[..valid.len() - 1].to_vec());
    assert!(read_primary_mcp(|buf| short.read(buf), HOST).is_err());
    let mut longer = valid;
    longer.extend_from_slice(b"trailing");
    let mut cursor = Cursor::new(longer);
    assert!(read_primary_mcp(|buf| cursor.read(buf), HOST).is_err());
    assert!(matches!(
        read_primary_mcp(|_| Err(io::Error::from(io::ErrorKind::TimedOut)), HOST),
        Err(RawHeadError::Deadline)
    ));
}

#[test]
fn actual_loopback_socket_keeps_pending_head_before_body_and_same_stream() {
    use std::{io::Write, net::TcpListener, sync::mpsc, thread};
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let address = listener.local_addr().unwrap();
    let body =
        r#"{"jsonrpc":"2.0","id":9,"method":"tools/call","params":{"name":"fictional.тест"}}"#
            .as_bytes();
    let (release, wait) = mpsc::channel();
    let client = thread::spawn(move || {
        let mut socket = TcpStream::connect(address).unwrap();
        write!(socket, "POST /mcp HTTP/1.1\r\nHost: {address}\r\nContent-Length: {}\r\nOrigin: http://{address}\r\n\r\n", body.len()).unwrap();
        // No body can exist in the socket until the receiver returns its
        // pending head. This exercises the actual receive path, not Cursor.
        wait.recv_timeout(Duration::from_secs(3)).unwrap();
        socket.write_all(body).unwrap();
    });
    let (mut stream, _) = listener.accept().unwrap();
    let pending = receive_primary_mcp_head(&mut stream).unwrap();
    assert_eq!(pending.head().raw_target(), "/mcp");
    assert!(pending
        .head()
        .header_pairs()
        .any(|(name, _)| name.eq_ignore_ascii_case("Origin")));
    release.send(()).unwrap();
    let message = pending.read_body().unwrap();
    assert_eq!(message.body(), body);
    assert_eq!(message.head().method(), "POST");
    client.join().unwrap();
}

#[test]
fn actual_dispatch_keeps_primary_head_and_body_or_old_bodyless_metadata() {
    use std::{io::Write, net::TcpListener};
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let address = listener.local_addr().unwrap();
    let body = br#"{"jsonrpc":"2.0","id":9,"method":"tools/call"}"#;

    // First request: body already written together with the head. No second
    // head read is allowed and the saved prefix must not be dropped.
    let mut client = TcpStream::connect(address).unwrap();
    let mut wire = format!(
        "POST /mcp HTTP/1.1\r\nHost: {address}\r\nContent-Length: {}\r\n\r\n",
        body.len()
    )
    .into_bytes();
    wire.extend_from_slice(body);
    client.write_all(&wire).unwrap();
    let (mut stream, _) = listener.accept().unwrap();
    match receive_dispatch_raw(&mut stream).unwrap() {
        RawDispatch::Primary(pending) => assert_eq!(pending.read_body().unwrap().body(), body),
        _ => panic!("exact primary POST was not classified as primary"),
    }
    drop(stream);
    drop(client);

    // Second request: no body exists until pending head has been returned.
    let mut client = TcpStream::connect(address).unwrap();
    write!(
        client,
        "POST /mcp HTTP/1.0\r\nHost: {address}\r\nContent-Length: {}\r\n\r\n",
        body.len()
    )
    .unwrap();
    let (mut stream, _) = listener.accept().unwrap();
    let RawDispatch::Primary(pending) = receive_dispatch_raw(&mut stream).unwrap() else {
        panic!("exact primary POST was classified as metadata")
    };
    client.write_all(body).unwrap();
    assert_eq!(pending.read_body().unwrap().body(), body);
    drop(stream);
    drop(client);

    // Existing bodyless metadata and GET /mcp must retain old routing.
    for target in ["/v1/preferences/reading", "/mcp", "/mcp?x=1"] {
        let mut client = TcpStream::connect(address).unwrap();
        write!(client, "GET {target} HTTP/1.1\r\nHost: {address}\r\n\r\n").unwrap();
        let (mut stream, _) = listener.accept().unwrap();
        let RawDispatch::Metadata(head) = receive_dispatch_raw(&mut stream).unwrap() else {
            panic!("bodyless GET was classified as primary POST");
        };
        assert_eq!(head.raw_target(), target);
    }
    // A non-exact POST is still bodyless policy and cannot gain primary
    // body privileges by path aliases, query, method casing, or whitespace.
    for target in ["/mcp?x=1", "/mcp/", "/%6dcp", "/other"] {
        let mut client = TcpStream::connect(address).unwrap();
        write!(
            client,
            "POST {target} HTTP/1.1\r\nHost: {address}\r\nContent-Length: {}\r\n\r\n",
            body.len()
        )
        .unwrap();
        client.write_all(body).unwrap();
        let (mut stream, _) = listener.accept().unwrap();
        assert!(receive_dispatch_raw(&mut stream).is_err());
    }
}

#[test]
fn actual_rest_workspace_claim_pending_body_and_finite_paths() {
    use std::{io::Write,net::{TcpListener,TcpStream}};
    let listener=TcpListener::bind("127.0.0.1:0").unwrap();
    let address=listener.local_addr().unwrap();
    let body=br#"{"worker_id":"worker"}"#;
    for (path,route) in [("/v1/workspace/claims",WorkspaceClaimRoute::Claim),("/v1/workspace/claims/7/renew",WorkspaceClaimRoute::Renew(7)),("/v1/workspace/claims/7/complete",WorkspaceClaimRoute::Complete(7)),("/v1/workspace/claims/7/fail",WorkspaceClaimRoute::Fail(7))] {
        let mut client=TcpStream::connect(address).unwrap();
        write!(client,"POST {path} HTTP/1.1\r\nHost: {address}\r\nContent-Length: {}\r\n\r\n",body.len()).unwrap();
        let (mut stream,_)=listener.accept().unwrap();
        let RawDispatch::WorkspaceClaim(pending)=receive_dispatch_raw(&mut stream).unwrap() else{panic!("rest body lost")};
        assert_eq!(workspace_claim_route(pending.head().raw_target()),Some(route));
        client.write_all(body).unwrap();
        assert_eq!(pending.read_body().unwrap().body(),body);
    }
    for path in ["/v1/workspace/claims/0/renew","/v1/workspace/claims/01/fail","/v1/workspace/claims/7/other","/v1/workspace/claims?x=1","/v1/workspace/claims/7%2Frenew"] {
        assert_eq!(workspace_claim_route(path),None);
        let bytes=format!("POST {path} HTTP/1.1\r\nHost: {HOST}\r\nContent-Length: 2\r\n\r\n").into_bytes();
        assert!(parse_pending_body_head(bytes,b"{}".to_vec(),HOST,BodyPolicy::WorkspaceClaim).is_err());
    }
}

#[test]
fn actual_passive_post_retain_body_and_refuse_aliases_or_duplicate_headers() {
    use std::{io::Write, net::TcpListener};
    let listener=TcpListener::bind((Ipv4Addr::LOCALHOST,0)).unwrap();
    let address=listener.local_addr().unwrap();
    let body=br#"{"route_id":"telegram","event":{}}"#;
    let mut client=TcpStream::connect(address).unwrap();
    write!(client,"POST /v1/messages HTTP/1.1\r\nHost: {address}\r\nAuthorization: Bearer fictional\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n",body.len()).unwrap();
    let (mut stream,_)=listener.accept().unwrap();
    let RawDispatch::PassiveTelegram(pending)=receive_dispatch_raw(&mut stream).unwrap() else { panic!("passive POST was not classified"); };
    assert_eq!(authorization(pending.head()),Some("Bearer fictional"));
    client.write_all(body).unwrap();
    assert_eq!(pending.read_body().unwrap().body(),body);
    for (target,extra) in [
        ("/v1/messages?foreign=1",""),
        ("/v1/messages/",""),
        ("/v1/messages","Authorization: Bearer other\r\n"),
        ("/v1/messages","Content-Length: 2\r\n"),
        ("/v1/messages","Transfer-Encoding: chunked\r\n"),
    ] {
        let mut client=TcpStream::connect(address).unwrap();
        write!(client,"POST {target} HTTP/1.1\r\nHost: {address}\r\nAuthorization: Bearer fictional\r\nContent-Length: 2\r\n{extra}\r\n{{}}").unwrap();
        let (mut stream,_)=listener.accept().unwrap();
        assert!(receive_dispatch_raw(&mut stream).is_err());
    }
}

#[test]
fn actual_auto_reply_rules_post_and_preview_retain_body_no_alias_dispatch() {
    use std::{io::Write,net::{TcpListener,TcpStream}};
    let listener=TcpListener::bind("127.0.0.1:0").unwrap();
    let address=listener.local_addr().unwrap();
    let body=br#"{"action":"delete","id":"fixture"}"#;
    let mut client=TcpStream::connect(address).unwrap();
    write!(client,"POST /v1/auto-replies HTTP/1.1\r\nHost: {address}\r\nContent-Length: {}\r\n\r\n",body.len()).unwrap();
    let (mut stream,_)=listener.accept().unwrap();
    let RawDispatch::AutoReplyRules(pending)=receive_dispatch_raw(&mut stream).unwrap() else{panic!("exact settings POST")};
    client.write_all(body).unwrap();
    assert_eq!(pending.read_body().unwrap().body(),body);
    let bytes=format!("POST /v1/auto-replies/preview HTTP/1.1\r\nHost: {HOST}\r\nContent-Length: 2\r\n\r\n").into_bytes();
    assert!(parse_pending_body_head(bytes,b"{}".to_vec(),HOST,BodyPolicy::AutoReplyRules).is_ok());
    for path in ["/v1/auto-replies?x=1","/v1/auto-replies/"]{
        let bytes=format!("POST {path} HTTP/1.1\r\nHost: {HOST}\r\nContent-Length: 2\r\n\r\n").into_bytes();
        assert!(parse_pending_body_head(bytes,b"{}".to_vec(),HOST,BodyPolicy::AutoReplyRules).is_err());
    }
}


#[test]
fn actual_secretary_deep_post_body_retains_exact_selected_path() {
    use std::{io::Write,net::{TcpListener,TcpStream}};
    let listener=TcpListener::bind("127.0.0.1:0").unwrap();
    let address=listener.local_addr().unwrap();
    let body=br#"{"retry_of_job_id":"secretary-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"}"#;
    let mut client=TcpStream::connect(address).unwrap();
    write!(client,"POST /v1/conversations/%73ame/secretary/deep HTTP/1.1\r\nHost: {address}\r\nContent-Length: {}\r\n\r\n",body.len()).unwrap();
    let (mut stream,_)=listener.accept().unwrap();
    let RawDispatch::SecretaryDeep(pending)=receive_dispatch_raw(&mut stream).unwrap() else{panic!("exact secretary deep POST")};
    assert_eq!(pending.head().raw_target(),"/v1/conversations/%73ame/secretary/deep");
    client.write_all(body).unwrap();
    assert_eq!(pending.read_body().unwrap().body(),body);
    for path in ["/v1/conversations/same/secretary/deep/","/v1/conversations/same/secretary/triage","/v1/conversations/same/secretary/deep?owner=foreign"]{
        let bytes=format!("POST {path} HTTP/1.1\r\nHost: {HOST}\r\nContent-Length: 2\r\n\r\n").into_bytes();
        assert!(parse_pending_body_head(bytes,b"{}".to_vec(),HOST,BodyPolicy::SecretaryDeep).is_err());
    }
}


#[test]
fn actual_secretary_progress_post_path_and_body_are_exact() {
    use std::{io::Write,net::{TcpListener,TcpStream}};
    let listener=TcpListener::bind("127.0.0.1:0").unwrap();
    let address=listener.local_addr().unwrap();
    let body=br#"{"phase":"accepted","worker_id":"fixture-worker"}"#;
    let mut client=TcpStream::connect(address).unwrap();
    write!(client,"POST /v1/workspace/secretary/deep-jobs/secretary-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa/progress HTTP/1.1\r\nHost: {address}\r\nContent-Length: {}\r\n\r\n",body.len()).unwrap();
    let (mut stream,_)=listener.accept().unwrap();
    let RawDispatch::SecretaryProgress(pending)=receive_dispatch_raw(&mut stream).unwrap() else{panic!("exact secretary progress POST")};
    client.write_all(body).unwrap();
    assert_eq!(pending.read_body().unwrap().body(),body);
    for path in ["/v1/workspace/secretary/deep-jobs/secretary-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa/progress/","/v1/workspace/secretary/deep-jobs/secretary-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","/v1/workspace/secretary/deep-jobs/secretary-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa/progress?owner=foreign"]{
        let bytes=format!("POST {path} HTTP/1.1\r\nHost: {HOST}\r\nContent-Length: 2\r\n\r\n").into_bytes();
        assert!(parse_pending_body_head(bytes,b"{}".to_vec(),HOST,BodyPolicy::SecretaryProgress).is_err());
    }
}


#[test]
fn actual_conversation_account_pin_post_is_exact_finite_route(){
    use std::{io::Write,net::{TcpListener,TcpStream}};
    let listener=TcpListener::bind("127.0.0.1:0").unwrap();
    let address=listener.local_addr().unwrap();
    let body=br#"{"conversation_id":"old","account_id":"account-new"}"#;
    let mut client=TcpStream::connect(address).unwrap();
    write!(client,"POST /v1/conversations/set-account HTTP/1.1\r\nHost: {address}\r\nContent-Length: {}\r\n\r\n",body.len()).unwrap();
    let(mut stream,_)=listener.accept().unwrap();
    let RawDispatch::ConversationAccountPin(pending)=receive_dispatch_raw(&mut stream).unwrap() else{panic!("exact local reply account pin")};
    client.write_all(body).unwrap();assert_eq!(pending.read_body().unwrap().body(),body);
    for path in ["/v1/conversations/set-account/","/v1/conversations/set-account?owner=foreign"]{
        let bytes=format!("POST {path} HTTP/1.1\r\nHost: {HOST}\r\nContent-Length: 2\r\n\r\n").into_bytes();
        assert!(parse_pending_body_head(bytes,b"{}".to_vec(),HOST,BodyPolicy::ConversationAccountPin).is_err());
    }
}


#[test]
fn actual_analysis_policy_boolean_post_retains_selected_route(){
    use std::{io::Write,net::{TcpListener,TcpStream}};
    let listener=TcpListener::bind("127.0.0.1:0").unwrap();
    let address=listener.local_addr().unwrap();
    let body=br#"{"enabled":false}"#;
    let mut client=TcpStream::connect(address).unwrap();
    write!(client,"POST /v1/conversations/%73ame/analysis-policy HTTP/1.1\r\nHost: {address}\r\nContent-Length: {}\r\n\r\n",body.len()).unwrap();
    let(mut stream,_)=listener.accept().unwrap();
    let RawDispatch::AnalysisPolicyWrite(pending)=receive_dispatch_raw(&mut stream).unwrap() else{panic!("exact local analysis setting")};
    client.write_all(body).unwrap();assert_eq!(pending.read_body().unwrap().body(),body);
    for path in ["/v1/conversations/same/analysis-policy/","/v1/conversations/same/analysis-policy?owner=foreign"]{
        let bytes=format!("POST {path} HTTP/1.1\r\nHost: {HOST}\r\nContent-Length: 2\r\n\r\n").into_bytes();
        assert!(parse_pending_body_head(bytes,b"{}".to_vec(),HOST,BodyPolicy::AnalysisPolicyWrite).is_err());
    }
}

#[test]
fn actual_context_preference_post_retains_bounded_exact_route(){
    use std::{io::Write,net::{TcpListener,TcpStream}};
    let listener=TcpListener::bind("127.0.0.1:0").unwrap();
    let address=listener.local_addr().unwrap();
    let body=br#"{"message_count":5,"summary_token_budget":64}"#;
    let mut client=TcpStream::connect(address).unwrap();
    write!(client,"POST /v1/preferences/context HTTP/1.1\r\nHost: {address}\r\nContent-Length: {}\r\n\r\n",body.len()).unwrap();
    let(mut stream,_)=listener.accept().unwrap();
    let RawDispatch::ContextPreferenceWrite(pending)=receive_dispatch_raw(&mut stream).unwrap() else{panic!("actual direct context setting")};
    client.write_all(body).unwrap();assert_eq!(pending.read_body().unwrap().body(),body);
    for path in ["/v1/preferences/context/","/v1/preferences/context?owner=foreign"]{
        let bytes=format!("POST {path} HTTP/1.1\r\nHost: {HOST}\r\nContent-Length: 2\r\n\r\n").into_bytes();
        assert!(parse_pending_body_head(bytes,b"{}".to_vec(),HOST,BodyPolicy::ContextPreferenceWrite).is_err());
    }
}

#[test]
fn actual_local_conversation_create_post_uses_exact_finite_route(){
    use std::{io::Write,net::{TcpListener,TcpStream}};
    let listener=TcpListener::bind("127.0.0.1:0").unwrap();
    let address=listener.local_addr().unwrap();
    let body=br#"{"source":"sms","sender":"fixture-peer"}"#;
    let mut client=TcpStream::connect(address).unwrap();
    write!(client,"POST /v1/conversations HTTP/1.1\r\nHost: {address}\r\nContent-Length: {}\r\n\r\n",body.len()).unwrap();
    let(mut stream,_)=listener.accept().unwrap();
    let RawDispatch::LocalConversationCreate(pending)=receive_dispatch_raw(&mut stream).unwrap() else{panic!("actual direct local create")};
    client.write_all(body).unwrap();assert_eq!(pending.read_body().unwrap().body(),body);
    for path in ["/v1/conversations/","/v1/conversations?owner=foreign"]{
        let bytes=format!("POST {path} HTTP/1.1\r\nHost: {HOST}\r\nContent-Length: 2\r\n\r\n").into_bytes();
        assert!(parse_pending_body_head(bytes,b"{}".to_vec(),HOST,BodyPolicy::LocalConversationCreate).is_err());
    }
}


#[test]
fn actual_ai_settings_public_and_reset_post_excludes_save(){
    use std::{io::Write,net::{TcpListener,TcpStream}};
    let listener=TcpListener::bind("127.0.0.1:0").unwrap();
    let address=listener.local_addr().unwrap();
    for path in ["/v1/ai-settings","/v1/ai-settings/reset"]{
        let mut client=TcpStream::connect(address).unwrap();
        write!(client,"POST {path} HTTP/1.1\r\nHost: {address}\r\nContent-Length: 2\r\n\r\n").unwrap();
        let(mut stream,_)=listener.accept().unwrap();
        let RawDispatch::AiSettingsPublic(pending)=receive_dispatch_raw(&mut stream).unwrap() else{panic!("actual public settings/reset route")};
        client.write_all(b"{}").unwrap();assert_eq!(pending.read_body().unwrap().body(),b"{}");
    }
    for path in ["/v1/ai-settings/save","/v1/ai-settings/reset/","/v1/ai-settings?owner=foreign"]{
        let bytes=format!("POST {path} HTTP/1.1\r\nHost: {HOST}\r\nContent-Length: 2\r\n\r\n").into_bytes();
        assert!(parse_pending_body_head(bytes,b"{}".to_vec(),HOST,BodyPolicy::AiSettingsPublic).is_err());
    }
}


#[test]
fn actual_cached_secretary_triage_post_is_distinct_from_deep(){
    use std::{io::Write,net::{TcpListener,TcpStream}};
    let listener=TcpListener::bind("127.0.0.1:0").unwrap();
    let address=listener.local_addr().unwrap();
    let mut client=TcpStream::connect(address).unwrap();
    write!(client,"POST /v1/conversations/%73ame/secretary/triage HTTP/1.1\r\nHost: {address}\r\nContent-Length: 2\r\n\r\n").unwrap();
    let(mut stream,_)=listener.accept().unwrap();
    let RawDispatch::SecretaryTriage(pending)=receive_dispatch_raw(&mut stream).unwrap() else{panic!("actual cached triage")};
    client.write_all(b"{}").unwrap();assert_eq!(pending.read_body().unwrap().body(),b"{}");
    for path in ["/v1/conversations/same/secretary/triage/","/v1/conversations/same/secretary/deep","/v1/conversations/same/secretary/triage?owner=foreign"]{
        let bytes=format!("POST {path} HTTP/1.1\r\nHost: {HOST}\r\nContent-Length: 2\r\n\r\n").into_bytes();
        assert!(parse_pending_body_head(bytes,b"{}".to_vec(),HOST,BodyPolicy::SecretaryTriage).is_err());
    }
}

#[test]
fn actual_automatic_workspace_triage_exact_post_path(){
    let path="/v1/workspace/triage";
    let bytes=format!("POST {path} HTTP/1.1\r\nHost: {HOST}\r\nContent-Length: 2\r\n\r\n").into_bytes();
    assert!(parse_pending_body_head(bytes,b"{}".to_vec(),HOST,BodyPolicy::WorkspaceAutomaticTriage).is_ok());
    for path in ["/v1/workspace/triage/","/v1/workspace/triage?event_seq=1","/v1/workspace/triage/1/send"] {
        let bytes=format!("POST {path} HTTP/1.1\r\nHost: {HOST}\r\nContent-Length: 2\r\n\r\n").into_bytes();
        assert!(parse_pending_body_head(bytes,b"{}".to_vec(),HOST,BodyPolicy::WorkspaceAutomaticTriage).is_err());
    }
}
