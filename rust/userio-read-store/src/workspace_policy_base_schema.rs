//! Exact empty legacy workspace policy schema prerequisites only.
//! No default grants, rows, classification, migration marker or activation.
//! Caller-owned fictional in-memory transaction; no path or storage opening.
use rusqlite::{Connection, OptionalExtension, Transaction};

#[derive(Debug)]
pub(crate) enum WorkspacePolicyBaseError {
    NotIsolatedTransaction,
    IncompatibleObject(&'static str),
    Storage(rusqlite::Error),
}

impl From<rusqlite::Error> for WorkspacePolicyBaseError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error)
    }
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) struct WorkspacePolicyBaseOutcome {
    pub(crate) tables_created: usize,
    pub(crate) index_created: bool,
}

type Column = (&'static str, &'static str, i64, Option<&'static str>, i64);
struct Table {
    name: &'static str,
    ddl: &'static str,
    columns: &'static [Column],
    pk: &'static [&'static str],
}

const TABLES: &[Table] = &[
    Table {
        name: "workspace_exclusions",
        ddl: r#"CREATE TABLE IF NOT EXISTS main.workspace_exclusions (
                user_id TEXT NOT NULL,conversation_id TEXT NOT NULL,
                source TEXT NOT NULL,reason TEXT NOT NULL DEFAULT '',
                created_at REAL NOT NULL,updated_at REAL NOT NULL,
                PRIMARY KEY(user_id,conversation_id)
            );"#,
        columns: &[
            ("user_id", "TEXT", 1, None, 1),
            ("conversation_id", "TEXT", 1, None, 2),
            ("source", "TEXT", 1, None, 0),
            ("reason", "TEXT", 1, Some("''"), 0),
            ("created_at", "REAL", 1, None, 0),
            ("updated_at", "REAL", 1, None, 0),
        ],
        pk: &["user_id", "conversation_id"],
    },
    Table {
        name: "workspace_policy_defaults",
        ddl: r#"CREATE TABLE IF NOT EXISTS main.workspace_policy_defaults (
                user_id TEXT NOT NULL,conversation_kind TEXT NOT NULL,
                enabled INTEGER NOT NULL,updated_at REAL NOT NULL,
                PRIMARY KEY(user_id,conversation_kind)
            );"#,
        columns: &[
            ("user_id", "TEXT", 1, None, 1),
            ("conversation_kind", "TEXT", 1, None, 2),
            ("enabled", "INTEGER", 1, None, 0),
            ("updated_at", "REAL", 1, None, 0),
        ],
        pk: &["user_id", "conversation_kind"],
    },
    Table {
        name: "workspace_chat_rules",
        ddl: r#"CREATE TABLE IF NOT EXISTS main.workspace_chat_rules (
                user_id TEXT NOT NULL,conversation_id TEXT NOT NULL,
                action TEXT NOT NULL,reason TEXT NOT NULL DEFAULT '',
                created_at REAL NOT NULL,updated_at REAL NOT NULL,
                PRIMARY KEY(user_id,conversation_id)
            );"#,
        columns: &[
            ("user_id", "TEXT", 1, None, 1),
            ("conversation_id", "TEXT", 1, None, 2),
            ("action", "TEXT", 1, None, 0),
            ("reason", "TEXT", 1, Some("''"), 0),
            ("created_at", "REAL", 1, None, 0),
            ("updated_at", "REAL", 1, None, 0),
        ],
        pk: &["user_id", "conversation_id"],
    },
];
const INDEX_NAME: &str = "workspace_exclusions_user_source_idx";
const INDEX_DDL: &str = r#"CREATE INDEX IF NOT EXISTS main.workspace_exclusions_user_source_idx
                ON workspace_exclusions(user_id,source,conversation_id);"#;
const INDEX_KEYS: &[&str] = &["user_id", "source", "conversation_id"];

fn require_isolated(tx: &Transaction<'_>) -> Result<(), WorkspacePolicyBaseError> {
    if crate::migration_stage_effect_matches(tx) {
        return Ok(());
    }
    let owned: i64 = tx.query_row(
        "SELECT count(*) FROM pragma_database_list
       WHERE name='main' AND file=''",
        [],
        |r| r.get(0),
    )?;
    let total: i64 = tx.query_row("SELECT count(*) FROM pragma_database_list", [], |r| {
        r.get(0)
    })?;
    if tx.is_autocommit() || owned != 1 || total != 1 {
        return Err(WorkspacePolicyBaseError::NotIsolatedTransaction);
    }
    Ok(())
}

fn object(
    db: &Connection,
    name: &'static str,
) -> rusqlite::Result<Option<(String, String, String, String)>> {
    db.query_row(
        "SELECT name,type,tbl_name,COALESCE(sql,'') FROM main.sqlite_schema
      WHERE name=?1 COLLATE NOCASE",
        [name],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
    )
    .optional()
}

fn keys_match(db: &Connection, name: &str, expected: &[&str]) -> rusqlite::Result<bool> {
    let mut statement = db.prepare(
        r#"SELECT name,desc,coll,cid
        FROM pragma_index_xinfo(?1,'main') WHERE "key"=1 ORDER BY seqno"#,
    )?;
    let mut rows = statement.query([name])?;
    for column in expected {
        let Some(row) = rows.next()? else {
            return Ok(false);
        };
        if row.get::<_, Option<String>>(0)?.as_deref() != Some(*column)
            || row.get::<_, i64>(1)? != 0
            || row.get::<_, String>(2)? != "BINARY"
            || row.get::<_, i64>(3)? < 0
        {
            return Ok(false);
        }
    }
    Ok(rows.next()?.is_none())
}

fn table_exists(db: &Connection, table: &Table) -> Result<bool, WorkspacePolicyBaseError> {
    let refuse = || WorkspacePolicyBaseError::IncompatibleObject(table.name);
    let Some((name, kind, tbl, sql)) = object(db, table.name)? else {
        return Ok(false);
    };
    if name != table.name || kind != "table" || tbl != table.name {
        return Err(refuse());
    }
    let ordinary: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_list(?1)
        WHERE schema='main' AND type='table' AND name=?1 COLLATE BINARY AND wr=0 AND strict=0)",
        [table.name],
        |r| r.get(0),
    )?;
    let upper = sql.to_ascii_uppercase();
    if !ordinary
        || ["COLLATE", "CHECK", "REFERENCES", "CONFLICT"]
            .iter()
            .any(|token| upper.contains(*token))
    {
        return Err(refuse());
    }
    let mut statement = db.prepare(
        r#"SELECT name,type,"notnull",dflt_value,pk,hidden
        FROM pragma_table_xinfo(?1,'main') ORDER BY cid"#,
    )?;
    let mut rows = statement.query([table.name])?;
    for (column, ty, nn, default, pk) in table.columns {
        let Some(row) = rows.next()? else {
            return Err(refuse());
        };
        if row.get::<_, String>(0)? != *column
            || !row.get::<_, String>(1)?.trim().eq_ignore_ascii_case(ty)
            || row.get::<_, i64>(2)? != *nn
            || row.get::<_, Option<String>>(3)?.as_deref() != *default
            || row.get::<_, i64>(4)? != *pk
            || row.get::<_, i64>(5)? != 0
        {
            return Err(refuse());
        }
    }
    if rows.next()?.is_some() {
        return Err(refuse());
    }
    let mut statement = db.prepare(
        r#"SELECT name,origin,partial
        FROM pragma_index_list(?1,'main') WHERE "unique"=1"#,
    )?;
    let mut rows = statement.query([table.name])?;
    let Some(row) = rows.next()? else {
        return Err(refuse());
    };
    let index: String = row.get(0)?;
    if row.get::<_, String>(1)? != "pk"
        || row.get::<_, i64>(2)? != 0
        || !keys_match(db, &index, table.pk)?
        || rows.next()?.is_some()
    {
        return Err(refuse());
    }
    Ok(true)
}

fn index_exists(db: &Connection) -> Result<bool, WorkspacePolicyBaseError> {
    let refuse = || WorkspacePolicyBaseError::IncompatibleObject(INDEX_NAME);
    let Some((name, kind, tbl, _)) = object(db, INDEX_NAME)? else {
        return Ok(false);
    };
    if name != INDEX_NAME || kind != "index" || tbl != "workspace_exclusions" {
        return Err(refuse());
    }
    let ordinary: bool = db.query_row(
        r#"SELECT EXISTS(SELECT 1 FROM pragma_index_list('workspace_exclusions','main')
        WHERE name=?1 COLLATE BINARY AND "unique"=0 AND origin='c' AND partial=0)"#,
        [INDEX_NAME],
        |r| r.get(0),
    )?;
    if !ordinary || !keys_match(db, INDEX_NAME, INDEX_KEYS)? {
        return Err(refuse());
    }
    Ok(true)
}

// Check all existing objects before any DDL. The exact fixed empty schema
// is the only change. Caller retains rollback and future migration custody.
pub(crate) fn stage_workspace_policy_base(
    tx: &Transaction<'_>,
) -> Result<WorkspacePolicyBaseOutcome, WorkspacePolicyBaseError> {
    require_isolated(tx)?;
    let tables = TABLES
        .iter()
        .map(|t| table_exists(tx, t))
        .collect::<Result<Vec<_>, _>>()?;
    let index = index_exists(tx)?;
    let mut result = WorkspacePolicyBaseOutcome {
        tables_created: 0,
        index_created: false,
    };
    for (table, exists) in TABLES.iter().zip(tables) {
        if !exists {
            tx.execute_batch(table.ddl)?;
            result.tables_created += 1;
        }
        // The legacy index immediately follows its exclusions table, before
        // either workspace_policy_defaults or workspace_chat_rules.
        if table.name == "workspace_exclusions" && !index {
            tx.execute_batch(INDEX_DDL)?;
            result.index_created = true;
        }
    }
    for table in TABLES {
        if !table_exists(tx, table)? {
            return Err(WorkspacePolicyBaseError::IncompatibleObject(table.name));
        }
    }
    if !index_exists(tx)? {
        return Err(WorkspacePolicyBaseError::IncompatibleObject(INDEX_NAME));
    }
    Ok(result)
}

#[cfg(test)]
#[path = "workspace_policy_base_schema_tests.rs"]
mod tests;
