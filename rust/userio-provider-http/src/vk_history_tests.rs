use super::*;

const TOKEN: &str = "fixture +/token";
const BODY: &[u8] = br#"{"response":{"items":[]}}"#;

#[test]
fn actual_fixed_vk_form_and_bounded_json_response() {
    let result = read_with(TOKEN, -111, 100, 25, |request| {
        assert_eq!(request.url, "https://api.vk.ru/method/messages.getHistory");
        assert_eq!(request.timeout, Duration::from_secs(12));
        assert_eq!(request.content_type, "application/x-www-form-urlencoded");
        assert_eq!(request.accept, "application/json");
        let fields: Vec<_> = url::form_urlencoded::parse(request.body.as_bytes()).collect();
        let wanted = [
            ("access_token", TOKEN),
            ("v", "5.199"),
            ("peer_id", "-111"),
            ("count", "100"),
            ("offset", "25"),
        ];
        let actual: Vec<(&str, &str)> = fields
            .iter()
            .map(|(k, v)| (k.as_ref(), v.as_ref()))
            .collect();
        assert_eq!(actual, wanted);
        Ok(Response {
            status: 200,
            body: BODY.to_vec(),
        })
    })
    .unwrap();
    assert_eq!(result, serde_json::json!({"response":{"items":[]}}));
}

#[test]
fn malformed_scope_never_runs_request() {
    for (token, peer, count) in [
        ("", 111, 1),
        (TOKEN, 0, 1),
        (TOKEN, 111, 0),
        (TOKEN, 111, 101),
    ] {
        assert_eq!(
            read_with(token, peer, count, 0, |_| panic!("unexpected send")),
            Err(HistoryHttpError::Configuration)
        );
    }
}

#[test]
fn status_and_malformed_response_cannot_become_success_or_retry() {
    for (status, body, expected) in [
        (302, "{}".as_bytes(), HistoryHttpError::Transport),
        (500, "{}".as_bytes(), HistoryHttpError::Transport),
        (
            200,
            "not json".as_bytes(),
            HistoryHttpError::InvalidResponse,
        ),
        (200, "[]".as_bytes(), HistoryHttpError::InvalidResponse),
    ] {
        let result = read_with(TOKEN, 111, 1, 0, |_| {
            Ok(Response {
                status,
                body: body.to_vec(),
            })
        });
        assert_eq!(result, Err(expected));
    }
    assert_eq!(
        read_with(TOKEN, 111, 1, 0, |_| Ok(Response {
            status: 200,
            body: vec![b' '; (MAX_BYTES + 1) as usize],
        })),
        Err(HistoryHttpError::TooLarge)
    );
    assert_eq!(
        read_with(TOKEN, 111, 1, 0, |_| Err(HistoryHttpError::Transport)),
        Err(HistoryHttpError::Transport)
    );
    assert_eq!(
        read_with(TOKEN, 111, 1, 0, |_| Ok(Response {
            status: 200,
            body: br#"{"error":{"error_code":15}}"#.to_vec(),
        }))
        .unwrap(),
        serde_json::json!({"error":{"error_code":15}})
    );
}

#[test]
fn actual_fixed_vk_dialog_catalog_uses_legacy_form() {
    let result = conversations_with(TOKEN, 40, 40, |request| {
        assert_eq!(
            request.url,
            "https://api.vk.ru/method/messages.getConversations"
        );
        assert_eq!(request.timeout, Duration::from_secs(12));
        let fields: Vec<_> = url::form_urlencoded::parse(request.body.as_bytes()).collect();
        let actual: Vec<_> = fields
            .iter()
            .map(|(k, v)| (k.as_ref(), v.as_ref()))
            .collect();
        assert_eq!(
            actual,
            [
                ("access_token", TOKEN),
                ("v", "5.199"),
                ("offset", "40"),
                ("count", "40"),
                ("extended", "1")
            ]
        );
        Ok(Response {
            status: 200,
            body: br#"{"response":{"count":1,"items":[]}}"#.to_vec(),
        })
    })
    .unwrap();
    assert_eq!(result["response"]["count"], 1);
    assert_eq!(
        conversations_with(TOKEN, 0, 0, |_| panic!("invalid request")),
        Err(HistoryHttpError::Configuration)
    );
}
