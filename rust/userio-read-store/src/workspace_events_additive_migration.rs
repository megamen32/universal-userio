//! Private, additive-only workspace event migration prerequisite. The earlier
//! data schema adds reconciled; the later policy migration adds eligible.
//! Neither that policy phase nor the actual writable schema owner is composed
//! here. Only a caller-owned fictional in-memory transaction is accepted.

use rusqlite::{OptionalExtension, Transaction};

const ADD_RECONCILED: &str =
    "ALTER TABLE main.workspace_events ADD COLUMN reconciled INTEGER NOT NULL DEFAULT 0";
const ADD_ELIGIBLE: &str =
    "ALTER TABLE main.workspace_events ADD COLUMN eligible INTEGER NOT NULL DEFAULT 0";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum AdditiveFlagsError {
    NotIsolatedTransaction,
    MissingTable,
    IncompatibleSchema,
    StorageUnavailable,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct WorkspaceFlagsStage {
    pub(crate) reconciled_added: bool,
    /// The future genuine policy phase must retain this fact in the same
    /// migration transaction. A second independent run cannot reconstruct it.
    pub(crate) eligible_added: bool,
}

struct Column {
    name: String,
    declared_type: String,
    not_null: i64,
    default_value: Option<String>,
    primary_key: i64,
    hidden: i64,
}

fn require_isolated_transaction(transaction: &Transaction<'_>) -> Result<(), AdditiveFlagsError> {
    if crate::migration_stage_effect_matches(transaction) {
        return Ok(());
    }
    use AdditiveFlagsError::*;
    if transaction.is_autocommit() {
        return Err(NotIsolatedTransaction);
    }
    let mut statement = transaction
        .prepare("PRAGMA database_list")
        .map_err(|_| StorageUnavailable)?;
    let mut rows = statement.query([]).map_err(|_| StorageUnavailable)?;
    let Some(row) = rows.next().map_err(|_| StorageUnavailable)? else {
        return Err(NotIsolatedTransaction);
    };
    let schema: String = row.get(1).map_err(|_| StorageUnavailable)?;
    let filename: String = row.get(2).map_err(|_| StorageUnavailable)?;
    if schema != "main"
        || !filename.is_empty()
        || rows.next().map_err(|_| StorageUnavailable)?.is_some()
    {
        return Err(NotIsolatedTransaction);
    }
    Ok(())
}

fn inspect_core(transaction: &Transaction<'_>) -> Result<Vec<Column>, AdditiveFlagsError> {
    use AdditiveFlagsError::*;
    let kind: Option<(String, i64, i64)> = transaction
        .query_row(
            "SELECT type,wr,strict FROM pragma_table_list('workspace_events')
             WHERE schema='main' AND name='workspace_events' COLLATE BINARY",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()
        .map_err(|_| StorageUnavailable)?;
    let Some((kind, without_rowid, strict)) = kind else {
        return Err(MissingTable);
    };
    if kind != "table" || without_rowid != 0 || strict != 0 {
        return Err(IncompatibleSchema);
    }

    let mut statement = transaction
        .prepare("PRAGMA main.table_xinfo(workspace_events)")
        .map_err(|_| StorageUnavailable)?;
    let columns = statement
        .query_map([], |row| {
            Ok(Column {
                name: row.get(1)?,
                declared_type: row.get(2)?,
                not_null: row.get(3)?,
                default_value: row.get(4)?,
                primary_key: row.get(5)?,
                hidden: row.get(6)?,
            })
        })
        .map_err(|_| StorageUnavailable)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(|_| StorageUnavailable)?;

    // Verify only the known core event identity. Later ordinary columns are
    // left untouched and this prerequisite cannot certify the full schema.
    const BASE: [(&str, &str, i64, i64); 5] = [
        ("seq", "INTEGER", 0, 1),
        ("user_id", "TEXT", 1, 0),
        ("source", "TEXT", 1, 0),
        ("message_id", "TEXT", 1, 0),
        ("conversation_id", "TEXT", 1, 0),
    ];
    for (name, declared_type, not_null, primary_key) in BASE {
        let column = columns
            .iter()
            .find(|c| c.name == name)
            .ok_or(IncompatibleSchema)?;
        if !column
            .declared_type
            .trim()
            .eq_ignore_ascii_case(declared_type)
            || column.not_null != not_null
            || column.primary_key != primary_key
            || column.default_value.is_some()
            || column.hidden != 0
        {
            return Err(IncompatibleSchema);
        }
    }

    // Existing legacy UNIQUE(user_id,source,message_id) must still be a
    // real ordinary constraint, not a partial or unrelated standalone index.
    let uniqueness: Option<(i64, String, i64)> = transaction
        .query_row(
            r#"SELECT "unique",origin,partial FROM pragma_index_list('workspace_events','main')
               WHERE name='sqlite_autoindex_workspace_events_1'"#,
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()
        .map_err(|_| StorageUnavailable)?;
    if uniqueness != Some((1, "u".to_owned(), 0)) {
        return Err(IncompatibleSchema);
    }
    let mut key_statement = transaction.prepare(
        r#"SELECT name,coll,"desc" FROM pragma_index_xinfo('sqlite_autoindex_workspace_events_1','main')
           WHERE "key"=1 ORDER BY seqno"#,
    ).map_err(|_| StorageUnavailable)?;
    let identity = key_statement
        .query_map([], |row| {
            Ok((
                row.get::<_, Option<String>>(0)?,
                row.get::<_, Option<String>>(1)?,
                row.get::<_, i64>(2)?,
            ))
        })
        .map_err(|_| StorageUnavailable)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(|_| StorageUnavailable)?;
    if identity.len() != 3
        || !identity
            .iter()
            .zip(["user_id", "source", "message_id"])
            .all(|((name, collation, reverse), expected)| {
                name.as_deref() == Some(expected)
                    && collation.as_deref() == Some("BINARY")
                    && *reverse == 0
            })
    {
        return Err(IncompatibleSchema);
    }
    Ok(columns)
}

fn flag_present(columns: &[Column], name: &str) -> Result<bool, AdditiveFlagsError> {
    // SQLite column names are case-insensitive; a noncanonical alias is not
    // a missing flag and must never trigger the corresponding ADD.
    let Some(column) = columns.iter().find(|c| c.name.eq_ignore_ascii_case(name)) else {
        return Ok(false);
    };
    if column.name != name
        || !column.declared_type.trim().eq_ignore_ascii_case("INTEGER")
        || column.not_null != 1
        || column.primary_key != 0
        || column.hidden != 0
        || column.default_value.as_deref() != Some("0")
    {
        return Err(AdditiveFlagsError::IncompatibleSchema);
    }
    Ok(true)
}

/// Exact earlier _data_schema phase: only reconciled is added. Eligible
/// belongs to the later workspace policy phase and is never added here.
/// Existing flag shapes are validated without reading values.
pub(crate) fn stage_workspace_reconciled_flag(
    transaction: &Transaction<'_>,
) -> Result<bool, AdditiveFlagsError> {
    require_isolated_transaction(transaction)?;
    let columns = inspect_core(transaction)?;
    let added = !flag_present(&columns, "reconciled")?;
    // Refuse malformed existing eligible metadata, but never create it.
    flag_present(&columns, "eligible")?;
    if added {
        transaction
            .execute_batch(ADD_RECONCILED)
            .map_err(|_| AdditiveFlagsError::StorageUnavailable)?;
    }
    Ok(added)
}

/// Stage only the exact additive DDL. Existing flag values are never read or
/// changed. Old rows acquire the legacy default 0. No classification/backfill,
/// policy receipt, event activation or global schema phase is established.
/// The isolated caller owns rollback if any step returns an error.
pub(crate) fn stage_workspace_event_flags(
    transaction: &Transaction<'_>,
) -> Result<WorkspaceFlagsStage, AdditiveFlagsError> {
    require_isolated_transaction(transaction)?;
    let columns = inspect_core(transaction)?;
    // Validate both existing flag definitions before either fixed ALTER.
    let reconciled_added = !flag_present(&columns, "reconciled")?;
    let eligible_added = !flag_present(&columns, "eligible")?;
    if reconciled_added {
        transaction
            .execute_batch(ADD_RECONCILED)
            .map_err(|_| AdditiveFlagsError::StorageUnavailable)?;
    }
    if eligible_added {
        transaction
            .execute_batch(ADD_ELIGIBLE)
            .map_err(|_| AdditiveFlagsError::StorageUnavailable)?;
    }
    Ok(WorkspaceFlagsStage {
        reconciled_added,
        eligible_added,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::{Connection, TransactionBehavior};

    fn fixture(extra: &str) -> Connection {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(&format!("
            CREATE TABLE workspace_events (
                seq INTEGER PRIMARY KEY AUTOINCREMENT,
                user_id TEXT NOT NULL,source TEXT NOT NULL,
                message_id TEXT NOT NULL,conversation_id TEXT NOT NULL{extra},
                UNIQUE(user_id,source,message_id));
            CREATE INDEX workspace_events_user_seq_idx ON workspace_events(user_id,seq);
            INSERT INTO workspace_events(user_id,source,message_id,conversation_id)
                VALUES('fictional-owner','fixture','m1','chat'),('other-fixture','fixture','m1','chat');
            CREATE TABLE settings(key TEXT PRIMARY KEY,value TEXT);
            INSERT INTO settings VALUES('fixture-schema','unmodified');
            PRAGMA user_version=17;
        ")).unwrap();
        db
    }

    fn has_column(db: &Connection, name: &str) -> bool {
        db.query_row("SELECT EXISTS(SELECT 1 FROM pragma_table_info('workspace_events','main') WHERE name=?1)",
            [name], |row| row.get(0)).unwrap()
    }

    fn values(db: &Connection) -> Vec<(i64, String, i64, i64)> {
        let mut statement = db
            .prepare("SELECT seq,user_id,eligible,reconciled FROM workspace_events ORDER BY seq")
            .unwrap();
        let rows = statement
            .query_map([], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
            })
            .unwrap();
        rows.collect::<rusqlite::Result<Vec<_>>>().unwrap()
    }

    fn unchanged_marker(db: &Connection) {
        assert_eq!(
            db.query_row("PRAGMA user_version", [], |row| row.get::<_, i64>(0))
                .unwrap(),
            17
        );
        assert_eq!(
            db.query_row(
                "SELECT value FROM settings WHERE key='fixture-schema'",
                [],
                |row| row.get::<_, String>(0)
            )
            .unwrap(),
            "unmodified"
        );
    }

    #[test]
    fn both_missing_default_zero_and_outer_rollback_then_reopen_is_idempotent() {
        let mut db = fixture("");
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .unwrap();
        assert_eq!(
            stage_workspace_event_flags(&tx).unwrap(),
            WorkspaceFlagsStage {
                reconciled_added: true,
                eligible_added: true
            }
        );
        assert_eq!(
            values(&tx),
            vec![
                (1, "fictional-owner".to_owned(), 0, 0),
                (2, "other-fixture".to_owned(), 0, 0)
            ]
        );
        assert!(tx
            .execute(
                "INSERT INTO workspace_events(user_id,source,message_id,conversation_id)
            VALUES('fictional-owner','fixture','m1','duplicate')",
                []
            )
            .is_err());
        unchanged_marker(&tx);
        tx.rollback().unwrap();
        assert!(!has_column(&db, "reconciled"));
        assert!(!has_column(&db, "eligible"));
        let tx = db.transaction().unwrap();
        assert_eq!(
            stage_workspace_event_flags(&tx).unwrap(),
            WorkspaceFlagsStage {
                reconciled_added: true,
                eligible_added: true
            }
        );
        tx.commit().unwrap(); // Synthetic caller only; no production commit contract.
        let reopened = db.transaction().unwrap();
        assert_eq!(
            stage_workspace_event_flags(&reopened).unwrap(),
            WorkspaceFlagsStage {
                reconciled_added: false,
                eligible_added: false
            }
        );
        assert_eq!(
            values(&reopened),
            vec![
                (1, "fictional-owner".to_owned(), 0, 0),
                (2, "other-fixture".to_owned(), 0, 0)
            ]
        );
        unchanged_marker(&reopened);
        reopened.rollback().unwrap();
    }

    #[test]
    fn partial_and_current_existing_flags_never_change_values_or_other_columns() {
        for existing in ["eligible", "reconciled"] {
            let mut db = fixture(&format!(",{existing} INTEGER NOT NULL DEFAULT 0"));
            // Set only fictional fixture data before the migration call.
            db.execute(
                &format!("UPDATE workspace_events SET {existing}=1 WHERE seq=1"),
                [],
            )
            .unwrap();
            let tx = db.transaction().unwrap();
            assert_eq!(
                stage_workspace_event_flags(&tx).unwrap(),
                WorkspaceFlagsStage {
                    reconciled_added: existing == "eligible",
                    eligible_added: existing == "reconciled",
                }
            );
            let expected = if existing == "eligible" {
                (1, "fictional-owner".to_owned(), 1, 0)
            } else {
                (1, "fictional-owner".to_owned(), 0, 1)
            };
            assert_eq!(values(&tx)[0], expected);
            unchanged_marker(&tx);
            tx.commit().unwrap(); // Disposable fixture owns this transaction.
            let repeat = db.transaction().unwrap();
            assert_eq!(
                stage_workspace_event_flags(&repeat).unwrap(),
                WorkspaceFlagsStage {
                    reconciled_added: false,
                    eligible_added: false
                }
            );
            assert_eq!(values(&repeat)[0], expected);
            unchanged_marker(&repeat);
            repeat.rollback().unwrap();
        }
        let mut db = fixture(",eligible INTEGER NOT NULL DEFAULT 0,reconciled INTEGER NOT NULL DEFAULT 0,other_fixture TEXT DEFAULT 'kept'");
        db.execute(
            "UPDATE workspace_events SET eligible=1,reconciled=1 WHERE seq=1",
            [],
        )
        .unwrap();
        let tx = db.transaction().unwrap();
        assert_eq!(
            stage_workspace_event_flags(&tx).unwrap(),
            WorkspaceFlagsStage {
                reconciled_added: false,
                eligible_added: false
            }
        );
        assert_eq!(values(&tx)[0], (1, "fictional-owner".to_owned(), 1, 1));
        assert_eq!(
            tx.query_row(
                "SELECT other_fixture FROM workspace_events WHERE seq=1",
                [],
                |row| row.get::<_, String>(0)
            )
            .unwrap(),
            "kept"
        );
        unchanged_marker(&tx);
        tx.rollback().unwrap();
    }

    #[test]
    fn invalid_existing_flag_or_identity_refuses_before_either_add() {
        for definition in [
            "eligible TEXT NOT NULL DEFAULT '0'",
            "eligible INTEGER DEFAULT 0",
            "eligible INTEGER NOT NULL DEFAULT 1",
            "Eligible INTEGER NOT NULL DEFAULT 0",
        ] {
            let mut db = fixture(&format!(",{definition}"));
            let tx = db.transaction().unwrap();
            assert_eq!(
                stage_workspace_event_flags(&tx),
                Err(AdditiveFlagsError::IncompatibleSchema)
            );
            assert!(!has_column(&tx, "reconciled"));
            unchanged_marker(&tx);
            tx.rollback().unwrap();
        }
        let mut db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE workspace_events(
            seq INTEGER PRIMARY KEY,user_id TEXT NOT NULL,source TEXT NOT NULL,
            message_id TEXT NOT NULL,conversation_id TEXT NOT NULL);
        ",
        )
        .unwrap();
        let tx = db.transaction().unwrap();
        assert_eq!(
            stage_workspace_event_flags(&tx),
            Err(AdditiveFlagsError::IncompatibleSchema)
        );
        assert!(!has_column(&tx, "reconciled"));
        assert!(!has_column(&tx, "eligible"));
        tx.rollback().unwrap();

        let mut missing = Connection::open_in_memory().unwrap();
        let tx = missing.transaction().unwrap();
        assert_eq!(
            stage_workspace_event_flags(&tx),
            Err(AdditiveFlagsError::MissingTable)
        );
        tx.rollback().unwrap();
    }

    #[test]
    fn attached_schema_is_not_an_isolated_migration_fixture() {
        let mut db = fixture("");
        db.execute_batch("ATTACH DATABASE ':memory:' AS other_fixture")
            .unwrap();
        let tx = db.transaction().unwrap();
        assert_eq!(
            stage_workspace_event_flags(&tx),
            Err(AdditiveFlagsError::NotIsolatedTransaction)
        );
        assert!(!has_column(&tx, "reconciled"));
        assert!(!has_column(&tx, "eligible"));
        tx.rollback().unwrap();
    }

    #[test]
    fn earlier_reconciled_stage_never_adds_later_eligible_flag() {
        let mut db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE workspace_events (
                seq INTEGER PRIMARY KEY AUTOINCREMENT,user_id TEXT NOT NULL,source TEXT NOT NULL,
                message_id TEXT NOT NULL,conversation_id TEXT NOT NULL,
                UNIQUE(user_id,source,message_id));
            CREATE INDEX workspace_events_user_seq_idx ON workspace_events(user_id,seq);",
        )
        .unwrap();
        let tx = db.transaction().unwrap();
        assert!(stage_workspace_reconciled_flag(&tx).unwrap());
        assert!(has_column(&tx, "reconciled"));
        assert!(!has_column(&tx, "eligible"));
        assert!(!stage_workspace_reconciled_flag(&tx).unwrap());
        tx.rollback().unwrap();
        assert!(!has_column(&db, "reconciled"));
    }
}

// Separate later constructor queue-time metadata; no row backfill.
#[path = "workspace_queued_at_migration.rs"]
pub(crate) mod workspace_queued_at_migration;
#[path = "workspace_event_backfill_effect.rs"]
pub(crate) mod workspace_event_backfill_effect;
#[path = "workspace_policy_effect.rs"]
pub(crate) mod workspace_policy_effect;
