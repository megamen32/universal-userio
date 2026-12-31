//! Fixed earlier _data_schema secretary metadata ALTERs only.
//! No worker/identity inference, row reads, rebuild, or delivery effects.
use super::{
    columns, expected_column, inspect, inspect_indexes, reserved_objects_valid,
    SecretaryMigrationError, Shape, ADDITIVE_METADATA, BASE, TABLE,
};
use rusqlite::{Connection, Transaction};

const ADDITIONS: &[(&str,&str)] = &[
    ("source", "ALTER TABLE main.conversation_secretary_jobs ADD COLUMN source TEXT NOT NULL DEFAULT ''"),
    ("account_ref", "ALTER TABLE main.conversation_secretary_jobs ADD COLUMN account_ref TEXT NOT NULL DEFAULT ''"),
    ("peer_id", "ALTER TABLE main.conversation_secretary_jobs ADD COLUMN peer_id TEXT NOT NULL DEFAULT ''"),
    ("message_id", "ALTER TABLE main.conversation_secretary_jobs ADD COLUMN message_id TEXT NOT NULL DEFAULT ''"),
];

fn require_isolated(tx: &Transaction<'_>) -> Result<(), SecretaryMigrationError> {
    if crate::migration_stage_effect_matches(tx) {
        return Ok(());
    }
    if tx.is_autocommit() {
        return Err(SecretaryMigrationError::NotIsolatedTransaction);
    }
    let mut statement = tx.prepare("PRAGMA database_list")?;
    let mut rows = statement.query([])?;
    let Some(row) = rows.next()? else {
        return Err(SecretaryMigrationError::NotIsolatedTransaction);
    };
    if row.get::<_, String>(1)? != "main"
        || !row.get::<_, String>(2)?.is_empty()
        || rows.next()?.is_some()
    {
        return Err(SecretaryMigrationError::NotIsolatedTransaction);
    }
    Ok(())
}

// The existing rebuild inspector handles complete historical shapes. For
// an interrupted earlier additive phase only, accept a subset of the four
// exact blank-default columns on the known pre-retry table. The same
// existing inspector must accept the completed result before committing
// this private savepoint. Never relax the rebuild inspector itself.
fn validate_partial_preretry(db: &Connection) -> Result<(), SecretaryMigrationError> {
    let invalid = SecretaryMigrationError::UnsupportedSchema;
    if !reserved_objects_valid(db)? {
        return Err(invalid);
    }
    let sql:Option<String>=db.query_row(
        "SELECT (SELECT sql FROM main.sqlite_schema WHERE name='conversation_secretary_jobs' AND type='table')",
        [],|r|r.get(0),
    )?;
    let Some(sql) = sql else {
        return Err(invalid);
    };
    let flattened: String = sql
        .chars()
        .filter(|c| !c.is_ascii_whitespace())
        .map(|c| c.to_ascii_lowercase())
        .collect();
    if [
        "check(",
        "withoutrowid",
        "strict",
        "collate",
        "onconflict",
        "generated",
    ]
    .iter()
    .any(|marker| flattened.contains(*marker))
    {
        return Err(invalid);
    }
    let has_fk:bool=db.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_foreign_key_list('conversation_secretary_jobs','main'))",[],|r|r.get(0),
    )?;
    if has_fk {
        return Err(invalid);
    }
    let facts = columns(db, TABLE)?;
    if facts.len() <= BASE.len()
        || facts.len() >= BASE.len() + ADDITIVE_METADATA.len()
        || !BASE
            .iter()
            .all(|name| facts.iter().any(|c| c.name == *name))
        || !facts.iter().all(|c| {
            expected_column(c)
                && (BASE.contains(&c.name.as_str())
                    || (ADDITIVE_METADATA.contains(&c.name.as_str())
                        && c.default.as_deref() == Some("''")))
        })
    {
        return Err(invalid);
    }
    let indexes = inspect_indexes(db)?;
    if !indexes.old_event || indexes.attempts || indexes.parent || indexes.root {
        return Err(invalid);
    }
    Ok(())
}

/// On the caller-owned fictional transaction, apply four literal metadata
/// columns in legacy order; preserve existing complete or compatible partial
/// shapes and leave all later rebuild/data copy to the distinct phase.
pub(crate) fn stage_secretary_additive_metadata(
    tx: &mut Transaction<'_>,
) -> Result<usize, SecretaryMigrationError> {
    require_isolated(tx)?;
    let phase = tx.savepoint()?;
    match inspect(&phase) {
        Ok(_) => {}
        Err(SecretaryMigrationError::UnsupportedSchema) => validate_partial_preretry(&phase)?,
        Err(other) => return Err(other),
    }
    let mut added = 0;
    for &(name, ddl) in ADDITIONS {
        if !columns(&phase, TABLE)?.iter().any(|c| c.name == name) {
            phase.execute_batch(ddl)?;
            added += 1;
        }
    }
    let (shape, _) = inspect(&phase)?;
    if matches!(shape, Shape::PreRetry | Shape::Intermediate) {
        return Err(SecretaryMigrationError::UnsupportedSchema);
    }
    phase.commit()?;
    Ok(added)
}

#[cfg(test)]
#[path = "secretary_metadata_additive_tests.rs"]
mod tests;
