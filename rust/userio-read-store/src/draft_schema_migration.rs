//! Fixed additive draft metadata DDL from the existing store._data_schema.
//! This phase has no draft operation, send, retry, receipt interpretation,
//! backfill, provider, authorization or startup activation. It never reads
//! draft rows. The caller owns an isolated synthetic transaction; the phase
//! owns only a nested savepoint, never the outer commit.

use rusqlite::{Connection, OptionalExtension, Transaction};

#[derive(Debug)]
pub(crate) enum DraftSchemaMigrationError {
    NotIsolatedTransaction,
    IncompatibleTable,
    IncompatibleColumn(&'static str),
    Storage(rusqlite::Error),
}

impl From<rusqlite::Error> for DraftSchemaMigrationError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct DraftSchemaMigrationOutcome {
    pub(crate) added_columns: usize,
}

type ColumnSpec = (
    &'static str,
    &'static str,
    i64,
    Option<&'static str>,
    &'static str,
);
const ADDITIONS: &[ColumnSpec] = &[
    (
        "browser_notified_at",
        "REAL",
        0,
        None,
        "ALTER TABLE main.drafts ADD COLUMN browser_notified_at REAL",
    ),
    (
        "sending_at",
        "REAL",
        0,
        None,
        "ALTER TABLE main.drafts ADD COLUMN sending_at REAL",
    ),
    (
        "delivery_state",
        "TEXT",
        1,
        Some("''"),
        "ALTER TABLE main.drafts ADD COLUMN delivery_state TEXT NOT NULL DEFAULT ''",
    ),
    (
        "delivery_attempt_generation",
        "INTEGER",
        1,
        Some("0"),
        "ALTER TABLE main.drafts ADD COLUMN delivery_attempt_generation INTEGER NOT NULL DEFAULT 0",
    ),
    (
        "schedule_date",
        "INTEGER",
        0,
        None,
        "ALTER TABLE main.drafts ADD COLUMN schedule_date INTEGER",
    ),
    (
        "media_ids",
        "TEXT",
        1,
        Some("'[]'"),
        "ALTER TABLE main.drafts ADD COLUMN media_ids TEXT NOT NULL DEFAULT '[]'",
    ),
    (
        "delivery_attempts",
        "INTEGER",
        1,
        Some("0"),
        "ALTER TABLE main.drafts ADD COLUMN delivery_attempts INTEGER NOT NULL DEFAULT 0",
    ),
    (
        "delivery_next_check_at",
        "REAL",
        0,
        None,
        "ALTER TABLE main.drafts ADD COLUMN delivery_next_check_at REAL",
    ),
    (
        "delivery_last_checked_at",
        "REAL",
        0,
        None,
        "ALTER TABLE main.drafts ADD COLUMN delivery_last_checked_at REAL",
    ),
    (
        "delivery_reason",
        "TEXT",
        1,
        Some("''"),
        "ALTER TABLE main.drafts ADD COLUMN delivery_reason TEXT NOT NULL DEFAULT ''",
    ),
    (
        "delivery_evidence_json",
        "TEXT",
        1,
        Some("'{}'"),
        "ALTER TABLE main.drafts ADD COLUMN delivery_evidence_json TEXT NOT NULL DEFAULT '{}'",
    ),
];

struct ColumnShape {
    ty: String,
    not_null: i64,
    default_value: Option<String>,
    pk: i64,
    hidden: i64,
}

fn column(db: &Connection, name: &str) -> rusqlite::Result<Option<ColumnShape>> {
    db.query_row(
        r#"SELECT type,"notnull",dflt_value,pk,hidden
            FROM pragma_table_xinfo('drafts','main') WHERE name=?1 COLLATE BINARY"#,
        [name],
        |row| {
            Ok(ColumnShape {
                ty: row.get(0)?,
                not_null: row.get(1)?,
                default_value: row.get(2)?,
                pk: row.get(3)?,
                hidden: row.get(4)?,
            })
        },
    )
    .optional()
}

fn base_shape(db: &Connection) -> Result<(), DraftSchemaMigrationError> {
    use DraftSchemaMigrationError::*;
    let (main_table, temp_shadow): (bool, bool) = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_list('drafts')
          WHERE schema='main' AND type='table' AND wr=0 AND name='drafts' COLLATE BINARY),
                EXISTS(SELECT 1 FROM pragma_table_list('drafts') WHERE schema='temp')",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let (pk_members, rowid_shadow, explicit_collation): (i64, bool, bool) = db.query_row(
        "SELECT (SELECT count(*) FROM pragma_table_xinfo('drafts','main') WHERE pk>0),
                EXISTS(SELECT 1 FROM pragma_table_xinfo('drafts','main') WHERE name='rowid' COLLATE NOCASE),
                EXISTS(SELECT 1 FROM main.sqlite_schema WHERE type='table'
                  AND name='drafts' COLLATE BINARY
                  AND instr(upper(COALESCE(sql,'')), 'COLLATE')>0)",
        [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    if !main_table || temp_shadow || pk_members != 2 || rowid_shadow || explicit_collation {
        return Err(IncompatibleTable);
    }
    // Existing legacy base identity, payload and receipt declarations.
    // The additive phase does not create, repair or reinterpret this table.
    for (name, ty, nn, pk) in [
        ("user_id", "TEXT", 1, 1),
        ("id", "TEXT", 1, 2),
        ("conversation_id", "TEXT", 1, 0),
        ("body", "TEXT", 1, 0),
        ("status", "TEXT", 1, 0),
        ("created_at", "REAL", 1, 0),
        ("approved_at", "REAL", 0, 0),
        ("outbox_receipt", "TEXT", 0, 0),
    ] {
        let facts = column(db, name)?.ok_or(IncompatibleColumn(name))?;
        if !facts.ty.trim().eq_ignore_ascii_case(ty)
            || (facts.not_null, facts.pk, facts.hidden) != (nn, pk, 0)
            || facts.default_value.is_some()
        {
            return Err(IncompatibleColumn(name));
        }
    }
    Ok(())
}

fn ensure_column(db: &Connection, spec: ColumnSpec) -> Result<bool, DraftSchemaMigrationError> {
    let (name, ty, nn, default, ddl) = spec;
    let added = column(db, name)?.is_none();
    if added {
        db.execute(ddl, [])?;
    }
    let facts = column(db, name)?.ok_or(DraftSchemaMigrationError::IncompatibleColumn(name))?;
    if !facts.ty.trim().eq_ignore_ascii_case(ty)
        || (facts.not_null, facts.pk, facts.hidden) != (nn, 0, 0)
        || facts.default_value.as_deref() != default
    {
        return Err(DraftSchemaMigrationError::IncompatibleColumn(name));
    }
    Ok(added)
}

fn require_isolated_transaction(
    transaction: &Transaction<'_>,
) -> Result<(), DraftSchemaMigrationError> {
    if crate::migration_stage_effect_matches(transaction) {
        return Ok(());
    }
    use DraftSchemaMigrationError::NotIsolatedTransaction;
    if transaction.is_autocommit() {
        return Err(NotIsolatedTransaction);
    }
    // Supplemental fixture guard, not a way to authorize a connection.
    // No file-backed or attached/temp schema is eligible.
    let mut statement = transaction.prepare("PRAGMA database_list")?;
    let mut rows = statement.query([])?;
    let Some(row) = rows.next()? else {
        return Err(NotIsolatedTransaction);
    };
    let schema: String = row.get(1)?;
    let filename: String = row.get(2)?;
    if schema != "main" || !filename.is_empty() || rows.next()?.is_some() {
        return Err(NotIsolatedTransaction);
    }
    Ok(())
}

/// Apply only the eleven fixed additive definitions to the already-existing
/// legacy base. Existing current fields are checked without reading values.
/// The savepoint rolls this phase back on error, retaining caller ownership
/// of the outer transaction. No data/status/receipt transformation occurs.
pub(crate) fn migrate_draft_schema(
    transaction: &mut Transaction<'_>,
) -> Result<DraftSchemaMigrationOutcome, DraftSchemaMigrationError> {
    require_isolated_transaction(transaction)?;
    let phase = transaction.savepoint()?;
    base_shape(&phase)?;
    let mut added_columns = 0;
    for &spec in ADDITIONS {
        if ensure_column(&phase, spec)? {
            added_columns += 1;
        }
    }
    phase.commit()?;
    Ok(DraftSchemaMigrationOutcome { added_columns })
}

#[cfg(test)]
#[path = "draft_schema_migration_tests.rs"]
mod tests;
