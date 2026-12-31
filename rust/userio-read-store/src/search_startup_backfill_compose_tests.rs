use super::super::{
    begin_search_normalization_custody,
    search_existing_init_observation::tests::fixture as lexical_fixture,
};
use super::*;
use crate::{
    configured_auth_match::configured_service_match,
    configured_owner_principal::VerifiedConfiguredOwner, ReadStore,
};
use rusqlite::Connection;

fn owner_fixture() -> ReadStore {
    let connection = Connection::open_in_memory().unwrap();
    connection.execute_batch("CREATE TABLE users(id TEXT,username TEXT,role TEXT,created_at REAL);
        CREATE TABLE settings(key TEXT,value TEXT);
        INSERT INTO users VALUES('fixture-owner','fixture-display','owner',1);
        INSERT INTO settings VALUES('service_owner_user_id','fixture-owner'); PRAGMA query_only=ON;").unwrap();
    ReadStore { connection }
}
fn verified(store: &ReadStore) -> VerifiedConfiguredOwner<'_> {
    let token = "fictional-lexical-startup";
    let receipt = configured_service_match(&format!("Bearer {token}"), token)
        .unwrap()
        .unwrap();
    store.observe_configured_owner(receipt).unwrap()
}
fn contact<'a>(owner: &'a str) -> Contact<'a> {
    Contact {
        owner,
        id: "fixture-chat",
        source: "sms",
        sender: "Fixture Sender",
        identity: None,
        account: "",
        peer: "",
    }
}
fn facts<'a>(
    limit: i64,
    contacts: &'a [Contact<'a>],
    messages: &'a [Message<'a>],
) -> ProjectedLexicalBackfillFacts<'a> {
    ProjectedLexicalBackfillFacts {
        requested_limit: limit,
        contacts,
        names: &[],
        profiles: &[],
        messages,
        existing_documents: &[],
    }
}

#[test]
fn literal_zero_same_catalogue_reuses_bounded_plan_and_withholds_even_short_marker() {
    let store = owner_fixture();
    let retained = verified(&store);
    let seen = retained.observe_earliest_bootstrap(&store).unwrap();
    let mut db = lexical_fixture();
    db.execute(
        "INSERT INTO search_index_state VALUES('text_backfill_complete','0')",
        [],
    )
    .unwrap();
    let custody = begin_search_normalization_custody(&mut db).unwrap();
    let contacts = [contact("fixture-owner")];
    let messages = [Message {
        owner: "fixture-owner",
        conversation: "fixture-chat",
        rowid: 8,
        sender: "fictional sender",
        body: "fictional body",
        deleted: false,
    }];
    for (limit, expected, count) in [(0, 1, 1), (10001, 10000, 2)] {
        let proposal = custody
            .propose_existing_lexical_backfill(&seen, &facts(limit, &contacts, &messages))
            .unwrap();
        let LexicalStartupBranch::Candidates {
            effective_limit,
            candidates,
        } = proposal.branch
        else {
            panic!("bounded candidate branch")
        };
        assert_eq!(effective_limit, expected);
        assert_eq!(candidates.len(), count);
        assert!(matches!(candidates[0], Candidate::Contact { .. }));
        assert_eq!(
            proposal.marker,
            LexicalMarkerDisposition::WithheldUntilCompleteGlobalCorpusAndConfirmedEffects
        );
        assert_eq!(proposal.missing, MISSING);
    }
    custody.close().unwrap();
    assert_eq!(
        db.query_row(
            "SELECT value FROM search_index_state WHERE key='text_backfill_complete'",
            [],
            |row| row.get::<_, String>(0)
        )
        .unwrap(),
        "0"
    );
}

#[test]
fn marker_one_or_missing_structure_writer_branch_never_plans_corpus() {
    let store = owner_fixture();
    let retained = verified(&store);
    let seen = retained.observe_earliest_bootstrap(&store).unwrap();
    let foreign = [contact("foreign-owner")];
    for marker in [Some("1"), None, Some("bad")] {
        let mut db = lexical_fixture();
        if let Some(marker) = marker {
            db.execute(
                "INSERT INTO search_index_state VALUES('text_backfill_complete',?1)",
                [marker],
            )
            .unwrap();
        }
        let custody = begin_search_normalization_custody(&mut db).unwrap();
        let proposal = custody
            .propose_existing_lexical_backfill(&seen, &facts(10, &foreign, &[]))
            .unwrap();
        if marker == Some("1") {
            assert!(matches!(
                proposal.branch,
                LexicalStartupBranch::ExistingMarkerObservedNoWork
            ));
            assert_eq!(
                proposal.marker,
                LexicalMarkerDisposition::ExistingOneObservedNoWrite
            );
        } else {
            assert!(matches!(
                proposal.branch,
                LexicalStartupBranch::WriterNeeded(_)
            ));
            assert_eq!(
                proposal.marker,
                LexicalMarkerDisposition::NoWriteNeedsStructureWriter
            );
        }
        assert_eq!(proposal.missing, MISSING);
        custody.close().unwrap();
    }
}

#[test]
fn marker_zero_foreign_projected_owner_refused_no_marker_write() {
    let store = owner_fixture();
    let retained = verified(&store);
    let seen = retained.observe_earliest_bootstrap(&store).unwrap();
    let mut db = lexical_fixture();
    db.execute(
        "INSERT INTO search_index_state VALUES('text_backfill_complete','0')",
        [],
    )
    .unwrap();
    let custody = begin_search_normalization_custody(&mut db).unwrap();
    let foreign = [contact("foreign-owner")];
    assert!(matches!(
        custody.propose_existing_lexical_backfill(&seen, &facts(2, &foreign, &[])),
        Err(LexicalStartupCompositionError::IncoherentProjection)
    ));
    custody.close().unwrap();
    assert_eq!(
        db.query_row(
            "SELECT value FROM search_index_state WHERE key='text_backfill_complete'",
            [],
            |row| row.get::<_, String>(0)
        )
        .unwrap(),
        "0"
    );
}
