use super::*;
use serde_json::{json, Value};

#[test]
fn actual_legacy_ingress_metadata_reference() {
    let cases: Value =
        serde_json::from_str(include_str!("../tests/fixtures/max_ingress_metadata.json")).unwrap();
    for case in cases.as_array().unwrap() {
        let facts = &case["history"];
        let history = if facts["missing"] == true {
            HistoryObservation::Missing
        } else {
            HistoryObservation::Present {
                already_stored: facts["stored"] == true,
                strictly_before_cursor: facts["before"] == true,
            }
        };
        let got = project(
            case["account"].as_str().unwrap(),
            case["peer"].as_str().unwrap(),
            case["own"].as_str().unwrap(),
            case["chat_type"].as_str(),
            &case["row"],
            history,
        );
        if case["error"] == true {
            assert!(got.is_err(), "{case}");
            continue;
        }
        let result=got.unwrap().map_or(Value::Null,|metadata|json!({
            "message_id":metadata.message_id,"sender":metadata.sender,"peer_id":metadata.peer_id,
            "received_at":metadata.received_at,"edited_at":metadata.edited_at,
            "direction":match metadata.direction{Direction::Incoming=>"incoming",Direction::Outgoing=>"outgoing"},
            "conversation_kind":metadata.kind,"provider_reply_to":metadata.provider_reply_to,
            "reconciliation":metadata.reconciliation==ReconciliationHint::Required
        }));
        assert_eq!(result, case["expected"], "{case}");
    }
}

#[test]
fn unsupported_large_integer_milliseconds_never_approximate() {
    assert!(matches!(
        project(
            "max",
            "fixture-peer",
            "fixture-own",
            None,
            &json!({"id":"fixture","time":9007199254740993u64}),
            HistoryObservation::Missing
        ),
        Err(ReadError::InvalidField("time"))
    ));
}
