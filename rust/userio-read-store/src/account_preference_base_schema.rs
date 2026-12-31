//! Fixed base DDL for existing account and preference tables, schema only.
//! No row values, account operation, credential access, or admission.
use rusqlite::{Connection, Transaction};

#[derive(Debug)]
pub(crate) enum AccountPreferenceBaseError {
    NotIsolated,
    Incompatible(&'static str),
    Storage(rusqlite::Error),
}

impl From<rusqlite::Error> for AccountPreferenceBaseError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error)
    }
}

const CREATE_ACCOUNTS: &str = "CREATE TABLE IF NOT EXISTS main.provider_accounts (
    user_id TEXT NOT NULL,id TEXT NOT NULL,provider TEXT NOT NULL,
    display_name TEXT NOT NULL,can_read INTEGER NOT NULL,can_reply INTEGER NOT NULL,
    credential_ref TEXT NOT NULL,enabled INTEGER NOT NULL DEFAULT 1,
    PRIMARY KEY(user_id,id)
)";
const CREATE_PREFERENCES: &str = "CREATE TABLE IF NOT EXISTS main.user_preferences (
    user_id TEXT NOT NULL,
    key TEXT NOT NULL,
    value TEXT NOT NULL,
    updated_at REAL NOT NULL,
    PRIMARY KEY(user_id,key)
)";

type Spec = (&'static str, &'static str, Option<&'static str>, i64);
const ACCOUNTS: &[Spec] = &[
    ("user_id", "TEXT", None, 1),
    ("id", "TEXT", None, 2),
    ("provider", "TEXT", None, 0),
    ("display_name", "TEXT", None, 0),
    ("can_read", "INTEGER", None, 0),
    ("can_reply", "INTEGER", None, 0),
    ("credential_ref", "TEXT", None, 0),
    ("enabled", "INTEGER", Some("1"), 0),
];
const PREFERENCES: &[Spec] = &[
    ("user_id", "TEXT", None, 1),
    ("key", "TEXT", None, 2),
    ("value", "TEXT", None, 0),
    ("updated_at", "REAL", None, 0),
];

#[derive(Debug)]
struct Column {
    name: String,
    ty: String,
    nn: i64,
    default: Option<String>,
    pk: i64,
    hidden: i64,
}

fn columns(db: &Connection, table: &str) -> rusqlite::Result<Vec<Column>> {
    let mut statement = db.prepare(
        r#"SELECT name,type,"notnull",dflt_value,pk,hidden
            FROM pragma_table_xinfo(?1,'main')"#,
    )?;
    let rows = statement.query_map([table], |r| {
        Ok(Column {
            name: r.get(0)?,
            ty: r.get(1)?,
            nn: r.get(2)?,
            default: r.get(3)?,
            pk: r.get(4)?,
            hidden: r.get(5)?,
        })
    })?;
    rows.collect()
}

fn validate(
    db: &Connection,
    table: &'static str,
    expected: &[Spec],
) -> Result<(), AccountPreferenceBaseError> {
    let good: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_list(?1)
        WHERE schema='main' AND type='table' AND wr=0 AND strict=0 AND name=?1 COLLATE BINARY)
        AND NOT EXISTS(SELECT 1 FROM main.sqlite_schema WHERE name=?1 COLLATE BINARY
        AND instr(upper(COALESCE(sql,'')), 'COLLATE')>0)",
        [table],
        |r| r.get(0),
    )?;
    let fields = columns(db, table)?;
    if !good
        || fields.len() != expected.len()
        || !expected.iter().all(|&(name, ty, default, pk)| {
            fields.iter().any(|c| {
                c.name == name
                    && c.ty.trim().eq_ignore_ascii_case(ty)
                    && (c.nn, c.pk, c.hidden) == (1, pk, 0)
                    && c.default.as_deref() == default
            })
        })
    {
        return Err(AccountPreferenceBaseError::Incompatible(table));
    }
    Ok(())
}

fn require_isolated(tx: &Transaction<'_>) -> Result<(), AccountPreferenceBaseError> {
    if crate::migration_stage_effect_matches(tx) {
        return Ok(());
    }
    if tx.is_autocommit() {
        return Err(AccountPreferenceBaseError::NotIsolated);
    }
    let mut statement = tx.prepare("PRAGMA database_list")?;
    let mut rows = statement.query([])?;
    let Some(row) = rows.next()? else {
        return Err(AccountPreferenceBaseError::NotIsolated);
    };
    if row.get::<_, String>(1)? != "main"
        || !row.get::<_, String>(2)?.is_empty()
        || rows.next()?.is_some()
    {
        return Err(AccountPreferenceBaseError::NotIsolated);
    }
    Ok(())
}

fn create_provider_accounts(db: &Connection) -> Result<(), AccountPreferenceBaseError> {
    db.execute_batch(CREATE_ACCOUNTS)?;
    validate(db, "provider_accounts", ACCOUNTS)
}

fn create_user_preferences(db: &Connection) -> Result<(), AccountPreferenceBaseError> {
    db.execute_batch(CREATE_PREFERENCES)?;
    validate(db, "user_preferences", PREFERENCES)
}

/// Fixed single-object stage, preserving the caller's outer transaction.
pub(crate) fn stage_provider_accounts_base(
    tx: &mut Transaction<'_>,
) -> Result<(), AccountPreferenceBaseError> {
    require_isolated(tx)?;
    let phase = tx.savepoint()?;
    create_provider_accounts(&phase)?;
    phase.commit()?;
    Ok(())
}

/// Fixed single-object stage, preserving the caller's outer transaction.
pub(crate) fn stage_user_preferences_base(
    tx: &mut Transaction<'_>,
) -> Result<(), AccountPreferenceBaseError> {
    require_isolated(tx)?;
    let phase = tx.savepoint()?;
    create_user_preferences(&phase)?;
    phase.commit()?;
    Ok(())
}

/// On a caller-owned fictional isolated transaction, execute only the two
/// fixed CREATE statements. Failure rolls back the private savepoint.
pub(crate) fn create_account_preference_base(
    tx: &mut Transaction<'_>,
) -> Result<(), AccountPreferenceBaseError> {
    require_isolated(tx)?;
    let phase = tx.savepoint()?;
    create_provider_accounts(&phase)?;
    create_user_preferences(&phase)?;
    phase.commit()?;
    Ok(())
}

#[cfg(test)]
#[path = "account_preference_base_schema_tests.rs"]
mod tests;
