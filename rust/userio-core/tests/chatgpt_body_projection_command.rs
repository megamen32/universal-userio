use serde_json::{json, Value};
use userio_core::command::execute_pure;

fn call(input: Value) -> Value {
    execute_pure(&json!({"version":1,"request_id":"fixture",
        "operation":"chatgpt.project_body","input":input}))
}

#[test]
fn legacy_display_spacing_placeholders_and_unicode_bound() {
    assert_eq!(
        call(json!({"parts":[{"text":" \u{001c}Alpha"},{"content_type":"image"},{"text":"tail\u{0085}"}]})),
        json!({"version":1,"request_id":"fixture","ok":true,"result":"Alpha [image] tail"})
    );
    assert_eq!(call(json!({"parts":[{"content_type":"None"},{"content_type":"False"}]}))["result"],json!("[None] [False]"));
    assert_eq!(call(json!({"parts":[{"text":" \u{001d}\u{0085} "}]}))["result"],json!(""));
    assert_eq!(call(json!({"parts":[]}))["result"],json!(""));
    let long = "😀".repeat(8_001);
    assert_eq!(call(json!({"parts":[{"text":long}]}))["result"],json!("😀".repeat(8_000)));
}

#[test]
fn invalid_part_shapes_are_not_successful_empty_bodies() {
    for input in [
        json!({}), json!({"parts":"text"}),
        json!({"parts":[{"text":null}]}), json!({"parts":[{"content_type":false}]}),
        json!({"parts":[{"text":"x","content_type":"y"}]}), json!({"parts":[{}]}),
        json!({"parts":[],"other":true}),
    ] {
        assert_eq!(call(input),json!({"version":1,"request_id":"fixture","ok":false,
                                    "error":{"code":"invalid_request"}}));
    }
}
