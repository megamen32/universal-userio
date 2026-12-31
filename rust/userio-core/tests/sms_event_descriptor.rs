use serde_json::json;
use userio_core::{
    primary_mcp_arguments::{normalize_tool_call, reviewed_read_tool_descriptor},
    StoredRestrictionScope,
};

#[test]
fn actual_sms_event_schema_keeps_only_exact_read_names() {
    let request = json!({"jsonrpc":"2.0","id":9,"method":"tools/call","params":{
        "name":"userio.messenger.events","arguments":{
            "account_ref":"sms:fixture","after":"1","limit":2,"user_id":"fictional-other"
        }
    }});
    let (args, ignored) =
        normalize_tool_call(&request, StoredRestrictionScope::PersonalFull).unwrap();
    assert_eq!(
        args,
        json!({"account_ref":"sms:fixture","after":1,"limit":2})
    );
    assert_eq!(ignored, vec!["user_id"]);
    let descriptor = reviewed_read_tool_descriptor("userio.messenger.events").unwrap();
    assert_eq!(descriptor["annotations"]["readOnlyHint"], true);
    assert_eq!(descriptor["inputSchema"]["additionalProperties"], false);
    assert_eq!(
        descriptor["inputSchema"]["required"],
        json!(["account_ref"])
    );
}
