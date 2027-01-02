use serde_json::{json, Value};
use std::io::Write;
use std::process::{Command, Stdio};
use userio_core::{command, read_contract};

fn fixture() -> Vec<Value> {
    let source: Value = serde_json::from_str(include_str!("fixtures/read_contract_v1.json")).unwrap();
    source["cases"].as_array().unwrap().clone()
}

fn command_for(case: &Value, id: usize) -> Value {
    let read = case["operation"] == "channels.read";
    let input = if read {
        json!({"target":case["target"],"result":case["result"]})
    } else {
        json!({"account_ref":case["account_ref"],"target":case["target"],"result":case["result"]})
    };
    json!({"version":1,"request_id":format!("fixture-{id}"),
           "operation":if read {"read.validate_one"} else {"history.validate_stored"},
           "input":input})
}

#[test]
fn exact_python_reference_fixture() {
    let cases = fixture();
    assert_eq!(cases.len(), 34);
    for (id, case) in cases.iter().enumerate() {
        let expected = case["valid"].as_bool().unwrap();
        let actual = if case["operation"] == "channels.read" {
            read_contract::read_one(&case["target"], &case["result"])
        } else {
            read_contract::stored_history(case["account_ref"].as_str().unwrap(), &case["target"], &case["result"])
        };
        assert_eq!(actual, expected, "{}", case["name"]);
        let request = command_for(case, id);
        let response = command::execute_pure(&request);
        assert_eq!(response["request_id"], request["request_id"]);
        assert_eq!(response["ok"], true);
        assert_eq!(response["result"]["valid"], expected, "{}", case["name"]);
    }
}

#[test]
fn one_stdio_process_executes_all_reference_cases() {
    let cases = fixture();
    let mut child = Command::new(env!("CARGO_BIN_EXE_userio-core"))
        .stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    {
        let mut input = child.stdin.take().unwrap();
        for (id, case) in cases.iter().enumerate() {
            writeln!(input, "{}", command_for(case, id)).unwrap();
        }
    }
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    let lines: Vec<Value> = String::from_utf8(output.stdout).unwrap().lines()
        .map(|line| serde_json::from_str(line).unwrap()).collect();
    assert_eq!(lines.len(), cases.len());
    for (id, (response, case)) in lines.iter().zip(cases.iter()).enumerate() {
        assert_eq!(response["request_id"], format!("fixture-{id}"));
        assert_eq!(response["ok"], true);
        assert_eq!(response["result"]["valid"],case["valid"],"{}",case["name"]);
    }
}

#[test]
fn unsupported_or_invalid_command_is_not_a_valid_read() {
    let mut request = command_for(&fixture()[0],0);
    request["operation"] = json!("anything.write");
    let result = command::execute_pure(&request);
    assert_eq!(result["error"]["code"], "unsupported_operation");
    request["version"] = json!(2);
    let result = command::execute_pure(&request);
    assert_eq!(result["error"]["code"], "invalid_request");
}

#[test]
fn exact_live_history_identity_fixture() {
    let rows: Value = serde_json::from_str(include_str!("fixtures/live_history_identities_v1.json")).unwrap();
    for row in rows.as_array().unwrap() {
        let id = row["id"].as_str().unwrap();
        let valid = row["valid"].as_bool().unwrap();
        assert_eq!(read_contract::unique_live_history_ids(&row["identities"]),valid,"{id}");
        let request = json!({"version":1,"request_id":id,"operation":"history.validate_refresh_identities",
            "input":{"identities":row["identities"]}});
        assert_eq!(command::execute_pure(&request),json!({"version":1,"request_id":id,"ok":true,
            "result":{"valid":valid}}),"{id}");
    }
    let malformed = json!({"version":1,"request_id":"bad","operation":"history.validate_refresh_identities","input":{}});
    assert_eq!(command::execute_pure(&malformed)["error"]["code"],"invalid_request");
}

#[test]
fn collection_result_page_preserves_exact_order_filter_and_bound() {
    let ids = json!(["fixture", "Fixture", null, "fixture", "other"]);
    for (filter, limit, expected) in [
        (json!("fixture"), 500, json!([0,3])),
        (json!("fixture"), 1, json!([0])),
        (json!("Fixture"), 2, json!([1])),
        (json!(null), 3, json!([0,1,2])),
        (json!("missing"), 500, json!([])),
    ] {
        let request = json!({"version":1,"request_id":"collect-fixture",
            "operation":"collect.select_result_page",
            "input":{"task_ids":ids,"task_id":filter,"limit":limit}});
        assert_eq!(command::execute_pure(&request),json!({"version":1,"request_id":"collect-fixture",
            "ok":true,"result":{"indices":expected}}));
    }
}

#[test]
fn collection_result_page_rejects_invalid_or_unbounded_descriptors() {
    for input in [
        json!({"task_ids":["task"],"task_id":null,"limit":0}),
        json!({"task_ids":["task"],"task_id":null,"limit":501}),
        json!({"task_ids":["task"],"task_id":true,"limit":1}),
        json!({"task_ids":["task",4],"task_id":null,"limit":1}),
        json!({"task_ids":vec![Value::Null;257],"task_id":null,"limit":1}),
        json!({"task_ids":["task"],"task_id":null,"limit":1,"data":"fixture"}),
    ] {
        let request = json!({"version":1,"request_id":"collect-fixture",
            "operation":"collect.select_result_page","input":input});
        assert_eq!(command::execute_pure(&request),json!({"version":1,"request_id":"collect-fixture",
            "ok":false,"error":{"code":"invalid_request"}}));
    }
}

#[test]
fn exact_read_error_classification_fixture() {
    let rows: Value = serde_json::from_str(include_str!("fixtures/read_error_v1.json")).unwrap();
    for row in rows.as_array().unwrap() {
        let input = &row["input"];
        let (code, effect) = read_contract::normalize_read_error(&input["code"], &input["effect"]);
        assert_eq!(json!({"code":code,"effect":effect}), row["expected"], "{}", row["id"]);
        let id = row["id"].as_str().unwrap();
        let request = json!({"version":1,"request_id":id,"operation":"read.normalize_error","input":input});
        assert_eq!(command::execute_pure(&request),json!({"version":1,"request_id":id,"ok":true,
            "result":row["expected"]}),"{id}");
    }
    let malformed = json!({"version":1,"request_id":"bad","operation":"read.normalize_error","input":{}});
    assert_eq!(command::execute_pure(&malformed)["error"]["code"],"invalid_request");
}

#[test]
fn exact_chat_list_summary_fixture() {
    let rows: Value = serde_json::from_str(include_str!("fixtures/chat_list_summary_v1.json")).unwrap();
    for row in rows.as_array().unwrap() {
        let id = row["id"].as_str().unwrap();
        let request = json!({"version":1,"request_id":id,"operation":"read.project_chat_summary","input":row["input"]});
        assert_eq!(command::execute_pure(&request),json!({"version":1,"request_id":id,"ok":true,
            "result":row["result"]}),"{id}");
    }
    let malformed = json!({"version":1,"request_id":"bad","operation":"read.project_chat_summary","input":{}});
    assert_eq!(command::execute_pure(&malformed)["error"]["code"],"invalid_request");
}

#[test]
fn stored_chat_fields_keep_unicode_clipping_and_integer_count_distinct_from_chatgpt() {
    let preview = "я😀".repeat(260);
    let result = command::execute_pure(&json!({
        "version":1,"request_id":"stored-display","operation":"read.project_stored_chat_fields",
        "input":{"title":"Fixture","preview":preview,"unread":42}
    }));
    assert_eq!(result, json!({"version":1,"request_id":"stored-display","ok":true,
        "result":{"title":"Fixture","last_message_snippet":"я😀".repeat(250),"unread":42}}));
    assert_eq!(read_contract::project_chat_summary(&json!({"id":"fixture","channel":"chatgpt",
        "title":"Fixture","preview":"","unread":42})),None);
    assert_eq!(read_contract::project_stored_chat_fields(&json!({"title":"","preview":"","unread":0})),
        Some(json!({"title":"","last_message_snippet":"","unread":0})));
}

#[test]
fn stored_chat_fields_reject_malformed_or_identity_bearing_input() {
    for input in [
        json!({"title":"Fixture","preview":"text","unread":true}),
        json!({"title":"Fixture","preview":"text","unread":0.0}),
        json!({"title":null,"preview":"text","unread":2}),
        json!({"title":"Fixture","preview":"text","unread":2,"id":"fixture"}),
    ] {
        let result = command::execute_pure(&json!({"version":1,"request_id":"stored-display",
            "operation":"read.project_stored_chat_fields","input":input}));
        assert_eq!(result,json!({"version":1,"request_id":"stored-display","ok":false,
            "error":{"code":"invalid_request"}}));
    }
}


#[test]
fn exact_live_history_item_shape_dispatch_keeps_only_validity() {
    let shape=json!({"scope":{"account_ref":"telegram:fixture","conversation_id":"room","peer_id":"peer","channel":"telegram"},
        "source":{"account_ref":"telegram:fixture","conversation_id":"room","peer_id":"peer","channel":"telegram",
            "message_id":"fixture:77","provider_message_id":"77","direction":"incoming"},
        "author_id_chars":1,"text_chars":0,"media_count":0,"reply_to_is_string":true,
        "thread_id_is_string":true,"at":1700000077});
    let mut request=json!({"version":1,"request_id":"poll-shape-fixture","operation":"history.validate_refresh_item_shape",
        "input":shape});
    assert_eq!(command::execute_pure(&request),json!({"version":1,"request_id":"poll-shape-fixture","ok":true,
        "result":{"valid":true}}));
    request["input"]["source"]["account_ref"]=json!("foreign");
    assert_eq!(command::execute_pure(&request),json!({"version":1,"request_id":"poll-shape-fixture","ok":true,
        "result":{"valid":false}}));
    request["input"]["raw_body"]=json!("fictional");
    assert_eq!(command::execute_pure(&request)["error"]["code"],"invalid_request");
}

#[test]
fn live_history_provider_header_shape_v1() {
    let mut request = json!({"version":1,"request_id":"header-shape","operation":"history.validate_refresh_header_shape",
        "input":{"limit":2,"message_count":2,"cursor_chars":1024,"partial":false,"more_stored":true,"page_limit":2}});
    assert_eq!(command::execute_pure(&request)["result"], json!({"valid":true}));
    for (field, invalid) in [("message_count",json!(3)),("cursor_chars",json!(1025)),
        ("page_limit",json!(true)),("page_limit",json!(0)),("partial",json!(1)),
        ("more_stored",json!(null))] {
        let mut malformed = request.clone();
        malformed["input"][field] = invalid;
        assert_eq!(command::execute_pure(&malformed)["result"], json!({"valid":false}), "{field}");
    }
    request["input"]["raw_cursor"] = json!("fixture");
    assert_eq!(command::execute_pure(&request)["error"]["code"], "invalid_request");
}

#[test]
fn registered_person_profile_readback_v1() {
    let mut request=json!({"version":1,"request_id":"person-profile-fixture",
        "operation":"connector.validate_person_profile","input":{"peer_ref":"604",
        "profile_kind":"user","profile_id":604}});
    assert_eq!(command::execute_pure(&request)["result"],json!({"valid":true}));
    request["input"]["profile_id"]=json!("604");
    assert_eq!(command::execute_pure(&request)["result"],json!({"valid":true}));
    for (field, invalid) in [("profile_id",json!(605)),("profile_id",json!("0604")),
        ("profile_id",json!(604.0)),("profile_id",json!(true)),("profile_id",json!(null)),
        ("profile_kind",json!("channel")),("peer_ref",json!("-604")),
        ("peer_ref",json!("12345678901234567890"))] {
        let mut malformed=request.clone();
        malformed["input"][field]=invalid;
        assert_eq!(command::execute_pure(&malformed)["result"],json!({"valid":false}),"{field}");
    }
    request["input"]["name"]=json!("fictional");
    assert_eq!(command::execute_pure(&request)["error"]["code"],"invalid_request");
}

#[test]
fn registered_telegram_event_timestamp_v1() {
    let mut request=json!({"version":1,"request_id":"event-date-fixture","operation":"telegram_event.parse_timestamp",
        "input":{"date":"2026-12-25T16:14:36Z"}});
    let utc=command::execute_pure(&request);
    assert_eq!(utc["ok"],true);
    assert_eq!(utc["result"]["timestamp"].as_f64(),Some(1798215276.0));
    request["input"]["date"]=json!("2026-12-25T18:14:36+02:00");
    assert_eq!(command::execute_pure(&request),utc);
    for invalid in [json!("2026-02-30T00:00:00Z"),json!("2026-12-25T16:14:36"),json!(0),json!(true)] {
        request["input"]["date"]=invalid;
        assert_eq!(command::execute_pure(&request)["error"]["code"], "invalid_date");
    }
    request["input"]["date"]=json!("2026-12-25T16:14:36Z");
    request["input"]["body"]=json!("fictional");
    assert_eq!(command::execute_pure(&request)["error"]["code"], "invalid_request");
}

#[test]
fn matrix_gap_page_metadata_v1() {
    let mut request=json!({"version":1,"request_id":"gap-fixture","operation":"matrix.accept_gap_page",
        "input":{"limit":4,"received_count":1,"chunk_count":1,"end_kind":"next"}});
    assert_eq!(command::execute_pure(&request)["result"],json!({"complete":false}));
    for kind in ["stop","missing"] {
        request["input"]["end_kind"]=json!(kind);
        assert_eq!(command::execute_pure(&request)["result"],json!({"complete":true}));
    }
    request["input"]["chunk_count"]=json!(4);
    assert_eq!(command::execute_pure(&request)["result"],json!({"error":"history_batch_limit"}));
    request["input"]["chunk_count"]=json!(true);
    assert_eq!(command::execute_pure(&request)["error"]["code"], "invalid_input");
    request["input"]["chunk_count"]=json!(0);
    request["input"]["token"]=json!("fictional-cursor");
    assert_eq!(command::execute_pure(&request)["error"]["code"], "invalid_input");
}

#[test]
fn max_group_sender_lookup_plan_v1() {
    let mut request=json!({"version":1,"request_id":"max-senders-fixture",
        "operation":"max.plan_group_sender_lookup","input":{"now":10.0,"senders":[
            {"sender_id":"2","cached":false,"retry_at":10.0},
            {"sender_id":"1","cached":true,"retry_at":0},
            {"sender_id":"10","cached":false,"retry_at":1},
            {"sender_id":"3","cached":false,"retry_at":11.0}
        ]}});
    assert_eq!(command::execute_pure(&request)["result"],json!({"batches":[["10","2"]]}));
    request["input"]["senders"][0]["sender_id"]=json!("٢");
    assert_eq!(command::execute_pure(&request)["error"]["code"],"invalid_input");
    request["input"]["senders"][0]["sender_id"]=json!("2");
    request["input"]["senders"][0]["cached"]=json!(0);
    assert_eq!(command::execute_pure(&request)["error"]["code"],"invalid_input");
}

#[test]
fn whatsapp_original_readback_v1() {
    let digest="a".repeat(64);
    let mut request=json!({"version":1,"request_id":"wa-readback-fixture",
        "operation":"whatsapp.validate_original_readback","input":{"state":"sent",
        "expected_body_sha256":digest,"observed_body_sha256":digest,"reply_absent":true,
        "message_id":"FIXTURE_NATIVE_12345678"}});
    assert_eq!(command::execute_pure(&request)["result"],json!({"message_id":"FIXTURE_NATIVE_12345678"}));
    for (field, invalid) in [("state",json!("unknown")),("observed_body_sha256",json!("b".repeat(64))),
        ("reply_absent",json!(false)),("reply_absent",json!(1)),("message_id",json!("short")),
        ("message_id",json!("fixture id")),("message_id",json!(null))] {
        let mut malformed=request.clone();
        malformed["input"][field]=invalid;
        assert_eq!(command::execute_pure(&malformed)["result"],json!({"message_id":null}),"{field}");
    }
    request["input"]["raw_body"]=json!("fictional body");
    assert_eq!(command::execute_pure(&request)["error"]["code"], "invalid_request");
}

#[test]
fn matrix_original_readback_v1() {
    let digest = "a".repeat(64);
    let mut request=json!({"version":1,"request_id":"matrix-readback-fixture",
        "operation":"matrix.validate_original_readback","input":{
        "event_type":"m.room.message","msgtype":"m.text","sender_matches":true,
        "room_matches":true,"body_sha256":digest,"expected_body_sha256":digest,
        "transaction_sha256":digest,"expected_transaction_sha256":digest,
        "relation_absent":true,"event_id":"$fixture-event"}});
    assert_eq!(command::execute_pure(&request)["result"],json!({"event_id":"$fixture-event"}));
    for (field, invalid) in [("event_type",json!("m.room.encrypted")),("msgtype",json!("m.file")),
        ("sender_matches",json!(false)),("room_matches",json!(1)),
        ("body_sha256",json!("b".repeat(64))),("transaction_sha256",json!("b".repeat(64))),
        ("relation_absent",json!(false)),("expected_body_sha256",json!(null)),
        ("event_id",json!("invalid")),("event_id",json!("$invalid space"))] {
        let mut malformed=request.clone();
        malformed["input"][field]=invalid;
        assert_eq!(command::execute_pure(&malformed)["result"],json!({"event_id":null}),"{field}");
    }
    request["input"]["raw_body"]=json!("fictional body");
    assert_eq!(command::execute_pure(&request)["error"]["code"], "invalid_request");
}
