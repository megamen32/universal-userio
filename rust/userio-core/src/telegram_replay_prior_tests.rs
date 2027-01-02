use super::*;
use serde_json::Value;

fn lookup(value: &Value) -> Lookup {
    if value.is_null() {
        return Lookup::Missing;
    }
    Lookup::Found(PriorFacts {
        relation: if value["same"].as_bool().unwrap() {
            ConversationRelation::Same
        } else {
            ConversationRelation::Different
        },
        direction: if value["incoming"].as_bool().unwrap() {
            Direction::Incoming
        } else {
            Direction::Outgoing
        },
        received_at: 100.0,
        edited_at: value["edit"].as_f64(),
    })
}

#[test]
fn exact_legacy_prior_replay_order() {
    let cases: Vec<Value> =
        serde_json::from_str(include_str!("../tests/fixtures/telegram_replay_prior.json")).unwrap();
    for case in cases {
        let expected = if case["known"].as_bool().unwrap() {
            ExpectedConversation::Known
        } else {
            ExpectedConversation::Absent
        };
        let observed = observe(
            expected,
            lookup(&case["canonical"]),
            lookup(&case["suffix"]),
            Direction::Incoming,
            OriginalNativeTime::Integer(100),
            Some(110.0),
        );
        let origin = match case["origin"].as_str() {
            None => None,
            Some("canonical") => Some(PriorOrigin::Canonical),
            Some("suffix") => Some(PriorOrigin::LegacySuffix),
            _ => panic!("unsupported fixture"),
        };
        let replay = match case["replay"].as_str().unwrap() {
            "none" => ReplayObservation::NoReplayObservation,
            "sender" => ReplayObservation::StoredSenderRetentionObserved,
            "newer" => ReplayObservation::StoredSenderAndNewerEditObserved,
            "refused" => ReplayObservation::DirectionRefusal,
            _ => panic!("unsupported fixture"),
        };
        assert_eq!(
            observed,
            Observation {
                selected: origin,
                replay
            },
            "{case}"
        );
    }
}

#[test]
fn unresolved_lookup_is_not_a_replay_observation() {
    let prior = PriorFacts {
        relation: ConversationRelation::Same,
        direction: Direction::Incoming,
        received_at: 100.0,
        edited_at: Some(120.0),
    };
    let evaluate = |expected, canonical, suffix| {
        observe(
            expected,
            canonical,
            suffix,
            Direction::Incoming,
            OriginalNativeTime::Integer(100),
            Some(110.0),
        )
    };
    assert_eq!(
        evaluate(
            ExpectedConversation::Known,
            Lookup::Missing,
            Lookup::NotQueried
        )
        .replay,
        ReplayObservation::LegacySuffixLookupRequired
    );
    assert_eq!(
        evaluate(
            ExpectedConversation::Absent,
            Lookup::Missing,
            Lookup::NotQueried
        )
        .replay,
        ReplayObservation::NoReplayObservation
    );
    for actual in [
        evaluate(
            ExpectedConversation::Unavailable,
            Lookup::Found(prior),
            Lookup::Missing,
        ),
        evaluate(
            ExpectedConversation::Known,
            Lookup::Unavailable,
            Lookup::Found(prior),
        ),
        evaluate(
            ExpectedConversation::Known,
            Lookup::Missing,
            Lookup::Unavailable,
        ),
        evaluate(
            ExpectedConversation::Known,
            Lookup::Found(PriorFacts {
                relation: ConversationRelation::Unavailable,
                ..prior
            }),
            Lookup::Found(prior),
        ),
    ] {
        assert_eq!(actual.replay, ReplayObservation::ProofUnavailable);
    }
}
