use serde_json::{json, Value};
use std::cell::Cell;
use userio_max_adapter::bound_history::{
    read_bound_messenger_history, read_bound_messenger_page, BoundHistoryError, BoundRefreshError,
    ExistingHistoryScope, ExistingMaxHistoryClient, FixedHistoryRead, RefreshPageError,
};

struct Fake {
    scope: Option<ExistingHistoryScope>,
    rebound: Option<ExistingHistoryScope>,
    checks: Cell<usize>,
    calls: Vec<FixedHistoryRead>,
    payload: Result<Value, &'static str>,
}

impl ExistingMaxHistoryClient for Fake {
    type Error = &'static str;
    fn admitted_history_scope(&self) -> Option<&ExistingHistoryScope> {
        let n = self.checks.get();
        self.checks.set(n + 1);
        if n > 0 && self.rebound.is_some() {
            self.rebound.as_ref()
        } else {
            self.scope.as_ref()
        }
    }
    fn ordinary_history(&mut self, r: &FixedHistoryRead) -> Result<Value, Self::Error> {
        self.calls.push(r.clone());
        self.payload.clone()
    }
}

fn fake(scope: &ExistingHistoryScope, rows: Vec<Value>) -> Fake {
    Fake {
        scope: Some(scope.clone()),
        rebound: None,
        checks: Cell::new(0),
        calls: vec![],
        payload: Ok(json!({"messages":rows})),
    }
}
fn scope() -> ExistingHistoryScope {
    ExistingHistoryScope {
        account_ref: "max:fixture".into(),
        peer: "42".into(),
        own_sender: "fixture-self".into(),
    }
}
fn raw_case(case: &Value) -> Vec<Value> {
    let pairs = case["pairs"].as_array().cloned().unwrap_or_else(|| {
        (0..case["generated_count"].as_u64().unwrap())
            .map(|n| json!([format!("fixture-{n}"), 1000 + n]))
            .collect()
    });
    pairs
        .iter()
        .map(|pair| json!({"id":pair[0],"time":pair[1],"text":"fixture","sender":"fixture-self"}))
        .collect()
}

#[test]
fn actual_legacy_messenger_page_request_scope_chronology_and_cursor() {
    let fixture: Value =
        serde_json::from_str(include_str!("fixtures/max_messenger_history_page.json")).unwrap();
    for case in fixture["cases"].as_array().unwrap() {
        let input = &case["scope"];
        let scope = ExistingHistoryScope {
            account_ref: input["account_ref"].as_str().unwrap().into(),
            peer: input["peer_id"].as_str().unwrap().into(),
            own_sender: "fixture-self".into(),
        };
        let mut client = fake(&scope, raw_case(case));
        let result = read_bound_messenger_page(
            Some(&mut client),
            &scope,
            input["conversation_id"].as_str().unwrap(),
            case["limit"].as_i64().unwrap(),
            case["cursor"].as_str().unwrap(),
        );
        if case["valid"] == true {
            let page = result.unwrap();
            assert_eq!(client.calls.len(), 1, "{}", case["name"]);
            let r = &client.calls[0];
            assert_eq!(
                json!([r.peer(), r.backward(), r.before()]),
                case["expected"]["request"],
                "{}",
                case["name"]
            );
            assert_eq!(r.forward(), 0);
            let ids = page
                .raw_rows
                .iter()
                .map(|row| row["id"].clone())
                .collect::<Vec<_>>();
            assert_eq!(json!(ids), case["expected"]["ids"], "{}", case["name"]);
            assert_eq!(
                json!(page.next_cursor),
                case["expected"]["next_cursor"],
                "{}",
                case["name"]
            );
            assert_eq!(
                json!(page.page_limit),
                case["expected"]["page_limit"],
                "{}",
                case["name"]
            );
        } else {
            assert_eq!(
                result,
                Err(BoundRefreshError::Page(RefreshPageError::InvalidCursor)),
                "{}",
                case["name"]
            );
            assert!(client.calls.is_empty());
        }
    }
}

#[test]
fn independent_existing_scope_and_rebind_are_checked_before_read() {
    let s = scope();
    for expected in [
        ExistingHistoryScope {
            own_sender: "other-fixture-owner".into(),
            ..s.clone()
        },
        ExistingHistoryScope {
            account_ref: "max:other".into(),
            ..s.clone()
        },
        ExistingHistoryScope {
            peer: "43".into(),
            ..s.clone()
        },
    ] {
        let mut client = fake(&s, vec![]);
        assert_eq!(
            read_bound_messenger_page(Some(&mut client), &expected, "fixture-chat", 1, ""),
            Err(BoundRefreshError::Bound(BoundHistoryError::ScopeMismatch))
        );
        assert!(client.calls.is_empty());
    }
    let mut client = fake(&s, vec![]);
    client.rebound = Some(ExistingHistoryScope {
        own_sender: "other-fixture-owner".into(),
        ..s.clone()
    });
    assert_eq!(
        read_bound_messenger_page(Some(&mut client), &s, "fixture-chat", 1, ""),
        Err(BoundRefreshError::Bound(BoundHistoryError::ScopeMismatch))
    );
    assert!(client.calls.is_empty());
    assert_eq!(
        read_bound_messenger_page::<Fake>(None, &s, "fixture-chat", 1, ""),
        Err(BoundRefreshError::Bound(BoundHistoryError::Unbound))
    );
    let mut client = fake(&s, vec![]);
    client.scope = None;
    assert_eq!(
        read_bound_messenger_page(Some(&mut client), &s, "fixture-chat", 1, ""),
        Err(BoundRefreshError::Bound(BoundHistoryError::Unbound))
    );
    assert!(client.calls.is_empty());
}

#[test]
fn refuse_invalid_request_page_overrun_foreign_raw_peer_and_transport_error() {
    let s = scope();
    let mut client = fake(&s, vec![]);
    for (chat, limit, cursor) in [
        ("", 1, String::new()),
        ("fixture-chat", 0, String::new()),
        ("fixture-chat", 101, String::new()),
        ("fixture-chat", 1, "x".repeat(1025)),
    ] {
        assert_eq!(
            read_bound_messenger_page(Some(&mut client), &s, chat, limit, &cursor),
            Err(BoundRefreshError::Page(RefreshPageError::InvalidRequest))
        );
    }
    assert!(client.calls.is_empty());
    for rows in [
        (1..=4).map(|id| json!({"id":id,"time":id})).collect(),
        vec![json!({"id":"fixture","time":1000,"chatId":"43"})],
        vec![json!({"id":"fixture","time":0})],
        vec![json!({"time":1000})],
    ] {
        let mut client = fake(&s, rows);
        assert_eq!(
            read_bound_messenger_page(Some(&mut client), &s, "fixture-chat", 1, ""),
            Err(BoundRefreshError::Page(RefreshPageError::InvalidPage))
        );
        assert_eq!(client.calls.len(), 1);
    }
    let mut client = fake(&s, vec![]);
    client.payload = Err("fixture transport");
    assert_eq!(
        read_bound_messenger_page(Some(&mut client), &s, "fixture-chat", 1, ""),
        Err(BoundRefreshError::Bound(BoundHistoryError::Transport(
            "fixture transport"
        )))
    );
    assert_eq!(client.calls.len(), 1);
}

#[test]
fn actual_bound_max_messenger_history_response_is_canonical_and_safe() {
    let fixture: Value = serde_json::from_str(include_str!(
        "fixtures/max_messenger_history_projection.json"
    ))
    .unwrap();
    let refusals: Value = serde_json::from_str(include_str!(
        "fixtures/max_messenger_history_projection_refusals.json"
    ))
    .unwrap();
    for case in fixture["cases"]
        .as_array()
        .unwrap()
        .iter()
        .chain(refusals["cases"].as_array().unwrap())
    {
        let input = &case["scope"];
        let scope = ExistingHistoryScope {
            account_ref: input["account_ref"].as_str().unwrap().into(),
            peer: input["peer_id"].as_str().unwrap().into(),
            own_sender: "fixture-self".into(),
        };
        let mut client = fake(&scope, case["rows"].as_array().unwrap().clone());
        let result = read_bound_messenger_history(
            Some(&mut client),
            &scope,
            input["conversation_id"].as_str().unwrap(),
            case["limit"].as_i64().unwrap(),
            "",
        );
        assert_eq!(client.calls.len(), 1, "{}", case["name"]);
        let r = &client.calls[0];
        assert_eq!(
            json!([r.peer(), r.backward(), r.before()]),
            case["request"],
            "{}",
            case["name"]
        );
        if case["native_valid"] == true {
            let value = result.unwrap();
            assert_eq!(value, case["expected"], "{}", case["name"]);
            let text = value.to_string();
            assert!(!text.contains("synthetic-not-for-output"));
            assert!(!text.contains("fixture.max.invalid"));
            assert!(!text.contains("token=synthetic"));
        } else {
            assert!(
                matches!(
                    result,
                    Err(BoundRefreshError::Projection(_) | BoundRefreshError::Page(_))
                ),
                "{}",
                case["name"]
            );
        }
    }
}

#[test]
fn canonical_history_refuses_wrong_scope_and_strips_ambiguous_sticker_url() {
    let scope = scope();
    let mut client = fake(&scope, vec![]);
    let wrong = ExistingHistoryScope {
        own_sender: "other-fixture-owner".into(),
        ..scope.clone()
    };
    assert_eq!(
        read_bound_messenger_history(Some(&mut client), &wrong, "fixture-chat", 1, ""),
        Err(BoundRefreshError::Bound(BoundHistoryError::ScopeMismatch))
    );
    assert!(client.calls.is_empty());

    let mut client = fake(
        &scope,
        vec![json!({"id":"fixture-sticker","time":1000,
        "text":"","attaches":[{"_type":"STICKER","stickerId":123,
        "url":"https://i.oneme.ru/getSmile?smileId=123&smileId=124"}]})],
    );
    let value =
        read_bound_messenger_history(Some(&mut client), &scope, "fixture-chat", 1, "").unwrap();
    assert!(value["messages"][0]["media"][0].get("src").is_none());
    assert_eq!(value["messages"][0]["media"][0]["attachment_id"], "123");
    assert_eq!(client.calls.len(), 1);
}
