use super::*;

#[test]
fn existing_fixed_peer_cursor_and_page_response() {
    let result = reconcile_with("http://fixture.invalid/bridge", "fixture-token", "telegram:1", "-123", 200, 78, |request| {
        assert_eq!(request.endpoint, "http://fixture.invalid/bridge/reconcile");
        assert_eq!(request.token, "fixture-token");
        assert_eq!(request.timeout, Duration::from_secs(20));
        assert_eq!(serde_json::from_str::<Value>(&request.body).unwrap(), json!({
            "account_id":"telegram:1","peer_id":"-123","limit":200,"before_id":78,
        }));
        Ok(Response { status: 200, body: br#"{"account_id":"telegram:1","peer_id":"-123","provider_read_acknowledged":false}"#.to_vec(), retry_after:None })
    }).unwrap();
    assert_eq!(
        result,
        json!({"status":200,"body":{"account_id":"telegram:1","peer_id":"-123","provider_read_acknowledged":false},"retry_after":null})
    );
}

#[test]
fn invalid_local_scope_never_runs_http() {
    for (account, peer, limit, cursor) in [
        ("", "-123", 1, 0),
        ("telegram:1", "unknown", 1, 0),
        ("telegram:1", "-123", 0, 0),
        ("telegram:1", "-123", 201, 0),
        ("telegram:1", "-123", 1, 2147483648),
    ] {
        assert_eq!(
            reconcile_with(
                "http://fixture.invalid",
                "fixture-token",
                account,
                peer,
                limit,
                cursor,
                |_| panic!("unexpected request")
            ),
            Err(ReconcileError::Configuration)
        );
    }
}

#[test]
fn rate_limit_preserves_only_retry_after_and_failures_are_not_success() {
    let result = reconcile_with(
        "http://fixture.invalid",
        "fixture-token",
        "telegram:1",
        "-123",
        1,
        0,
        |_| {
            Ok(Response {
                status: 429,
                body: b"private fixture".to_vec(),
                retry_after: Some("123".to_owned()),
            })
        },
    )
    .unwrap();
    assert_eq!(
        result,
        json!({"status":429,"body":null,"retry_after":"123"})
    );
    assert_eq!(
        reconcile_with(
            "http://fixture.invalid",
            "fixture-token",
            "telegram:1",
            "-123",
            1,
            0,
            |_| Ok(Response {
                status: 200,
                body: b"not json".to_vec(),
                retry_after: None,
            })
        ),
        Err(ReconcileError::Response)
    );
    assert_eq!(
        reconcile_with(
            "http://fixture.invalid",
            "fixture-token",
            "telegram:1",
            "-123",
            1,
            0,
            |_| Err(ReconcileError::Transport)
        ),
        Err(ReconcileError::Transport)
    );
}
