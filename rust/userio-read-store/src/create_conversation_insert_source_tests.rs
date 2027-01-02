use super::*;
use crate::{
    create_conversation_key_candidate::{prepare_create_key, CreateConversationLexemes},
    AdmittedOwner,
};
use rusqlite::{params, Connection};

fn lex() -> CreateConversationLexemes<'static> {
    CreateConversationLexemes {
        source: "local",
        sender: "Fictional-Marker",
        sender_folded: "fictional-marker",
        account_ref: "fictional-account",
        peer_id: "fictional-peer",
    }
}
#[test]
fn metadata_exact_defaults_and_labels_not_authority() {
    let owner = AdmittedOwner::from_admission("fictional-owner").unwrap();
    let prepared = prepare_create_key(&owner, lex()).unwrap();
    for label in [None, Some("")] {
        let facts = prepared.insert_metadata(label, 17.5).unwrap();
        assert_eq!(
            facts,
            InsertMetadata {
                owner: "fictional-owner",
                key: "local:Fictional-Marker",
                route_label: "local",
                source: "local",
                sender: "Fictional-Marker",
                identity_id: None,
                response_mode: "approve",
                observed_at: 17.5
            }
        );
    }
    assert_eq!(
        prepared
            .insert_metadata(Some(" fictional-label "), 17.5)
            .unwrap()
            .route_label,
        " fictional-label "
    );
    assert!(prepared.insert_metadata(None, f64::NAN).is_err());
    assert!(prepared.insert_metadata(None, f64::INFINITY).is_err());
}

#[test]
fn exact_statement_in_fictional_caller_transaction_and_rollback() {
    let mut db = Connection::open_in_memory().unwrap();
    db.execute_batch("CREATE TABLE conversations(user_id TEXT NOT NULL,id TEXT NOT NULL,conversation_key TEXT NOT NULL,route_id TEXT NOT NULL,source TEXT NOT NULL,sender TEXT NOT NULL,identity_id TEXT,response_mode TEXT NOT NULL,updated_at REAL NOT NULL,PRIMARY KEY(user_id,id),UNIQUE(user_id,conversation_key))").unwrap();
    let tx = db.transaction().unwrap();
    let owner = AdmittedOwner::from_admission("fictional-owner").unwrap();
    let prepared = prepare_create_key(&owner, lex()).unwrap();
    let facts = prepared.insert_metadata(None, 17.5).unwrap();
    let insert = |owner: &str, id: &str, key: &str| {
        tx.execute(
            INSERT_CONVERSATION,
            params![
                owner,
                id,
                key,
                facts.route_label,
                facts.source,
                facts.sender,
                facts.observed_at
            ],
        )
        .unwrap()
    };
    assert_eq!(insert(facts.owner, "fictional-id", facts.key), 1);
    // Duplicate existing key and same-owner id collision both ignore; neither
    // row count establishes that an unrelated proposed id was actually created.
    assert_eq!(insert(facts.owner, "other-fictional-id", facts.key), 0);
    assert_eq!(
        insert(facts.owner, "fictional-id", "other-fictional-key"),
        0
    );
    assert_eq!(
        insert("foreign-fictional-owner", "fictional-id", facts.key),
        1
    );
    let observed:(String,String,Option<String>,String,f64)=tx.query_row(
        "SELECT id,route_id,identity_id,response_mode,updated_at FROM conversations WHERE user_id=?1 AND conversation_key=?2",
        params![facts.owner,facts.key],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?))).unwrap();
    assert_eq!(
        observed,
        (
            "fictional-id".into(),
            "local".into(),
            None,
            "approve".into(),
            17.5
        )
    );
    tx.rollback().unwrap();
    assert_eq!(
        db.query_row("SELECT COUNT(*) FROM conversations", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        0
    );
}
