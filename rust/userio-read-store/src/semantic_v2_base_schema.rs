//! Fixed existing empty semantic V2 derived schema only.
//! No namespace or active markers, row values, vectors, model, or activation.
use rusqlite::{Connection, OptionalExtension, Transaction};

#[derive(Debug)]
pub(crate) enum SemanticV2BaseError {
    NotIsolated,
    Incompatible(&'static str),
    Storage(rusqlite::Error),
}

impl From<rusqlite::Error> for SemanticV2BaseError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error)
    }
}

const NAMESPACE: &str = "search_vector_namespace_v2";
const ACTIVE: &str = "search_vector_active_v2";
const STATE: &str = "search_vector_state_v2";
const STATE_INDEX: &str = "search_vector_state_v2_status";
const QUEUE: &str = "search_vector_queue_v2";
const QUEUE_INDEX: &str = "search_vector_queue_v2_created";
const CREATE_NAMESPACE: &str = "CREATE TABLE IF NOT EXISTS main.search_vector_namespace_v2 (
    user_id TEXT NOT NULL, fingerprint TEXT NOT NULL, collection TEXT NOT NULL,
    checkpoint INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY(user_id,fingerprint), UNIQUE(user_id,collection))";
const CREATE_ACTIVE: &str = "CREATE TABLE IF NOT EXISTS main.search_vector_active_v2 (
    user_id TEXT PRIMARY KEY, fingerprint TEXT NOT NULL)";
const CREATE_STATE: &str = "CREATE TABLE IF NOT EXISTS main.search_vector_state_v2 (
    user_id TEXT NOT NULL, fingerprint TEXT NOT NULL, message_rowid INTEGER NOT NULL,
    conversation_id TEXT NOT NULL, message_id TEXT NOT NULL,
    body_sha256 TEXT NOT NULL, chunks INTEGER NOT NULL DEFAULT 0,
    state TEXT NOT NULL DEFAULT 'pending', error TEXT NOT NULL DEFAULT '',
    updated_at REAL NOT NULL DEFAULT 0,
    PRIMARY KEY(user_id,fingerprint,message_rowid))";
const CREATE_STATE_INDEX: &str = "CREATE INDEX IF NOT EXISTS main.search_vector_state_v2_status
    ON search_vector_state_v2(user_id,fingerprint,state,message_rowid)";
const CREATE_QUEUE: &str = "CREATE TABLE IF NOT EXISTS main.search_vector_queue_v2 (
    user_id TEXT NOT NULL, fingerprint TEXT NOT NULL, message_rowid INTEGER NOT NULL,
    operation TEXT NOT NULL DEFAULT 'upsert', created_at REAL NOT NULL DEFAULT 0,
    revision INTEGER NOT NULL DEFAULT 1,
    PRIMARY KEY(user_id,fingerprint,message_rowid))";
const CREATE_QUEUE_INDEX: &str = "CREATE INDEX IF NOT EXISTS main.search_vector_queue_v2_created
    ON search_vector_queue_v2(user_id,fingerprint,created_at,message_rowid)";

const OBJECTS: &[(&str, &str, &str, &str)] = &[
    (NAMESPACE, "table", NAMESPACE, CREATE_NAMESPACE),
    (ACTIVE, "table", ACTIVE, CREATE_ACTIVE),
    (STATE, "table", STATE, CREATE_STATE),
    (STATE_INDEX, "index", STATE, CREATE_STATE_INDEX),
    (QUEUE, "table", QUEUE, CREATE_QUEUE),
    (QUEUE_INDEX, "index", QUEUE, CREATE_QUEUE_INDEX),
];

fn normalized(sql: &str) -> String {
    // All fixed literals are unescaped; preserve case/spacing within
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

fn unique_key(
    db: &Connection,
    table: &str,
    origin: &str,
    expected: &[&str],
) -> rusqlite::Result<bool> {
    let mut statement=db.prepare(
        r#"SELECT name FROM pragma_index_list(?1,'main') WHERE "unique"=1 AND origin=?2 AND partial=0"#,
    )?;
    let names = statement
        .query_map([table, origin], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    if names.len() != 1 {
        return Ok(false);
    }
    keys_match(db, &names[0], expected)
}

fn validate_metadata(db: &Connection, name: &'static str) -> Result<(), SemanticV2BaseError> {
    let good = match name {
        NAMESPACE | ACTIVE | STATE | QUEUE => {
            let (count, pk): (i64, &[&str]) = match name {
                NAMESPACE => (4, &["user_id", "fingerprint"]),
                ACTIVE => (2, &["user_id"]),
                STATE => (10, &["user_id", "fingerprint", "message_rowid"]),
                _ => (6, &["user_id", "fingerprint", "message_rowid"]),
            };
            let actual: i64 = db.query_row(
                "SELECT count(*) FROM pragma_table_xinfo(?1,'main')",
                [name],
                |r| r.get(0),
            )?;
            actual == count
                && unique_key(db, name, "pk", pk)?
                && (name != NAMESPACE || unique_key(db, name, "u", &["user_id", "collection"])?)
        }
        STATE_INDEX | QUEUE_INDEX => {
            let (table, expected): (&str, &[&str]) = if name == STATE_INDEX {
                (STATE, &["user_id", "fingerprint", "state", "message_rowid"])
            } else {
                (
                    QUEUE,
                    &["user_id", "fingerprint", "created_at", "message_rowid"],
                )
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
        return Err(SemanticV2BaseError::Incompatible(name));
    }
    Ok(())
}

fn compatible_exists(
    db: &Connection,
    name: &'static str,
    kind: &str,
    table: &str,
    fixed: &str,
) -> Result<bool, SemanticV2BaseError> {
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
        return Err(SemanticV2BaseError::Incompatible(name));
    }
    validate_metadata(db, name)?;
    Ok(true)
}

fn require_isolated(tx: &Transaction<'_>) -> Result<(), SemanticV2BaseError> {
    if crate::migration_stage_effect_matches(tx) {
        return Ok(());
    }
    if tx.is_autocommit() {
        return Err(SemanticV2BaseError::NotIsolated);
    }
    let mut statement = tx.prepare("PRAGMA database_list")?;
    let mut rows = statement.query([])?;
    let Some(row) = rows.next()? else {
        return Err(SemanticV2BaseError::NotIsolated);
    };
    if row.get::<_, String>(1)? != "main"
        || !row.get::<_, String>(2)?.is_empty()
        || rows.next()?.is_some()
    {
        return Err(SemanticV2BaseError::NotIsolated);
    }
    Ok(())
}

/// Six adjacent exact fixed legacy V2 CREATEs in their original order, after
/// the separate V1 definitions and before separately pending triggers.
/// Preflight catalogue metadata; never create a namespace or active record.
pub(crate) fn stage_semantic_v2_base(tx: &mut Transaction<'_>) -> Result<(), SemanticV2BaseError> {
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
            return Err(SemanticV2BaseError::Incompatible(name));
        }
    }
    phase.commit()?;
    Ok(())
}

/// Observe the exact complete existing schema only; no creation or row access.
pub(crate) fn validate_existing_semantic_v2_base(
    db: &Connection,
) -> Result<(), SemanticV2BaseError> {
    for &(name, kind, table, ddl) in OBJECTS {
        if !compatible_exists(db, name, kind, table, ddl)? {
            return Err(SemanticV2BaseError::Incompatible(name));
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "semantic_v2_base_schema_tests.rs"]
mod tests;
