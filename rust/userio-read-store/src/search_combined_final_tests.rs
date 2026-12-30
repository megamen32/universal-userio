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
