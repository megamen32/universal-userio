use super::*;

const ACCOUNT: &str = "telegram:900000101";
const PEER: &str = "900000300";

fn input<'a>() -> SourceReply<'a> {
    SourceReply {
        account_ref: ACCOUNT,
        chat_id: PEER,
        message_id: "77",
        thread_id: "70",
        expected_text: "synthetic source",
        text: "answer",
        request_id: "draft_1",
        format: None,
    }
}

#[test]
fn exact_reply_uses_the_existing_path_and_body_once() {
    let result = send_with(
        "http://fixture.invalid/bridge",
        "fixture-token",
        20,
        input(),
        |request| {
            assert_eq!(request.endpoint, "http://fixture.invalid/bridge/send");
            assert_eq!(request.token, "fixture-token");
            assert_eq!(request.timeout, Duration::from_secs(20));
            assert_eq!(
                serde_json::from_str::<Value>(&request.body).unwrap(),
                json!({
                    "account_id":ACCOUNT,"chat_id":PEER,"reply_to_id":"77","thread_id":"70",
                    "expected_text":"synthetic source","body":"answer","request_id":"draft_1",
                })
            );
            Ok(Response {
                status: 200,
                body: br#"{"ok":true,"message_id":"78"}"#.to_vec(),
            })
        },
    )
    .unwrap();
    // Existing caller validates all receipt bindings before calling success.
    assert_eq!(
        result,
        json!({"status":200,"body":{"ok":true,"message_id":"78"}})
    );
}

#[test]
fn malformed_scope_never_runs_request() {
    for reply in [
        SourceReply {
            chat_id: "foreign",
            ..input()
        },
        SourceReply {
            message_id: "2147483648",
            ..input()
        },
        SourceReply {
            request_id: " draft_1",
            ..input()
        },
        SourceReply {
            text: " ",
            ..input()
        },
        SourceReply {
            format: Some("unknown"),
            ..input()
        },
    ] {
        assert_eq!(
            send_with(
                "http://fixture.invalid",
                "fixture-token",
                20,
                reply,
                |_| panic!("unexpected send")
            ),
            Err(ReplyHttpError::Configuration)
        );
    }
}

#[test]
fn refusals_omit_upstream_error_details_and_unknown_does_not_retry() {
    let got = send_with("http://fixture.invalid", "fixture-token", 20, input(), |_| Ok(Response {
        status: 409, body: br#"{"code":"account_not_connected","submitted":false,"error":"private fixture"}"#.to_vec(),
    })).unwrap();
    assert_eq!(
        got,
        json!({"status":409,"body":{"code":"account_not_connected","submitted":false}})
    );
    let got = send_with("http://fixture.invalid", "fixture-token", 20, input(), |_| Ok(Response {
        status: 502, body: br#"{"code":"send_outcome_unknown","submitted":"unknown","error":"private fixture"}"#.to_vec(),
    })).unwrap();
    assert_eq!(
        got,
        json!({"status":502,"body":{"code":"send_outcome_unknown","submitted":"unknown"}})
    );
    assert_eq!(
        send_with(
            "http://fixture.invalid",
            "fixture-token",
            20,
            input(),
            |_| Err(ReplyHttpError::Transport)
        ),
        Err(ReplyHttpError::Transport)
    );
    assert_eq!(
        send_with(
            "http://fixture.invalid",
            "fixture-token",
            20,
            input(),
            |_| Ok(Response {
                status: 200,
                body: vec![b' '; (MAX_BYTES + 1) as usize],
            })
        ),
        Err(ReplyHttpError::Response)
    );
}
