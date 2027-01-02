use serde_json::{json, Value};
use userio_core::{
    primary_mcp_arguments::{normalize_tool_call, ArgumentError},
    StoredRestrictionScope as Scope,
};

fn call(name: &str, args: Value, scope: Scope) -> Result<(Value, Vec<String>), ArgumentError> {
    normalize_tool_call(
        &json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":name,"arguments":args}}),
        scope,
    )
}

#[test]
fn actual_workspace_catalog_lossless_defaults_required_and_unknown() {
    assert_eq!(
        call(
            "userio.workspace.policy.chats.list",
            json!({"limit":" +12 ","offset":3.0,"action":"ignore","z":1,"a":2}),
            Scope::PersonalReadOnly
        ),
        Ok((
            json!({"limit":12,"offset":3,"action":"ignore"}),
            vec!["a".into(), "z".into()]
        ))
    );
    assert_eq!(
        call(
            "userio.workspace.policy.get",
            json!({}),
            Scope::PersonalFull
        ),
        Ok((json!({}), vec![]))
    );
    assert_eq!(
        call(
            "userio.workspace.policy.evaluate",
            json!({}),
            Scope::PersonalFull
        ),
        Err(ArgumentError::Required("conversation_id".into()))
    );
    assert_eq!(
        call(
            "userio.workspace.claim_log",
            json!({"event_seq":"14"}),
            Scope::PersonalFull
        ),
        Ok((json!({"event_seq":14}), vec![]))
    );
    assert_eq!(
        call(
            "userio.workspace.exclusions.list",
            json!({}),
            Scope::PersonalFull
        ),
        Ok((json!({}), vec![]))
    );
    assert_eq!(
        call(
            "userio.workspace.triage.get",
            json!({}),
            Scope::PersonalReadOnly
        ),
        Ok((json!({}), vec![]))
    );
}

#[test]
fn wrong_values_methods_and_restricted_scope_are_refused() {
    assert_eq!(
        call(
            "userio.workspace.policy.chats.list",
            json!({"limit":true}),
            Scope::PersonalFull
        ),
        Err(ArgumentError::Type("limit".into()))
    );
    assert_eq!(
        call(
            "userio.workspace.policy.chats.list",
            json!({"action":"write"}),
            Scope::PersonalFull
        ),
        Err(ArgumentError::Enum("action".into()))
    );
    assert_eq!(
        call(
            "userio.workspace.policy.get",
            json!([]),
            Scope::PersonalFull
        ),
        Err(ArgumentError::Arguments)
    );
    assert_eq!(
        call(
            "userio.workspace.policy.get",
            json!({}),
            Scope::MeetingRecorder
        ),
        Err(ArgumentError::Restricted("meeting_recording_scope_only"))
    );
    assert_eq!(
        call(
            "userio.workspace.policy.get",
            json!({}),
            Scope::ScopedMessenger
        ),
        Err(ArgumentError::Restricted("messenger_scope_only"))
    );
    assert_eq!(
        call(
            "userio.workspace.triage.set",
            json!({}),
            Scope::PersonalFull
        ),
        Err(ArgumentError::UnsupportedTool)
    );
    assert_eq!(
        normalize_tool_call(
            &json!({"jsonrpc":"2.0","id":1,"method":"tools/list","params":{}}),
            Scope::PersonalFull
        ),
        Err(ArgumentError::Envelope)
    );
}

#[test]
fn preexisting_channel_normalization_and_array_types() {
    assert_eq!(
        call(
            "userio.channels.list",
            json!({"channel":"Те-ле-грам","ignored_chats":"fictional","limit":null}),
            Scope::PersonalFull
        ),
        Ok((
            json!({"channel":"telegram","ignored_chats":["fictional"],"limit":null}),
            vec![]
        ))
    );
    assert_eq!(
        call(
            "userio.channels.list",
            json!({"ignored_chats":[1]}),
            Scope::PersonalFull
        ),
        Err(ArgumentError::Type("ignored_chats".into()))
    );
    assert_eq!(
        normalize_tool_call(
            &json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"userio.workspace.policy.get"}}),
            Scope::PersonalFull
        ),
        Ok((json!({}), vec![]))
    );
}
