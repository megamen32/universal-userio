use super::*;

fn fixture(db: &mut Connection) {
    let mut tx = db.transaction().unwrap();
    crate::ordinary_message_base_schema::stage_ordinary_message_base(&tx).unwrap();
    crate::conversation_schema_migration::migrate_conversation_account_ref_schema(&mut tx).unwrap();
    crate::conversation_schema_migration::migrate_conversation_schema(&mut tx).unwrap();
    crate::contact_draft_base_schema::create_contact_draft_base(&mut tx).unwrap();
    crate::search_relational_base_schema::stage_search_relational_base_schema(&mut tx).unwrap();
    crate::search_document_base_schema::create_search_document_base(&mut tx).unwrap();
    tx.commit().unwrap();
}

fn version(db: &Connection) -> i64 {
    db.query_row("PRAGMA main.schema_version", [], |r| r.get(0))
        .unwrap()
}

fn docs(db: &Connection) -> Vec<(String, String)> {
    let mut s = db
        .prepare("SELECT user_id,text FROM search_documents ORDER BY user_id")
        .unwrap();
    let rows = s.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
    rows.collect::<rusqlite::Result<Vec<_>>>().unwrap()
}

#[test]
fn fictional_owner_isolation_and_existing_derivation() {
    let mut db = Connection::open_in_memory().unwrap();
    fixture(&mut db);
    let mut tx = db.transaction().unwrap();
    stage_contact_search_triggers(&mut tx).unwrap();
    let v = version(&tx);
    stage_contact_search_triggers(&mut tx).unwrap();
    assert_eq!(version(&tx), v);
    tx.execute_batch("INSERT INTO conversations(user_id,id,conversation_key,route_id,source,sender,identity_id,updated_at,account_ref,peer_id)
        VALUES ('fictional-a','chat','key','route','max','toy sender a','',1,'local-a','peer'),
               ('fictional-b','chat','key','route','max','toy sender b','',1,'local-a','peer');
        INSERT INTO contact_names(user_id,source,sender,name,updated_at)
        VALUES ('fictional-a','max','chat:local-a:peer','toy alias a',1);
        INSERT INTO search_profiles(user_id,conversation_id,username,first_name,last_name,phone)
        VALUES ('fictional-b','chat','toy profile b','','','');").unwrap();
    assert_eq!(
        docs(&tx),
        vec![
            ("fictional-a".into(), "toy sender a toy alias a".into()),
            ("fictional-b".into(), "toy sender b toy profile b".into())
        ]
    );
    tx.execute_batch("UPDATE search_profiles SET first_name='toy given' WHERE user_id='fictional-b'; UPDATE conversations SET sender='toy changed a' WHERE user_id='fictional-a'").unwrap();
    assert_eq!(
        docs(&tx),
        vec![
            ("fictional-a".into(), "toy changed a toy alias a".into()),
            (
                "fictional-b".into(),
                "toy sender b toy profile b toy given".into()
            )
        ]
    );
    tx.execute_batch(
        "UPDATE contact_names SET name='toy revised a' WHERE user_id='fictional-a';
        DELETE FROM search_profiles WHERE user_id='fictional-b'",
    )
    .unwrap();
    assert_eq!(
        docs(&tx),
        vec![
            ("fictional-a".into(), "toy changed a toy revised a".into()),
            ("fictional-b".into(), "toy sender b".into())
        ]
    );
    tx.execute_batch("DELETE FROM contact_names WHERE user_id='fictional-a'")
        .unwrap();
    assert_eq!(
        docs(&tx),
        vec![
            ("fictional-a".into(), "toy changed a".into()),
            ("fictional-b".into(), "toy sender b".into())
        ]
    );
    tx.execute_batch("DELETE FROM conversations WHERE user_id='fictional-a'")
        .unwrap();
    assert_eq!(
        docs(&tx),
        vec![("fictional-b".into(), "toy sender b".into())]
    );
}

#[test]
fn no_initial_population_and_outer_rollback() {
    let mut db = Connection::open_in_memory().unwrap();
    fixture(&mut db);
    db.execute_batch("INSERT INTO conversations(user_id,id,conversation_key,route_id,source,sender,identity_id,updated_at) VALUES ('fictional-a','chat','key','route','local','toy existing','',1)").unwrap();
    let mut tx = db.transaction().unwrap();
    stage_contact_search_triggers(&mut tx).unwrap();
    assert!(docs(&tx).is_empty());
    assert!(validate_catalogue(&tx).unwrap());
    tx.rollback().unwrap();
    assert!(!validate_catalogue(&db).unwrap());
}

#[test]
fn wrong_or_partial_triggers_refused_without_changes() {
    let mut db = Connection::open_in_memory().unwrap();
    fixture(&mut db);
    db.execute_batch(TRIGGERS[0].1).unwrap();
    let mut tx = db.transaction().unwrap();
    let v = version(&tx);
    assert!(matches!(
        stage_contact_search_triggers(&mut tx),
        Err(ContactSearchTriggerError::Incompatible)
    ));
    assert_eq!(version(&tx), v);
}

#[test]
fn missing_required_structure_refused() {
    let mut db = Connection::open_in_memory().unwrap();
    let mut tx = db.transaction().unwrap();
    let v = version(&tx);
    assert!(matches!(
        stage_contact_search_triggers(&mut tx),
        Err(ContactSearchTriggerError::Incompatible)
    ));
    assert_eq!(version(&tx), v);
}
