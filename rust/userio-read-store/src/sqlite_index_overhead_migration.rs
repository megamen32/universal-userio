//! Private, caller-owned writable schema prerequisite. The existing legacy
//! migration removes two redundant main-schema indexes after all earlier
//! schema phases. A real writable schema owner and its phase proof do not yet
//! exist here: staging never writes the global version marker or commits.

use rusqlite::{OptionalExtension, Transaction};

const LEGACY_SCHEMA_VERSION: i64 = 1;
const FIXED_DROP_SQL: &str = r#"
DROP INDEX IF EXISTS main.message_attachments_msg_idx;
DROP INDEX IF EXISTS main.visitor_sessions_user_idx;
"#;

struct IndexSpec {
    table: &'static str,
    constraint: &'static str,
    constraint_origin: &'static str,
    constraint_columns: &'static [&'static str],
    redundant: &'static str,
    redundant_columns: &'static [&'static str],
}

const SPECS: [IndexSpec; 2] = [
    IndexSpec {
        table: "message_attachments",
        constraint: "sqlite_autoindex_message_attachments_1",
        constraint_origin: "pk",
        constraint_columns: &["user_id", "source", "message_id", "idx"],
        redundant: "message_attachments_msg_idx",
        redundant_columns: &["user_id", "source", "message_id"],
    },
    IndexSpec {
        table: "visitor_sessions",
        constraint: "sqlite_autoindex_visitor_sessions_2",
        constraint_origin: "u",
        constraint_columns: &["user_id"],
        redundant: "visitor_sessions_user_idx",
        redundant_columns: &["user_id"],
    },
];

#[derive(Debug)]
pub(crate) enum IndexCleanupError {
    ConstraintCoverage(&'static str),
    UnexpectedRedundantIndex(&'static str),
    MarkerChanged,
    Storage(rusqlite::Error),
}

impl From<rusqlite::Error> for IndexCleanupError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error)
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum IndexCleanupStage {
    AlreadyCurrent,
    /// The caller must not advance or commit the global marker on this
    /// evidence alone. Mandatory prior auth/bootstrap/legacy/data schema
    /// phases are not yet composed by the actual writable owner.
    PendingSchemaMarker {
        observed_version: i64,
        target_version: i64,
    },
}

#[derive(Debug)]
struct IndexMetadata {
    unique: bool,
    origin: String,
    partial: bool,
}

fn index_metadata(
    tx: &Transaction<'_>,
    table: &str,
    name: &str,
) -> rusqlite::Result<Option<IndexMetadata>> {
    tx.query_row(
        r#"SELECT "unique",origin,partial
           FROM pragma_index_list(?1,'main') WHERE name=?2"#,
        [table, name],
        |row| {
            Ok(IndexMetadata {
                unique: row.get(0)?,
                origin: row.get(1)?,
                partial: row.get(2)?,
            })
        },
    )
    .optional()
}

fn exact_key_columns(
    tx: &Transaction<'_>,
    name: &str,
    expected: &[&str],
) -> rusqlite::Result<bool> {
    // The legacy indexes have ordinary BINARY, ascending key columns.
    // Expressions, auxiliary rowids, partial or different-collation indexes
    // are not treated as equivalent constraints or as redundant.
    let mut statement = tx.prepare(
        r#"SELECT name,coll,"desc" FROM pragma_index_xinfo(?1,'main')
           WHERE "key"=1 ORDER BY seqno"#,
    )?;
    let rows = statement
        .query_map([name], |row| {
            Ok((
                row.get::<_, Option<String>>(0)?,
                row.get::<_, Option<String>>(1)?,
                row.get::<_, bool>(2)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows.len() == expected.len()
        && rows
            .iter()
            .zip(expected)
            .all(|((column, collation, descending), expected)| {
                column.as_deref() == Some(*expected)
                    && collation.as_deref() == Some("BINARY")
                    && !*descending
            }))
}

fn verify_ordinary_shape(tx: &Transaction<'_>, spec: &IndexSpec) -> Result<(), IndexCleanupError> {
    let constraint = index_metadata(tx, spec.table, spec.constraint)?
        .ok_or(IndexCleanupError::ConstraintCoverage(spec.table))?;
    if !constraint.unique
        || constraint.partial
        || constraint.origin != spec.constraint_origin
        || !exact_key_columns(tx, spec.constraint, spec.constraint_columns)?
    {
        return Err(IndexCleanupError::ConstraintCoverage(spec.table));
    }

    // SQLite index names are globally unique within a schema and
    // case-insensitive for DDL. Never drop a same-named unrelated index.
    let existing: Option<(String, String)> = tx
        .query_row(
            "SELECT name,tbl_name FROM main.sqlite_master
         WHERE type='index' AND name=?1 COLLATE NOCASE",
            [spec.redundant],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let Some((name, table)) = existing else {
        return Ok(()); // Legacy DROP IF EXISTS is deliberately idempotent.
    };
    if name != spec.redundant || table != spec.table {
        return Err(IndexCleanupError::UnexpectedRedundantIndex(spec.redundant));
    }
    let redundant = index_metadata(tx, spec.table, spec.redundant)?
        .ok_or(IndexCleanupError::UnexpectedRedundantIndex(spec.redundant))?;
    if redundant.unique
        || redundant.partial
        || redundant.origin != "c"
        || !exact_key_columns(tx, spec.redundant, spec.redundant_columns)?
    {
        return Err(IndexCleanupError::UnexpectedRedundantIndex(spec.redundant));
    }
    Ok(())
}

/// Stage only the exact legacy cleanup in the caller's existing transaction.
/// All expected constraint and redundant-index shapes are proven before either
/// DROP. The transaction owner must roll back on any failure and may not commit
/// the migration or advance the global marker from this result alone.
pub(crate) fn stage_index_overhead_cleanup(
    tx: &Transaction<'_>,
) -> Result<IndexCleanupStage, IndexCleanupError> {
    let observed_version: i64 = tx.query_row("PRAGMA main.user_version", [], |row| row.get(0))?;
    if observed_version >= LEGACY_SCHEMA_VERSION {
        return Ok(IndexCleanupStage::AlreadyCurrent);
    }
    for spec in &SPECS {
        verify_ordinary_shape(tx, spec)?;
    }
    tx.execute_batch(FIXED_DROP_SQL)?;
    Ok(IndexCleanupStage::PendingSchemaMarker {
        observed_version,
        target_version: LEGACY_SCHEMA_VERSION,
    })
}

/// Actual legacy index migration marker, inside the constructor's retained
/// rollback-owned transaction. This is only SQLite index-maintenance version
/// 1, not a whole-runtime readiness or owner authority claim.
pub(crate) fn stage_index_cleanup_with_marker(
    tx: &Transaction<'_>,
    expected_original: i64,
) -> Result<i64, IndexCleanupError> {
    let original: i64 = tx.query_row("PRAGMA main.user_version", [], |r| r.get(0))?;
    if original != expected_original {
        return Err(IndexCleanupError::MarkerChanged);
    }
    let expected = match stage_index_overhead_cleanup(tx)? {
        IndexCleanupStage::AlreadyCurrent => original,
        IndexCleanupStage::PendingSchemaMarker {
            observed_version,
            target_version,
        } => {
            if observed_version != original || target_version != LEGACY_SCHEMA_VERSION {
                return Err(IndexCleanupError::MarkerChanged);
            }
            for spec in &SPECS {
                verify_ordinary_shape(tx, spec)?;
                let still_exists: bool = tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM main.sqlite_schema WHERE name=?1 COLLATE NOCASE)",
                    [spec.redundant],
                    |r| r.get(0),
                )?;
                if still_exists {
                    return Err(IndexCleanupError::UnexpectedRedundantIndex(spec.redundant));
                }
            }
            if tx.query_row("PRAGMA main.user_version", [], |r| r.get::<_, i64>(0))? != original {
                return Err(IndexCleanupError::MarkerChanged);
            }
            tx.execute_batch(include_str!("sqlite_index_version_marker.sql"))?;
            target_version
        }
    };
    if tx.query_row("PRAGMA main.user_version", [], |r| r.get::<_, i64>(0))? != expected {
        return Err(IndexCleanupError::MarkerChanged);
    }
    Ok(expected)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::{Connection, TransactionBehavior};

    fn fixture() -> Connection {
        let connection = Connection::open_in_memory().unwrap();
        connection
            .execute_batch(
                "
            CREATE TABLE message_attachments(
                user_id TEXT NOT NULL,source TEXT NOT NULL,message_id TEXT NOT NULL,
                idx INTEGER NOT NULL,PRIMARY KEY(user_id,source,message_id,idx));
            CREATE TABLE visitor_sessions(
                visitor_hash BLOB PRIMARY KEY,user_id TEXT UNIQUE NOT NULL);
            CREATE INDEX message_attachments_msg_idx
                ON message_attachments(user_id,source,message_id);
            CREATE INDEX visitor_sessions_user_idx ON visitor_sessions(user_id);
            INSERT INTO message_attachments VALUES('fictional-owner','fixture','m',0);
            INSERT INTO visitor_sessions VALUES(X'00','fictional-owner');
        ",
            )
            .unwrap();
        connection
    }

    fn has_index(connection: &Connection, name: &str) -> bool {
        connection
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM main.sqlite_master WHERE type='index' AND name=?1)",
                [name],
                |row| row.get(0),
            )
            .unwrap()
    }

    fn version(connection: &Connection) -> i64 {
        connection
            .query_row("PRAGMA main.user_version", [], |row| row.get(0))
            .unwrap()
    }

    #[test]
    fn exact_redundant_indexes_removed_in_stage_and_outer_rollback_preserves_all() {
        let mut connection = fixture();
        let tx = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .unwrap();
        assert_eq!(
            stage_index_overhead_cleanup(&tx).unwrap(),
            IndexCleanupStage::PendingSchemaMarker {
                observed_version: 0,
                target_version: 1
            }
        );
        assert!(!has_index(&tx, "message_attachments_msg_idx"));
        assert!(!has_index(&tx, "visitor_sessions_user_idx"));
        assert!(has_index(&tx, "sqlite_autoindex_message_attachments_1"));
        assert!(has_index(&tx, "sqlite_autoindex_visitor_sessions_2"));
        let attachment_plan: String = tx
            .query_row(
                "EXPLAIN QUERY PLAN SELECT * FROM message_attachments
             WHERE user_id='fictional-owner' AND source='fixture' AND message_id='m'",
                [],
                |row| row.get(3),
            )
            .unwrap();
        let visitor_plan: String = tx
            .query_row(
                "EXPLAIN QUERY PLAN SELECT * FROM visitor_sessions WHERE user_id='fictional-owner'",
                [],
                |row| row.get(3),
            )
            .unwrap();
        assert!(attachment_plan.contains("sqlite_autoindex_message_attachments_1"));
        assert!(visitor_plan.contains("sqlite_autoindex_visitor_sessions_2"));
        assert!(tx
            .execute(
                "INSERT INTO message_attachments VALUES('fictional-owner','fixture','m',0)",
                []
            )
            .is_err());
        assert!(tx
            .execute(
                "INSERT INTO visitor_sessions VALUES(X'01','fictional-owner')",
                []
            )
            .is_err());
        assert_eq!(version(&tx), 0);
        // Missing redundant indexes remain a safe repeat within the same stage.
        assert_eq!(
            stage_index_overhead_cleanup(&tx).unwrap(),
            IndexCleanupStage::PendingSchemaMarker {
                observed_version: 0,
                target_version: 1
            }
        );
        tx.rollback().unwrap();
        assert!(has_index(&connection, "message_attachments_msg_idx"));
        assert!(has_index(&connection, "visitor_sessions_user_idx"));
        assert_eq!(version(&connection), 0);
        for table in ["message_attachments", "visitor_sessions"] {
            let count: i64 = connection
                .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
                    row.get(0)
                })
                .unwrap();
            assert_eq!(count, 1);
        }
    }

    #[test]
    fn current_and_newer_markers_leave_even_reintroduced_indexes_unchanged() {
        for version_value in [1, 2] {
            let mut connection = fixture();
            connection
                .pragma_update(None, "user_version", version_value)
                .unwrap();
            let tx = connection.transaction().unwrap();
            assert_eq!(
                stage_index_overhead_cleanup(&tx).unwrap(),
                IndexCleanupStage::AlreadyCurrent
            );
            assert!(has_index(&tx, "message_attachments_msg_idx"));
            assert!(has_index(&tx, "visitor_sessions_user_idx"));
            assert_eq!(version(&tx), version_value);
            tx.rollback().unwrap();
        }
    }

    #[test]
    fn missing_constraint_and_wrong_second_index_refuse_before_either_drop() {
        let mut no_constraint = fixture();
        no_constraint
            .execute_batch(
                "
            DROP TABLE visitor_sessions;
            CREATE TABLE visitor_sessions(visitor_hash BLOB PRIMARY KEY,user_id TEXT);
            CREATE INDEX visitor_sessions_user_idx ON visitor_sessions(user_id);
        ",
            )
            .unwrap();
        let tx = no_constraint.transaction().unwrap();
        assert!(matches!(
            stage_index_overhead_cleanup(&tx),
            Err(IndexCleanupError::ConstraintCoverage("visitor_sessions"))
        ));
        assert!(has_index(&tx, "message_attachments_msg_idx"));
        assert!(has_index(&tx, "visitor_sessions_user_idx"));
        assert_eq!(version(&tx), 0);
        tx.rollback().unwrap();

        for wrong in [
            "CREATE UNIQUE INDEX visitor_sessions_user_idx ON visitor_sessions(user_id)",
            "CREATE INDEX visitor_sessions_user_idx ON visitor_sessions(user_id DESC)",
            "CREATE INDEX visitor_sessions_user_idx ON visitor_sessions(user_id COLLATE NOCASE)",
            "CREATE INDEX visitor_sessions_user_idx ON visitor_sessions(user_id) WHERE user_id<>''",
            "CREATE INDEX visitor_sessions_user_idx ON message_attachments(message_id)",
        ] {
            let mut connection = fixture();
            connection
                .execute_batch("DROP INDEX visitor_sessions_user_idx")
                .unwrap();
            connection.execute_batch(wrong).unwrap();
            let tx = connection.transaction().unwrap();
            assert!(matches!(
                stage_index_overhead_cleanup(&tx),
                Err(IndexCleanupError::UnexpectedRedundantIndex(
                    "visitor_sessions_user_idx"
                ))
            ));
            assert!(has_index(&tx, "message_attachments_msg_idx"));
            assert!(has_index(&tx, "visitor_sessions_user_idx"));
            assert_eq!(version(&tx), 0);
            tx.rollback().unwrap();
        }
    }

    #[test]
    fn actual_index_cleanup_marker_advances_only_after_exact_drop_and_rolls_back() {
        let mut db = fixture();
        let tx = db.transaction().unwrap();
        assert_eq!(stage_index_cleanup_with_marker(&tx, 0).unwrap(), 1);
        assert_eq!(version(&tx), 1);
        assert!(!has_index(&tx, "message_attachments_msg_idx"));
        assert!(!has_index(&tx, "visitor_sessions_user_idx"));
        tx.rollback().unwrap();
        assert_eq!(version(&db), 0);
        assert!(has_index(&db, "message_attachments_msg_idx"));
    }

    #[test]
    fn actual_index_marker_preserves_current_and_refuses_wrong_prestate() {
        let mut db = fixture();
        db.execute_batch("PRAGMA user_version=7").unwrap();
        let tx = db.transaction().unwrap();
        assert!(stage_index_cleanup_with_marker(&tx, 0).is_err());
        assert_eq!(stage_index_cleanup_with_marker(&tx, 7).unwrap(), 7);
        assert!(has_index(&tx, "message_attachments_msg_idx"));
        tx.rollback().unwrap();
        assert_eq!(version(&db), 7);
    }

    #[test]
    fn actual_index_marker_refuses_malformed_index_without_advancing() {
        let mut db = fixture();
        db.execute_batch("DROP INDEX visitor_sessions_user_idx; CREATE INDEX visitor_sessions_user_idx ON visitor_sessions(visitor_hash)").unwrap();
        let tx = db.transaction().unwrap();
        assert!(stage_index_cleanup_with_marker(&tx, 0).is_err());
        assert_eq!(version(&tx), 0);
        assert!(has_index(&tx, "message_attachments_msg_idx"));
        tx.rollback().unwrap();
    }
}
