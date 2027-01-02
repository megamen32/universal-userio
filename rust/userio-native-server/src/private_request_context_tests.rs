use super::*;
use tiny_http::{Method, TestRequest};

const HOST: &str = "127.0.0.1:8123";
fn header(name: &str, value: &str) -> Header {
    Header::from_bytes(name.as_bytes(), value.as_bytes()).unwrap()
}
fn local() -> TestRequest {
    TestRequest::new().with_header(header("Host", HOST))
}

#[test]
fn actual_parser_fields_exact_occurrence_order_no_decoding() {
    let request: Request = local()
        .with_method(Method::Get)
        .with_path("/fictional%2Ftarget?toy=1&toy=2")
        .with_header(header("X-Fixture", "first"))
        .with_header(header("x-fixture", "second"))
        .into();
    let snapshot = capture_local_request(&request, HOST).unwrap();
    assert_eq!(snapshot.method(), request.method().as_str());
    assert_eq!(snapshot.raw_target(), request.url());
    let expected: Vec<_> = request
        .headers()
        .iter()
        .map(|h| (h.field.as_str().as_str(), h.value.as_str()))
        .collect();
    assert_eq!(snapshot.header_pairs().collect::<Vec<_>>(), expected);
    assert_eq!(
        snapshot
            .header_pairs()
            .filter(|(k, _)| k.eq_ignore_ascii_case("x-fixture"))
            .count(),
        2
    );
}

#[test]
fn same_existing_peer_and_host_refusals() {
    let missing: Request = TestRequest::new().into();
    let wrong: Request = TestRequest::new()
        .with_header(header("Host", "other.invalid"))
        .into();
    let duplicate: Request = local().with_header(header("hOsT", HOST)).into();
    let remote: Request = local()
        .with_remote_addr("192.0.2.1:12345".parse().unwrap())
        .into();
    for request in [&missing, &wrong, &duplicate, &remote] {
        assert!(matches!(
            capture_local_request(request, HOST),
            Err(LocalRequestCaptureError::NotLocal)
        ));
    }
}

#[test]
fn bounded_parser_observations_refuse_not_truncate() {
    // TestRequest appends one synthetic Content-Length if absent.
    let mut many = local();
    for _ in 0..MAX_HEADER_OCCURRENCES - 2 {
        many = many.with_header(header("X-Fixture", "v"));
    }
    let exact: Request = many.into();
    assert_eq!(exact.headers().len(), MAX_HEADER_OCCURRENCES);
    assert_eq!(
        capture_local_request(&exact, HOST)
            .unwrap()
            .header_pairs()
            .count(),
        MAX_HEADER_OCCURRENCES
    );
    let mut excess = local();
    for _ in 0..MAX_HEADER_OCCURRENCES - 1 {
        excess = excess.with_header(header("X-Fixture", "v"));
    }
    let excess: Request = excess.into();
    assert!(matches!(
        capture_local_request(&excess, HOST),
        Err(LocalRequestCaptureError::TooManyHeaders)
    ));
    let too_long: Request = local()
        .with_path(&"/x".repeat(MAX_PARSED_LINE_BYTES))
        .into();
    assert!(matches!(
        capture_local_request(&too_long, HOST),
        Err(LocalRequestCaptureError::ParsedLineTooLong)
    ));
    let long_value: Request = local()
        .with_header(header("X-Fixture", &"v".repeat(MAX_PARSED_LINE_BYTES)))
        .into();
    assert!(matches!(
        capture_local_request(&long_value, HOST),
        Err(LocalRequestCaptureError::ParsedLineTooLong)
    ));
}
