//! Private exact text search entry. Requires the existing immutable direct
//! owner/query admission fact, never principal construction or request user ID.
//! An exact hit page is NOT a complete /v1/search success: actual coverage and
//! per-hit workspace policy effects are still mandatory before public output.
use crate::{
    search_exact_composition::ExactSearchError,
    search_exact_page::ExactTextScope,
    search_request_params::{
        prepare_text_message_search, SearchMatchType, SearchRequestError, VerifiedSearchQuery,
    },
    AdmittedOwner, ReadStore,
};
use serde_json::{json, Value};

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
    let prepared = match prepare_text_message_search(fact, query) {
        Ok(params) => params,
        Err(error) => return request_error(error),
    };
    if prepared.match_type != SearchMatchType::Exact {
        return request_error(SearchRequestError::UnsupportedScopeOrMode);
    }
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
        let cases: Value = Value::Array([
            include_str!("../tests/fixtures/search_exact_composition.json"),
            include_str!("../tests/fixtures/search_exact_composition_filters.json"),
        ]
        .into_iter()
        .flat_map(|fixture| serde_json::from_str::<Vec<Value>>(fixture).unwrap())
        .collect());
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
