use super::*;

fn version(db: &Connection) -> i64 {
    db.query_row("PRAGMA main.schema_version", [], |r| r.get(0))
        .unwrap()
}
fn exists(db: &Connection) -> bool {
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM main.sqlite_schema WHERE name=?1)",
        [NAME],
        |r| r.get(0),
    )
    .unwrap()
}

#[test]
fn fresh_exact_metadata_and_repeat_without_outer_commit() {
    let mut db = Connection::open_in_memory().unwrap();
    let mut tx = db.transaction().unwrap();
    stage_webhook_settings_base(&mut tx).unwrap();
    validate(&tx).unwrap();
    let v = version(&tx);
    stage_webhook_settings_base(&mut tx).unwrap();
    assert_eq!(version(&tx), v);
    assert!(!tx.is_autocommit());
    tx.rollback().unwrap();
    assert!(!exists(&db));
}

#[test]
fn compatible_existing_shape_is_unchanged() {
    let mut db = Connection::open_in_memory().unwrap();
    db.execute_batch(CREATE_WEBHOOK_SETTINGS).unwrap();
    let mut tx = db.transaction().unwrap();
    let v = version(&tx);
    stage_webhook_settings_base(&mut tx).unwrap();
    assert_eq!(version(&tx), v);
}

#[test]
fn incompatible_defaults_or_key_refused_without_rebuild() {
    for wrong in [
        CREATE_WEBHOOK_SETTINGS.replace(
            "enabled INTEGER NOT NULL DEFAULT 0",
            "enabled INTEGER NOT NULL DEFAULT 1",
        ),
        CREATE_WEBHOOK_SETTINGS.replace("user_id TEXT PRIMARY KEY", "user_id TEXT"),
        CREATE_WEBHOOK_SETTINGS.replace("last_attempt_at REAL", "last_attempt_at REAL NOT NULL"),
    ] {
        let mut db = Connection::open_in_memory().unwrap();
        db.execute_batch(&wrong).unwrap();
        let mut tx = db.transaction().unwrap();
        let v = version(&tx);
        assert!(matches!(
            stage_webhook_settings_base(&mut tx),
            Err(WebhookSettingsBaseError::Incompatible)
        ));
        assert_eq!(version(&tx), v);
        assert!(!tx.is_autocommit());
    }
}
