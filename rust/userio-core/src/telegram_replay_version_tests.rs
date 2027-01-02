use super::*;
use serde_json::Value;

fn direction(value: &Value) -> Direction {
    if value == "incoming" {
        Direction::Incoming
    } else {
        Direction::Outgoing
    }
}
fn original(value: &Value) -> OriginalNativeTime {
    if let Some(value) = value.as_i64() {
        OriginalNativeTime::Integer(i128::from(value))
    } else if let Some(value) = value.as_u64() {
        OriginalNativeTime::Integer(i128::from(value))
    } else if let Some(value) = value.as_f64() {
        OriginalNativeTime::Float(value)
    } else {
        OriginalNativeTime::Unavailable
    }
}

#[test]
fn actual_legacy_replay_version_reference() {
    let cases: Value = serde_json::from_str(include_str!(
        "../tests/fixtures/telegram_replay_version.json"
    ))
    .unwrap();
    for case in cases.as_array().unwrap() {
        let facts = SameRecordReplayFacts {
            prior_received_at: case["prior_received_at"].as_f64().unwrap(),
            prior_direction: direction(&case["prior_direction"]),
            prior_edited_at: case["prior_edited_at"].as_f64(),
            incoming_direction: direction(&case["incoming_direction"]),
            original_native_at: original(&case["original_native_at"]),
            incoming_edited_at: case["incoming_edited_at"].as_f64(),
        };
        assert_eq!(
            observe(&facts),
            if case["expected"] == true {
                VersionObservation::NewerEditObserved
            } else {
                VersionObservation::NoObservation
            },
            "{case}"
        );
    }
}

#[test]
fn malformed_nonfinite_metadata_cannot_observe_a_newer_edit() {
    let facts = SameRecordReplayFacts {
        prior_received_at: 100.0,
        prior_direction: Direction::Incoming,
        prior_edited_at: Some(200.0),
        incoming_direction: Direction::Incoming,
        original_native_at: OriginalNativeTime::Float(100.0),
        incoming_edited_at: Some(0.0),
    };
    assert_eq!(observe(&facts), VersionObservation::NewerEditObserved);
    for changed in [
        SameRecordReplayFacts {
            prior_edited_at: Some(f64::INFINITY),
            ..facts
        },
        SameRecordReplayFacts {
            prior_received_at: f64::NAN,
            ..facts
        },
        SameRecordReplayFacts {
            incoming_edited_at: Some(f64::NAN),
            ..facts
        },
        SameRecordReplayFacts {
            original_native_at: OriginalNativeTime::Float(f64::INFINITY),
            ..facts
        },
    ] {
        assert_eq!(observe(&changed), VersionObservation::NoObservation);
    }
}
