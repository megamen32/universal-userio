use super::*;
use rusqlite::Connection;

fn fixture() -> ReadStore {
    let connection = Connection::open_in_memory().unwrap();
    connection
        .execute_batch(include_str!("../tests/fixtures/mcp_channels_list.sql"))
        .unwrap();
    connection
        .execute_batch(include_str!("../tests/fixtures/mcp_inbox_list.sql"))
        .unwrap();
    ReadStore { connection }
}

fn selection(v: &Value) -> InboxSelection {
    InboxSelection {
        source: v["source"].as_str().map(str::to_owned),
        limit: v["limit"].as_i64().unwrap(),
        ignored: v["ignored"]
            .as_array()
            .unwrap()
            .iter()
            .map(|x| x.as_str().unwrap().to_owned())
            .collect(),
    }
}

#[test]
fn actual_legacy_inbox_complete_and_pending_pages() {
    let store = fixture();
    let owner = AdmittedOwner::from_admission("a").unwrap();
    let cases: Value =
        serde_json::from_str(include_str!("../tests/fixtures/mcp_inbox_list.json")).unwrap();
    for case in cases.as_array().unwrap() {
        let args = &case["legacy"]["normalized"];
        if let Some(obs) = case.get("selection") {
            let selected = selection(obs);
            let fact = VerifiedPrimaryInbox {
                store: &store,
                owner: &owner,
                arguments: args,
                read: ReadCapabilityFact::Enabled,
                selection: &selected,
            };
            let result = store
                .project_private_mcp_inbox(TOOL, args, Some(&fact))
                .unwrap();
            let pending: Vec<_> = case["legacy"]["body"]["messages"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|m| {
                    m["conversation_id"] == "old-phone" || m.get("task_reply_association").is_some()
                })
                .collect();
            match result {
                PrivateInboxPage::Complete(body) => {
                    assert!(pending.is_empty());
                    assert_eq!(body, case["legacy"]["body"]);
                }
                PrivateInboxPage::PendingAssociation(issues) => {
                    assert!(!pending.is_empty());
                    assert_eq!(issues.len(), pending.len());
                    for (issue, expected) in issues.iter().zip(pending) {
                        assert_eq!(json!(issue.message_id), expected["message_id"]);
                        assert_eq!(json!(issue.conversation_id), expected["conversation_id"]);
                        assert_eq!(
                            issue.reason,
                            if expected["conversation_id"] == "old-phone" {
                                AssociationUnavailable::AliasOrInvalidIdentity
                            } else if expected["task_reply_association"]["reason"]
                                == "canonical_message_ambiguous"
                            {
                                AssociationUnavailable::AmbiguousOrNoncanonical
                            } else {
                                AssociationUnavailable::ExactReplyNeedsResolver
                            }
                        );
                    }
                }
            }
        } else if args.is_object() {
            if args.get("limit").is_some() {
                assert_eq!(prepare_inbox(args), Err(InboxError::Unsupported));
            } else {
                assert_eq!(
                    prepare_inbox(args),
                    Err(InboxError::Invalid(
                        "ignored_chats must contain non-empty chat ids"
                    ))
                );
            }
        }
    }
}

#[test]
fn receipt_scope_and_read_decision_precede_sql() {
    let store = fixture();
    let other = fixture();
    let owner = AdmittedOwner::from_admission("a").unwrap();
    let args = json!({"channel":"telegram","limit":1,"ignored_chats":["t-new"]});
    let observed = InboxSelection {
        source: Some("telegram".to_owned()),
        limit: 1,
        ignored: BTreeSet::from(["t-new".to_owned()]),
    };
    let mut fact = VerifiedPrimaryInbox {
        store: &store,
        owner: &owner,
        arguments: &args,
        read: ReadCapabilityFact::Enabled,
        selection: &observed,
    };
    assert_eq!(
        store.project_private_mcp_inbox(TOOL, &args, Some(&fact)),
        Ok(PrivateInboxPage::Complete(json!({"ok":true,"messages":[]})))
    );
    assert_eq!(
        store.project_private_mcp_inbox(TOOL, &args, None),
        Err(InboxError::Unavailable)
    );
    assert_eq!(
        other.project_private_mcp_inbox(TOOL, &args, Some(&fact)),
        Err(InboxError::Unavailable)
    );
    assert_eq!(
        store.project_private_mcp_inbox(TOOL, &args.clone(), Some(&fact)),
        Err(InboxError::Unavailable)
    );
    let mismatched = InboxSelection {
        source: Some("telegram".to_owned()),
        limit: 1,
        ignored: BTreeSet::new(),
    };
    fact.selection = &mismatched;
    assert_eq!(
        store.project_private_mcp_inbox(TOOL, &args, Some(&fact)),
        Err(InboxError::Unavailable)
    );
    let blank = ReadStore {
        connection: Connection::open_in_memory().unwrap(),
    };
    fact.store = &blank;
    fact.read = ReadCapabilityFact::Disabled;
    assert_eq!(
        blank.project_private_mcp_inbox(TOOL, &args, Some(&fact)),
        Err(InboxError::Refused("read_capability_disabled"))
    );
    fact.read = ReadCapabilityFact::Unverified;
    assert_eq!(
        blank.project_private_mcp_inbox(TOOL, &args, Some(&fact)),
        Err(InboxError::Unavailable)
    );
}

#[test]
fn writable_fixture_without_query_only_cannot_project_even_exact_fact() {
    let store = fixture();
    let owner = AdmittedOwner::from_admission("a").unwrap();
    let args = json!({"channel":"telegram","limit":1});
    let observed = InboxSelection {
        source: Some("telegram".to_owned()),
        limit: 1,
        ignored: BTreeSet::new(),
    };
    let fact = VerifiedPrimaryInbox {
        store: &store,
        owner: &owner,
        arguments: &args,
        read: ReadCapabilityFact::Enabled,
        selection: &observed,
    };
    assert!(matches!(
        store.project_private_mcp_inbox(TOOL, &args, Some(&fact)),
        Ok(PrivateInboxPage::PendingAssociation(_))
    ));
    store
        .connection
        .execute_batch("PRAGMA query_only=OFF;")
        .unwrap();
    assert!(!store.connection.is_readonly("main").unwrap());
    assert_eq!(
        store.project_private_mcp_inbox(TOOL, &args, Some(&fact)),
        Err(InboxError::Unavailable)
    );
}
