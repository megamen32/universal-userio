//! Fixed existing empty workspace claim/log schema only.
//! No lease or claim operation, row/log values, token values, or authority.
use rusqlite::{Connection, OptionalExtension, Transaction};

#[derive(Debug)]
pub(crate) enum WorkspaceClaimsBaseError {
    NotIsolated,
    Incompatible(&'static str),
    Storage(rusqlite::Error),
}

impl From<rusqlite::Error> for WorkspaceClaimsBaseError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error)
    }
}

const CLAIMS: &str = "workspace_claims";
const CLAIMS_INDEX: &str = "workspace_claims_user_status_idx";
const LOG: &str = "workspace_claim_log";
const LOG_INDEX: &str = "workspace_claim_log_event_idx";
const CREATE_CLAIMS: &str = "CREATE TABLE IF NOT EXISTS main.workspace_claims (
    user_id TEXT NOT NULL,event_seq INTEGER NOT NULL,
    worker_id TEXT NOT NULL,lease_token_hash TEXT NOT NULL,
    status TEXT NOT NULL,lease_expires_at REAL NOT NULL,
    attempts INTEGER NOT NULL DEFAULT 1,claimed_at REAL NOT NULL,
    updated_at REAL NOT NULL,completed_at REAL,last_error TEXT,
    PRIMARY KEY(user_id,event_seq)
)";
const CREATE_CLAIMS_INDEX: &str = "CREATE INDEX IF NOT EXISTS main.workspace_claims_user_status_idx
    ON workspace_claims(user_id,status,lease_expires_at,event_seq)";
const CREATE_LOG: &str = "CREATE TABLE IF NOT EXISTS main.workspace_claim_log (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    user_id TEXT NOT NULL,event_seq INTEGER NOT NULL,
    worker_id TEXT NOT NULL,action TEXT NOT NULL,
    at REAL NOT NULL,detail TEXT
)";
const CREATE_LOG_INDEX: &str = "CREATE INDEX IF NOT EXISTS main.workspace_claim_log_event_idx
    ON workspace_claim_log(user_id,event_seq,id)";

const OBJECTS: &[(&str, &str, &str, &str)] = &[
    (CLAIMS, "table", CLAIMS, CREATE_CLAIMS),
    (CLAIMS_INDEX, "index", CLAIMS, CREATE_CLAIMS_INDEX),
    (LOG, "table", LOG, CREATE_LOG),
    (LOG_INDEX, "index", LOG, CREATE_LOG_INDEX),
];

fn normalized(sql: &str) -> String {
    // All defaults in this fixed schema are numeric. Ignore ASCII spacing
    // and case only; never execute or transform a stored definition.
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

fn validate_metadata(db: &Connection, name: &'static str) -> Result<(), WorkspaceClaimsBaseError> {
    let good = match name {
        CLAIMS => {
            let pk: Option<String> = db
                .query_row(
                    r#"SELECT name FROM pragma_index_list('workspace_claims','main')
                WHERE "unique"=1 AND origin='pk' AND partial=0"#,
                    [],
                    |r| r.get(0),
                )
                .optional()?;
            if let Some(pk) = pk {
                keys_match(db, &pk, &["user_id", "event_seq"])?
            } else {
                false
            }
        }
        LOG => db.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_xinfo('workspace_claim_log','main')
                WHERE name='id' COLLATE BINARY AND type='INTEGER' AND pk=1 AND hidden=0)",
            [],
            |r| r.get(0),
        )?,
        CLAIMS_INDEX | LOG_INDEX => {
            let (table, keys): (&str, &[&str]) = if name == CLAIMS_INDEX {
                (
                    CLAIMS,
                    &["user_id", "status", "lease_expires_at", "event_seq"],
                )
            } else {
                (LOG, &["user_id", "event_seq", "id"])
            };
            let ordinary: bool = db.query_row(
                r#"SELECT EXISTS(SELECT 1 FROM pragma_index_list(?1,'main')
                WHERE name=?2 COLLATE BINARY AND "unique"=0 AND origin='c' AND partial=0)"#,
                [table, name],
                |r| r.get(0),
            )?;
            ordinary && keys_match(db, name, keys)?
        }
        _ => false,
    };
    if !good {
        return Err(WorkspaceClaimsBaseError::Incompatible(name));
    }
    Ok(())
}

fn compatible_exists(
    db: &Connection,
    name: &'static str,
    kind: &str,
    table: &str,
    fixed: &str,
) -> Result<bool, WorkspaceClaimsBaseError> {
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
        return Err(WorkspaceClaimsBaseError::Incompatible(name));
    }
    validate_metadata(db, name)?;
    Ok(true)
}

/// Reuse the exact existing legacy schema validation on an actual retained
/// read snapshot. Unlike the migration stage this never creates objects.
pub(crate) fn validate_workspace_claims_read_snapshot(
    snapshot: &Transaction<'_>,
) -> Result<(), WorkspaceClaimsBaseError> {
    for &(name, kind, table, ddl) in OBJECTS {
        if !compatible_exists(snapshot, name, kind, table, ddl)? {
            return Err(WorkspaceClaimsBaseError::Incompatible(name));
        }
    }
    Ok(())
}

fn require_isolated(tx: &Transaction<'_>) -> Result<(), WorkspaceClaimsBaseError> {
    if crate::migration_stage_effect_matches(tx) {
        return Ok(());
    }
    if tx.is_autocommit() {
        return Err(WorkspaceClaimsBaseError::NotIsolated);
    }
    let mut statement = tx.prepare("PRAGMA database_list")?;
    let mut rows = statement.query([])?;
    let Some(row) = rows.next()? else {
        return Err(WorkspaceClaimsBaseError::NotIsolated);
    };
    if row.get::<_, String>(1)? != "main"
        || !row.get::<_, String>(2)?.is_empty()
        || rows.next()?.is_some()
    {
        return Err(WorkspaceClaimsBaseError::NotIsolated);
    }
    Ok(())
}

/// Four consecutive fixed legacy definitions, preflight all existing shapes
/// before any creation; nested savepoint keeps outer caller custody.
pub(crate) fn stage_workspace_claims_base(
    tx: &mut Transaction<'_>,
) -> Result<(), WorkspaceClaimsBaseError> {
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
            return Err(WorkspaceClaimsBaseError::Incompatible(name));
        }
    }
    phase.commit()?;
    Ok(())
}

#[cfg(test)]
#[path = "workspace_claims_base_schema_tests.rs"]
mod tests;
