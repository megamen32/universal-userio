use super::*;
use serde_json::{json, Value};

fn facts<'a>(target: &'a Target<'a>, page: &'a Value) -> ScopedHistoryFacts<'a> {
    ScopedHistoryFacts {
        target,
        page,
        owner: Equality::Equal,
        account: Equality::Equal,
        source: Equality::Equal,
        peer: Equality::Equal,
        history_operation: Equality::Equal,
    }
}

#[test]
fn exact_legacy_registered_history_first_row_reference() {
    let cases: Vec<Value> = serde_json::from_str(include_str!(
        "../tests/fixtures/telegram_source_readback.json"
    ))
    .unwrap();
    for case in cases {
        let got = match parse_target(&case["peer"], &case["message"]) {
            Err(error) => json!({"error":error.legacy_message()}),
            Ok(target) => match observe(&target, &case["page"], &facts(&target, &case["page"])) {
                Observation::Refused(error) => json!({"error":error.legacy_message()}),
                Observation::NoRefusalObserved => json!({"no_refusal":true}),
                e => panic!("unsupported fixture {e:?}"),
            },
        };
        assert_eq!(got, case["expected"], "{case}");
    }
}

#[test]
fn different_target_page_scope_or_unavailable_receipt_never_produces_observation() {
    let peer = json!("-1");
    let id = json!("2");
    let target = parse_target(&peer, &id).unwrap();
    let other_target = parse_target(&peer, &id).unwrap();
    let page = json!({"messages":[{"peer_ref":"-1","message_ref":"2","outgoing":false,"text":"fictional"}]});
    let other_page = page.clone();
    assert_eq!(
        observe(&target, &page, &facts(&other_target, &page)),
        Observation::ScopeRefused
    );
    assert_eq!(
        observe(&target, &page, &facts(&target, &other_page)),
        Observation::ScopeRefused
    );
    assert_eq!(
        observe(
            &target,
            &page,
            &ScopedHistoryFacts {
                account: Equality::Different,
                ..facts(&target, &page)
            }
        ),
        Observation::ScopeRefused
    );
    assert_eq!(
        observe(
            &target,
            &page,
            &ScopedHistoryFacts {
                history_operation: Equality::Unavailable,
                ..facts(&target, &page)
            }
        ),
        Observation::ScopeUnavailable
    );
}
