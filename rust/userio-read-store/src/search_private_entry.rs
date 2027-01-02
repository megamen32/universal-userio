//! Private exact text search entry. Requires the existing immutable direct
//! owner/query admission fact, never principal construction or request user ID.
//! An exact hit page is NOT a complete /v1/search success: actual coverage and
//! per-hit workspace policy effects are still mandatory before public output.
use crate::{
    search_coverage_projection::{
        project_search_coverage, CoverageConfiguration, SemanticCoverageFacts, TextCoverageFacts,
    },
    search_exact_composition::ExactSearchError,
    search_exact_page::ExactTextScope,
    search_request_params::{
        prepare_text_message_search, PreparedTextMessageSearch, SearchMatchType,
        SearchRequestError, VerifiedSearchQuery,
    },
    workspace_chat_policy::ReadCapabilityFact,
    AdmittedOwner, ReadStore,
};
use serde_json::{json, Value};
use userio_core::{
    search_normalized_terms::prepare_normalized_query, search_raw_normalize::normalize_search_text,
};

/// Intentionally no status/response serialization. The future public envelope
/// must obtain actual scoped coverage and analysis_policy and correlate them
/// to the same admitted owner/ordered request and exact results.
pub(crate) struct ExactPagePendingPublicEnvelope<'a, 'r> {
    pub(crate) owner: &'a AdmittedOwner<'a>,
    pub(crate) decoded_query: &'r [(&'r str, &'r str)],
    pub(crate) text: &'r str,
    pub(crate) source: Option<String>,
    pub(crate) account_ref: Option<&'r str>,
    pub(crate) conversation_ids: Option<Vec<&'r str>>,
    pub(crate) limit: u16,
    pub(crate) offset: i64,
    pub(crate) results: Vec<Value>,
}

pub(crate) enum PrivateSearchEntryReply<'a, 'r> {
    Refused { status: u16, body: Value },
    ExactPagePendingEnvelope(ExactPagePendingPublicEnvelope<'a, 'r>),
}
fn refused<'a, 'r>(status: u16, reason: &str) -> PrivateSearchEntryReply<'a, 'r> {
    PrivateSearchEntryReply::Refused {
        status,
        body: json!({"error":reason}),
    }
}
fn request_error<'a, 'r>(error: SearchRequestError) -> PrivateSearchEntryReply<'a, 'r> {
    let (status, reason) = error.response();
    refused(status, reason)
}
fn unavailable<'a, 'r>() -> PrivateSearchEntryReply<'a, 'r> {
    refused(503, "search unavailable")
}

/// Only call after the existing trusted principal/route decision. The
/// parameter stage checks exact ordered decoded query and read capability
/// before parsing. All / Fuzzy are valid legacy syntax but not implemented
/// as complete paths yet, and thus explicitly unavailable before SQL.
pub(crate) fn handle_verified_exact_search<'a, 'r>(
    store: &ReadStore,
    fact: VerifiedSearchQuery<'a, 'r>,
    query: &'r [(&'r str, &'r str)],
    trusted_base_url: &str,
) -> PrivateSearchEntryReply<'a, 'r> {
    let prepared = match prepare_exact_search(fact, query) {
        Ok(params) => params,
        Err(error) => return request_error(error),
    };
    execute_prepared_page(store, prepared, query, trusted_base_url)
}

pub(crate) fn prepare_exact_search<'a, 'r>(
    fact: VerifiedSearchQuery<'a, 'r>,
    query: &'r [(&'r str, &'r str)],
) -> Result<PreparedTextMessageSearch<'a, 'r>, SearchRequestError> {
    let prepared = prepare_text_message_search(fact, query)?;
    if prepared.match_type != SearchMatchType::Exact {
        return Err(SearchRequestError::UnsupportedScopeOrMode);
    }
    Ok(prepared)
}

/// Only called with the private, already-verified preparation above. Neither
/// this function nor the envelope below constructs a new admission fact.
fn execute_prepared_page<'a, 'r>(
    store: &ReadStore,
    prepared: PreparedTextMessageSearch<'a, 'r>,
    query: &'r [(&'r str, &'r str)],
    trusted_base_url: &str,
) -> PrivateSearchEntryReply<'a, 'r> {
    let scope = ExactTextScope {
        source: prepared.source.as_deref(),
        account_ref: prepared.account_ref,
        conversation_ids: prepared.conversation_ids.as_deref(),
    };
    let results = match store.exact_search_text_page(
        prepared.owner,
        scope,
        prepared.text,
        i64::from(prepared.limit),
        prepared.offset,
        trusted_base_url,
    ) {
        Ok(results) => results,
        Err(ExactSearchError::UnsupportedUnindexed) => {
            return request_error(SearchRequestError::UnsupportedScopeOrMode)
        }
        // Explicit unavailable, no partial result or fallback. Do not expose
        // internal SQL/projection/storage errors as a response payload.
        Err(_) => return unavailable(),
    };
    PrivateSearchEntryReply::ExactPagePendingEnvelope(ExactPagePendingPublicEnvelope {
        owner: prepared.owner,
        decoded_query: query,
        text: prepared.text,
        source: prepared.source,
        account_ref: prepared.account_ref,
        conversation_ids: prepared.conversation_ids,
        limit: prepared.limit,
        offset: prepared.offset,
        results,
    })
}

/// Download is a separate capability decision. Python defaults it to enabled,
/// which adds attachment text to exact search. A body-only page may not be
/// exposed as a complete HTTP envelope unless that decision is verified off.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum SearchDownloadCapability {
    Disabled,
    Enabled,
    Unverified,
}

/// Mandatory independently obtained facts for this exact private request and
/// opened store. These are existing verified boundary results, never decoded
/// request parameters. The coverage projector additionally checks owner,
/// configuration fingerprint, selected scope and freshness.
pub(crate) struct VerifiedSearchResponseFacts<'s, 'a, 'r, 'c> {
    pub(crate) store: &'s ReadStore,
    pub(crate) owner: &'a AdmittedOwner<'a>,
    pub(crate) decoded_query: &'r [(&'r str, &'r str)],
    pub(crate) download: SearchDownloadCapability,
    pub(crate) configuration: CoverageConfiguration<'c>,
    pub(crate) text: Option<&'c TextCoverageFacts<'c>>,
    pub(crate) semantic: Option<&'c SemanticCoverageFacts<'c>>,
    pub(crate) scoped: Option<&'c SemanticCoverageFacts<'c>>,
}

/// Complete private response body, deliberately not wired to public HTTP or MCP
/// dispatch. MCP search has different argument, paging and ignored-chat
/// semantics and is not representable by the GET query admission.
pub(crate) enum PrivateExactSearchHttpReply {
    Refused { status: u16, body: Value },
    Envelope { body: Value },
}

fn http_refused(status: u16, reason: &str) -> PrivateExactSearchHttpReply {
    PrivateExactSearchHttpReply::Refused {
        status,
        body: json!({"error":reason}),
    }
}

pub(crate) fn http_request_error(error: SearchRequestError) -> PrivateExactSearchHttpReply {
    let (status, reason) = error.response();
    http_refused(status, reason)
}

pub(crate) fn http_unavailable() -> PrivateExactSearchHttpReply {
    http_refused(503, "search unavailable")
}

/// Supported private GET slice only: indexed exact text messages with
/// independently verified download-disabled capability. Missing/foreign facts,
/// attachment/other match modes and policy read failures are explicit refusals.
/// An empty normalized query still has actual coverage and legacy mode "none".
/// The existing conservative live-row revalidation may omit a stale index hit
/// that Python would still display. That is not broad exact-search parity or a
/// reason to weaken the native revalidation; public activation remains separate.
pub(crate) fn handle_verified_exact_search_http<'s, 'a, 'r, 'c>(
    store: &'s ReadStore,
    fact: VerifiedSearchQuery<'a, 'r>,
    query: &'r [(&'r str, &'r str)],
    response_facts: Option<VerifiedSearchResponseFacts<'s, 'a, 'r, 'c>>,
) -> PrivateExactSearchHttpReply {
    // Translate the supplied capability for the policy reader, rather than
    // manufacturing a new authority decision. Preparation still verifies it.
    let policy_read = if fact.read {
        ReadCapabilityFact::Enabled
    } else {
        ReadCapabilityFact::Disabled
    };
    let prepared = match prepare_exact_search(fact, query) {
        Ok(params) => params,
        Err(error) => return http_request_error(error),
    };
    let Some(facts) = response_facts else {
        return http_unavailable();
    };
    if !std::ptr::eq(store, facts.store)
        || !std::ptr::eq(prepared.owner, facts.owner)
        || query != facts.decoded_query
    {
        return http_unavailable();
    }
    if facts.download != SearchDownloadCapability::Disabled {
        return http_refused(503, "attachment search unavailable");
    }
    let normalized = normalize_search_text(prepared.text);
    let has_query = match prepare_normalized_query(&normalized) {
        Ok(Some(terms)) if terms.requires_unindexed() => {
            return http_request_error(SearchRequestError::UnsupportedScopeOrMode);
        }
        Ok(Some(_)) => true,
        Ok(None) => false,
        Err(_) => return http_unavailable(),
    };
    let coverage = match project_search_coverage(
        prepared.owner,
        facts.configuration,
        prepared.conversation_ids.as_deref().unwrap_or(&[]),
        facts.text,
        facts.semantic,
        facts.scoped,
    ) {
        Ok(coverage) => coverage,
        Err(_) => return http_unavailable(),
    };
    // This is the existing fixed PUBLIC_WEB_URL for the HTTP route, not a
    // request-supplied host. The private page keeps live-row revalidation.
    let pending = match execute_prepared_page(store, prepared, query, "https://msg.bezrabotnyi.com")
    {
        PrivateSearchEntryReply::ExactPagePendingEnvelope(pending) => pending,
        PrivateSearchEntryReply::Refused { status, body } => {
            return PrivateExactSearchHttpReply::Refused { status, body };
        }
    };
    finish_exact_http_envelope(
        store,
        pending.owner,
        pending.results,
        policy_read,
        coverage,
        has_query,
    )
}

/// Shared existing private HTTP response projection. Only the already verified
/// private entry paths call this; it does not admit a request or read a page.
pub(super) fn finish_exact_http_envelope(
    store: &ReadStore,
    owner: &AdmittedOwner<'_>,
    mut results: Vec<Value>,
    policy_read: ReadCapabilityFact,
    coverage: Value,
    has_query: bool,
) -> PrivateExactSearchHttpReply {
    for entry in &mut results {
        let Some(conversation_id) = entry.get("conversation_id").and_then(Value::as_str) else {
            return http_unavailable();
        };
        // A successful prepare_exact_search already checked the trusted read
        // capability. The policy read is from this same opened store and
        // exact admitted owner, never a request-supplied policy or principal.
        let policy =
            match store.workspace_policy_for_conversation_id(owner, conversation_id, policy_read) {
                Ok(policy) => policy,
                Err(_) => return http_unavailable(),
            };
        if attach_search_analysis_policy(entry, policy).is_err() {
            return http_unavailable();
        }
    }
    // Analysis policy is metadata, not a search hit filter: preserve the old
    // HTTP response even for a hit with analysis_policy.allowed == false.
    let semantic = if has_query {
        json!({"available":false,"reason":"not_requested"})
    } else {
        json!({"available":false})
    };
    PrivateExactSearchHttpReply::Envelope {
        body: json!({
            "results":results,"scope":"message","coverage":coverage,"semantic":semantic,
            "mode_used":if has_query {"text"} else {"none"}
        }),
    }
}

/// Same exact public hit-to-policy correlation, used by proven ordinary
/// field projection only. Does not read data or establish any permission.
pub(crate) fn attach_search_analysis_policy(entry: &mut Value, policy: Value) -> Result<(), ()> {
    // If a conversation changes between page and policy snapshots, do not
    // attach another conversation/account's policy to these live hits.
    if [
        ("conversation_id", "conversation_id"),
        ("source", "source"),
        ("account_ref", "account_ref"),
        ("peer_id", "peer_id"),
        ("sender", "chat_name"),
    ]
    .into_iter()
    .any(|(hit_key, policy_key)| {
        let hit = entry.get(hit_key).and_then(Value::as_str);
        hit.is_none() || hit != policy.get(policy_key).and_then(Value::as_str)
    }) {
        return Err(());
    }
    let Some(object) = entry.as_object_mut() else {
        return Err(());
    };
    if object.insert("analysis_policy".into(), policy).is_some() {
        return Err(());
    }
    Ok(())
}

#[cfg(test)]
#[path = "search_private_http_envelope_tests.rs"]
mod http_envelope_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;
    fn blank() -> ReadStore {
        ReadStore {
            connection: Connection::open_in_memory().unwrap(),
        }
    }
    fn fixture() -> ReadStore {
        let connection = Connection::open_in_memory().unwrap();
        connection
            .execute_batch(include_str!(
                "../tests/fixtures/search_exact_composition.sql"
            ))
            .unwrap();
        connection.execute_batch("PRAGMA query_only=ON;").unwrap();
        ReadStore { connection }
    }
    fn text<'a>(v: &'a Value, k: &str) -> &'a str {
        v[k].as_str().unwrap()
    }
    fn expect_error(reply: PrivateSearchEntryReply<'_, '_>, status: u16, reason: &str) {
        match reply {
            PrivateSearchEntryReply::Refused { status: s, body } => {
                assert_eq!(s, status);
                assert_eq!(body, json!({"error":reason}));
            }
            _ => panic!("pending page is not a refusal"),
        }
    }
    #[test]
    fn exact_bound_query_and_read_gate_before_parse_or_sql() {
        let db = blank();
        let owner = AdmittedOwner::from_admission("fixture-owner").unwrap();
        let q = [
            ("q", "fixture"),
            ("scope", "message"),
            ("mode", "text"),
            ("match_type", "invalid"),
        ];
        let changed = [
            ("q", "other"),
            ("scope", "message"),
            ("mode", "text"),
            ("match_type", "invalid"),
        ];
        expect_error(
            handle_verified_exact_search(
                &db,
                VerifiedSearchQuery {
                    owner: &owner,
                    read: false,
                    decoded_query: &q,
                },
                &changed,
                "",
            ),
            403,
            "forbidden",
        );
        expect_error(
            handle_verified_exact_search(
                &db,
                VerifiedSearchQuery {
                    owner: &owner,
                    read: false,
                    decoded_query: &q,
                },
                &q,
                "",
            ),
            403,
            "read_capability_disabled",
        );
        expect_error(
            handle_verified_exact_search(
                &db,
                VerifiedSearchQuery {
                    owner: &owner,
                    read: true,
                    decoded_query: &q,
                },
                &q,
                "",
            ),
            400,
            "invalid match_type",
        );
        for match_type in ["all", "fuzzy"] {
            let q = [
                ("scope", "message"),
                ("mode", "text"),
                ("match_type", match_type),
                ("q", "alpha"),
            ];
            expect_error(
                handle_verified_exact_search(
                    &db,
                    VerifiedSearchQuery {
                        owner: &owner,
                        read: true,
                        decoded_query: &q,
                    },
                    &q,
                    "",
                ),
                503,
                "search scope or mode unavailable",
            );
        }
        let q = [
            ("scope", "message"),
            ("mode", "hybrid"),
            ("match_type", "exact"),
        ];
        expect_error(
            handle_verified_exact_search(
                &db,
                VerifiedSearchQuery {
                    owner: &owner,
                    read: true,
                    decoded_query: &q,
                },
                &q,
                "",
            ),
            503,
            "search scope or mode unavailable",
        );
        let q = [
            ("scope", "message"),
            ("mode", "text"),
            ("match_type", "exact"),
            ("q", "ab"),
        ];
        expect_error(
            handle_verified_exact_search(
                &db,
                VerifiedSearchQuery {
                    owner: &owner,
                    read: true,
                    decoded_query: &q,
                },
                &q,
                "",
            ),
            503,
            "search scope or mode unavailable",
        );
    }
    #[test]
    fn actual_exact_page_keeps_verified_owner_filters_and_result_shape() {
        let db = fixture();
        let cases: Value = Value::Array(
            [
                include_str!("../tests/fixtures/search_exact_composition.json"),
                include_str!("../tests/fixtures/search_exact_composition_filters.json"),
            ]
            .into_iter()
            .flat_map(|fixture| serde_json::from_str::<Vec<Value>>(fixture).unwrap())
            .collect(),
        );
        for case in cases.as_array().unwrap() {
            let owner = AdmittedOwner::from_admission(text(case, "owner")).unwrap();
            let limit = case["limit"].as_i64().unwrap().to_string();
            let offset = case["offset"].as_i64().unwrap().to_string();
            let ids = case["conversation_ids"].as_array().map(|a| {
                a.iter()
                    .map(|v| v.as_str().unwrap())
                    .collect::<Vec<_>>()
                    .join(",")
            });
            let mut query = vec![
                ("scope", "message"),
                ("mode", "text"),
                ("match_type", "exact"),
                ("q", text(case, "query")),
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
            // Ignore request user_id; exact query admission, not this field,
            // determines caller identity. The synthetic request remains bound.
            query.push(("user_id", "fictional-untrusted-owner"));
            let reply = handle_verified_exact_search(
                &db,
                VerifiedSearchQuery {
                    owner: &owner,
                    read: true,
                    decoded_query: &query,
                },
                &query,
                text(case, "base_url"),
            );
            if case["native_error"].is_string() {
                expect_error(reply, 503, "search unavailable");
                continue;
            }
            match reply {
                PrivateSearchEntryReply::ExactPagePendingEnvelope(pending) => {
                    assert!(std::ptr::eq(pending.owner, &owner));
                    assert_eq!(pending.decoded_query, query.as_slice());
                    assert_eq!(pending.text, text(case, "query"));
                    assert_eq!(pending.source.as_deref(), case["source"].as_str());
                    assert_eq!(pending.account_ref, case["account_ref"].as_str());
                    let expected_ids = case["conversation_ids"]
                        .as_array()
                        .map(|a| a.iter().map(|v| v.as_str().unwrap()).collect::<Vec<_>>());
                    assert_eq!(pending.conversation_ids, expected_ids);
                    assert_eq!(i64::from(pending.limit), case["limit"].as_i64().unwrap());
                    assert_eq!(pending.offset, case["offset"].as_i64().unwrap());
                    assert_eq!(
                        json!(pending.results),
                        case["expected_native"],
                        "{}",
                        case["name"]
                    );
                }
                _ => panic!("expected private pending page for {}", case["name"]),
            }
        }
    }
}
