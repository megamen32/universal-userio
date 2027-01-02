//! Fixed additive ordinary conversation metadata from legacy store._data_schema.
//! Pure schema phase on a caller-owned synthetic transaction. No conversation
//! classification, account ownership recovery, routing, authorization or startup.
use rusqlite::{Connection, OptionalExtension, Transaction};

#[derive(Debug)]
pub(crate) enum ConversationSchemaMigrationError {
    NotIsolatedTransaction,
    IncompatibleTable,
    IncompatibleColumn(&'static str),
    Storage(rusqlite::Error),
}

impl From<rusqlite::Error> for ConversationSchemaMigrationError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct ConversationSchemaMigrationOutcome {
    pub(crate) added_columns: usize,
}

type ColumnSpec = (
    &'static str,
    &'static str,
    i64,
    Option<&'static str>,
    &'static str,
);
const ACCOUNT_REF: ColumnSpec = (
    "account_ref",
    "TEXT",
    1,
    Some("''"),
    "ALTER TABLE main.conversations ADD COLUMN account_ref TEXT NOT NULL DEFAULT ''",
);
const ADDITIONS: &[ColumnSpec] = &[
    (
        "conversation_kind", "TEXT", 1, Some("'unknown'"),
        "ALTER TABLE main.conversations ADD COLUMN conversation_kind TEXT NOT NULL DEFAULT 'unknown'",
    ),
    (
        "peer_id", "TEXT", 1, Some("''"),
        "ALTER TABLE main.conversations ADD COLUMN peer_id TEXT NOT NULL DEFAULT ''",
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
            FROM pragma_table_xinfo('conversations','main') WHERE name=?1 COLLATE BINARY"#,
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

fn base_shape(db: &Connection) -> Result<(), ConversationSchemaMigrationError> {
    use ConversationSchemaMigrationError::*;
    let (main_table, temp_shadow): (bool, bool) = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_list('conversations')
          WHERE schema='main' AND type='table' AND wr=0 AND name='conversations' COLLATE BINARY),
                EXISTS(SELECT 1 FROM pragma_table_list('conversations') WHERE schema='temp')",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let (pk_members, rowid_shadow, explicit_collation): (i64, bool, bool) = db.query_row(
        "SELECT (SELECT count(*) FROM pragma_table_xinfo('conversations','main') WHERE pk>0),
                EXISTS(SELECT 1 FROM pragma_table_xinfo('conversations','main') WHERE name='rowid' COLLATE NOCASE),
                EXISTS(SELECT 1 FROM main.sqlite_schema WHERE type='table'
                  AND name='conversations' COLLATE BINARY
                  AND instr(upper(COALESCE(sql,'')), 'COLLATE')>0)",
        [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    if !main_table || temp_shadow || pk_members != 2 || rowid_shadow || explicit_collation {
        return Err(IncompatibleTable);
    }
    // Validate only the legacy pre-account_ref base. No row inference or classification.
    for (name, ty, nn, pk, default) in [
        ("user_id", "TEXT", 1, 1, None),
        ("id", "TEXT", 1, 2, None),
        ("conversation_key", "TEXT", 1, 0, None),
        ("route_id", "TEXT", 1, 0, None),
        ("source", "TEXT", 1, 0, None),
        ("sender", "TEXT", 1, 0, None),
        ("identity_id", "TEXT", 0, 0, None),
        ("response_mode", "TEXT", 1, 0, Some("'approve'")),
        ("updated_at", "REAL", 1, 0, None),
    ] {
        let facts = column(db, name)?.ok_or(IncompatibleColumn(name))?;
        if !facts.ty.trim().eq_ignore_ascii_case(ty)
            || (facts.not_null, facts.pk, facts.hidden) != (nn, pk, 0)
            || facts.default_value.as_deref() != default
        {
            return Err(IncompatibleColumn(name));
        }
    }
    Ok(())
}

fn validate_column(
    db: &Connection,
    spec: ColumnSpec,
) -> Result<(), ConversationSchemaMigrationError> {
    let (name, ty, nn, default, _) = spec;
    let facts =
        column(db, name)?.ok_or(ConversationSchemaMigrationError::IncompatibleColumn(name))?;
    if !facts.ty.trim().eq_ignore_ascii_case(ty)
        || (facts.not_null, facts.pk, facts.hidden) != (nn, 0, 0)
        || facts.default_value.as_deref() != default
    {
        return Err(ConversationSchemaMigrationError::IncompatibleColumn(name));
    }
    Ok(())
}

fn ensure_column(
    db: &Connection,
    spec: ColumnSpec,
) -> Result<bool, ConversationSchemaMigrationError> {
    let (name, _, _, _, ddl) = spec;
    let added = column(db, name)?.is_none();
    if added {
        db.execute(ddl, [])?;
    }
    validate_column(db, spec)?;
    Ok(added)
}

fn require_isolated_transaction(
    transaction: &Transaction<'_>,
) -> Result<(), ConversationSchemaMigrationError> {
    if crate::migration_stage_effect_matches(transaction) {
        return Ok(());
    }
    use ConversationSchemaMigrationError::NotIsolatedTransaction;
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

/// Fixed prior additive account_ref schema step only. Empty default is
/// unbound; this never performs the separate legacy ownership recovery.
/// No row reads or rewrites and no account selection or routing permission.
pub(crate) fn migrate_conversation_account_ref_schema(
    transaction: &mut Transaction<'_>,
) -> Result<ConversationSchemaMigrationOutcome, ConversationSchemaMigrationError> {
    require_isolated_transaction(transaction)?;
    let phase = transaction.savepoint()?;
    base_shape(&phase)?;
    let added_columns = usize::from(ensure_column(&phase, ACCOUNT_REF)?);
    phase.commit()?;
    Ok(ConversationSchemaMigrationOutcome { added_columns })
}

/// Apply only the two fixed additive definitions to the already-existing
/// legacy base. Existing current fields are checked without reading values.
/// The savepoint rolls this phase back on error, retaining caller ownership
/// of the outer transaction. No classification, account identity or row transformation occurs.
pub(crate) fn migrate_conversation_schema(
    transaction: &mut Transaction<'_>,
) -> Result<ConversationSchemaMigrationOutcome, ConversationSchemaMigrationError> {
    require_isolated_transaction(transaction)?;
    let phase = transaction.savepoint()?;
    base_shape(&phase)?;
    validate_column(&phase, ACCOUNT_REF)?;
    let mut added_columns = 0;
    for &spec in ADDITIONS {
        if ensure_column(&phase, spec)? {
            added_columns += 1;
        }
    }
    phase.commit()?;
    Ok(ConversationSchemaMigrationOutcome { added_columns })
}

#[cfg(test)]
#[path = "conversation_schema_migration_tests.rs"]
mod tests;

// Separate legacy recovery decision only; no migration completion or authority.
#[path = "legacy_account_ref_recovery.rs"]
pub(crate) mod legacy_account_ref_recovery;
#[path = "legacy_account_ref_effect.rs"]
pub(crate) mod legacy_account_ref_effect;
