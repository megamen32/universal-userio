//! Fixed existing empty AI/search settings schema only.
//! No settings values, model, provider, credential, grants or activation.
use rusqlite::{Connection, OptionalExtension, Transaction};

#[derive(Debug)]
pub(crate) enum SettingsBaseSchemaError {
    NotIsolated,
    Incompatible(&'static str),
    Storage(rusqlite::Error),
}

impl From<rusqlite::Error> for SettingsBaseSchemaError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error)
    }
}

const AI: &str = "user_ai_settings";
const SEARCH: &str = "user_search_settings";
const CREATE_AI: &str = "CREATE TABLE IF NOT EXISTS main.user_ai_settings (
    user_id TEXT PRIMARY KEY,
    endpoint TEXT NOT NULL,
    model TEXT NOT NULL,
    token TEXT NOT NULL,
    updated_at REAL NOT NULL
)";
const CREATE_SEARCH: &str = "CREATE TABLE IF NOT EXISTS main.user_search_settings (
    user_id TEXT PRIMARY KEY,
    enabled INTEGER NOT NULL DEFAULT 0,
    qdrant_url TEXT NOT NULL DEFAULT '',
    qdrant_collection TEXT NOT NULL DEFAULT '',
    qdrant_token TEXT NOT NULL DEFAULT '',
    embedding_url TEXT NOT NULL DEFAULT '',
    embedding_model TEXT NOT NULL DEFAULT '',
    embedding_token TEXT NOT NULL DEFAULT '',
    dimensions INTEGER NOT NULL DEFAULT 2048,
    priority_conversations TEXT NOT NULL DEFAULT '',
    limits_json TEXT NOT NULL DEFAULT '',
    updated_at REAL NOT NULL
)";

type Spec = (&'static str, &'static str, i64, Option<&'static str>, i64);
const AI_FIELDS: &[Spec] = &[
    ("user_id", "TEXT", 0, None, 1),
    ("endpoint", "TEXT", 1, None, 0),
    ("model", "TEXT", 1, None, 0),
    ("token", "TEXT", 1, None, 0),
    ("updated_at", "REAL", 1, None, 0),
];
const SEARCH_FIELDS: &[Spec] = &[
    ("user_id", "TEXT", 0, None, 1),
    ("enabled", "INTEGER", 1, Some("0"), 0),
    ("qdrant_url", "TEXT", 1, Some("''"), 0),
    ("qdrant_collection", "TEXT", 1, Some("''"), 0),
    ("qdrant_token", "TEXT", 1, Some("''"), 0),
    ("embedding_url", "TEXT", 1, Some("''"), 0),
    ("embedding_model", "TEXT", 1, Some("''"), 0),
    ("embedding_token", "TEXT", 1, Some("''"), 0),
    ("dimensions", "INTEGER", 1, Some("2048"), 0),
    ("priority_conversations", "TEXT", 1, Some("''"), 0),
    ("updated_at", "REAL", 1, None, 0),
];
const LIMITS_FIELD: Spec = ("limits_json", "TEXT", 1, Some("''"), 0);

fn normalized(sql: &str) -> String {
    sql.chars()
        .filter(|c| !c.is_ascii_whitespace())
        .collect::<String>()
        .to_ascii_lowercase()
}

fn expected_sql(fixed: &str) -> String {
    normalized(&fixed.replace("IF NOT EXISTS main.", ""))
}

fn validate(db: &Connection, name: &'static str) -> Result<(), SettingsBaseSchemaError> {
    let stored:Option<String>=db.query_row(
        "SELECT sql FROM main.sqlite_schema WHERE type='table' AND name=?1 COLLATE BINARY AND tbl_name=?1 COLLATE BINARY",
        [name],|r|r.get(0),
    ).optional()?;
    let Some(stored) = stored else {
        return Err(SettingsBaseSchemaError::Incompatible(name));
    };
    let stored = normalized(&stored);
    let mut expected = if name == AI {
        AI_FIELDS.to_vec()
    } else {
        SEARCH_FIELDS.to_vec()
    };
    let valid = if name == AI {
        stored == expected_sql(CREATE_AI)
    } else {
        let fresh = expected_sql(CREATE_SEARCH);
        let old = fresh.replace("limits_jsontextnotnulldefault'',", "");
        // The separate, later legacy ALTER appends the limits column after
        // updated_at. Recognize such existing tables; do not ALTER here.
        let upgraded = old
            .strip_suffix(')')
            .map(|s| format!("{s},limits_jsontextnotnulldefault'')"));
        if stored == fresh || upgraded.as_deref() == Some(stored.as_str()) {
            expected.push(LIMITS_FIELD);
            true
        } else {
            stored == old
        }
    };
    if !valid {
        return Err(SettingsBaseSchemaError::Incompatible(name));
    }
    let mut statement = db.prepare(
        r#"SELECT name,type,"notnull",dflt_value,pk,hidden
        FROM pragma_table_xinfo(?1,'main')"#,
    )?;
    let rows = statement
        .query_map([name], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, Option<String>>(3)?,
                r.get::<_, i64>(4)?,
                r.get::<_, i64>(5)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    if rows.len() != expected.len()
        || !expected.iter().all(|&(column, ty, nn, default, pk)| {
            rows.iter().any(|r| {
                r.0 == column
                    && r.1.eq_ignore_ascii_case(ty)
                    && r.2 == nn
                    && r.3.as_deref() == default
                    && r.4 == pk
                    && r.5 == 0
            })
        })
    {
        return Err(SettingsBaseSchemaError::Incompatible(name));
    }
    Ok(())
}

fn require_isolated(tx: &Transaction<'_>) -> Result<(), SettingsBaseSchemaError> {
    if crate::migration_stage_effect_matches(tx) {
        return Ok(());
    }
    if tx.is_autocommit() {
        return Err(SettingsBaseSchemaError::NotIsolated);
    }
    let mut statement = tx.prepare("PRAGMA database_list")?;
    let mut rows = statement.query([])?;
    let Some(row) = rows.next()? else {
        return Err(SettingsBaseSchemaError::NotIsolated);
    };
    if row.get::<_, String>(1)? != "main"
        || !row.get::<_, String>(2)?.is_empty()
        || rows.next()?.is_some()
    {
        return Err(SettingsBaseSchemaError::NotIsolated);
    }
    Ok(())
}

/// Two adjacent fixed legacy CREATEs. Known earlier settings definitions
/// remain unchanged, including the absent later limits_json column.
/// Only the nested savepoint is committed; no settings rows are accessed.
pub(crate) fn stage_ai_search_settings_base(
    tx: &mut Transaction<'_>,
) -> Result<(), SettingsBaseSchemaError> {
    require_isolated(tx)?;
    let phase = tx.savepoint()?;
    phase.execute_batch(CREATE_AI)?;
    validate(&phase, AI)?;
    phase.execute_batch(CREATE_SEARCH)?;
    validate(&phase, SEARCH)?;
    phase.commit()?;
    Ok(())
}

const ADD_LIMITS_JSON: &str =
    "ALTER TABLE main.user_search_settings ADD COLUMN limits_json TEXT NOT NULL DEFAULT ''";

fn limits_present(db: &Connection) -> rusqlite::Result<bool> {
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_xinfo('user_search_settings','main')
            WHERE name='limits_json' COLLATE BINARY)",
        [],
        |r| r.get(0),
    )
}

/// Separate fixed later legacy ALTER, not part of earlier base CREATEs.
/// Existing compatible definitions are unchanged; no row values are read.
pub(crate) fn stage_search_limits_additive(
    tx: &mut Transaction<'_>,
) -> Result<bool, SettingsBaseSchemaError> {
    require_isolated(tx)?;
    let phase = tx.savepoint()?;
    validate(&phase, SEARCH)?;
    let added = !limits_present(&phase)?;
    if added {
        phase.execute_batch(ADD_LIMITS_JSON)?;
    }
    validate(&phase, SEARCH)?;
    if !limits_present(&phase)? {
        return Err(SettingsBaseSchemaError::Incompatible(SEARCH));
    }
    phase.commit()?;
    Ok(added)
}

#[cfg(test)]
#[path = "ai_search_settings_base_schema_tests.rs"]
mod tests;
