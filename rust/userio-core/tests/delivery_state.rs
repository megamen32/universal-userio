//! Cross-language golden decisions from the live Python Store implementation.
use std::collections::BTreeMap;
use serde_json::{json, Value};
use userio_core::command::execute_pure;
use userio_core::delivery_state::{
    reconcile_record, AuditEvent, Check, CheckMetadata, DraftState, DraftStatus, Lease, RowWrite,
    StaleReason, TransitionError,
};

const REFERENCE: &str = include_str!("fixtures/delivery_state_reference.tsv");

fn maybe(value: &str) -> Option<&str> {
    (value != "~").then_some(value)
}

fn time(value: &str) -> Option<f64> {
    maybe(value).map(|s| s.parse().expect("finite fixture time"))
}

fn number(value: &str) -> i64 {
    value.parse().expect("fixture SQLite integer")
}

fn boolean(value: &str) -> bool {
    value.parse().expect("fixture boolean")
}

fn stored(value: &str) -> DraftStatus {
    DraftStatus::from_stored(value)
}

#[test]
fn matches_python_sqlite_recording_and_audit_fixtures() {
    let mut lines = REFERENCE.lines();
    let header: Vec<_> = lines.next().expect("header").split('\t').collect();
    let mut count = 0;
    for line in lines {
        let values: Vec<_> = line.split('\t').collect();
        assert_eq!(values.len(), header.len());
        let row: BTreeMap<_, _> = header.iter().copied().zip(values).collect();
        let name = row["name"];
        let initial = DraftState {
            status: stored(row["row_status"]),
            delivery_state: row["row_state"].to_owned(),
            generation: number(row["generation"]),
            receipt: row["row_receipt"].to_owned(),
            metadata: CheckMetadata {
                attempts: number(row["attempts"]),
                next_check_at: time(row["old_next"]),
                last_checked_at: time(row["old_last"]),
                reason: row["old_reason"].to_owned(),
                evidence_json: row["row_evidence"].to_owned(),
            },
        };
        let check = Check {
            now: time(row["now"]).unwrap(),
            automatic: boolean(row["automatic"]),
            terminal_unknown: boolean(row["terminal_unknown"]),
            next_check_at: time(row["next_check"]),
            previous_status: maybe(row["prior_status"]),
            previous_delivery_state: maybe(row["prior_state"]),
            expected_generation: maybe(row["expected_generation"]).map(number),
            expected_lease_owner: maybe(row["expected_lease_owner"]),
            resolution: maybe(row["resolution"]),
            receipt: maybe(row["receipt"]),
            reason: maybe(row["reason"]),
            evidence_json: row["payload"],
        };
        let lease = maybe(row["lease_worker"]).map(|worker_id| Lease {
            worker_id,
            lease_until: time(row["lease_until"]).unwrap(),
        });
        let input_copy = initial.clone();
        let transition = reconcile_record(&initial, lease, &check).unwrap();
        assert_eq!(initial, input_copy, "{name}: immutable input");
        assert_eq!(
            transition.final_state,
            DraftState {
                status: stored(row["final_status"]),
                delivery_state: row["final_state"].to_owned(),
                generation: initial.generation,
                receipt: initial.receipt.clone(),
                metadata: CheckMetadata {
                    attempts: number(row["final_attempts"]),
                    next_check_at: time(row["final_next"]),
                    last_checked_at: time(row["final_last"]),
                    reason: row["final_reason"].to_owned(),
                    evidence_json: row["final_evidence"].to_owned(),
                },
            },
            "{name}: final row"
        );
        assert_eq!(
            transition.event,
            AuditEvent {
                checked_at: time(row["event_checked_at"]).unwrap(),
                automatic: boolean(row["event_automatic"]),
                previous_status: stored(row["event_prev_status"]),
                previous_delivery_state: row["event_prev_state"].to_owned(),
                new_status: stored(row["event_new_status"]),
                new_delivery_state: row["event_new_state"].to_owned(),
                resolution: row["event_resolution"].to_owned(),
                reason: row["event_reason"].to_owned(),
                evidence_json: row["event_evidence"].to_owned(),
            },
            "{name}: audit event"
        );
        let expected_stale = match row["event_reason"] {
            "attempt_generation_changed" => Some(StaleReason::GenerationChanged),
            "reconciliation_lease_expired_or_replaced" => Some(StaleReason::LeaseExpiredOrReplaced),
            "attempt_already_terminal" => Some(StaleReason::AlreadyTerminal),
            _ => None,
        };
        assert_eq!(transition.stale, expected_stale, "{name}: stale reason");
        assert_eq!(transition.stale.is_some(), boolean(row["stale"]), "{name}");
        let mode = match &transition.write {
            RowWrite::None => "none",
            RowWrite::Metadata(metadata) => {
                assert_eq!(metadata, &transition.final_state.metadata, "{name}");
                "metadata"
            }
            RowWrite::MarkDeliveryUnknown(metadata) => {
                assert_eq!(metadata, &transition.final_state.metadata, "{name}");
                "unknown"
            }
        };
        assert_eq!(mode, row["write_mode"], "{name}: typed write plan");

        // Same immutable input through the one versioned command envelope.
        let request = json!({
            "version":1,"request_id":name,"operation":"delivery.record_reconciliation",
            "input":{
                "row":{"status":row["row_status"],"delivery_state":row["row_state"],
                    "generation":number(row["generation"]),"receipt":row["row_receipt"],
                    "metadata":{"attempts":number(row["attempts"]),"next_check_at":time(row["old_next"]),
                        "last_checked_at":time(row["old_last"]),"reason":row["old_reason"],
                        "evidence_json":row["row_evidence"]}},
                "lease":match lease {
                    Some(current)=>json!({"worker_id":current.worker_id,"lease_until":current.lease_until}),
                    None=>Value::Null,
                },
                "check":{"now":check.now,"automatic":check.automatic,"terminal_unknown":check.terminal_unknown,
                    "next_check_at":check.next_check_at,"previous_status":check.previous_status,
                    "previous_delivery_state":check.previous_delivery_state,
                    "expected_generation":check.expected_generation,"expected_lease_owner":check.expected_lease_owner,
                    "resolution":check.resolution,"receipt":check.receipt,"reason":check.reason,
                    "evidence_json":check.evidence_json}
            }
        });
        let final_metadata = json!({
            "attempts":number(row["final_attempts"]),"next_check_at":time(row["final_next"]),
            "last_checked_at":time(row["final_last"]),"reason":row["final_reason"],
            "evidence_json":row["final_evidence"]
        });
        let expected_write = match row["write_mode"] {
            "none" => json!({"kind":"none"}),
            "metadata" => json!({"kind":"metadata","metadata":final_metadata}),
            "unknown" => json!({"kind":"mark_delivery_unknown","metadata":final_metadata}),
            _ => panic!("invalid reference write mode"),
        };
        let expected = json!({
            "version":1,"request_id":name,"ok":true,"result":{
                "row_write":expected_write,
                "final_state":{"status":row["final_status"],"delivery_state":row["final_state"],
                    "generation":number(row["generation"]),"receipt":row["row_receipt"],
                    "metadata":final_metadata},
                "event":{"checked_at":time(row["event_checked_at"]).unwrap(),
                    "automatic":boolean(row["event_automatic"]),"previous_status":row["event_prev_status"],
                    "previous_delivery_state":row["event_prev_state"],"new_status":row["event_new_status"],
                    "new_delivery_state":row["event_new_state"],"resolution":row["event_resolution"],
                    "reason":row["event_reason"],"evidence_json":row["event_evidence"]},
                "stale_reason":expected_stale.as_ref().map(StaleReason::as_str)
            }
        });
        assert_eq!(execute_pure(&request), expected, "{name}: shared command DTO");
        count += 1;
    }
    assert_eq!(count, 22);
}

#[test]
fn overflowing_sqlite_integer_returns_no_write_plan() {
    let input = DraftState {
        status: DraftStatus::Sending,
        delivery_state: "claimed".into(),
        generation: 1,
        receipt: String::new(),
        metadata: CheckMetadata {
            attempts: i64::MAX,
            next_check_at: None,
            last_checked_at: None,
            reason: String::new(),
            evidence_json: "{}".into(),
        },
    };
    let check = Check {
        now: 100.0,
        automatic: true,
        terminal_unknown: false,
        next_check_at: Some(110.0),
        previous_status: None,
        previous_delivery_state: None,
        expected_generation: Some(1),
        expected_lease_owner: None,
        resolution: Some("unknown"),
        receipt: None,
        reason: None,
        evidence_json: "{}",
    };
    assert_eq!(
        reconcile_record(&input, None, &check),
        Err(TransitionError::AttemptsOverflow)
    );
    let stale = Check {
        expected_generation: Some(2),
        ..check
    };
    assert_eq!(
        reconcile_record(&input, None, &stale).unwrap().write,
        RowWrite::None
    );
}


fn simple_state_request() -> Value {
    json!({"version":1,"request_id":"state-fixture","operation":"delivery.record_reconciliation",
        "input":{"row":{"status":"sending","delivery_state":"claimed","generation":1,"receipt":"",
            "metadata":{"attempts":2,"next_check_at":null,"last_checked_at":null,
                "reason":"","evidence_json":"{}"}},
            "lease":null,"check":{"now":100.0,"automatic":true,"terminal_unknown":false,
                "next_check_at":110.0,"previous_status":null,"previous_delivery_state":null,
                "expected_generation":1,"expected_lease_owner":null,"resolution":"unknown",
                "receipt":null,"reason":null,"evidence_json":"{}"}}})
}

#[test]
fn state_command_preserves_shape_and_rejects_malformed_input_as_no_plan() {
    let source = simple_state_request();
    let result = execute_pure(&source);
    assert_eq!(result["ok"], true);
    assert_eq!(result["result"]["row_write"]["kind"], "metadata");
    assert_eq!(result["result"]["final_state"]["metadata"]["attempts"], 3);
    for changed in ["extra", "version", "generation", "automatic", "lease"] {
        let mut request = source.clone();
        match changed {
            "extra" => request["input"]["check"]["provider"] = json!("foreign"),
            "version" => request["version"] = json!(2),
            "generation" => request["input"]["row"]["generation"] = json!(true),
            "automatic" => request["input"]["check"]["automatic"] = json!(1),
            "lease" => request["input"]["lease"] = json!({"worker_id":"owner"}),
            _ => unreachable!(),
        }
        let response = execute_pure(&request);
        assert_eq!(response, json!({"version":1,"request_id":"state-fixture","ok":false,
                                  "error":{"code":"invalid_request"}}));
    }
    let mut overflow = source;
    overflow["input"]["row"]["metadata"]["attempts"] = json!(i64::MAX);
    assert_eq!(execute_pure(&overflow), json!({"version":1,"request_id":"state-fixture",
        "ok":false,"error":{"code":"state_integer_overflow"}}));
}

#[test]
fn one_stdio_process_executes_read_and_state_commands() {
    use std::io::Write;
    use std::process::{Command, Stdio};

    let state = simple_state_request();
    let read = json!({"version":1,"request_id":"read-fixture","operation":"read.validate_one",
                      "input":{"target":{"chat_id":"fixture"},"result":{"chat":{}}}});
    let mut child = Command::new(env!("CARGO_BIN_EXE_userio-core"))
        .stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    {
        let mut input = child.stdin.take().unwrap();
        writeln!(input, "{read}").unwrap();
        writeln!(input, "{state}").unwrap();
    }
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    let responses: Vec<Value> = String::from_utf8(output.stdout).unwrap().lines()
        .map(|line| serde_json::from_str(line).unwrap()).collect();
    assert_eq!(responses, vec![execute_pure(&read), execute_pure(&state)]);
}
