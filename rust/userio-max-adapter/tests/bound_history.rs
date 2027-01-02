use serde_json::{json, Value};
use std::cell::Cell;
use userio_max_adapter::{
    bound_history::{
        read_bound_chat, read_bound_message, BoundHistoryError, ExistingHistoryScope,
        ExistingMaxHistoryClient, FixedHistoryRead, MaxBoundHistory,
    },
    stable_ref_id, ReadError, ReadTransport,
};

struct Fake {
    scope: Option<ExistingHistoryScope>,
    next_scope: Option<ExistingHistoryScope>,
    checks: Cell<usize>,
    payload: Result<Value, &'static str>,
    calls: Vec<FixedHistoryRead>,
}

impl ExistingMaxHistoryClient for Fake {
    type Error = &'static str;
    fn admitted_history_scope(&self) -> Option<&ExistingHistoryScope> {
        let calls = self.checks.get();
        self.checks.set(calls + 1);
        if calls > 0 && self.next_scope.is_some() {
            self.next_scope.as_ref()
        } else {
            self.scope.as_ref()
        }
    }
    fn ordinary_history(&mut self, request: &FixedHistoryRead) -> Result<Value, Self::Error> {
        self.calls.push(request.clone());
        self.payload.clone()
    }
}
fn fixture(payload: Result<Value, &'static str>) -> Fake {
    Fake {
        scope: Some(ExistingHistoryScope {
            account_ref: "fixture-account".into(),
            peer: "42".into(),
            own_sender: "fixture-self".into(),
        }),
        next_scope: None,
        checks: Cell::new(0),
        payload,
        calls: vec![],
    }
}
fn rows() -> Value {
    json!({"messages":[
    {"id":"a","text":"first","sender":"fixture-self","time":-1},
    {"id":"b","text":"second","sender":"fixture-other","time":0},
    {"id":"c","text":"third"}]})
}

#[test]
fn bound_real_history_adapter_clamps_one_fixed_effect_and_preserves_order() {
    for (limit, backward, count) in [
        (None, 100, 3),
        (Some(0), 100, 3),
        (Some(-1), 1, 2),
        (Some(1), 1, 1),
        (Some(999), 100, 3),
    ] {
        let mut f = fixture(Ok(rows()));
        let projected = read_bound_chat(Some(&mut f), limit).unwrap();
        assert_eq!(projected.len(), count);
        assert_eq!(projected[0]["id"], stable_ref_id("a"));
        assert_eq!(projected[0]["out"], true);
        assert_eq!(projected[0]["date"], "1969-12-31T23:59:59.999000+00:00");
        assert_eq!(f.calls.len(), 1);
        let request = &f.calls[0];
        assert_eq!(
            (
                request.peer(),
                request.backward(),
                request.forward(),
                request.before()
            ),
            ("42", backward, 0, None)
        );
    }
}

#[test]
fn bound_exact_reference_and_empty_payload_match_legacy() {
    let mut f = fixture(Ok(rows()));
    let got = read_bound_message(Some(&mut f), stable_ref_id("b"))
        .unwrap()
        .unwrap();
    assert_eq!(got["text"], "second");
    assert_eq!(f.calls.len(), 1);
    assert_eq!(f.calls[0].backward(), 100);
    assert_eq!(
        read_bound_message(Some(&mut f), stable_ref_id("missing")).unwrap(),
        None
    );
    for value in [
        Value::Null,
        json!({}),
        json!({"messages":null}),
        json!({"messages":"wrong"}),
        json!([]),
    ] {
        assert!(read_bound_chat(Some(&mut fixture(Ok(value))), None)
            .unwrap()
            .is_empty());
    }
    assert_eq!(
        read_bound_chat(Some(&mut fixture(Ok(json!("truthy")))), None),
        Err(ReadError::Transport(BoundHistoryError::InvalidPayload))
    );
}

#[test]
fn absent_rebound_or_foreign_scope_never_calls_client() {
    let mut f = fixture(Ok(rows()));
    f.scope = None;
    assert_eq!(
        read_bound_chat::<Fake>(None, None),
        Err(ReadError::Transport(BoundHistoryError::Unbound))
    );
    assert_eq!(
        read_bound_chat(Some(&mut f), None),
        Err(ReadError::Transport(BoundHistoryError::Unbound))
    );
    assert!(f.calls.is_empty());
    let mut f = fixture(Ok(rows()));
    let mut adapter = MaxBoundHistory::from_existing(Some(&mut f)).unwrap();
    assert_eq!(
        adapter.history("foreign", 10),
        Err(BoundHistoryError::ScopeMismatch)
    );
    drop(adapter);
    assert!(f.calls.is_empty());
    let mut changed = fixture(Ok(rows()));
    changed.next_scope = Some(ExistingHistoryScope {
        account_ref: "fixture-account".into(),
        peer: "42".into(),
        own_sender: "rebound-fixture".into(),
    });
    assert_eq!(
        read_bound_chat(Some(&mut changed), None),
        Err(ReadError::Transport(BoundHistoryError::ScopeMismatch))
    );
    assert!(changed.calls.is_empty());
    let mut changed_account = fixture(Ok(rows()));
    changed_account.next_scope = Some(ExistingHistoryScope {
        account_ref: "other-fixture-account".into(),
        peer: "42".into(),
        own_sender: "fixture-self".into(),
    });
    assert_eq!(
        read_bound_chat(Some(&mut changed_account), None),
        Err(ReadError::Transport(BoundHistoryError::ScopeMismatch))
    );
    assert!(changed_account.calls.is_empty());
}

#[test]
fn transport_error_and_projection_failure_are_not_retried() {
    let mut f = fixture(Err("fixture offline"));
    assert_eq!(
        read_bound_chat(Some(&mut f), None),
        Err(ReadError::Transport(BoundHistoryError::Transport(
            "fixture offline"
        )))
    );
    assert_eq!(f.calls.len(), 1);
    let mut f = fixture(Ok(
        json!({"messages":[{"id":"a"},{"id":"b","time":"invalid"}]}),
    ));
    assert_eq!(
        read_bound_chat(Some(&mut f), Some(1)),
        Err(ReadError::InvalidField("time"))
    );
    assert_eq!(f.calls.len(), 1);
}
