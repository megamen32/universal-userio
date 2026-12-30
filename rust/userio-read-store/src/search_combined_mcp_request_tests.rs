use super::super::CombinedPageOutcome;
use super::*;
use crate::search_coverage_projection::{
    project_search_coverage, CoverageAge, CoverageConfiguration, TextCoverageFacts,
};
use crate::{
    search_exact_page::ExactTextScope, verified_read_admission::VerifiedCapabilityMask,
    AdmittedOwner,
};
use rusqlite::{params, Connection};
use serde_json::json;

#[test]
fn actual_legacy_mcp_request_cases() {
    let cases: Value = serde_json::from_str(include_str!(
        "../tests/fixtures/search_mcp_private_request.json"
    ))
    .unwrap();
    for case in cases.as_array().unwrap() {
        let actual = match parse_mcp_request(TOOL, &case["args"]) {
            Ok(x) => {
                json!({"scope":x.scope,"mode":x.mode,"match_type":x.match_type,"conversation_ids":x.conversation_ids,
                "conversation_id":x.conversation_id,"message_id":x.message_id,"account_ref":x.account_ref,
                "source":x.source,"ignored":x.ignored,"text":x.text,"offset":x.offset,"limit":x.limit})
            }
            Err(McpRequestError::Invalid(error)) => json!({"error":error}),
            Err(McpRequestError::Unsupported) => panic!("unexpected unsupported {:?}", case),
        };
        assert_eq!(actual, case["expected"], "{:?}", case["args"]);
    }
}

/// The owned test fixture has an independently declared request and
/// ignored observation; this receipt cannot be constructed in production.
struct FixtureReceipt<'s, 'f, 'a, 'r, 'q> {
    store: &'s ReadStore,
    fact: &'f VerifiedAttachmentRead<'a, 'r>,
    args: &'q Value,
    ignored: BTreeSet<String>,
}

fn compose_fixture_mcp(
    receipt: &FixtureReceipt<'_, '_, '_, '_, '_>,
    args: &Value,
    page: &CombinedPrivatePage<'_, '_, '_, '_>,
    text: &TextCoverageFacts<'_>,
) -> Option<Value> {
    if !std::ptr::eq(receipt.args, args) {
        return None;
    }
    let parsed = parse_mcp_request(TOOL, args).ok()?;
    if !parsed.matches_combined_fact(receipt.store, receipt.fact, page, &receipt.ignored) {
        return None;
    }
    let CombinedPageOutcome::Complete { results, .. } = page.outcome() else {
        return None;
    };
    let coverage = project_search_coverage(
        receipt.fact.owner,
        CoverageConfiguration::NotConfigured,
        receipt.fact.scope.conversation_ids.unwrap_or(&[]),
        Some(text),
        None,
        None,
    )
    .ok()?;
    let mut visible = Vec::new();
    // Legacy ignored-chat filtering is after the page; never backfill.
    for hit in results {
        let conversation = hit.get("conversation_id")?.as_str()?;
        if !receipt.ignored.contains(conversation) {
            visible.push(hit);
        }
    }
    let next = parsed.offset.checked_add(visible.len() as i64)?;
    Some(
        json!({"ok":true,"scope":"message","results":visible,"coverage":coverage,
        "semantic":{"available":false,"reason":"not_requested"},"mode_used":"text",
        "offset":parsed.offset,"limit":parsed.limit,"next_offset":next}),
    )
}

#[test]
fn fixture_bound_receipt_filters_after_page_and_refuses_mismatches() {
    let store = ReadStore {
        connection: Connection::open_in_memory().unwrap(),
    };
    for sql in [
        include_str!("../tests/fixtures/search_exact_composition.sql"),
        include_str!("../tests/fixtures/search_combined_final.sql"),
        include_str!("../tests/fixtures/search_private_http_envelope.sql"),
    ] {
        store.connection.execute_batch(sql).unwrap();
    }
    store.connection.execute_batch("UPDATE user_preferences SET value='1' WHERE user_id='fixture-owner' AND key='capability:download'; PRAGMA query_only=ON;").unwrap();
    let owner = AdmittedOwner::from_admission("fixture-owner").unwrap();
    for key in ["capability:read", "capability:download"] {
        let enabled: String = store
            .connection
            .query_row(
                "SELECT value FROM user_preferences WHERE user_id=?1 AND key=?2",
                params![owner.user_id(), key],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(enabled, "1");
    }
    let text=TextCoverageFacts{owner:owner.user_id(),fingerprint:None,age:CoverageAge::Fresh,
        messages:store.connection.query_row("SELECT COUNT(*) FROM messages WHERE user_id=?1 AND deleted_at IS NULL AND length(trim(coalesce(body,'')))>0",params![owner.user_id()],|r|r.get(0)).unwrap(),
        conversations:store.connection.query_row("SELECT COUNT(*) FROM conversations WHERE user_id=?1",params![owner.user_id()],|r|r.get(0)).unwrap()};
    let fact = VerifiedAttachmentRead {
        owner: &owner,
        capabilities: VerifiedCapabilityMask {
            read: true,
            download: true,
            send: false,
        },
        scope: ExactTextScope {
            source: Some("telegram"),
            account_ref: None,
            conversation_ids: None,
        },
        query: "alpha beta",
        limit: 1,
        offset: 3,
    };
    let page = store.complete_private_combined_exact_page(&fact).unwrap();
    let args = json!({"query":"alpha beta","scope":"message","mode":"text","match_type":"exact","channel":"telegram","limit":1,"offset":3,"ignored_chats":["chat"]});
    let receipt = FixtureReceipt {
        store: &store,
        fact: &fact,
        args: &args,
        ignored: BTreeSet::from(["chat".to_owned()]),
    };
    let result = compose_fixture_mcp(&receipt, &args, &page, &text).unwrap();
    assert_eq!(result["results"], json!([]));
    assert_eq!(result["offset"], 3);
    assert_eq!(result["next_offset"], 3);
    let envelopes: Value = serde_json::from_str(include_str!(
        "../tests/fixtures/search_combined_private_envelopes.json"
    ))
    .unwrap();
    let mut expected = envelopes
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["offset"] == 3)
        .unwrap()["mcp"]
        .clone();
    // The real Python ignored-chat reference confirms exactly these
    // changes from the unfiltered legacy page, not a new prefilter page.
    expected["results"] = json!([]);
    expected["next_offset"] = json!(3);
    assert_eq!(result, expected);
    assert!(compose_fixture_mcp(&receipt, &args.clone(), &page, &text).is_none());
    let different = FixtureReceipt {
        ignored: BTreeSet::new(),
        ..receipt
    };
    assert!(compose_fixture_mcp(&different, &args, &page, &text).is_none());
    for (field, value) in [
        ("mode", json!("hybrid")),
        ("limit", json!(2)),
        ("scope", json!("conversation")),
        ("conversation_ids", json!(["chat"])),
        ("query", json!("other")),
    ] {
        let mut mutated = args.clone();
        mutated[field] = value;
        let parsed = parse_mcp_request(TOOL, &mutated).unwrap();
        assert!(!parsed.matches_combined_fact(
            &store,
            &fact,
            &page,
            &BTreeSet::from(["chat".to_owned()])
        ));
    }
}
