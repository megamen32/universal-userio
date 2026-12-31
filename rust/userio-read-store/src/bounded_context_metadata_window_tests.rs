use super::*;

fn fixture() -> ReadStore {
    let connection = Connection::open_in_memory().unwrap();
    connection
        .execute_batch(include_str!(
            "../tests/fixtures/bounded_context_metadata_window.sql"
        ))
        .unwrap();
    ReadStore { connection }
}
fn selection() -> BoundedContextSelection<'static> {
    BoundedContextSelection {
        conversation_id: "canonical",
        current_message_id: "",
        current_message_source: "",
        current_message_rowid: None,
        before_message_id: "",
        message_limit: None,
        token_limit: None,
    }
}
fn limits(owner: &str) -> Option<ObservedContextLimits<'_>> {
    Some(ObservedContextLimits {
        owner,
        message_count: 3,
        max_message_count: 10,
        token_budget: 100,
        max_token_budget: 1000,
    })
}
fn ids(store: &ReadStore, owner: &str, q: BoundedContextSelection<'_>) -> Vec<i64> {
    let admitted = AdmittedOwner::from_admission(owner).unwrap();
    store
        .bounded_context_metadata_window(&admitted, q, limits(owner))
        .unwrap()
        .into_iter()
        .map(|r| r.rowid)
        .collect()
}
#[test]
fn latest_default_limit_reverse_nondeleted_and_one_alias_hop() {
    let store = fixture();
    assert_eq!(ids(&store, "fictional-a", selection()), vec![4, 5, 7]);
    assert_eq!(
        ids(
            &store,
            "fictional-a",
            BoundedContextSelection {
                conversation_id: "old",
                ..selection()
            }
        ),
        vec![4, 5, 7]
    );
    assert_eq!(
        ids(
            &store,
            "fictional-a",
            BoundedContextSelection {
                conversation_id: "chain",
                ..selection()
            }
        ),
        vec![8, 9]
    );
    assert_eq!(ids(&store, "fictional-b", selection()), vec![10]);
}
#[test]
fn source_scoped_anchor_ambiguity_before_override_and_explicit_rowid() {
    let store = fixture();
    assert!(ids(
        &store,
        "fictional-a",
        BoundedContextSelection {
            current_message_id: "ambiguous",
            ..selection()
        }
    )
    .is_empty());
    assert_eq!(
        ids(
            &store,
            "fictional-a",
            BoundedContextSelection {
                current_message_id: "ambiguous",
                current_message_source: "other",
                ..selection()
            }
        ),
        vec![1, 2, 4]
    );
    assert_eq!(
        ids(
            &store,
            "fictional-a",
            BoundedContextSelection {
                current_message_id: "missing",
                before_message_id: "anchor",
                ..selection()
            }
        ),
        vec![1, 2]
    );
    assert_eq!(
        ids(
            &store,
            "fictional-a",
            BoundedContextSelection {
                current_message_id: "missing",
                before_message_id: "anchor",
                current_message_rowid: Some(5),
                ..selection()
            }
        ),
        vec![1, 2, 4]
    );
    assert_eq!(
        ids(
            &store,
            "fictional-a",
            BoundedContextSelection {
                current_message_id: "rowid: +٣ ",
                ..selection()
            }
        ),
        vec![1, 2]
    );
}
#[test]
fn zero_before_conversation_check_limit_errors_and_missing_distinct() {
    let store = fixture();
    let owner = AdmittedOwner::from_admission("fictional-a").unwrap();
    let missing = BoundedContextSelection {
        conversation_id: "missing",
        ..selection()
    };
    assert!(matches!(
        store.bounded_context_metadata_window(&owner, missing, limits("fictional-a")),
        Err(ContextWindowError::MissingConversation)
    ));
    assert!(store
        .bounded_context_metadata_window(
            &owner,
            BoundedContextSelection {
                message_limit: Some(0),
                ..missing
            },
            limits("fictional-a")
        )
        .unwrap()
        .is_empty());
    assert!(store
        .bounded_context_metadata_window(
            &owner,
            BoundedContextSelection {
                token_limit: Some(0),
                ..missing
            },
            limits("fictional-a")
        )
        .unwrap()
        .is_empty());
    assert!(matches!(
        store.bounded_context_metadata_window(
            &owner,
            BoundedContextSelection {
                message_limit: Some(11),
                ..selection()
            },
            limits("fictional-a")
        ),
        Err(ContextWindowError::InvalidMessageLimit)
    ));
    assert!(matches!(
        store.bounded_context_metadata_window(
            &owner,
            BoundedContextSelection {
                token_limit: Some(1001),
                ..selection()
            },
            limits("fictional-a")
        ),
        Err(ContextWindowError::InvalidTokenLimit)
    ));
    assert!(matches!(
        store.bounded_context_metadata_window(&owner, selection(), limits("foreign")),
        Err(ContextWindowError::IncoherentLimits)
    ));
    assert!(matches!(
        store.bounded_context_metadata_window(&owner, selection(), None),
        Err(ContextWindowError::MissingLimits)
    ));
}
