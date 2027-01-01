//! Synthetic direct boundary tests. No listener or principal construction
//! outside these fixtures. Expected HTTP bodies come from actual Python
//! search_messages + evaluate_workspace_chat in the source reference test.
use super::*;
use crate::search_coverage_projection::CoverageAge;
use rusqlite::{params, Connection};

fn fixture(with_policy: bool) -> ReadStore {
    let connection = Connection::open_in_memory().unwrap();
    connection
        .execute_batch(include_str!(
            "../tests/fixtures/search_exact_composition.sql"
        ))
        .unwrap();
    if with_policy {
        connection
            .execute_batch(include_str!(
                "../tests/fixtures/search_private_http_envelope.sql"
            ))
            .unwrap();
    }
    connection.execute_batch("PRAGMA query_only=ON").unwrap();
    ReadStore { connection }
}

fn blank() -> ReadStore {
    ReadStore {
        connection: Connection::open_in_memory().unwrap(),
    }
}

fn counts<'a>(store: &ReadStore, owner: &'a AdmittedOwner<'a>) -> TextCoverageFacts<'a> {
    let messages: i64 = store
        .connection
        .query_row(
            "SELECT COUNT(*) FROM messages WHERE user_id=?1 AND deleted_at IS NULL
             AND length(trim(coalesce(body,'')))>0",
            params![owner.user_id()],
            |row| row.get(0),
        )
        .unwrap();
    let conversations: i64 = store
        .connection
        .query_row(
            "SELECT COUNT(*) FROM conversations WHERE user_id=?1",
            params![owner.user_id()],
            |row| row.get(0),
        )
        .unwrap();
    TextCoverageFacts {
        owner: owner.user_id(),
        fingerprint: None,
        messages: messages.try_into().unwrap(),
        conversations: conversations.try_into().unwrap(),
        age: CoverageAge::Fresh,
    }
}

fn query_fact<'a, 'r>(
    owner: &'a AdmittedOwner<'a>,
    query: &'r [(&'r str, &'r str)],
) -> VerifiedSearchQuery<'a, 'r> {
    VerifiedSearchQuery {
        owner,
        read: true,
        decoded_query: query,
    }
}

fn facts<'s, 'a, 'r, 'c>(
    store: &'s ReadStore,
    owner: &'a AdmittedOwner<'a>,
    query: &'r [(&'r str, &'r str)],
    text: &'c TextCoverageFacts<'c>,
) -> VerifiedSearchResponseFacts<'s, 'a, 'r, 'c> {
    VerifiedSearchResponseFacts {
        store,
        owner,
        decoded_query: query,
        download: SearchDownloadCapability::Disabled,
        configuration: CoverageConfiguration::NotConfigured,
        text: Some(text),
        semantic: None,
        scoped: None,
    }
}

fn refused(reply: PrivateExactSearchHttpReply, status: u16, error: &str) {
    match reply {
        PrivateExactSearchHttpReply::Refused { status: s, body } => {
            assert_eq!(s, status);
            assert_eq!(body, json!({"error":error}));
        }
        PrivateExactSearchHttpReply::Envelope { .. } => panic!("unexpected completed envelope"),
    }
}

#[test]
fn actual_legacy_http_envelope_reference() {
    let cases: Value = serde_json::from_str(include_str!(
        "../tests/fixtures/search_private_http_envelope.json"
    ))
    .unwrap();
    for case in cases.as_array().unwrap() {
        let store = fixture(true);
        let owner = AdmittedOwner::from_admission(case["owner"].as_str().unwrap()).unwrap();
        // Confirm facts from this synthetic store independently of its hits.
        let download: String = store
            .connection
            .query_row(
                "SELECT value FROM user_preferences WHERE user_id=?1 AND key='capability:download'",
                params![owner.user_id()],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(download, "0");
        let configured: i64 = store
            .connection
            .query_row(
                "SELECT COUNT(*) FROM user_search_settings WHERE user_id=?1",
                params![owner.user_id()],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(configured, 0);
        let text = counts(&store, &owner);
        let limit = case["limit"].as_i64().unwrap().to_string();
        let offset = case["offset"].as_i64().unwrap().to_string();
        let ids = case["conversation_ids"].as_array().map(|ids| {
            ids.iter()
                .map(|id| id.as_str().unwrap())
                .collect::<Vec<_>>()
                .join(",")
        });
        let mut query = vec![
            ("q", case["query"].as_str().unwrap()),
            ("scope", "message"),
            ("mode", "text"),
            ("match_type", "exact"),
            ("limit", limit.as_str()),
            ("offset", offset.as_str()),
        ];
        if let Some(source) = case["source"].as_str() {
            query.push(("source", source));
        }
        if let Some(account) = case["account_ref"].as_str() {
            query.push(("account_ref", account));
        }
        if let Some(ids) = ids.as_deref() {
            query.push(("conversation_ids", ids));
        }
        query.push(("user_id", "fictional-untrusted-owner"));
        match handle_verified_exact_search_http(
            &store,
            query_fact(&owner, &query),
            &query,
            Some(facts(&store, &owner, &query, &text)),
        ) {
            PrivateExactSearchHttpReply::Envelope { body } => {
                assert_eq!(body, case["expected"], "{}", case["name"]);
                assert!(body.get("ok").is_none());
                assert!(body.get("next_offset").is_none());
            }
            PrivateExactSearchHttpReply::Refused { status, body } => {
                panic!("unexpected {status}: {body}, {}", case["name"]);
            }
        }
    }
}

#[test]
fn missing_or_foreign_facts_refuse_before_search_sql() {
    let store = blank(); // no search/policy tables: any premature SQL fails
    let other_store = blank();
    let owner = AdmittedOwner::from_admission("fixture-owner").unwrap();
    let other_owner = AdmittedOwner::from_admission("other-owner").unwrap();
    let same_id_other_fact = AdmittedOwner::from_admission("fixture-owner").unwrap();
    let q = [
        ("q", "alpha"),
        ("scope", "message"),
        ("mode", "text"),
        ("match_type", "exact"),
    ];
    let changed = [
        ("scope", "message"),
        ("q", "alpha"),
        ("mode", "text"),
        ("match_type", "exact"),
    ];
    let text = TextCoverageFacts {
        owner: owner.user_id(),
        fingerprint: None,
        messages: 0,
        conversations: 0,
        age: CoverageAge::Fresh,
    };
    refused(
        handle_verified_exact_search_http(&store, query_fact(&owner, &q), &changed, None),
        403,
        "forbidden",
    );
    refused(
        handle_verified_exact_search_http(
            &store,
            VerifiedSearchQuery {
                owner: &owner,
                read: false,
                decoded_query: &q,
            },
            &q,
            None,
        ),
        403,
        "read_capability_disabled",
    );
    refused(
        handle_verified_exact_search_http(&store, query_fact(&owner, &q), &q, None),
        503,
        "search unavailable",
    );
    for download in [
        SearchDownloadCapability::Enabled,
        SearchDownloadCapability::Unverified,
    ] {
        let mut value = facts(&store, &owner, &q, &text);
        value.download = download;
        refused(
            handle_verified_exact_search_http(&store, query_fact(&owner, &q), &q, Some(value)),
            503,
            "attachment search unavailable",
        );
    }
    for value in [
        facts(&other_store, &owner, &q, &text),
        facts(&store, &other_owner, &q, &text),
        facts(&store, &same_id_other_fact, &q, &text),
        facts(&store, &owner, &changed, &text),
    ] {
        refused(
            handle_verified_exact_search_http(&store, query_fact(&owner, &q), &q, Some(value)),
            503,
            "search unavailable",
        );
    }
    let mut missing = facts(&store, &owner, &q, &text);
    missing.text = None;
    refused(
        handle_verified_exact_search_http(&store, query_fact(&owner, &q), &q, Some(missing)),
        503,
        "search unavailable",
    );
    let mut unknown_config = facts(&store, &owner, &q, &text);
    unknown_config.configuration = CoverageConfiguration::Unverified;
    refused(
        handle_verified_exact_search_http(&store, query_fact(&owner, &q), &q, Some(unknown_config)),
        503,
        "search unavailable",
    );
}

#[test]
fn ordinary_valid_but_unsupported_search_modes_remain_explicit() {
    let store = blank();
    let owner = AdmittedOwner::from_admission("fixture-owner").unwrap();
    let text = TextCoverageFacts {
        owner: owner.user_id(),
        fingerprint: None,
        messages: 0,
        conversations: 0,
        age: CoverageAge::Fresh,
    };
    for (q_value, mode, match_type) in [
        ("alpha", "text", "all"),
        ("alpha", "text", "fuzzy"),
        ("alpha", "hybrid", "exact"),
        ("alpha", "semantic", "exact"),
        ("ab", "text", "exact"),
    ] {
        let q = [
            ("q", q_value),
            ("scope", "message"),
            ("mode", mode),
            ("match_type", match_type),
        ];
        refused(
            handle_verified_exact_search_http(
                &store,
                query_fact(&owner, &q),
                &q,
                Some(facts(&store, &owner, &q, &text)),
            ),
            503,
            "search scope or mode unavailable",
        );
    }
}

#[test]
fn missing_workspace_policy_never_returns_a_partial_hit_page() {
    let store = fixture(false);
    let owner = AdmittedOwner::from_admission("fixture-owner").unwrap();
    let text = counts(&store, &owner);
    let q = [
        ("q", "alpha beta"),
        ("scope", "message"),
        ("mode", "text"),
        ("match_type", "exact"),
    ];
    refused(
        handle_verified_exact_search_http(
            &store,
            query_fact(&owner, &q),
            &q,
            Some(facts(&store, &owner, &q, &text)),
        ),
        503,
        "search unavailable",
    );
}

#[test]
fn composing_http_metadata_never_reintroduces_a_stale_index_hit() {
    let store = fixture(true);
    let owner = AdmittedOwner::from_admission("fixture-owner").unwrap();
    let text = counts(&store, &owner);
    let q = [
        ("q", "alpha"),
        ("source", "telegram"),
        ("scope", "message"),
        ("mode", "text"),
        ("match_type", "exact"),
    ];
    match handle_verified_exact_search_http(
        &store,
        query_fact(&owner, &q),
        &q,
        Some(facts(&store, &owner, &q, &text)),
    ) {
        PrivateExactSearchHttpReply::Envelope { body } => {
            let ids: Vec<_> = body["results"]
                .as_array()
                .unwrap()
                .iter()
                .map(|hit| hit["message_id"].as_str().unwrap())
                .collect();
            assert!(ids.contains(&"telegram:a|42:1"));
            assert!(!ids.contains(&"telegram:a|42:stale"));
        }
        PrivateExactSearchHttpReply::Refused { .. } => panic!("expected conservative text page"),
    }
}
