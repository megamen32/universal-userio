use super::*;
use serde_json::{json, Value};

#[test]
fn legacy_registry_response_envelopes_with_fictional_values() {
    let cases: Vec<Value> = serde_json::from_str(include_str!(
        "../tests/fixtures/telegram_registry_response.json"
    ))
    .unwrap();
    let peer = json!("-1");
    let message = json!("2");
    let target = super::super::parse_target(&peer, &message).unwrap();
    for case in cases {
        let bytes = serde_json::to_vec(&case["response"]).unwrap();
        let observed = if case["mode"] == "capabilities" {
            match decode_capabilities(&bytes) {
                Ok(value) => json!({"history_page": value.advertises_history_page()}),
                Err(()) => json!({"error":"unavailable"}),
            }
        } else {
            match observe_history_response(&bytes, "fictional-request", &target) {
                HistoryResponse::EnvelopeRefusal { code, effect } => {
                    json!({"error":code,"effect":effect})
                }
                HistoryResponse::RowRefusal(reason) => {
                    json!({"row_refusal":reason.legacy_message()})
                }
                HistoryResponse::EnvelopeAndRowShapeObserved => json!({"shape_observed":true}),
            }
        };
        assert_eq!(observed, case["expected"], "{case}");
    }
}

#[test]
fn raw_envelope_bound_and_malformed_json_refuse_before_shape() {
    let peer = json!("-1");
    let message = json!("2");
    let target = super::super::parse_target(&peer, &message).unwrap();
    for bytes in [b"not-json".as_slice(), b"\xff", b""] {
        assert!(decode_capabilities(bytes).is_err());
        assert_eq!(
            observe_history_response(bytes, "fictional-request", &target),
            HistoryResponse::EnvelopeRefusal {
                code: "unknown",
                effect: "unknown"
            }
        );
    }
    let raw = br#"{"version":1,"capabilities":["history_page"]}"#;
    let mut at_limit = raw.to_vec();
    at_limit.resize(MAX_RESPONSE_BYTES, b' ');
    assert!(decode_capabilities(&at_limit).is_ok());
    at_limit.push(b' ');
    assert!(decode_capabilities(&at_limit).is_err());
    let valid = br#"{"version":1,"request_id":"fictional-request","ok":true,"effect":"accepted","result":{}}"#;
    let mut at_limit = valid.to_vec();
    at_limit.resize(MAX_RESPONSE_BYTES, b' ');
    assert_eq!(
        observe_history_response(&at_limit, "fictional-request", &target),
        HistoryResponse::RowRefusal(Refusal::ProviderSourceNotFound)
    );
    at_limit.push(b' ');
    assert_eq!(
        observe_history_response(&at_limit, "fictional-request", &target),
        HistoryResponse::EnvelopeRefusal {
            code: "unknown",
            effect: "unknown"
        }
    );
}
