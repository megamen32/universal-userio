use super::super::parse_target;
use super::*;
use serde_json::{json, Value};

fn facts<'a>(target: &'a Target<'a>, snapshot: &'a RegistryObservation<'a>) -> DiscoveryFacts<'a> {
    DiscoveryFacts {
        target,
        snapshot,
        owner: Equality::Equal,
        account: Equality::Equal,
        source: Equality::Equal,
        peer: Equality::Equal,
        read_scope: Equality::Equal,
    }
}
fn declaration(value: &Value) -> Declaration<'_> {
    match value.as_str() {
        Some("forbidden") => Declaration::Forbidden,
        Some("unavailable") => Declaration::Unavailable,
        _ => Declaration::Advertised(value),
    }
}
#[test]
fn exact_legacy_registered_history_discovery_reference() {
    let cases: Vec<Value> = serde_json::from_str(include_str!(
        "../tests/fixtures/telegram_history_registry_selection.json"
    ))
    .unwrap();
    let peer = json!("-1");
    let id = json!("2");
    let target = parse_target(&peer, &id).unwrap();
    for case in cases {
        let declarations: Vec<_> = case["configured"]
            .as_array()
            .into_iter()
            .flatten()
            .map(declaration)
            .collect();
        let snapshot = if case["configured"].is_array() {
            RegistryObservation::Configured(&declarations)
        } else {
            let first = match case["linked_first"].as_str().unwrap() {
                "present" => LinkedPresence::Present,
                "absent" => LinkedPresence::Absent,
                _ => LinkedPresence::Unavailable,
            };
            let current = if case["linked_current"].is_null() {
                LinkedCurrent::Missing
            } else {
                LinkedCurrent::Found(declaration(&case["linked_current"]))
            };
            RegistryObservation::NoConfigured { first, current }
        };
        let got = match observe(&target, &snapshot, &facts(&target, &snapshot)) {
            Observation::Unique {
                slot,
                declaration: decl,
                capabilities,
            } => {
                let expected_decl = if case["configured"].is_array() {
                    &case["configured"][slot]
                } else {
                    &case["linked_current"]
                };
                assert!(std::ptr::eq(decl, expected_decl));
                json!({"slot":slot,"capabilities":capabilities})
            }
            Observation::Ambiguous { .. } => json!({"error":"invalid_request"}),
            Observation::UnsupportedOperation => json!({"error":"unsupported_operation"}),
            Observation::Unavailable => json!({"error":"unavailable"}),
            Observation::Forbidden => json!({"error":"forbidden"}),
            e => panic!("unsupported fixture {e:?}"),
        };
        assert_eq!(got, case["expected"], "{case}");
    }
}
#[test]
fn foreign_or_unavailable_discovery_cannot_return_slot() {
    let peer = json!("-1");
    let id = json!("2");
    let target = parse_target(&peer, &id).unwrap();
    let value = json!(["history_page"]);
    let slots = [Declaration::Advertised(&value)];
    let snapshot = RegistryObservation::Configured(&slots);
    let other = RegistryObservation::Configured(&slots);
    assert_eq!(
        observe(&target, &snapshot, &facts(&target, &other)),
        Observation::ScopeRefused
    );
    assert_eq!(
        observe(
            &target,
            &snapshot,
            &DiscoveryFacts {
                account: Equality::Different,
                ..facts(&target, &snapshot)
            }
        ),
        Observation::ScopeRefused
    );
    assert_eq!(
        observe(
            &target,
            &snapshot,
            &DiscoveryFacts {
                source: Equality::Unavailable,
                ..facts(&target, &snapshot)
            }
        ),
        Observation::ScopeUnavailable
    );
    let missing = RegistryObservation::Unavailable;
    assert_eq!(
        observe(&target, &missing, &facts(&target, &missing)),
        Observation::Unavailable
    );
}
