use super::*;
use serde_json::json;
use std::io::{self, Cursor, Read};

#[test]
fn legacy_fixed_http_response_failures_and_successful_observations() {
    let peer = json!("-1");
    let message = json!("2");
    let target = super::super::super::parse_target(&peer, &message).unwrap();
    let cases: Vec<serde_json::Value> = serde_json::from_str(include_str!(
        "../tests/fixtures/telegram_registry_response_reader.json"
    ))
    .unwrap();
    for case in cases {
        let operation = if case["mode"] == "capabilities" {
            FixedOperation::Capabilities
        } else {
            FixedOperation::HistoryPage {
                expected_request_id: "fictional-request",
                target: &target,
            }
        };
        let observed = if case["fault"] == "transport" {
            consume_transport_failure(operation)
        } else {
            let mut raw = case["raw"].as_str().unwrap().as_bytes().to_vec();
            if let Some(size) = case["pad_to"].as_u64() {
                raw.resize(size as usize, b' ');
            }
            consume_response(
                operation,
                case["status"].as_u64().unwrap() as u16,
                FictionalReader {
                    bytes: Cursor::new(raw),
                    fail: case["fault"] == "read",
                },
            )
        };
        let value = match observed {
            ResponseObservation::Refusal { code, effect } => json!({"error":code,"effect":effect}),
            ResponseObservation::Capabilities { history_page } => {
                json!({"history_page":history_page})
            }
            ResponseObservation::History(HistoryResponse::EnvelopeRefusal { code, effect }) => {
                json!({"error":code,"effect":effect})
            }
            ResponseObservation::History(HistoryResponse::RowRefusal(reason)) => {
                json!({"row_refusal":reason.legacy_message()})
            }
            ResponseObservation::History(HistoryResponse::EnvelopeAndRowShapeObserved) => {
                json!({"shape_observed":true})
            }
        };
        assert_eq!(value, case["expected"], "{case}");
    }
}

struct FictionalReader {
    bytes: Cursor<Vec<u8>>,
    fail: bool,
}
impl Read for FictionalReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.fail {
            return Err(io::Error::other("fictional read failure"));
        }
        self.bytes.read(buf)
    }
}

#[test]
fn http_errors_do_not_read_body_and_oversize_stops_at_limit_plus_one() {
    let mut consumed = 0usize;
    let mut endless = io::repeat(b' ');
    let mut count = |buffer: &mut [u8]| {
        let read = endless.read(buffer)?;
        consumed += read;
        Ok(read)
    };
    struct Counting<'a, F>(&'a mut F);
    impl<F: FnMut(&mut [u8]) -> io::Result<usize>> Read for Counting<'_, F> {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            (self.0)(buf)
        }
    }
    assert_eq!(
        consume_response(FixedOperation::Capabilities, 403, Counting(&mut count)),
        ResponseObservation::Refusal {
            code: "forbidden",
            effect: "unknown"
        }
    );
    assert_eq!(
        consume_response(FixedOperation::Capabilities, 200, Counting(&mut count)),
        ResponseObservation::Refusal {
            code: "unavailable",
            effect: "unknown"
        }
    );
    assert_eq!(consumed, MAX_RESPONSE_BYTES + 1);
}
