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
