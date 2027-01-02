use super::super::parse_target;
use super::*;
use serde_json::{json, Value};

fn facts<'a>(target: &'a Target<'a>) -> RequestFacts<'a> {
    RequestFacts {
        target,
        owner: Equality::Equal,
        account: Equality::Equal,
        source: Equality::Equal,
        peer: Equality::Equal,
        read_scope: Equality::Equal,
        registry_account: Equality::Equal,
        history_page_capability_count: Some(1),
    }
}

#[test]
fn exact_legacy_registered_history_request_reference() {
    let cases: Vec<Value> = serde_json::from_str(include_str!(
        "../tests/fixtures/telegram_source_request_bound.json"
    ))
    .unwrap();
    for case in cases {
        let target = parse_target(&case["peer"], &case["message"]).unwrap();
        let scoped = RequestFacts {
            registry_account: if case["registered"].as_bool().unwrap() {
                Equality::Equal
            } else {
                Equality::Different
            },
            history_page_capability_count: Some(case["capabilities"].as_u64().unwrap() as usize),
            ..facts(&target)
        };
        let got = match plan(&target, &scoped) {
            Ok(shape) => json!({"operation":shape.operation,"peer_ref":shape.peer_ref,
                "cursor":shape.cursor_upper_bound,"limit":shape.limit}),
            Err(RequestError::RegisteredHistoryNotSelected) => json!({"not_selected":true}),
            Err(e) => panic!("unexpected fixture {e:?}"),
        };
        assert_eq!(got, case["expected"], "{case}");
    }
}

#[test]
fn unknown_or_foreign_scope_never_shapes_registered_request() {
    let peer = json!("-1");
    let id = json!("9");
    let target = parse_target(&peer, &id).unwrap();
    let other = parse_target(&peer, &id).unwrap();
    assert_eq!(
        plan(&target, &facts(&other)),
        Err(RequestError::ScopeRefused)
    );
    assert_eq!(
        plan(
            &target,
            &RequestFacts {
                read_scope: Equality::Different,
                ..facts(&target)
            }
        ),
        Err(RequestError::ScopeRefused)
    );
    assert_eq!(
        plan(
            &target,
            &RequestFacts {
                registry_account: Equality::Unavailable,
                ..facts(&target)
            }
        ),
        Err(RequestError::ScopeUnavailable)
    );
    assert_eq!(
        plan(
            &target,
            &RequestFacts {
                history_page_capability_count: None,
                ..facts(&target)
            }
        ),
        Err(RequestError::ScopeUnavailable)
    );
    for n in [0, 2] {
        assert_eq!(
            plan(
                &target,
                &RequestFacts {
                    history_page_capability_count: Some(n),
                    ..facts(&target)
                }
            ),
            Err(RequestError::RegisteredHistoryNotSelected)
        );
    }
}

#[test]
fn arbitrary_decimal_successor_is_exact_or_refused() {
    let peer = json!("-1");
    let long = json!("9".repeat(4299));
    let target = parse_target(&peer, &long).unwrap();
    assert_eq!(
        plan(&target, &facts(&target)).unwrap().cursor_upper_bound,
        format!("1{}", "0".repeat(4299))
    );
    for raw in ["9".repeat(4300), "1".repeat(4301)] {
        let message = json!(raw);
        let target = parse_target(&peer, &message).unwrap();
        assert_eq!(
            plan(&target, &facts(&target)),
            Err(RequestError::UnsupportedBound)
        );
    }
}
