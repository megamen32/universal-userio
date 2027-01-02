//! Exact adapter DTO/result shapes; pure Rust only, no provider effects.
#[path = "../src/matrix_adapter_core.rs"] mod matrix_adapter_core;
#[path = "../src/yandex_messenger_adapter_core.rs"] mod yandex_messenger_adapter_core;
#[path = "../src/matrix_yandex_adapter_commands.rs"] mod matrix_yandex_adapter_commands;
use matrix_yandex_adapter_commands::{evaluate_gap_page, matrix_project_room, yandex_project_chat};
use serde_json::{json, Value};

fn room_event(id: Option<&str>, sender: Option<&str>, kind: &str, body: Option<&str>, original: Option<&str>) -> Value {
    json!({"event_id":id,"sender":sender,"timestamp_ms":1500.0,"timestamp_invalid":false,
           "kind":kind,"body":body,"original":original})
}
fn matrix_input(events: Vec<Value>, limit: u64) -> Value {
    json!({"room_id":"r","events":events,"own_sender":"fixture-self","include_own":false,"limit":limit})
}

#[test]
fn consumed_before_missing_identity_and_duplicate_malformed_content() {
    let events=vec![room_event(None,Some("peer"),"text",Some("lost"),None),
        room_event(Some("e"),Some("peer"),"text",Some("old"),None),
        room_event(Some("e"),Some("peer"),"invalid_message",None,None),
        room_event(Some("edit"),Some("peer"),"replacement",Some("new"),Some("e"))];
    let actual=matrix_project_room(&matrix_input(events.clone(),3)).unwrap();
    assert_eq!(actual,json!({"consumed":3,"duplicate_events":1,"messages":[
        {"room_id":"r","event_id":"e","sender":"peer","body":"old","received_at":1.5,"direction":"incoming"},
        {"room_id":"r","event_id":"e","sender":"peer","body":"new","received_at":1.5,"direction":"incoming"}]}));
    assert_eq!(matrix_project_room(&matrix_input(events,2)).unwrap(),json!({"error":"batch_limit"}));
}

#[test]
fn matrix_invalid_message_only_matters_when_selected() {
    let skipped=room_event(Some("own"),Some("fixture-self"),"invalid_message",None,None);
    assert_eq!(matrix_project_room(&matrix_input(vec![skipped],1)).unwrap(),json!({"consumed":0,"messages":[]}));
    let invalid=room_event(Some("peer"),Some("peer"),"invalid_message",None,None);
    assert_eq!(matrix_project_room(&matrix_input(vec![invalid],1)).unwrap(),json!({"error":"invalid_content"}));
    assert!(matrix_project_room(&json!({"events":[]})).is_err());
}

#[test]
fn yandex_returns_only_existing_ingress_projection_shape() {
    let mut input=json!({"peer":"g","partner_present":false,"partner_display":null,"chat_name":"Fixture",
        "account_ref":"account","own_guid":"self","reconciliation":true,"messages":[{
            "timestamp":1000000,"last_edit_timestamp":null,"author_guid":"peer","author_display":"Peer",
            "author_is_robot":false,"text_kind":"nested","body":"text",
            "attachments":{"image":"{}","misc_file":null,"voice":null}
        }]});
    assert_eq!(yandex_project_chat(&input).unwrap(),json!({"messages":[{
        "source":"yandex","message_id":"account|g:1000000","sender":"peer","sender_name":"Peer",
        "body":"text","attachments":[{"kind":"image","provider_ref":"{}","idx":0}],
        "received_at":1.0,"edited_at":0.0,"direction":"incoming","peer_id":"g","conversation_title":"Fixture",
        "conversation_kind":"group","sender_is_bot":false,"reconciliation":true
    }]}));
    input["messages"][0]["timestamp"]=Value::Bool(true);
    assert!(yandex_project_chat(&input).is_err());
}


#[test]
fn matrix_gap_dto_preserves_bounded_continuation_and_refusal() {
    let mut input = json!({"limit":4,"received_count":1,"chunk_count":1,"end_kind":"next"});
    assert_eq!(evaluate_gap_page(&input), Ok(json!({"complete":false})));
    input["end_kind"] = json!("stop");
    assert_eq!(evaluate_gap_page(&input), Ok(json!({"complete":true})));
    input["chunk_count"] = json!(4);
    assert_eq!(evaluate_gap_page(&input), Ok(json!({"error":"history_batch_limit"})));
    input["chunk_count"] = json!(true);
    assert_eq!(evaluate_gap_page(&input), Err("invalid_input"));
    input["chunk_count"] = json!(1);
    input["cursor"] = json!("foreign");
    assert_eq!(evaluate_gap_page(&input), Err("invalid_input"));
    input.as_object_mut().unwrap().remove("cursor");
    input.as_object_mut().unwrap().remove("end_kind");
    assert_eq!(evaluate_gap_page(&input), Err("invalid_input"));
}
