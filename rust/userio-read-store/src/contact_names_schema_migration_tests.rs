use super::*;
use rusqlite::Connection;

const OLD_NULLABLE: &str =
    "CREATE TABLE contact_names(user_id TEXT,source TEXT,sender TEXT,name TEXT,updated_at REAL,
     PRIMARY KEY(user_id,source,sender));";
const OLD_REQUIRED: &str =
    "CREATE TABLE contact_names(user_id TEXT NOT NULL,source TEXT NOT NULL,sender TEXT NOT NULL,
     name TEXT NOT NULL,updated_at REAL NOT NULL,PRIMARY KEY(user_id,source,sender));";
const CURRENT_FRESH: &str =
    "CREATE TABLE contact_names(user_id TEXT NOT NULL,source TEXT NOT NULL,sender TEXT NOT NULL,
     name TEXT NOT NULL,updated_at REAL NOT NULL,is_explicit INTEGER NOT NULL DEFAULT 1,
     PRIMARY KEY(user_id,source,sender));";

fn fixture(schema: &str) -> Connection {
    let connection = Connection::open_in_memory().unwrap();
    connection.execute_batch(schema).unwrap();
    connection
}

fn has_explicit(connection: &Connection) -> bool {
    connection
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_xinfo('contact_names','main')
             WHERE name='is_explicit')",
            [],
            |row| row.get(0),
        )
        .unwrap()
}

fn label(connection: &Connection, sender: &str) -> (String, i64) {
    connection
        .query_row(
            "SELECT name,is_explicit FROM contact_names
             WHERE user_id='fictional-owner' AND source='telegram' AND sender=?1",
            [sender],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap()
}

#[test]
fn old_known_shapes_keep_existing_labels_add_synced_default_and_are_idempotent() {
    for old in [OLD_NULLABLE, OLD_REQUIRED] {
        let mut connection = fixture(old);
        connection
            .execute_batch(
                "INSERT INTO contact_names VALUES
                 ('fictional-owner','telegram','fixture-old','fictional-old-label',2),
                 ('fictional-other','telegram','fixture-old','fictional-other-label',3);",
            )
            .unwrap();
        let transaction = connection.transaction().unwrap();
        assert_eq!(
            migrate_contact_names_schema(&transaction).unwrap(),
            ContactNamesMigration::AddedSyncedDefault
        );
        assert_eq!(
            label(&transaction, "fixture-old"),
            ("fictional-old-label".to_owned(), 0)
        );
        let other: (String, i64) = transaction
            .query_row(
                "SELECT name,is_explicit FROM contact_names WHERE user_id='fictional-other'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(other, ("fictional-other-label".to_owned(), 0));
        transaction
            .execute_batch(
                "INSERT INTO contact_names(user_id,source,sender,name,updated_at)
                 VALUES('fictional-owner','telegram','fixture-new','fictional-synced-new',4);
                 INSERT INTO contact_names VALUES
                 ('fictional-owner','telegram','fixture-explicit','fictional-alias',5,1);",
            )
            .unwrap();
        assert_eq!(
            migrate_contact_names_schema(&transaction).unwrap(),
            ContactNamesMigration::AlreadyPresent(ContactNamesDefault::Synced)
        );
        transaction.commit().unwrap();
        let next_startup = connection.transaction().unwrap();
        assert_eq!(
            migrate_contact_names_schema(&next_startup).unwrap(),
            ContactNamesMigration::AlreadyPresent(ContactNamesDefault::Synced)
        );
        next_startup.commit().unwrap();
        assert_eq!(
            label(&connection, "fixture-new"),
            ("fictional-synced-new".to_owned(), 0)
        );
        assert_eq!(
            label(&connection, "fixture-explicit"),
            ("fictional-alias".to_owned(), 1)
        );
    }
}

#[test]
fn current_fresh_default_explicit_and_existing_synced_labels_are_preserved() {
    let mut connection = fixture(CURRENT_FRESH);
    connection
        .execute_batch(
            "INSERT INTO contact_names VALUES
         ('fictional-owner','telegram','fixture-synced','fictional-synced',1,0),
         ('fictional-owner','telegram','fixture-explicit','fictional-explicit',2,1);",
        )
        .unwrap();
    let transaction = connection.transaction().unwrap();
    assert_eq!(
        migrate_contact_names_schema(&transaction).unwrap(),
        ContactNamesMigration::AlreadyPresent(ContactNamesDefault::Explicit)
    );
    transaction
        .execute_batch(
            "INSERT INTO contact_names(user_id,source,sender,name,updated_at)
         VALUES('fictional-owner','telegram','fixture-new','fictional-new',3);",
        )
        .unwrap();
    transaction.commit().unwrap();
    assert_eq!(
        label(&connection, "fixture-synced"),
        ("fictional-synced".to_owned(), 0)
    );
    assert_eq!(
        label(&connection, "fixture-explicit"),
        ("fictional-explicit".to_owned(), 1)
    );
    assert_eq!(
        label(&connection, "fixture-new"),
        ("fictional-new".to_owned(), 1)
    );
}

#[test]
fn caller_owned_rollback_restores_shape_and_old_labels() {
    let mut connection = fixture(OLD_NULLABLE);
    connection
        .execute_batch(
            "INSERT INTO contact_names VALUES
         ('fictional-owner','telegram','fixture-old','fictional-before-rollback',2);",
        )
        .unwrap();
    {
        let transaction = connection.transaction().unwrap();
        assert_eq!(
            migrate_contact_names_schema(&transaction).unwrap(),
            ContactNamesMigration::AddedSyncedDefault
        );
        assert!(has_explicit(&transaction));
        transaction.rollback().unwrap();
    }
    assert!(!has_explicit(&connection));
    let before: String = connection
        .query_row(
            "SELECT name FROM contact_names WHERE user_id='fictional-owner'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(before, "fictional-before-rollback");
    let retry = connection.transaction().unwrap();
    assert_eq!(
        migrate_contact_names_schema(&retry).unwrap(),
        ContactNamesMigration::AddedSyncedDefault
    );
    retry.commit().unwrap();
    assert_eq!(
        label(&connection, "fixture-old"),
        ("fictional-before-rollback".to_owned(), 0)
    );
}

#[test]
fn unknown_or_missing_shape_and_attached_schema_are_refused() {
    use ContactNamesMigrationError::*;
    for (schema, expected) in [
        ("", MissingTable),
        ("CREATE TABLE contact_names(user_id TEXT,source TEXT,sender TEXT,name TEXT,updated_at REAL);", IncompatibleSchema),
        ("CREATE TABLE contact_names(user_id TEXT,source TEXT,sender TEXT,name TEXT,updated_at REAL,is_explicit INTEGER NOT NULL DEFAULT 2,PRIMARY KEY(user_id,source,sender));", IncompatibleSchema),
        ("CREATE TABLE contact_names(user_id TEXT,source TEXT,sender TEXT,name TEXT,updated_at REAL,extra TEXT,PRIMARY KEY(user_id,source,sender));", IncompatibleSchema),
    ] {
        let mut connection = fixture(schema);
        let transaction = connection.transaction().unwrap();
        assert_eq!(migrate_contact_names_schema(&transaction), Err(expected));
        transaction.rollback().unwrap();
    }

    let mut attached = fixture(OLD_REQUIRED);
    attached
        .execute_batch("ATTACH DATABASE ':memory:' AS fictional_extra")
        .unwrap();
    let transaction = attached.transaction().unwrap();
    assert_eq!(
        migrate_contact_names_schema(&transaction),
        Err(NotIsolatedTransaction)
    );
    assert!(!has_explicit(&transaction));
    transaction.rollback().unwrap();

    let mut shadowed = fixture(OLD_REQUIRED);
    shadowed
        .execute_batch("CREATE TEMP TABLE contact_names(name TEXT)")
        .unwrap();
    let transaction = shadowed.transaction().unwrap();
    assert_eq!(
        migrate_contact_names_schema(&transaction),
        Err(NotIsolatedTransaction)
    );
    assert!(!has_explicit(&transaction));
    transaction.rollback().unwrap();
}
