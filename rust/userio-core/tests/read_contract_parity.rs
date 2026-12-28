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
