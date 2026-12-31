//! Fixed empty relational search prerequisites only. No FTS, triggers,
//! readiness marker, reindex, backfill, row reads/writes or startup activation.
use rusqlite::{Connection, OptionalExtension, Transaction};

#[derive(Debug)]
pub(crate) enum SearchRelationalBaseError {
    NotIsolatedTransaction,
    IncompatibleTable(&'static str),
    Storage(rusqlite::Error),
}

impl From<rusqlite::Error> for SearchRelationalBaseError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error)
    }
}

const PROFILES: &str = r#"CREATE TABLE IF NOT EXISTS main.search_profiles (
        user_id TEXT NOT NULL,conversation_id TEXT NOT NULL,username TEXT NOT NULL DEFAULT '',
        first_name TEXT NOT NULL DEFAULT '',last_name TEXT NOT NULL DEFAULT '',phone TEXT NOT NULL DEFAULT '',
        PRIMARY KEY(user_id,conversation_id));"#;
const INDEX_STATE: &str = r#"CREATE TABLE IF NOT EXISTS main.search_index_state (
        key TEXT PRIMARY KEY, value TEXT NOT NULL);"#;
const ATTACHMENT_TEXT: &str = r#"CREATE TABLE IF NOT EXISTS main.attachment_search_text (
            user_id TEXT NOT NULL, source TEXT NOT NULL, message_id TEXT NOT NULL,
            idx INTEGER NOT NULL, text TEXT NOT NULL,
            PRIMARY KEY(user_id,source,message_id,idx));"#;
const ATTACHMENT_REVISION: &str = r#"CREATE TABLE IF NOT EXISTS main.attachment_search_revision (
            user_id TEXT NOT NULL, source TEXT NOT NULL, message_id TEXT NOT NULL,
            idx INTEGER NOT NULL, revision INTEGER NOT NULL DEFAULT 0,
            PRIMARY KEY(user_id,source,message_id,idx));"#;

type ColumnSpec = (&'static str, &'static str, i64, i64, Option<&'static str>);
const PROFILES_COLUMNS: &[ColumnSpec] = &[
    ("user_id", "TEXT", 1, 1, None),
    ("conversation_id", "TEXT", 1, 2, None),
    ("username", "TEXT", 1, 0, Some("''")),
    ("first_name", "TEXT", 1, 0, Some("''")),
    ("last_name", "TEXT", 1, 0, Some("''")),
    ("phone", "TEXT", 1, 0, Some("''")),
];
const STATE_COLUMNS: &[ColumnSpec] = &[
    // The legacy rowid table's TEXT PRIMARY KEY is nullable. Preserve the
    // declaration exactly; this base stage never creates any state key.
    ("key", "TEXT", 0, 1, None),
    ("value", "TEXT", 1, 0, None),
];
const TEXT_COLUMNS: &[ColumnSpec] = &[
    ("user_id", "TEXT", 1, 1, None),
    ("source", "TEXT", 1, 2, None),
    ("message_id", "TEXT", 1, 3, None),
    ("idx", "INTEGER", 1, 4, None),
    ("text", "TEXT", 1, 0, None),
];
const REVISION_COLUMNS: &[ColumnSpec] = &[
    ("user_id", "TEXT", 1, 1, None),
    ("source", "TEXT", 1, 2, None),
    ("message_id", "TEXT", 1, 3, None),
    ("idx", "INTEGER", 1, 4, None),
    ("revision", "INTEGER", 1, 0, Some("0")),
];

const TABLES: &[(&str, &str, &[ColumnSpec])] = &[
    ("search_profiles", PROFILES, PROFILES_COLUMNS),
    ("search_index_state", INDEX_STATE, STATE_COLUMNS),
    ("attachment_search_text", ATTACHMENT_TEXT, TEXT_COLUMNS),
    (
        "attachment_search_revision",
        ATTACHMENT_REVISION,
        REVISION_COLUMNS,
    ),
];

fn require_isolated(transaction: &Transaction<'_>) -> Result<(), SearchRelationalBaseError> {
    if crate::migration_stage_effect_matches(transaction) {
        return Ok(());
    }
    if transaction.is_autocommit() {
        return Err(SearchRelationalBaseError::NotIsolatedTransaction);
    }
    let mut statement = transaction.prepare("PRAGMA database_list")?;
    let mut rows = statement.query([])?;
    let Some(row) = rows.next()? else {
        return Err(SearchRelationalBaseError::NotIsolatedTransaction);
    };
    let schema: String = row.get(1)?;
    let filename: String = row.get(2)?;
    if schema != "main" || !filename.is_empty() || rows.next()?.is_some() {
        return Err(SearchRelationalBaseError::NotIsolatedTransaction);
    }
    Ok(())
}

fn normalized(sql: &str) -> String {
    sql.chars()
        .filter(|c| !c.is_ascii_whitespace())
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

fn validate(
    db: &Connection,
    name: &'static str,
    ddl: &str,
    columns: &[ColumnSpec],
) -> Result<(), SearchRelationalBaseError> {
    let bad = || SearchRelationalBaseError::IncompatibleTable(name);
    // Exact known definition validates PK/column constraints/defaults. No
    // executing stored SQL, no introspection of FTS tables or trigger bodies.
    let actual: Option<String> = db
        .query_row(
            "SELECT sql FROM main.sqlite_schema WHERE name=?1 COLLATE BINARY AND type='table'",
            [name],
            |r| r.get(0),
        )
        .optional()?;
    let expected = normalized(ddl).replace("createtableifnotexistsmain.", "createtable");
    if actual.as_deref().map(normalized).as_deref() != Some(expected.trim_end_matches(';')) {
        return Err(bad());
    }
    let mut statement=db.prepare(
        r#"SELECT name,type,"notnull",pk,dflt_value,hidden FROM pragma_table_xinfo(?1,'main') ORDER BY cid"#)?;
    let mapped = statement.query_map([name], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, i64>(2)?,
            row.get::<_, i64>(3)?,
            row.get::<_, Option<String>>(4)?,
            row.get::<_, i64>(5)?,
        ))
    })?;
    let actual = mapped.collect::<rusqlite::Result<Vec<_>>>()?;
    if actual.len() != columns.len()
        || !actual
            .iter()
            .zip(columns)
            .all(|(c, &(name, ty, nn, pk, default))| {
                c.0 == name
                    && c.1.eq_ignore_ascii_case(ty)
                    && c.2 == nn
                    && c.3 == pk
                    && c.4.as_deref() == default
                    && c.5 == 0
            })
    {
        return Err(bad());
    }
    Ok(())
}

/// Create exactly the four fixed ordinary tables, or preserve their existing
/// compatible definitions. A nested savepoint rolls this phase back on
/// any conflict. The caller retains the outer transaction.
pub(crate) fn stage_search_relational_base_schema(
    transaction: &mut Transaction<'_>,
) -> Result<(), SearchRelationalBaseError> {
    stage_relational_tables(transaction, TABLES)
}

fn stage_relational_tables(
    transaction: &mut Transaction<'_>,
    tables: &[(&'static str, &'static str, &[ColumnSpec])],
) -> Result<(), SearchRelationalBaseError> {
    require_isolated(transaction)?;
    let phase = transaction.savepoint()?;
    for &(name, ddl, columns) in tables {
        phase.execute_batch(ddl)?;
        validate(&phase, name, ddl, columns)?;
    }
    phase.commit()?;
    Ok(())
}

#[cfg(test)]
#[path = "search_relational_base_schema_tests.rs"]
mod tests;

#[path = "attachment_fts_base_schema.rs"]
pub(crate) mod attachment_fts_base_schema;

#[path = "search_structure_prefix.rs"]
pub(crate) mod search_structure_prefix;

#[path = "search_catalog_observation.rs"]
pub(crate) mod search_catalog_observation;
