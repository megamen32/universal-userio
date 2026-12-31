use serde_json::{json, Value};
use userio_core::command::execute_pure;

fn call(input: Value) -> Value {
    execute_pure(&json!({"version":1,"request_id":"fixture",
        "operation":"adapter.email.list_chats","input":input}))
}

#[test]
fn first_nonempty_sender_order_and_sdk_fields() {
    assert_eq!(call(json!({"senders":["first","","second","first","  "]})),
        json!({"version":1,"request_id":"fixture","ok":true,"result":[
            {"id":"first","title":"first","username":null,"kind":"dm","unread_count":0},
            {"id":"second","title":"second","username":null,"kind":"dm","unread_count":0},
            {"id":"  ","title":"  ","username":null,"kind":"dm","unread_count":0}
        ]}));
    assert_eq!(call(json!({"senders":[]}))["result"],json!([]));
}

#[test]
fn invalid_summary_request_is_not_an_empty_success() {
    for input in [json!({"senders":[1]}),json!({"senders":[null]}),
                  json!({"senders":"first"}),json!({"senders":[],"extra":false})] {
        assert_eq!(call(input),json!({"version":1,"request_id":"fixture","ok":false,
                                    "error":{"code":"invalid_request"}}));
    }
}
