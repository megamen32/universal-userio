use super::*;
use rusqlite::params;

fn fixture() -> Connection {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(include_str!(
        "../tests/fixtures/attachment_metadata_schema_legacy.sql"
    ))
    .unwrap();
    db
}

fn schema_version(db: &Connection) -> i64 {
    db.query_row("PRAGMA main.schema_version", [], |r| r.get(0))
        .unwrap()
}

type BaseRow = (
    String,
    String,
    String,
    i64,
    String,
    String,
    String,
    Option<i64>,
    Option<String>,
    Option<String>,
    Option<String>,
);
fn base_rows(db: &Connection) -> Vec<BaseRow> {
    let mut statement = db.prepare("SELECT user_id,source,message_id,idx,kind,content_type,filename,size,src,attachment_id,provider_ref FROM message_attachments ORDER BY user_id,idx").unwrap();
    let rows = statement
        .query_map([], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
                r.get(6)?,
                r.get(7)?,
                r.get(8)?,
                r.get(9)?,
                r.get(10)?,
            ))
        })
        .unwrap();
    rows.collect::<rusqlite::Result<Vec<_>>>().unwrap()
}

#[test]
fn oldest_schema_adds_only_null_metadata_and_current_schema_no_change() {
    let mut db = fixture();
    let before = base_rows(&db);
    let changes: i64 = db
        .query_row("SELECT total_changes()", [], |r| r.get(0))
        .unwrap();
    assert_eq!(
        migrate_existing_attachment_metadata_schema(&mut db).unwrap(),
        4
    );
    assert_eq!(base_rows(&db), before);
    assert_eq!(
        db.query_row("SELECT total_changes()", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        changes
    );
    let nulls: i64 = db.query_row("SELECT count(*) FROM message_attachments WHERE transcript IS NULL AND transcription_status IS NULL AND transcription_model IS NULL AND provider_media_id IS NULL",[],|r|r.get(0)).unwrap();
    assert_eq!(nulls, 2);
    let version = schema_version(&db);
    assert_eq!(
        migrate_existing_attachment_metadata_schema(&mut db).unwrap(),
        0
    );
    assert_eq!(schema_version(&db), version);
    assert_eq!(base_rows(&db), before);
}

#[test]
fn partial_legacy_metadata_survives_and_old_named_columns_remain_usable() {
    let mut db = fixture();
    db.execute_batch("ALTER TABLE message_attachments ADD COLUMN transcript TEXT; ALTER TABLE message_attachments ADD COLUMN transcription_status TEXT; ALTER TABLE message_attachments ADD COLUMN transcription_model TEXT; UPDATE message_attachments SET transcript='fictional-note',transcription_status='fixture' WHERE user_id='fictional-owner-a';").unwrap();
    assert_eq!(
        migrate_existing_attachment_metadata_schema(&mut db).unwrap(),
        1
    );
    let existing: (String,String,Option<String>) = db.query_row("SELECT transcript,transcription_status,provider_media_id FROM message_attachments WHERE user_id='fictional-owner-a'",[],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).unwrap();
    assert_eq!(existing, ("fictional-note".into(), "fixture".into(), None));
    db.execute("INSERT OR REPLACE INTO message_attachments
        (user_id,source,message_id,idx,kind,content_type,filename,size,src,attachment_id,provider_ref,
        transcript,transcription_status,transcription_model) VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
        params!["fictional-owner-a","fictional-channel","fictional-message",0,"document","application/octet-stream","fictional-old-client.bin",Option::<i64>::None,Option::<String>::None,Option::<String>::None,Option::<String>::None,"fictional-old-note","fixture",Option::<String>::None]).unwrap();
    let old: (String,Option<String>) = db.query_row("SELECT transcript,provider_media_id FROM message_attachments WHERE user_id='fictional-owner-a'",[],|r|Ok((r.get(0)?,r.get(1)?))).unwrap();
    assert_eq!(old, ("fictional-old-note".into(), None));
    let foreign: String = db
        .query_row(
            "SELECT filename FROM message_attachments WHERE user_id='fictional-owner-b'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(foreign, "fictional-two.bin");
}

#[test]
fn late_wrong_nullable_shape_rolls_back_earlier_additions() {
    for change in [
        "ALTER TABLE message_attachments ADD COLUMN provider_media_id INTEGER",
        "ALTER TABLE message_attachments ADD COLUMN provider_media_id TEXT NOT NULL DEFAULT ''",
    ] {
        let mut db = fixture();
        db.execute_batch(change).unwrap();
        let before = base_rows(&db);
        let version = schema_version(&db);
        assert!(matches!(
            migrate_existing_attachment_metadata_schema(&mut db),
            Err(AttachmentMetadataSchemaError::IncompatibleColumn(
                "provider_media_id"
            ))
        ));
        for &(name, _) in &ADDITIVE_COLUMNS[..3] {
            assert!(column(&db, name).unwrap().is_none());
        }
        assert_eq!(schema_version(&db), version);
        assert_eq!(base_rows(&db), before);
        assert!(db.is_autocommit());
    }
}

#[test]
fn temp_shadow_or_incompatible_owner_shape_refuses_before_alter() {
    let mut shadow = fixture();
    shadow
        .execute_batch("CREATE TEMP TABLE message_attachments(transcript TEXT);")
        .unwrap();
    let version = schema_version(&shadow);
    assert!(matches!(
        migrate_existing_attachment_metadata_schema(&mut shadow),
        Err(AttachmentMetadataSchemaError::IncompatibleTable)
    ));
    assert_eq!(schema_version(&shadow), version);
    let mut wrong = Connection::open_in_memory().unwrap();
    wrong.execute_batch("CREATE TABLE message_attachments(user_id TEXT NOT NULL,source TEXT NOT NULL,message_id TEXT NOT NULL,idx INTEGER NOT NULL,kind TEXT NOT NULL,content_type TEXT NOT NULL,filename TEXT NOT NULL,size INTEGER,src TEXT,attachment_id TEXT,provider_ref TEXT,PRIMARY KEY(source,user_id,message_id,idx));").unwrap();
    assert!(matches!(
        migrate_existing_attachment_metadata_schema(&mut wrong),
        Err(AttachmentMetadataSchemaError::IncompatibleColumn("user_id"))
    ));
    assert!(column(&wrong, "transcript").unwrap().is_none());
}

#[test]
fn exact_metadata_uses_existing_caller_transaction_and_rolls_back() {
    let mut db = Connection::open_in_memory().unwrap();
    db.execute_batch(
        "CREATE TABLE message_attachments(
       user_id TEXT NOT NULL,source TEXT NOT NULL,message_id TEXT NOT NULL,
       idx INTEGER NOT NULL,kind TEXT NOT NULL,content_type TEXT NOT NULL,filename TEXT NOT NULL,
       size INTEGER,src TEXT,attachment_id TEXT,provider_ref TEXT,
       PRIMARY KEY(user_id,source,message_id,idx))",
    )
    .unwrap();
    let mut tx = db.transaction().unwrap();
    assert_eq!(stage_attachment_metadata_schema(&mut tx).unwrap(), 4);
    assert_eq!(stage_attachment_metadata_schema(&mut tx).unwrap(), 0);
    tx.rollback().unwrap();
    let count:i64=db.query_row("SELECT count(*) FROM pragma_table_info('message_attachments')
       WHERE name IN ('transcript','transcription_status','transcription_model','provider_media_id')",
       [],|r|r.get(0)).unwrap();
    assert_eq!(count, 0);
}
