//! Fixed existing empty semantic V1 derived schema only.
//! No vector, body/hash, queue/meta rows, model, trigger or activation.
use rusqlite::{Connection, OptionalExtension, Transaction};

#[derive(Debug)]
pub(crate) enum SemanticV1BaseError {
    NotIsolated,
    Incompatible(&'static str),
    Storage(rusqlite::Error),
}

impl From<rusqlite::Error> for SemanticV1BaseError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error)
    }
}

const STATE: &str = "search_vector_state";
const STATE_INDEX: &str = "search_vector_state_state";
const QUEUE: &str = "search_vector_queue";
const QUEUE_INDEX: &str = "search_vector_queue_created";
const META: &str = "search_vector_meta";
const CREATE_STATE: &str = "CREATE TABLE IF NOT EXISTS main.search_vector_state (
    message_rowid INTEGER PRIMARY KEY, user_id TEXT NOT NULL,
    conversation_id TEXT NOT NULL, message_id TEXT NOT NULL,
    body_sha256 TEXT NOT NULL, chunks INTEGER NOT NULL DEFAULT 0,
    state TEXT NOT NULL DEFAULT 'pending', error TEXT NOT NULL DEFAULT '',
    updated_at REAL NOT NULL DEFAULT 0)";
const CREATE_STATE_INDEX: &str = "CREATE INDEX IF NOT EXISTS main.search_vector_state_state
    ON search_vector_state(state,message_rowid)";
const CREATE_QUEUE: &str = "CREATE TABLE IF NOT EXISTS main.search_vector_queue (
    message_rowid INTEGER PRIMARY KEY, operation TEXT NOT NULL DEFAULT 'upsert',
    created_at REAL NOT NULL DEFAULT 0)";
const CREATE_QUEUE_INDEX: &str = "CREATE INDEX IF NOT EXISTS main.search_vector_queue_created
    ON search_vector_queue(created_at,message_rowid)";
const CREATE_META: &str = "CREATE TABLE IF NOT EXISTS main.search_vector_meta (
    name TEXT PRIMARY KEY, value TEXT NOT NULL, updated_at REAL NOT NULL)";

const OBJECTS: &[(&str, &str, &str, &str)] = &[
    (STATE, "table", STATE, CREATE_STATE),
    (STATE_INDEX, "index", STATE, CREATE_STATE_INDEX),
    (QUEUE, "table", QUEUE, CREATE_QUEUE),
    (QUEUE_INDEX, "index", QUEUE, CREATE_QUEUE_INDEX),
    (META, "table", META, CREATE_META),
];

fn normalized(sql: &str) -> String {
    // All fixed literals are unescaped; preserve case and whitespace inside
    // quoted defaults, normalize only ASCII spacing/case outside them.
    let mut quoted = false;
    sql.chars()
        .filter_map(|c| {
            if c == '\'' {
                quoted = !quoted;
                Some(c)
            } else if quoted {
                Some(c)
            } else if c.is_ascii_whitespace() {
                None
            } else {
                Some(c.to_ascii_lowercase())
            }
        })
        .collect()
}

fn keys_match(db: &Connection, index: &str, expected: &[&str]) -> rusqlite::Result<bool> {
    let mut statement=db.prepare(
        r#"SELECT name,"desc",coll FROM pragma_index_xinfo(?1,'main') WHERE "key"=1 ORDER BY seqno"#,
    )?;
    let keys = statement
        .query_map([index], |r| {
            Ok((
                r.get::<_, Option<String>>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, Option<String>>(2)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(keys.len() == expected.len()
        && keys.iter().zip(expected).all(|((name, desc, coll), want)| {
            name.as_deref() == Some(*want) && *desc == 0 && coll.as_deref() == Some("BINARY")
        }))
}

fn validate_metadata(db: &Connection, name: &'static str) -> Result<(), SemanticV1BaseError> {
    let good = match name {
        STATE | QUEUE | META => {
            let (pk, ty, count) = if name == META {
                ("name", "TEXT", 3)
            } else if name == STATE {
                ("message_rowid", "INTEGER", 9)
            } else {
                ("message_rowid", "INTEGER", 3)
            };
            let (count_actual, key): (i64, bool) = db.query_row(
                r#"SELECT count(*), EXISTS(SELECT 1 FROM pragma_table_xinfo(?1,'main')
                   WHERE name=?2 COLLATE BINARY AND type=?3 AND pk=1 AND hidden=0 AND "notnull"=0)
                   FROM pragma_table_xinfo(?1,'main')"#,
                [name, pk, ty],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
            count_actual == count && key
        }
        STATE_INDEX | QUEUE_INDEX => {
            let (table, expected): (&str, &[&str]) = if name == STATE_INDEX {
                (STATE, &["state", "message_rowid"])
            } else {
                (QUEUE, &["created_at", "message_rowid"])
            };
            let ordinary: bool = db.query_row(
                r#"SELECT EXISTS(SELECT 1 FROM pragma_index_list(?1,'main')
                    WHERE name=?2 COLLATE BINARY AND "unique"=0 AND origin='c' AND partial=0)"#,
                [table, name],
                |r| r.get(0),
            )?;
            ordinary && keys_match(db, name, expected)?
        }
        _ => false,
    };
    if !good {
        return Err(SemanticV1BaseError::Incompatible(name));
    }
    Ok(())
}

fn compatible_exists(
    db: &Connection,
    name: &'static str,
    kind: &str,
    table: &str,
    fixed: &str,
) -> Result<bool, SemanticV1BaseError> {
    let existing: Option<(String, String, String, Option<String>)> = db
        .query_row(
            "SELECT name,type,tbl_name,sql FROM main.sqlite_schema WHERE name=?1 COLLATE NOCASE",
            [name],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()?;
    let Some((actual_name, actual_kind, actual_table, sql)) = existing else {
        return Ok(false);
    };
    if actual_name != name
        || actual_kind != kind
        || actual_table != table
        || !sql
            .as_deref()
            .is_some_and(|s| normalized(s) == normalized(&fixed.replace("IF NOT EXISTS main.", "")))
    {
        return Err(SemanticV1BaseError::Incompatible(name));
    }
    validate_metadata(db, name)?;
    Ok(true)
}

fn require_isolated(tx: &Transaction<'_>) -> Result<(), SemanticV1BaseError> {
    if crate::migration_stage_effect_matches(tx) {
        return Ok(());
    }
    if tx.is_autocommit() {
        return Err(SemanticV1BaseError::NotIsolated);
    }
    let mut statement = tx.prepare("PRAGMA database_list")?;
    let mut rows = statement.query([])?;
    let Some(row) = rows.next()? else {
        return Err(SemanticV1BaseError::NotIsolated);
    };
    if row.get::<_, String>(1)? != "main"
        || !row.get::<_, String>(2)?.is_empty()
        || rows.next()?.is_some()
    {
        return Err(SemanticV1BaseError::NotIsolated);
    }
    Ok(())
}

/// Five adjacent fixed legacy semantic V1 CREATEs in their original order.
/// Preflight existing metadata, then preserve outer caller transaction.
/// No initializer marker, V2, trigger, queue state or other row effect.
pub(crate) fn stage_semantic_v1_base(tx: &mut Transaction<'_>) -> Result<(), SemanticV1BaseError> {
    require_isolated(tx)?;
    let phase = tx.savepoint()?;
    let existing = OBJECTS
        .iter()
        .map(|&(name, kind, table, ddl)| compatible_exists(&phase, name, kind, table, ddl))
        .collect::<Result<Vec<_>, _>>()?;
    for (&(name, kind, table, ddl), present) in OBJECTS.iter().zip(existing) {
        if !present {
            phase.execute_batch(ddl)?;
        }
        if !compatible_exists(&phase, name, kind, table, ddl)? {
            return Err(SemanticV1BaseError::Incompatible(name));
        }
    }
    phase.commit()?;
    Ok(())
}

/// Observe the exact complete existing schema only; no creation or row access.
pub(crate) fn validate_existing_semantic_v1_base(
    db: &Connection,
) -> Result<(), SemanticV1BaseError> {
    for &(name, kind, table, ddl) in OBJECTS {
        if !compatible_exists(db, name, kind, table, ddl)? {
            return Err(SemanticV1BaseError::Incompatible(name));
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "semantic_v1_base_schema_tests.rs"]
mod tests;
