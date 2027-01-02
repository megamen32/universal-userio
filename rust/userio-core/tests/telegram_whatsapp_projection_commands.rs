//! Existing SDK read calls use only the local pure command envelope.
use serde_json::{json, Value};
use userio_core::command::execute_pure;

fn call(operation: &str, input: Value) -> Value {
    execute_pure(&json!({
        "version":1,"request_id":"fixture","operation":operation,"input":input
    }))
}

#[test]
fn whatsapp_projection_preserves_existing_reference_and_ignores_unused_caption() {
    let mut input = json!({
        "item":{"key":{"id":"BRIDGE-1","remoteJid":"fiction@s.whatsapp.net","fromMe":false},
                "message":{"conversation":"fixture","imageMessage":{"caption":{"invalid_provider_scalar":true}}}},
        "bridge_id":"BRIDGE-1","stable_ref_id":223069749913779u64
    });
    let actual = call("whatsapp.project_message", input.clone());
    assert_eq!(
        actual,
        json!({"version":1,"request_id":"fixture","ok":true,"result":{
            "chat_id":"fiction@s.whatsapp.net","id":223069749913779u64,"text":"fixture",
            "sender_id":"fiction@s.whatsapp.net","date":null,"media_type":null,"filename":null,
            "caption":null,"buttons":[],"out":false,"reply_to_msg_id":null,
            "provider_message_id":null,"provider_reply_to_message_id":null
        }})
    );
    input["bridge_id"] = json!("different-fixture");
    assert_eq!(
        call("whatsapp.project_message", input)["error"]["code"],
        "invalid_request"
    );
    assert_eq!(
        call(
            "whatsapp.project_summary",
            json!({"chat_id":"fiction@s.whatsapp.net"})
        ),
        json!({"version":1,"request_id":"fixture","ok":true,"result":{
            "id":"fiction@s.whatsapp.net","title":"fiction@s.whatsapp.net","username":null,
            "kind":"dm","unread_count":0
        }})
    );
}

#[test]
fn whatsapp_summary_batch_preserves_observed_first_order_and_skips_empty_ids() {
    let summary = |id| json!({"id":id,"title":id,"username":null,"kind":"dm","unread_count":0});
    assert_eq!(
        call(
            "whatsapp.project_summaries",
            json!({"chat_ids":["second-fixture","","first-fixture","second-fixture"]})
        ),
        json!({"version":1,"request_id":"fixture","ok":true,"result":[summary("second-fixture"),summary("first-fixture")]})
    );
    assert_eq!(
        call("whatsapp.project_summaries", json!({"chat_ids":[""]}))["result"],
        json!([])
    );
    for input in [
        json!({"chat_ids":[1]}),
        json!({"chat_ids":[null]}),
        json!({"chat_ids":[], "extra":true}),
    ] {
        assert_eq!(
            call("whatsapp.project_summaries", input)["error"]["code"],
            "invalid_request"
        );
    }
}

#[test]
fn telegram_dialog_and_message_preserve_existing_sdk_dto() {
    assert_eq!(
        call(
            "telegram.project_dialog",
            json!({
                "id":-100123,"dialog_title":"","entity_title":"Fixture","first_name":null,
                "username":null,"broadcast":false,"megagroup":true,"group":false,"unread_count":2
            })
        ),
        json!({"version":1,"request_id":"fixture","ok":true,"result":{
            "id":-100123,"title":"Fixture","username":null,"kind":"group","unread_count":2
        }})
    );
    let mut input = json!({
        "chat_id":-100123,"id":8,"message":"","text":"fixture","sender_id":12,
        "document_mime":null,"file_mime":"","has_photo":true,"filename":"fixture.jpg",
        "caption":null,"prepared_button_labels":[["label"]],"out":false,"reply_to_msg_id":null
    });
    assert_eq!(
        call("telegram.project_message", input.clone()),
        json!({"version":1,
        "request_id":"fixture","ok":true,"result":{
            "chat_id":-100123,"id":8,"text":"fixture","sender_id":12,"date":null,
            "media_type":"image/jpeg","filename":"fixture.jpg","caption":null,
            "buttons":[["label"]],"out":false,"reply_to_msg_id":null,
            "provider_message_id":null,"provider_reply_to_message_id":null
        }})
    );
    // The existing datetime is retained by the caller, not reconstructed.
    input["date"] = json!("unexpected");
    assert_eq!(
        call("telegram.project_message", input)["error"]["code"],
        "invalid_request"
    );
}

#[test]
fn malformed_inputs_are_not_accepted_as_successful_sdk_projection() {
    for operation in [
        "whatsapp.project_message",
        "whatsapp.project_summary",
        "whatsapp.project_summaries",
        "telegram.project_dialog",
        "telegram.project_message",
    ] {
        assert_eq!(
            call(operation, json!({})),
            json!({
                "version":1,"request_id":"fixture","ok":false,
                "error":{"code":"invalid_request"}
            })
        );
    }
}
