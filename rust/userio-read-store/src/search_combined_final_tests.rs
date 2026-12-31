use super::*;
use crate::{
    search_exact_page::ExactTextScope, verified_read_admission::VerifiedCapabilityMask,
    AdmittedOwner,
};
use rusqlite::Connection;

fn fixture() -> ReadStore {
    let connection = Connection::open_in_memory().unwrap();
    connection
        .execute_batch(include_str!(
            "../tests/fixtures/search_exact_composition.sql"
        ))
        .unwrap();
    connection
        .execute_batch(include_str!("../tests/fixtures/search_combined_final.sql"))
        .unwrap();
    ReadStore { connection }
}

fn fact<'a>(
    owner: &'a AdmittedOwner<'a>,
    read: bool,
    download: bool,
) -> VerifiedAttachmentRead<'a, 'static> {
    VerifiedAttachmentRead {
        owner,
        capabilities: VerifiedCapabilityMask {
            read,
            download,
            send: false,
        },
        scope: ExactTextScope {
            source: Some("telegram"),
            account_ref: None,
            conversation_ids: None,
        },
        query: "alpha beta",
        limit: 200,
        offset: 0,
    }
}

#[test]
fn current_body_fields_and_attachment_metadata_are_distinct_next_gates() {
    let store = fixture();
    store
        .connection
        .execute_batch("PRAGMA query_only=ON;")
        .unwrap();
    let owner = AdmittedOwner::from_admission("fixture-owner").unwrap();
    let admitted = fact(&owner, true, true);
    let outcomes = store
        .project_private_combined_exact_page(&admitted)
        .unwrap();
    let actual: Vec<Value> = outcomes.into_iter().map(|row| match row {
        CombinedProjectionRow::BodyProjected { document_id, hit } | CombinedProjectionRow::AttachmentProjected { document_id, hit } =>
            json!({"document_id":document_id,"body_hit":hit}),
        CombinedProjectionRow::AttachmentEvidenceRequired(candidate) => {
            assert_eq!(candidate.locator().document_id,102);
            assert_eq!(candidate.locator().message_id,"telegram:a|42:2");
            json!({"document_id":candidate.locator().document_id,"next_gate":"attachment_evidence_required"})
        }
        CombinedProjectionRow::Unavailable { document_id, reason } => {
            assert_eq!(reason,CombinedRowUnavailable::NoCurrentMatchingArm);
            json!({"document_id":document_id,"unavailable":"no_current_matching_arm"})
        }
    }).collect();
    let expected: Value =
        serde_json::from_str(include_str!("../tests/fixtures/search_combined_final.json")).unwrap();
    assert_eq!(json!(actual), expected);
}

#[test]
fn missing_authority_refuses_before_even_a_schema_read() {
    let store = ReadStore {
        connection: Connection::open_in_memory().unwrap(),
    };
    let owner = AdmittedOwner::from_admission("fixture-owner").unwrap();
    for (read, download) in [(false, true), (true, false), (false, false)] {
        let admitted = fact(&owner, read, download);
        assert!(matches!(
            store.project_private_combined_exact_page(&admitted),
            Err(CombinedProjectionError::Candidate(
                ExactAttachmentError::NotAuthorized
            ))
        ));
    }
}

#[test]
fn missing_live_body_and_removed_attachment_never_become_a_projected_hit() {
    let store = fixture();
    store.connection.execute_batch("UPDATE messages SET body=NULL WHERE rowid=10;
        DELETE FROM message_attachments WHERE user_id='fixture-owner' AND source='telegram' AND message_id='telegram:a|42:2';").unwrap();
    let owner = AdmittedOwner::from_admission("fixture-owner").unwrap();
    let admitted = fact(&owner, true, true);
    let outcomes = store
        .project_private_combined_exact_page(&admitted)
        .unwrap();
    assert!(outcomes.iter().any(|entry| matches!(
        entry,
        CombinedProjectionRow::Unavailable {
            document_id: 101,
            reason: CombinedRowUnavailable::BodyEvidenceUnavailable
        }
    )));
    assert!(!outcomes.iter().any(|entry| matches!(
        entry,
        CombinedProjectionRow::BodyProjected {
            document_id: 101,
            ..
        }
    )));
    assert!(!outcomes.iter().any(|entry| matches!(entry,
        CombinedProjectionRow::AttachmentEvidenceRequired(candidate) if candidate.locator().document_id==102)));
}

#[test]
fn combined_completeness_preserves_global_page_and_refuses_partial_success() {
    let store = fixture();
    store
        .connection
        .execute_batch("PRAGMA query_only=ON;")
        .unwrap();
    let owner = AdmittedOwner::from_admission("fixture-owner").unwrap();
    let other = fixture();
    for (offset, limit, missing, expected) in [
        (0, 4, vec![105, 102], vec![]),
        (0, 1, vec![105], vec![]),
        (1, 1, vec![], vec!["telegram:b|43:3"]),
        (2, 1, vec![102], vec![]),
        (3, 1, vec![], vec!["telegram:a|42:1"]),
        (4, 1, vec![], vec![]),
    ] {
        let mut admitted = fact(&owner, true, true);
        admitted.offset = offset;
        admitted.limit = limit;
        let page = store
            .complete_private_combined_exact_page(&admitted)
            .unwrap();
        assert!(page.matches(&store, &admitted));
        assert!(!page.matches(&other, &admitted));
        let identical = VerifiedAttachmentRead {
            offset,
            limit,
            ..fact(&owner, true, true)
        };
        assert!(!page.matches(&store, &identical));
        assert_eq!((page.offset(), page.limit()), (offset, limit));
        match page.outcome() {
            CombinedPageOutcome::Complete {
                results,
                next_offset,
            } => {
                assert!(missing.is_empty());
                assert_eq!(*next_offset, offset + expected.len() as i64);
                let actual: Vec<_> = results
                    .iter()
                    .map(|hit| hit["message_id"].as_str().unwrap())
                    .collect();
                assert_eq!(actual, expected);
            }
            CombinedPageOutcome::Incomplete { issues } => {
                assert!(!missing.is_empty());
                let actual: Vec<_> = issues
                    .iter()
                    .map(|(index, issue)| match issue {
                        CombinedPageIssue::Attachment(candidate) => {
                            assert_eq!(*index, if limit == 4 { 2 } else { 0 });
                            candidate.locator().document_id
                        }
                        CombinedPageIssue::Unavailable { document_id, .. } => {
                            assert_eq!(*index, 0);
                            *document_id
                        }
                    })
                    .collect();
                assert_eq!(actual, missing);
            }
        }
    }
}

#[test]
fn incomplete_authority_has_no_private_envelope() {
    let store = fixture();
    let owner = AdmittedOwner::from_admission("fixture-owner").unwrap();
    let admitted = fact(&owner, true, false);
    assert!(matches!(
        store.complete_private_combined_exact_page(&admitted),
        Err(CombinedProjectionError::Candidate(
            ExactAttachmentError::NotAuthorized
        ))
    ));
}

#[test]
fn combined_private_http_exact_fixture_and_mcp_shape_only() {
    use crate::search_coverage_projection::{
        project_search_coverage, CoverageAge, CoverageConfiguration, TextCoverageFacts,
    };
    use crate::search_private_entry::{
        PrivateExactSearchHttpReply, SearchDownloadCapability, VerifiedSearchResponseFacts,
    };
    use crate::search_request_params::VerifiedSearchQuery;
    let store = fixture();
    store
        .connection
        .execute_batch(include_str!(
            "../tests/fixtures/search_private_http_envelope.sql"
        ))
        .unwrap();
    store.connection.execute_batch("UPDATE user_preferences SET value='1' WHERE user_id='fixture-owner' AND key='capability:download'; PRAGMA query_only=ON;").unwrap();
    let owner = AdmittedOwner::from_admission("fixture-owner").unwrap();
    let text = TextCoverageFacts {
        owner: owner.user_id(), fingerprint: None, age: CoverageAge::Fresh,
        messages: store.connection.query_row("SELECT COUNT(*) FROM messages WHERE user_id=?1 AND deleted_at IS NULL AND length(trim(coalesce(body,'')))>0", params![owner.user_id()], |row| row.get::<_, u64>(0)).unwrap(),
        conversations: store.connection.query_row("SELECT COUNT(*) FROM conversations WHERE user_id=?1", params![owner.user_id()], |row| row.get::<_, u64>(0)).unwrap(),
    };
    let cases: Value = serde_json::from_str(include_str!(
        "../tests/fixtures/search_combined_private_envelopes.json"
    ))
    .unwrap();
    for offset in 0..=4 {
        let mut admitted = fact(&owner, true, true);
        admitted.limit = 1;
        admitted.offset = offset;
        let offset_text = offset.to_string();
        let query = [
            ("q", "alpha beta"),
            ("scope", "message"),
            ("mode", "text"),
            ("match_type", "exact"),
            ("limit", "1"),
            ("offset", offset_text.as_str()),
            ("source", "telegram"),
        ];
        let request = || VerifiedSearchQuery {
            owner: &owner,
            read: true,
            decoded_query: &query,
        };
        let response = || VerifiedSearchResponseFacts {
            store: &store,
            owner: &owner,
            decoded_query: &query,
            download: SearchDownloadCapability::Enabled,
            configuration: CoverageConfiguration::NotConfigured,
            text: Some(&text),
            semantic: None,
            scoped: None,
        };
        let page = store
            .complete_private_combined_exact_page(&admitted)
            .unwrap();
        let expected = cases
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["offset"] == offset);
        let same_values = VerifiedAttachmentRead {
            limit: 1,
            offset,
            ..fact(&owner, true, true)
        };
        let refused = |reply| match reply {
            PrivateExactSearchHttpReply::Refused { status, body } => {
                assert_eq!(status, 503);
                assert_eq!(body, json!({"error":"search unavailable"}));
            }
            _ => panic!("unexpected success"),
        };
        refused(store.compose_private_combined_http(&admitted, &page, request(), &query, None));
        refused(store.compose_private_combined_http(
            &same_values,
            &page,
            request(),
            &query,
            Some(response()),
        ));
        let reply = store.compose_private_combined_http(
            &admitted,
            &page,
            request(),
            &query,
            Some(response()),
        );
        if let Some(expected) = expected {
            match reply {
                PrivateExactSearchHttpReply::Envelope { body } => {
                    assert_eq!(body, expected["http"])
                }
                _ => panic!("complete fixture must produce private HTTP envelope"),
            }
            // Fixture-only MCP shape: the synthetic test independently knows
            // ignored=[] and exact mode. A GET receipt is NOT an MCP admission.
            let CombinedPageOutcome::Complete {
                results,
                next_offset,
            } = page.outcome()
            else {
                panic!("complete fixture");
            };
            let coverage = project_search_coverage(
                &owner,
                CoverageConfiguration::NotConfigured,
                &[],
                Some(&text),
                None,
                None,
            )
            .unwrap();
            let mcp = json!({"ok":true,"scope":"message","results":results,"coverage":coverage,"semantic":{"available":false,"reason":"not_requested"},"mode_used":"text","offset":offset,"limit":1,"next_offset":next_offset});
            assert_eq!(mcp, expected["mcp"]);
            if offset == 3 {
                // A fixture-owned edit between the approved page and envelope
                // must not make an old body projection a current result.
                let old: String = store
                    .connection
                    .query_row("SELECT body FROM messages WHERE rowid=10", [], |row| {
                        row.get(0)
                    })
                    .unwrap();
                store.connection.execute_batch("PRAGMA query_only=OFF; UPDATE messages SET body=NULL WHERE rowid=10; PRAGMA query_only=ON;").unwrap();
                refused(store.compose_private_combined_http(
                    &admitted,
                    &page,
                    request(),
                    &query,
                    Some(response()),
                ));
                store
                    .connection
                    .execute_batch("PRAGMA query_only=OFF;")
                    .unwrap();
                store
                    .connection
                    .execute("UPDATE messages SET body=?1 WHERE rowid=10", params![old])
                    .unwrap();
                store
                    .connection
                    .execute_batch("PRAGMA query_only=ON;")
                    .unwrap();
            }
        } else {
            refused(reply);
        }
    }
}
