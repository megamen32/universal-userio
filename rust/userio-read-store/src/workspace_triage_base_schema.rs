//! Fixed existing empty workspace triage schema only.
//! No triage execution, rows, send state, receipt values, or authority.
use rusqlite::{Connection, OptionalExtension, Transaction};

#[derive(Debug)]
pub(crate) enum WorkspaceTriageBaseError {
    NotIsolated,
    Incompatible(&'static str),
    Storage(rusqlite::Error),
}

impl From<rusqlite::Error> for WorkspaceTriageBaseError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error)
    }
}

const SETTINGS: &str = "workspace_triage_settings";
const TRIAGE: &str = "workspace_triage";
const INDEX: &str = "workspace_triage_status_idx";
const CREATE_SETTINGS: &str = "CREATE TABLE IF NOT EXISTS main.workspace_triage_settings (
    user_id TEXT PRIMARY KEY,enabled INTEGER NOT NULL DEFAULT 1,
    threshold REAL NOT NULL DEFAULT 0.75,
    min_confidence REAL NOT NULL DEFAULT 0.65,
    revision INTEGER NOT NULL DEFAULT 1,updated_at REAL NOT NULL
)";
const CREATE_TRIAGE: &str = "CREATE TABLE IF NOT EXISTS main.workspace_triage (
    user_id TEXT NOT NULL,event_seq INTEGER NOT NULL,request_id TEXT NOT NULL,
    status TEXT NOT NULL,result_json TEXT,draft_ids_json TEXT NOT NULL DEFAULT '[]',
    attempts INTEGER NOT NULL DEFAULT 0,last_error TEXT,
    send_state TEXT NOT NULL DEFAULT 'none',selected_draft_id TEXT,
    send_actor TEXT,send_receipt TEXT,deep_actor TEXT,deep_requested_at REAL,
    feedback_label TEXT,feedback_actor TEXT,feedback_at REAL,
    created_at REAL NOT NULL,updated_at REAL NOT NULL,
    PRIMARY KEY(user_id,event_seq),UNIQUE(user_id,request_id)
)";
const CREATE_INDEX: &str = "CREATE INDEX IF NOT EXISTS main.workspace_triage_status_idx
    ON workspace_triage(user_id,status,event_seq)";

fn normalized(sql: &str) -> String {
    // All literals in these exact fixed DDLs are unescaped. Ignore only
    // ASCII spacing/case outside quoted defaults; preserve default values.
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

fn validate_definition(
    db: &Connection,
    kind: &str,
    name: &'static str,
    table: &str,
    fixed: &str,
) -> Result<(), WorkspaceTriageBaseError> {
    let stored:Option<String>=db.query_row(
        "SELECT sql FROM main.sqlite_schema WHERE type=?1 AND name=?2 COLLATE BINARY AND tbl_name=?3 COLLATE BINARY",
        [kind,name,table],|r|r.get(0),
    ).optional()?;
    if !stored
        .as_deref()
        .is_some_and(|sql| normalized(sql) == normalized(&fixed.replace("IF NOT EXISTS main.", "")))
    {
        return Err(WorkspaceTriageBaseError::Incompatible(name));
    }
    Ok(())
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

fn validate_unique(
    db: &Connection,
    table: &'static str,
    origin: &str,
    expected: &[&str],
) -> Result<(), WorkspaceTriageBaseError> {
    let mut statement=db.prepare(
        r#"SELECT name FROM pragma_index_list(?1,'main') WHERE "unique"=1 AND origin=?2 AND partial=0"#,
    )?;
    let keys = statement
        .query_map([table, origin], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    if keys.len() != 1 || !keys_match(db, &keys[0], expected)? {
        return Err(WorkspaceTriageBaseError::Incompatible(table));
    }
    Ok(())
}

fn validate_tables(db: &Connection) -> Result<(), WorkspaceTriageBaseError> {
    validate_definition(db, "table", SETTINGS, SETTINGS, CREATE_SETTINGS)?;
    validate_definition(db, "table", TRIAGE, TRIAGE, CREATE_TRIAGE)?;
    validate_unique(db, SETTINGS, "pk", &["user_id"])?;
    validate_unique(db, TRIAGE, "pk", &["user_id", "event_seq"])?;
    validate_unique(db, TRIAGE, "u", &["user_id", "request_id"])?;
    Ok(())
}

fn validate_index(db: &Connection) -> Result<(), WorkspaceTriageBaseError> {
    validate_definition(db, "index", INDEX, TRIAGE, CREATE_INDEX)?;
    let shape: bool = db.query_row(
        r#"SELECT EXISTS(SELECT 1 FROM pragma_index_list('workspace_triage','main')
            WHERE name=?1 COLLATE BINARY AND "unique"=0 AND origin='c' AND partial=0)"#,
        [INDEX],
        |r| r.get(0),
    )?;
    if !shape || !keys_match(db, INDEX, &["user_id", "status", "event_seq"])? {
        return Err(WorkspaceTriageBaseError::Incompatible(INDEX));
    }
    Ok(())
}

fn require_isolated(tx: &Transaction<'_>) -> Result<(), WorkspaceTriageBaseError> {
    if crate::migration_stage_effect_matches(tx) {
        return Ok(());
    }
    if tx.is_autocommit() {
        return Err(WorkspaceTriageBaseError::NotIsolated);
    }
    let mut statement = tx.prepare("PRAGMA database_list")?;
    let mut rows = statement.query([])?;
    let Some(row) = rows.next()? else {
        return Err(WorkspaceTriageBaseError::NotIsolated);
    };
    if row.get::<_, String>(1)? != "main"
        || !row.get::<_, String>(2)?.is_empty()
        || rows.next()?.is_some()
    {
        return Err(WorkspaceTriageBaseError::NotIsolated);
    }
    Ok(())
}

/// Three adjacent fixed legacy CREATEs in their original order, only on the
/// caller's fictional transaction. No existing row is read or changed.
pub(crate) fn stage_workspace_triage_base(
    tx: &mut Transaction<'_>,
) -> Result<(), WorkspaceTriageBaseError> {
    require_isolated(tx)?;
    let phase = tx.savepoint()?;
    phase.execute_batch(CREATE_SETTINGS)?;
    phase.execute_batch(CREATE_TRIAGE)?;
    validate_tables(&phase)?;
    phase.execute_batch(CREATE_INDEX)?;
    validate_index(&phase)?;
    phase.commit()?;
    Ok(())
}

#[cfg(test)]
#[path = "workspace_triage_base_schema_tests.rs"]
mod tests;

// Private existing workspace.triage.get read-only metadata.
#[allow(dead_code)]
#[path = "workspace_triage_settings_read.rs"]
pub(crate) mod settings_read;
