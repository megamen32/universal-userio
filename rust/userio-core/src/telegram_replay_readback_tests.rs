use super::*;
use serde_json::Value;

fn equality(value: &Value) -> Equality {
    match value.as_str().unwrap() {
        "equal" => Equality::Equal,
        "different" => Equality::Different,
        _ => panic!("unsupported fixture"),
    }
}

fn lookup(value: &Value) -> Lookup {
    if value.is_null() {
        return Lookup::Missing;
    }
    Lookup::Found(ReadbackFacts {
        conversation: equality(&value["conversation"]),
        direction: equality(&value["direction"]),
        sender: equality(&value["sender"]),
        body: equality(&value["body"]),
    })
}

#[test]
fn exact_legacy_terminal_replay_reference() {
    let cases: Vec<Value> = serde_json::from_str(include_str!(
        "../tests/fixtures/telegram_replay_readback.json"
    ))
    .unwrap();
    for case in cases {
        let prior = match case["prior"].as_str().unwrap() {
            "absent" => PriorRelation::Absent,
            "same" => PriorRelation::SameReturnedConversation,
            "other" => PriorRelation::OtherConversation,
            _ => panic!("unsupported fixture"),
        };
        let observed = observe(
            lookup(&case["canonical"]),
            prior,
            lookup(&case["fallback"]),
            (!case["expected_conversation"].is_null())
                .then(|| equality(&case["expected_conversation"])),
        );
        let expected = if case["refused"].as_bool().unwrap() {
            ReadbackObservation::Refused
        } else {
            ReadbackObservation::NoRefusalObserved
        };
        assert_eq!(observed, expected, "{case}");
    }
}

#[test]
fn missing_and_unavailable_proof_never_produces_acknowledgement() {
    let equal = ReadbackFacts {
        conversation: Equality::Equal,
        direction: Equality::Equal,
        sender: Equality::Equal,
        body: Equality::Equal,
    };
    let same = PriorRelation::SameReturnedConversation;
    assert_eq!(
        observe(Lookup::Missing, same, Lookup::NotQueried, None),
        ReadbackObservation::PriorReadbackRequired
    );
    for kind in [Lookup::Unavailable, Lookup::NotQueried] {
        assert_eq!(
            observe(kind, same, Lookup::Found(equal), None),
            ReadbackObservation::Refused
        );
    }
    assert_eq!(
        observe(
            Lookup::Missing,
            PriorRelation::Unavailable,
            Lookup::Found(equal),
            None
        ),
        ReadbackObservation::Refused
    );
    assert_eq!(
        observe(Lookup::Missing, same, Lookup::Unavailable, None),
        ReadbackObservation::Refused
    );
    assert_eq!(
        observe(
            Lookup::Found(equal),
            same,
            Lookup::Missing,
            Some(Equality::Unavailable)
        ),
        ReadbackObservation::Refused
    );
    for candidate in [
        ReadbackFacts {
            conversation: Equality::Unavailable,
            ..equal
        },
        ReadbackFacts {
            direction: Equality::Unavailable,
            ..equal
        },
        ReadbackFacts {
            sender: Equality::Unavailable,
            ..equal
        },
        ReadbackFacts {
            body: Equality::Unavailable,
            ..equal
        },
    ] {
        assert_eq!(
            observe(Lookup::Found(candidate), same, Lookup::Found(equal), None),
            ReadbackObservation::Refused
        );
    }
}
