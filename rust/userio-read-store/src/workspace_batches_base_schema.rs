//! Fixed existing empty workspace batch schema only.
//! No event grouping, claim rows, backfill, permission or delivery.
use rusqlite::{Connection, OptionalExtension, Transaction};

#[derive(Debug)]
pub(crate) enum WorkspaceBatchesBaseError {
    NotIsolated,
    Incompatible(&'static str),
    Storage(rusqlite::Error),
}

impl From<rusqlite::Error> for WorkspaceBatchesBaseError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error)
    }
}

const TABLE: &str = "workspace_batches";
const INDEX: &str = "workspace_batches_leader_idx";
const CREATE_TABLE: &str = "CREATE TABLE IF NOT EXISTS main.workspace_batches (
    user_id TEXT NOT NULL,leader_seq INTEGER NOT NULL,event_seq INTEGER NOT NULL,
    PRIMARY KEY(user_id,event_seq)
)";
const CREATE_INDEX:&str="CREATE INDEX IF NOT EXISTS main.workspace_batches_leader_idx ON workspace_batches(user_id,leader_seq,event_seq)";

fn normalized(sql: &str) -> String {
    sql.chars()
        .filter(|c| !c.is_ascii_whitespace())
        .collect::<String>()
        .to_ascii_lowercase()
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

fn validate_table(db: &Connection) -> Result<(), WorkspaceBatchesBaseError> {
    let mut statement = db.prepare(
        r#"SELECT name,type,"notnull",dflt_value,pk,hidden
        FROM pragma_table_xinfo('workspace_batches','main') ORDER BY cid"#,
    )?;
    let fields = statement
        .query_map([], |r| {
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
    let expected = [
        ("user_id", "TEXT", 1),
        ("leader_seq", "INTEGER", 0),
        ("event_seq", "INTEGER", 2),
    ];
    if fields.len() != expected.len()
        || !fields.iter().zip(expected).all(|(f, (column, ty, pk))| {
            f.0 == column
                && f.1.eq_ignore_ascii_case(ty)
                && f.2 == 1
                && f.3.is_none()
                && f.4 == pk
                && f.5 == 0
        })
    {
        return Err(WorkspaceBatchesBaseError::Incompatible(TABLE));
    }
    let pk:Option<String>=db.query_row(
        r#"SELECT name FROM pragma_index_list('workspace_batches','main') WHERE "unique"=1 AND origin='pk' AND partial=0"#,
        [],|r|r.get(0),
    ).optional()?;
    let Some(pk) = pk else {
        return Err(WorkspaceBatchesBaseError::Incompatible(TABLE));
    };
    if !keys_match(db, &pk, &["user_id", "event_seq"])? {
        return Err(WorkspaceBatchesBaseError::Incompatible(TABLE));
    }
    Ok(())
}

fn validate_index(db: &Connection) -> Result<(), WorkspaceBatchesBaseError> {
    let ordinary: bool = db.query_row(
        r#"SELECT EXISTS(SELECT 1 FROM pragma_index_list('workspace_batches','main')
            WHERE name=?1 COLLATE BINARY AND "unique"=0 AND origin='c' AND partial=0)"#,
        [INDEX],
        |r| r.get(0),
    )?;
    if !ordinary || !keys_match(db, INDEX, &["user_id", "leader_seq", "event_seq"])? {
        return Err(WorkspaceBatchesBaseError::Incompatible(INDEX));
    }
    Ok(())
}

fn compatible_exists(
    db: &Connection,
    name: &'static str,
    kind: &str,
    fixed: &str,
) -> Result<bool, WorkspaceBatchesBaseError> {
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
        || actual_table != TABLE
        || !sql
            .as_deref()
            .is_some_and(|s| normalized(s) == normalized(&fixed.replace("IF NOT EXISTS main.", "")))
    {
        return Err(WorkspaceBatchesBaseError::Incompatible(name));
    }
    if name == TABLE {
        validate_table(db)?;
    } else {
        validate_index(db)?;
    }
    Ok(true)
}

fn require_isolated(tx: &Transaction<'_>) -> Result<(), WorkspaceBatchesBaseError> {
    if crate::migration_stage_effect_matches(tx) {
        return Ok(());
    }
    if tx.is_autocommit() {
        return Err(WorkspaceBatchesBaseError::NotIsolated);
    }
    let mut statement = tx.prepare("PRAGMA database_list")?;
    let mut rows = statement.query([])?;
    let Some(row) = rows.next()? else {
        return Err(WorkspaceBatchesBaseError::NotIsolated);
    };
    if row.get::<_, String>(1)? != "main"
        || !row.get::<_, String>(2)?.is_empty()
        || rows.next()?.is_some()
    {
        return Err(WorkspaceBatchesBaseError::NotIsolated);
    }
    Ok(())
}

/// Two exact fixed CREATEs at the later legacy constructor stage, after the
/// separate queued_at/data migration. This does not certify that predecessor.
/// Caller retains an isolated fictional outer transaction; no rows accessed.
pub(crate) fn stage_workspace_batches_base(
    tx: &mut Transaction<'_>,
) -> Result<(), WorkspaceBatchesBaseError> {
    require_isolated(tx)?;
    let phase = tx.savepoint()?;
    let table = compatible_exists(&phase, TABLE, "table", CREATE_TABLE)?;
    let index = compatible_exists(&phase, INDEX, "index", CREATE_INDEX)?;
    if !table {
        phase.execute_batch(CREATE_TABLE)?;
    }
    if !compatible_exists(&phase, TABLE, "table", CREATE_TABLE)? {
        return Err(WorkspaceBatchesBaseError::Incompatible(TABLE));
    }
    if !index {
        phase.execute_batch(CREATE_INDEX)?;
    }
    if !compatible_exists(&phase, INDEX, "index", CREATE_INDEX)? {
        return Err(WorkspaceBatchesBaseError::Incompatible(INDEX));
    }
    phase.commit()?;
    Ok(())
}

#[cfg(test)]
#[path = "workspace_batches_base_schema_tests.rs"]
mod tests;
