//! The injected adapter callsites must resolve through the existing pure
//! command envelope, not through an independently callable provider route.
use serde_json::{json, Value};
use userio_core::command::execute_pure;

fn call(operation: &str, input: Value) -> Value {
    execute_pure(&json!({
        "version":1,"request_id":"fixture","operation":operation,"input":input
    }))
}

#[test]
fn matrix_and_yandex_projectors_are_registered_as_pure_commands() {
    let matrix = call(
        "matrix.project_room",
        json!({
            "room_id":"r","own_sender":"fixture-self","include_own":false,"limit":1,
            "events":[{"event_id":"e","sender":"fixture-peer","timestamp_ms":1500.0,
                "timestamp_invalid":false,"kind":"text","body":"synthetic","original":null}]
        }),
    );
    assert_eq!(
        matrix,
        json!({
            "version":1,"request_id":"fixture","ok":true,"result":{
                "consumed":1,"messages":[{"room_id":"r","event_id":"e",
                    "sender":"fixture-peer","body":"synthetic","received_at":1.5,
                    "direction":"incoming"}]
            }
        })
    );
    let yandex = call(
        "yandex.project_chat",
        json!({
            "peer":"g","partner_present":false,"partner_display":null,"chat_name":"Fixture",
            "account_ref":"account","own_guid":"self","reconciliation":true,"messages":[]
        }),
    );
    assert_eq!(
        yandex,
        json!({
            "version":1,"request_id":"fixture","ok":true,"result":{"messages":[]}
        })
    );
}

#[test]
fn registered_commands_refuse_malformed_inputs_without_inventing_a_result() {
    for operation in ["matrix.project_room", "yandex.project_chat"] {
        assert_eq!(
            call(operation, json!({})),
            json!({
                "version":1,"request_id":"fixture","ok":false,
                "error":{"code":"invalid_request"}
            })
        );
    }
}
