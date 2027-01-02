use super::super::{CONVERSATIONS_INITIAL, MESSAGES_INITIAL};
use super::*;
use rusqlite::Connection;

fn metadata<'a>(name: &'a str, sql: &'a str) -> OldTableMetadata<'a> {
    OldTableMetadata {
        name,
        create_sql: sql,
        has_extra_dependencies: false,
    }
}

#[test]
fn recognized_builder_keeps_unbound_parameter_and_fixed_sequence() {
    let conversation = format!("CREATE TABLE conversations {CONVERSATIONS_INITIAL}");
    let message = format!("CREATE TABLE messages {MESSAGES_INITIAL}");
    let catalogue = [
        metadata("conversations", &conversation),
        metadata("messages", &message),
    ];
    let plan = build_blocked_legacy_sql(&catalogue, false).unwrap();
    assert_eq!(plan.step_count(), 5);
    assert!(plan
        .missing()
        .contains(&LegacyBlocker::VerifiedWritableOwnerMissing));
    assert_eq!(
        plan.steps[0],
        FixedStep::Rename("ALTER TABLE main.conversations RENAME TO legacy_conversations".into())
    );
    assert_eq!(plan.steps[2], FixedStep::StageCurrentDataBase);
    let FixedStep::CopyWithProof {
        copy,
        lossless,
        conditional_drop,
        ..
    } = &plan.steps[3]
    else {
        panic!("copy plan")
    };
    assert!(copy.contains(
        "SELECT ?1,id,conversation_key,route_id,source,sender,NULL,'approve',updated_at"
    ));
    assert!(lossless.contains("EXCEPT"));
    assert_eq!(conditional_drop, "DROP TABLE main.legacy_conversations");
    assert_eq!(plan.savepoint, "SAVEPOINT userio_legacy_ordinary");
    assert_eq!(plan.rollback_to, "ROLLBACK TO userio_legacy_ordinary");
    assert_eq!(plan.release, "RELEASE userio_legacy_ordinary");
}

#[test]
fn credential_table_and_unknown_shape_refuse() {
    let conversation = format!("CREATE TABLE conversations {CONVERSATIONS_INITIAL}");
    assert!(matches!(
        build_blocked_legacy_sql(&[metadata("conversations", &conversation)], true),
        Err(FixedConversionError::CredentialBearingProviderTablePresent)
    ));
    assert!(matches!(
        build_blocked_legacy_sql(
            &[metadata(
                "conversations",
                "CREATE TABLE conversations(unexpected TEXT)"
            )],
            false
        ),
        Err(FixedConversionError::Shape(
            LegacyPlanError::UnsupportedShape(LegacyTable::Conversations)
        ))
    ));
}

#[test]
fn synthetic_templates_copy_losslessly_and_rollback_outer_scope() {
    let mut db = Connection::open_in_memory().unwrap();
    let old = format!("CREATE TABLE conversations {CONVERSATIONS_INITIAL}");
    db.execute_batch(&old).unwrap();
    db.execute("INSERT INTO conversations VALUES('fictional-id','fictional-key','route','fixture','sender',1)",[]).unwrap();
    let plan = build_blocked_legacy_sql(&[metadata("conversations", &old)], false).unwrap();
    let tx = db.transaction().unwrap();
    tx.execute_batch(plan.savepoint).unwrap();
    let FixedStep::Rename(rename) = &plan.steps[0] else {
        panic!("rename plan")
    };
    tx.execute_batch(rename).unwrap();
    // Fictional destination shape only; no actual runtime owner or executor.
    tx.execute_batch("CREATE TABLE conversations(user_id TEXT NOT NULL,id TEXT NOT NULL,conversation_key TEXT NOT NULL,route_id TEXT NOT NULL,source TEXT NOT NULL,sender TEXT NOT NULL,identity_id TEXT,response_mode TEXT NOT NULL DEFAULT 'approve',updated_at REAL NOT NULL,PRIMARY KEY(user_id,id),UNIQUE(user_id,conversation_key))").unwrap();
    let FixedStep::CopyWithProof {
        target_empty,
        copy,
        lossless,
        conditional_drop,
    } = &plan.steps[2]
    else {
        panic!("copy plan")
    };
    assert!(tx
        .query_row(target_empty, [], |r| r.get::<_, bool>(0))
        .unwrap());
    tx.execute(copy, ["fictional-owner"]).unwrap();
    assert!(tx
        .query_row(lossless, ["fictional-owner"], |r| r.get::<_, bool>(0))
        .unwrap());
    tx.execute_batch(conditional_drop).unwrap();
    tx.execute_batch(plan.rollback_to).unwrap();
    tx.execute_batch(plan.release).unwrap();
    tx.rollback().unwrap();
    assert_eq!(
        db.query_row("SELECT id FROM conversations", [], |row| row
            .get::<_, String>(0))
            .unwrap(),
        "fictional-id"
    );
}
