//! Fixed contact_names compatibility migration from the existing Python
//! store bootstrap. This candidate runs only inside a caller-owned isolated
//! SQLite transaction; it does not open a database, own transaction commit,
//! run startup migrations, inspect labels, certify readiness or activate a
//! runtime. No file-backed or attached database is eligible here.

use rusqlite::{OptionalExtension, Transaction};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ContactNamesDefault {
    /// Existing upgraded rows and omitted future values remain synced.
    Synced,
    /// The current freshly created schema defaults to explicit labels.
    Explicit,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ContactNamesMigration {
    AddedSyncedDefault,
    AlreadyPresent(ContactNamesDefault),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ContactNamesMigrationError {
    NotIsolatedTransaction,
    MissingTable,
    IncompatibleSchema,
    StorageUnavailable,
}

#[derive(Debug, Eq, PartialEq)]
enum Shape {
    Legacy,
    Current(ContactNamesDefault),
}

struct Column {
    name: String,
    declared_type: String,
    not_null: i64,
    default_value: Option<String>,
    primary_key: i64,
    hidden: i64,
}

fn require_isolated_transaction(
    transaction: &Transaction<'_>,
) -> Result<(), ContactNamesMigrationError> {
    if crate::migration_stage_effect_matches(transaction) {
        return Ok(());
    }
    use ContactNamesMigrationError::*;
    if transaction.is_autocommit() {
        return Err(NotIsolatedTransaction);
    }
    // Supplemental guard, not a way to admit an arbitrary connection.
    // The caller must own the fictional isolated connection and transaction.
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

fn inspect(transaction: &Transaction<'_>) -> Result<Shape, ContactNamesMigrationError> {
    use ContactNamesMigrationError::*;
    let kind: Option<(String, i64)> = transaction
        .query_row(
            "SELECT type,wr FROM pragma_table_list('contact_names')
             WHERE schema='main' AND name='contact_names' COLLATE BINARY",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .map_err(|_| StorageUnavailable)?;
    let Some((kind, without_rowid)) = kind else {
        return Err(MissingTable);
    };
    if kind != "table" || without_rowid != 0 {
        return Err(IncompatibleSchema);
    }

    let mut statement = transaction
        .prepare("PRAGMA main.table_xinfo(contact_names)")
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

    // Both the original rowid schema and the legacy migration fixture have
    // this three-part key and five columns. Older fixture columns were
    // nullable; current bootstrap columns are NOT NULL. The ALTER must not
    // rebuild either base shape to reinterpret their existing constraints.
    const BASE: [(&str, &str, i64); 5] = [
        ("user_id", "TEXT", 1),
        ("source", "TEXT", 2),
        ("sender", "TEXT", 3),
        ("name", "TEXT", 0),
        ("updated_at", "REAL", 0),
    ];
    if !matches!(columns.len(), 5 | 6) {
        return Err(IncompatibleSchema);
    }
    let mut base_nullability = None;
    for (name, declared_type, pk) in BASE {
        let column = columns
            .iter()
            .find(|c| c.name == name)
            .ok_or(IncompatibleSchema)?;
        if !column
            .declared_type
            .trim()
            .eq_ignore_ascii_case(declared_type)
            || !matches!(column.not_null, 0 | 1)
            || column.default_value.is_some()
            || column.primary_key != pk
            || column.hidden != 0
            || base_nullability.is_some_and(|known| known != column.not_null)
        {
            return Err(IncompatibleSchema);
        }
        base_nullability = Some(column.not_null);
    }
    if columns.len() == BASE.len() {
        return Ok(Shape::Legacy);
    }

    let explicit = columns
        .iter()
        .find(|c| c.name == "is_explicit")
        .ok_or(IncompatibleSchema)?;
    if !explicit
        .declared_type
        .trim()
        .eq_ignore_ascii_case("INTEGER")
        || explicit.not_null != 1
        || explicit.primary_key != 0
        || explicit.hidden != 0
    {
        return Err(IncompatibleSchema);
    }
    // Existing upgraded tables have DEFAULT 0; _data_schema fresh tables
    // have DEFAULT 1. Preserve both, never rewrite current labels/defaults.
    let default = match explicit.default_value.as_deref() {
        Some("0") => ContactNamesDefault::Synced,
        Some("1") => ContactNamesDefault::Explicit,
        _ => return Err(IncompatibleSchema),
    };
    Ok(Shape::Current(default))
}

/// Port only the existing fixed ALTER from store._contact_names_migration.
/// The caller controls commit/rollback. This module never executes unrelated
/// DDL, rewrites labels or creates missing tables.
pub(crate) fn migrate_contact_names_schema(
    transaction: &Transaction<'_>,
) -> Result<ContactNamesMigration, ContactNamesMigrationError> {
    require_isolated_transaction(transaction)?;
    match inspect(transaction)? {
        Shape::Current(default) => Ok(ContactNamesMigration::AlreadyPresent(default)),
        Shape::Legacy => {
            transaction
                .execute(
                    "ALTER TABLE main.contact_names ADD COLUMN is_explicit INTEGER NOT NULL DEFAULT 0",
                    [],
                )
                .map_err(|_| ContactNamesMigrationError::StorageUnavailable)?;
            if inspect(transaction)? != Shape::Current(ContactNamesDefault::Synced) {
                return Err(ContactNamesMigrationError::IncompatibleSchema);
            }
            Ok(ContactNamesMigration::AddedSyncedDefault)
        }
    }
}

#[cfg(test)]
#[path = "contact_names_schema_migration_tests.rs"]
mod tests;
