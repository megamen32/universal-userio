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
        CombinedProjectionRow::BodyProjected { document_id, hit } =>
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
