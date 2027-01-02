//! Fixed ordinary state metadata schema only. No state updates or provider activity.
use rusqlite::{Connection, Transaction, TransactionBehavior};

#[derive(Debug)]
pub(crate) enum TelegramStateSchemaError {
    Incompatible(&'static str),
    Storage(rusqlite::Error),
}

impl From<rusqlite::Error> for TelegramStateSchemaError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error)
    }
}

const CREATE_READ: &str = "CREATE TABLE IF NOT EXISTS main.telegram_read_state (
    user_id TEXT NOT NULL, account_ref TEXT NOT NULL, peer_id TEXT NOT NULL,
    inbox_max INTEGER NOT NULL DEFAULT 0, outbox_max INTEGER NOT NULL DEFAULT 0,
    unread_count INTEGER, unread_observed_at REAL,
    PRIMARY KEY(user_id,account_ref,peer_id))";
const CREATE_HISTORY: &str = "CREATE TABLE IF NOT EXISTS main.telegram_history_state (
    user_id TEXT NOT NULL, account_ref TEXT NOT NULL, peer_id TEXT NOT NULL,
    oldest_id INTEGER NOT NULL DEFAULT 0, complete INTEGER NOT NULL DEFAULT 0,
    fetched_count INTEGER NOT NULL DEFAULT 0, updated_at REAL NOT NULL,
    PRIMARY KEY(user_id,account_ref,peer_id))";
const ADD_UNREAD_COUNT: &str =
    "ALTER TABLE main.telegram_read_state ADD COLUMN unread_count INTEGER";
const ADD_UNREAD_OBSERVED: &str =
    "ALTER TABLE main.telegram_read_state ADD COLUMN unread_observed_at REAL";

type Spec = (&'static str, &'static str, i64, Option<&'static str>, i64);
const KEYS: &[Spec] = &[
    ("user_id", "TEXT", 1, None, 1),
    ("account_ref", "TEXT", 1, None, 2),
    ("peer_id", "TEXT", 1, None, 3),
];
const READ_REQUIRED: &[Spec] = &[
    ("inbox_max", "INTEGER", 1, Some("0"), 0),
    ("outbox_max", "INTEGER", 1, Some("0"), 0),
];
const READ_ADDITIVE: &[(Spec, &str)] = &[
    (("unread_count", "INTEGER", 0, None, 0), ADD_UNREAD_COUNT),
    (
        ("unread_observed_at", "REAL", 0, None, 0),
        ADD_UNREAD_OBSERVED,
    ),
];
const HISTORY_REQUIRED: &[Spec] = &[
    ("oldest_id", "INTEGER", 1, Some("0"), 0),
    ("complete", "INTEGER", 1, Some("0"), 0),
    ("fetched_count", "INTEGER", 1, Some("0"), 0),
    ("updated_at", "REAL", 1, None, 0),
];

struct Column {
    name: String,
    ty: String,
    not_null: i64,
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
            not_null: r.get(2)?,
            default: r.get(3)?,
            pk: r.get(4)?,
            hidden: r.get(5)?,
        })
    })?;
    rows.collect()
}

fn validate_column(columns: &[Column], spec: Spec) -> bool {
    let (name, ty, nn, default, pk) = spec;
    columns.iter().any(|c| {
        c.name == name
            && c.ty.trim().eq_ignore_ascii_case(ty)
            && (c.not_null, c.pk, c.hidden) == (nn, pk, 0)
            && c.default.as_deref() == default
    })
}

fn ensure_table(
    db: &Connection,
    table: &'static str,
    ddl: &str,
) -> Result<(), TelegramStateSchemaError> {
    let temp_shadow: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_list(?1) WHERE schema='temp')",
        [table],
        |r| r.get(0),
    )?;
    if temp_shadow {
        return Err(TelegramStateSchemaError::Incompatible(table));
    }
    db.execute_batch(ddl)?;
    let table_ok: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_list(?1)
            WHERE schema='main' AND type='table' AND wr=0 AND strict=0 AND name=?1 COLLATE BINARY)
         AND NOT EXISTS(SELECT 1 FROM main.sqlite_schema WHERE type='table'
            AND name=?1 COLLATE BINARY AND instr(upper(COALESCE(sql,'')), 'COLLATE')>0)",
        [table],
        |r| r.get(0),
    )?;
    if !table_ok {
        return Err(TelegramStateSchemaError::Incompatible(table));
    }
    Ok(())
}

fn validate_shape(
    db: &Connection,
    table: &'static str,
    required: &[Spec],
    extra: &[Spec],
) -> Result<(), TelegramStateSchemaError> {
    let fields = columns(db, table)?;
    if fields.len() != KEYS.len() + required.len() + extra.len()
        || !KEYS
            .iter()
            .chain(required)
            .chain(extra)
            .all(|s| validate_column(&fields, *s))
    {
        return Err(TelegramStateSchemaError::Incompatible(table));
    }
    Ok(())
}

/// One rollback-safe schema phase on the isolated connection supplied by its caller.
/// No inserts, updates, or deletes of state rows are performed.
pub(crate) fn migrate_telegram_state_schema(
    connection: &mut Connection,
) -> Result<(), TelegramStateSchemaError> {
    let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    stage_telegram_state_schema(&tx)?;
    tx.commit()?;
    Ok(())
}

/// Stage the identical fixed DDL on a transaction already owned by the caller.
/// Never begin, commit, or roll back the transaction here. A phase error
/// obligates the caller to roll back the entire enclosing sequence.
pub(crate) fn stage_telegram_state_schema(
    tx: &Transaction<'_>,
) -> Result<(), TelegramStateSchemaError> {
    ensure_table(tx, "telegram_read_state", CREATE_READ)?;
    for (spec, ddl) in READ_ADDITIVE {
        if !columns(tx, "telegram_read_state")?
            .iter()
            .any(|c| c.name == spec.0)
        {
            tx.execute_batch(ddl)?;
        }
    }
    let additive: Vec<Spec> = READ_ADDITIVE.iter().map(|(spec, _)| *spec).collect();
    validate_shape(tx, "telegram_read_state", READ_REQUIRED, &additive)?;
    ensure_table(tx, "telegram_history_state", CREATE_HISTORY)?;
    validate_shape(tx, "telegram_history_state", HISTORY_REQUIRED, &[])?;
    Ok(())
}

#[cfg(test)]
#[path = "telegram_state_schema_migration_tests.rs"]
mod tests;
