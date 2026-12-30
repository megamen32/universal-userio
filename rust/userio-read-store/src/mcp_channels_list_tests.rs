use super::*;
use rusqlite::Connection;

fn fixture() -> ReadStore {
    let connection = Connection::open_in_memory().unwrap();
    connection
        .execute_batch(include_str!("../tests/fixtures/mcp_channels_list.sql"))
        .unwrap();
    ReadStore { connection }
}

fn selection(v: &Value) -> ListSelection {
    let strings = |v: &Value| {
        v.as_array()
            .unwrap()
            .iter()
            .map(|x| x.as_str().unwrap().to_owned())
            .collect()
    };
    ListSelection {
        source: v["source"].as_str().map(str::to_owned),
        limit: v["limit"].as_i64().unwrap(),
        ignored: strings(&v["ignored"]),
        allowed: v["allowed"].as_array().map(|_| strings(&v["allowed"])),
    }
}

#[test]
fn actual_legacy_primary_surface_exact_plain_list_body() {
    let store = fixture();
    let owner = AdmittedOwner::from_admission("a").unwrap();
    let cases: Value =
        serde_json::from_str(include_str!("../tests/fixtures/mcp_channels_list.json")).unwrap();
    for case in cases.as_array().unwrap() {
        let args = &case["legacy"]["normalized"];
        if let Some(observed) = case.get("selection") {
            let selected = selection(observed);
            let fact = VerifiedPrimaryMcpList {
                store: &store,
                owner: &owner,
                arguments: args,
                read: ReadCapabilityFact::Enabled,
                selection: &selected,
            };
            let body = store
                .project_private_mcp_channels_list(TOOL, args, Some(&fact))
                .unwrap();
            assert_eq!(body, case["legacy"]["body"], "{:?}", case["arguments"]);
            assert!(body.get("offset").is_none() && body.get("next_offset").is_none());
        } else if args.is_object() {
            if args.get("account_ref").is_some() {
                assert_eq!(prepare_plain_list(args), Err(McpListError::Unsupported));
            } else if args.get("ignored_chats").is_some() {
                assert_eq!(
                    prepare_plain_list(args),
                    Err(McpListError::Invalid(
                        "ignored_chats must contain non-empty chat ids"
                    ))
                );
            } else if args.get("conversation_ids").is_some() {
                assert_eq!(
                    prepare_plain_list(args),
                    Err(McpListError::Invalid("conversation_ids must be an array"))
                );
            } else {
                panic!("unexpected normalized case");
            }
        }
        // Null normalized args means actual transport rejected the request
        // before any dispatch; there is no verified context to consume.
        assert_eq!(
            store.project_private_mcp_channels_list(TOOL, args, None),
            Err(McpListError::Unavailable)
        );
    }
}

#[test]
fn exact_store_request_and_independent_selection_required_before_rows() {
    let store = fixture();
    let other = fixture();
    let owner = AdmittedOwner::from_admission("a").unwrap();
    let args = json!({"channel":"telegram","limit":1,"ignored_chats":["t-new"]});
    let selected = ListSelection {
        source: Some("telegram".to_owned()),
        limit: 1,
        ignored: BTreeSet::from(["t-new".to_owned()]),
        allowed: None,
    };
    let mut fact = VerifiedPrimaryMcpList {
        store: &store,
        owner: &owner,
        arguments: &args,
        read: ReadCapabilityFact::Enabled,
        selection: &selected,
    };
    assert_eq!(
        store.project_private_mcp_channels_list(TOOL, &args, Some(&fact)),
        Ok(json!({"ok":true,"chats":[]}))
    );
    assert_eq!(
        store.project_private_mcp_channels_list(TOOL, &args.clone(), Some(&fact)),
        Err(McpListError::Unavailable)
    );
    assert_eq!(
        other.project_private_mcp_channels_list(TOOL, &args, Some(&fact)),
        Err(McpListError::Unavailable)
    );
    let mismatched = ListSelection {
        source: Some("telegram".to_owned()),
        limit: 1,
        ignored: BTreeSet::new(),
        allowed: None,
    };
    fact.selection = &mismatched;
    assert_eq!(
        store.project_private_mcp_channels_list(TOOL, &args, Some(&fact)),
        Err(McpListError::Unavailable)
    );
    let blank = ReadStore {
        connection: Connection::open_in_memory().unwrap(),
    };
    fact.store = &blank;
    fact.read = ReadCapabilityFact::Disabled;
    assert_eq!(
        blank.project_private_mcp_channels_list(TOOL, &args, Some(&fact)),
        Err(McpListError::Refused("read_capability_disabled"))
    );
    fact.read = ReadCapabilityFact::Unverified;
    assert_eq!(
        blank.project_private_mcp_channels_list(TOOL, &args, Some(&fact)),
        Err(McpListError::Unavailable)
    );
}

#[test]
fn unsupported_adapter_and_search_routes_never_read_stored_fallback() {
    let blank = ReadStore {
        connection: Connection::open_in_memory().unwrap(),
    };
    let owner = AdmittedOwner::from_admission("a").unwrap();
    let selected = ListSelection {
        source: None,
        limit: 100,
        ignored: BTreeSet::new(),
        allowed: None,
    };
    for args in [
        json!({"channel":"sms"}),
        json!({"channel":"chatgpt"}),
        json!({"channel":"max"}),
        json!({"search":"alpha beta"}),
        json!({"account_ref":"telegram:10"}),
        json!({"user_id":"claimed"}),
    ] {
        let fact = VerifiedPrimaryMcpList {
            store: &blank,
            owner: &owner,
            arguments: &args,
            read: ReadCapabilityFact::Enabled,
            selection: &selected,
        };
        assert_eq!(
            blank.project_private_mcp_channels_list(TOOL, &args, Some(&fact)),
            Err(McpListError::Unsupported)
        );
    }
}

#[test]
fn writable_fixture_without_query_only_cannot_project_even_exact_fact() {
    let store = fixture();
    let owner = AdmittedOwner::from_admission("a").unwrap();
    let args = json!({"channel":"telegram","limit":1});
    let selected = ListSelection {
        source: Some("telegram".to_owned()),
        limit: 1,
        ignored: BTreeSet::new(),
        allowed: None,
    };
    let fact = VerifiedPrimaryMcpList {
        store: &store,
        owner: &owner,
        arguments: &args,
        read: ReadCapabilityFact::Enabled,
        selection: &selected,
    };
    assert!(store
        .project_private_mcp_channels_list(TOOL, &args, Some(&fact))
        .is_ok());
    store
        .connection
        .execute_batch("PRAGMA query_only=OFF;")
        .unwrap();
    assert!(!store.connection.is_readonly("main").unwrap());
    assert_eq!(
        store.project_private_mcp_channels_list(TOOL, &args, Some(&fact)),
        Err(McpListError::Unavailable)
    );
}
