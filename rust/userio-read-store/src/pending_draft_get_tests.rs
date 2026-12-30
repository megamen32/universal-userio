use super::*;
use crate::{AdmittedOwner, ReadStore};
use rusqlite::Connection;
use serde_json::Value;

#[test]
fn actual_legacy_response_envelopes_with_exact_synthetic_expiry_receipt() {
    let fixture: Value = serde_json::from_str(include_str!(
        "../tests/fixtures/pending_draft_list_reference.json"
    ))
    .unwrap();
    let store = super::super::tests::fixture(&fixture);
    let owner = AdmittedOwner::from_admission("owner-a").unwrap();
    let completed = CompletedPendingDraftExpiry {
        owner: &owner,
        store: &store,
    };
    let before: i64 = store
        .connection
        .query_row("SELECT total_changes()", [], |r| r.get(0))
        .unwrap();
    for case in fixture["cases"].as_array().unwrap() {
        let raw = format!("/v1/drafts/pending?{}", case["raw_query"].as_str().unwrap());
        let target = parse_read_target(&raw).unwrap();
        let pairs = target.query_pairs();
        let read = if case["read"] == true {
            ReadCapabilityFact::Enabled
        } else {
            ReadCapabilityFact::Disabled
        };
        let verified = VerifiedPendingDraftGet {
            admitted: AdmittedPendingDraftList {
                owner: &owner,
                read,
            },
            method: "GET",
            raw_target: &raw,
            query: &pairs,
        };
        let expiry = CompletedPendingDraftGetExpiry {
            request: &verified,
            completed: &completed,
        };
        let reply = compose_pending_draft_get(
            &store,
            "GET",
            &raw,
            Some(&verified),
            (read == ReadCapabilityFact::Enabled).then_some(&expiry),
        );
        assert_eq!(
            reply,
            OwnerGetReply::Handled {
                status: case["python_response"]["status"].as_u64().unwrap() as u16,
                body: case["python_response"]["body"].clone(),
            },
            "{}",
            case["name"]
        );
    }
    let after: i64 = store
        .connection
        .query_row("SELECT total_changes()", [], |r| r.get(0))
        .unwrap();
    assert_eq!(before, after);
}

#[test]
fn selected_limit_matches_actual_legacy_python_query_rules() {
    let fixture: Value = serde_json::from_str(include_str!(
        "../tests/fixtures/pending_draft_get_limits.json"
    ))
    .unwrap();
    for case in fixture.as_array().unwrap() {
        let raw = format!("/v1/drafts/pending?{}", case["raw_query"].as_str().unwrap());
        let target = parse_read_target(&raw).unwrap();
        assert_eq!(
            selected_limit(&target.query_pairs()),
            case["limit"].as_i64().unwrap(),
            "{}",
            case["name"]
        );
    }
    // Boundary input from an already-decoded target: legacy int raises
    // ValueError for >4300 digits rather than silently clamping.
    assert_eq!(selected_limit(&[("limit", &"9".repeat(4300))]), 200);
    assert_eq!(selected_limit(&[("limit", &"9".repeat(4301))]), 100);
}

#[test]
fn missing_foreign_or_unavailable_facts_refuse_before_select() {
    let store = ReadStore {
        connection: Connection::open_in_memory().unwrap(),
    };
    let other = ReadStore {
        connection: Connection::open_in_memory().unwrap(),
    };
    let owner = AdmittedOwner::from_admission("owner-a").unwrap();
    let other_owner = AdmittedOwner::from_admission("owner-a").unwrap();
    let raw = "/v1/drafts/pending?limit=2";
    let query = [("limit", "2")];
    let request = VerifiedPendingDraftGet {
        admitted: AdmittedPendingDraftList {
            owner: &owner,
            read: ReadCapabilityFact::Enabled,
        },
        method: "GET",
        raw_target: raw,
        query: &query,
    };
    let same_request = VerifiedPendingDraftGet {
        admitted: AdmittedPendingDraftList {
            owner: &owner,
            read: ReadCapabilityFact::Enabled,
        },
        method: "GET",
        raw_target: raw,
        query: &query,
    };
    let completed = CompletedPendingDraftExpiry {
        owner: &owner,
        store: &store,
    };
    let expiry = CompletedPendingDraftGetExpiry {
        request: &request,
        completed: &completed,
    };
    assert_eq!(
        compose_pending_draft_get(&store, "GET", raw, None, None),
        error(503, "read service unavailable")
    );
    assert_eq!(
        compose_pending_draft_get(&store, "GET", raw, Some(&request), None),
        error(503, "pending draft expiry unavailable")
    );
    assert_eq!(
        compose_pending_draft_get(&store, "POST", raw, Some(&request), Some(&expiry)),
        error(405, "method not allowed")
    );
    assert_eq!(
        compose_pending_draft_get(
            &store,
            "GET",
            "/v1/drafts/pending?limit=1",
            Some(&request),
            Some(&expiry)
        ),
        error(403, "forbidden")
    );
    assert_eq!(
        compose_pending_draft_get(&store, "GET", raw, Some(&same_request), Some(&expiry)),
        error(403, "forbidden")
    );
    assert_eq!(
        compose_pending_draft_get(&other, "GET", raw, Some(&request), Some(&expiry)),
        error(403, "forbidden")
    );
    let wrong_owner = CompletedPendingDraftExpiry {
        owner: &other_owner,
        store: &store,
    };
    let wrong_expiry = CompletedPendingDraftGetExpiry {
        request: &request,
        completed: &wrong_owner,
    };
    assert_eq!(
        compose_pending_draft_get(&store, "GET", raw, Some(&request), Some(&wrong_expiry)),
        error(403, "forbidden")
    );
    // No schema: valid evidence reaches SELECT and fails closed, not 200 [].
    assert_eq!(
        compose_pending_draft_get(&store, "GET", raw, Some(&request), Some(&expiry)),
        error(500, "pending drafts unavailable")
    );
    for (read, expected) in [
        (
            ReadCapabilityFact::Disabled,
            error(403, "read_capability_disabled"),
        ),
        (
            ReadCapabilityFact::Unverified,
            error(503, "read service unavailable"),
        ),
    ] {
        let restricted = VerifiedPendingDraftGet {
            admitted: AdmittedPendingDraftList {
                owner: &owner,
                read,
            },
            method: "GET",
            raw_target: raw,
            query: &query,
        };
        assert_eq!(
            compose_pending_draft_get(&store, "GET", raw, Some(&restricted), None),
            expected
        );
    }
    let wrong_pairs = [("limit", "1")];
    let mismatched = VerifiedPendingDraftGet {
        admitted: AdmittedPendingDraftList {
            owner: &owner,
            read: ReadCapabilityFact::Enabled,
        },
        method: "GET",
        raw_target: raw,
        query: &wrong_pairs,
    };
    assert_eq!(
        compose_pending_draft_get(&store, "GET", raw, Some(&mismatched), None),
        error(403, "forbidden")
    );
}
