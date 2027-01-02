use super::*;

fn catalogue(db: &Connection) -> Vec<(String, String, Option<String>)> {
    let mut statement = db
        .prepare("SELECT name,type,sql FROM main.sqlite_schema ORDER BY rowid")
        .unwrap();
    let rows = statement
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .unwrap();
    rows.collect::<rusqlite::Result<_>>().unwrap()
}

#[test]
fn separate_empty_pairs_keep_intervening_base_order_and_rollback() {
    let mut db = Connection::open_in_memory().unwrap();
    let mut tx = db.transaction().unwrap();
    assert_eq!(stage_identity_reply_rules_bases(&mut tx).unwrap(), 2);
    tx.execute_batch("CREATE TABLE toy_intervening(v TEXT)")
        .unwrap();
    assert_eq!(stage_enrollment_channel_routes_bases(&mut tx).unwrap(), 2);
    let first = catalogue(&tx);
    let order = first
        .iter()
        .filter(|(_, _, sql)| sql.is_some())
        .map(|(name, _, _)| name.as_str())
        .collect::<Vec<_>>();
    assert_eq!(
        order,
        vec![
            "identities",
            "reply_rules",
            "toy_intervening",
            "legacy_default_account_enrollments",
            "channel_routes"
        ]
    );
    assert_eq!(stage_identity_reply_rules_bases(&mut tx).unwrap(), 0);
    assert_eq!(stage_enrollment_channel_routes_bases(&mut tx).unwrap(), 0);
    assert_eq!(catalogue(&tx), first);
    tx.rollback().unwrap();
    assert!(catalogue(&db).is_empty());
}

#[test]
fn compatible_existing_shape_is_left_unchanged() {
    let mut db = Connection::open_in_memory().unwrap();
    db.execute_batch(
        "CREATE TABLE identities(user_id TEXT NOT NULL,source TEXT NOT NULL,
       external_id TEXT NOT NULL,identity_id TEXT NOT NULL,display_name TEXT NOT NULL,
       PRIMARY KEY(user_id,source,external_id))",
    )
    .unwrap();
    let before = catalogue(&db);
    let mut tx = db.transaction().unwrap();
    assert_eq!(stage_identity_reply_rules_bases(&mut tx).unwrap(), 1);
    for row in &before {
        assert!(catalogue(&tx).contains(row));
    }
    tx.rollback().unwrap();
    assert_eq!(catalogue(&db), before);
}

#[test]
fn wrong_owner_key_or_missing_enrollment_constraint_refuses_whole_pair() {
    for ddl in [
       "CREATE TABLE reply_rules(user_id TEXT NOT NULL,identity_id TEXT NOT NULL,source TEXT NOT NULL,
        route_id TEXT NOT NULL,response_mode TEXT NOT NULL,PRIMARY KEY(identity_id,user_id,source))",
       "CREATE VIEW reply_rules AS SELECT 1",
    ] {
        let mut db=Connection::open_in_memory().unwrap();
        db.execute_batch(ddl).unwrap();
        let before=catalogue(&db);
        let mut tx=db.transaction().unwrap();
        assert!(matches!(stage_identity_reply_rules_bases(&mut tx),Err(IdentityRuleRouteBaseError::IncompatibleObject("reply_rules"))));
        assert_eq!(catalogue(&tx),before);
    }
    let mut db = Connection::open_in_memory().unwrap();
    db.execute_batch(
        "CREATE TABLE legacy_default_account_enrollments(user_id TEXT NOT NULL,
        provider TEXT NOT NULL,PRIMARY KEY(user_id,provider))",
    )
    .unwrap();
    let before = catalogue(&db);
    let mut tx = db.transaction().unwrap();
    assert!(matches!(
        stage_enrollment_channel_routes_bases(&mut tx),
        Err(IdentityRuleRouteBaseError::IncompatibleObject(
            "legacy_default_account_enrollments"
        ))
    ));
    assert_eq!(catalogue(&tx), before);
}

#[test]
fn attached_schema_refuses_each_pair() {
    let mut db = Connection::open_in_memory().unwrap();
    db.execute_batch("ATTACH ':memory:' AS toy_extra").unwrap();
    let mut tx = db.transaction().unwrap();
    assert!(matches!(
        stage_identity_reply_rules_bases(&mut tx),
        Err(IdentityRuleRouteBaseError::NotIsolated)
    ));
    assert!(matches!(
        stage_enrollment_channel_routes_bases(&mut tx),
        Err(IdentityRuleRouteBaseError::NotIsolated)
    ));
    assert!(catalogue(&tx).is_empty());
}
