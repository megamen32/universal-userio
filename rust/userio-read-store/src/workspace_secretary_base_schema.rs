//! Fixed empty base schema only, before subsequent additive/retry stages.
//! Caller-owned synthetic transaction; never reads or writes event/job rows.
use super::{index_columns, inspect, SecretaryMigrationError};
use rusqlite::{Connection, Transaction};

#[derive(Debug)]
pub(crate) enum BaseSchemaError {
    NotIsolatedTransaction,
    IncompatibleWorkspace,
    IncompatibleSecretary(SecretaryMigrationError),
    Storage(rusqlite::Error),
}

impl From<rusqlite::Error> for BaseSchemaError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error)
    }
}

const WORKSPACE_TABLE: &str = r#"CREATE TABLE IF NOT EXISTS main.workspace_events (
                seq INTEGER PRIMARY KEY AUTOINCREMENT,
                user_id TEXT NOT NULL,source TEXT NOT NULL,
                message_id TEXT NOT NULL,conversation_id TEXT NOT NULL,
                eligible INTEGER NOT NULL DEFAULT 0,
                reconciled INTEGER NOT NULL DEFAULT 0,
                UNIQUE(user_id,source,message_id)
            );"#;
const WORKSPACE_INDEX: &str = r#"CREATE INDEX IF NOT EXISTS main.workspace_events_user_seq_idx
                ON workspace_events(user_id,seq);"#;
const SECRETARY_TABLE: &str = r#"CREATE TABLE IF NOT EXISTS main.conversation_secretary_jobs (
                user_id TEXT NOT NULL,job_id TEXT NOT NULL,
                conversation_id TEXT NOT NULL,event_seq INTEGER NOT NULL,
                triage_request_id TEXT NOT NULL,actor TEXT NOT NULL,
                source TEXT NOT NULL,account_ref TEXT NOT NULL,
                peer_id TEXT NOT NULL,message_id TEXT NOT NULL,
                parent_job_id TEXT,attempt INTEGER NOT NULL DEFAULT 1,
                status TEXT NOT NULL DEFAULT 'accepted',worker_id TEXT,
                session_id TEXT,session_url TEXT,result_text TEXT,last_error TEXT,
                created_at REAL NOT NULL,updated_at REAL NOT NULL,
                PRIMARY KEY(user_id,job_id),
                UNIQUE(user_id,parent_job_id),
                UNIQUE(user_id,conversation_id,event_seq,attempt)
            );"#;
const SECRETARY_INDEX: &str = r#"CREATE INDEX IF NOT EXISTS main.conversation_secretary_jobs_status_idx
                ON conversation_secretary_jobs(user_id,status,created_at);"#;

fn require_isolated(transaction: &Transaction<'_>) -> Result<(), BaseSchemaError> {
    if crate::migration_stage_effect_matches(transaction) {
        return Ok(());
    }
    if transaction.is_autocommit() {
        return Err(BaseSchemaError::NotIsolatedTransaction);
    }
    let mut statement = transaction.prepare("PRAGMA database_list")?;
    let mut rows = statement.query([])?;
    let Some(row) = rows.next()? else {
        return Err(BaseSchemaError::NotIsolatedTransaction);
    };
    let schema: String = row.get(1)?;
    let filename: String = row.get(2)?;
    if schema != "main" || !filename.is_empty() || rows.next()?.is_some() {
        return Err(BaseSchemaError::NotIsolatedTransaction);
    }
    Ok(())
}

fn normalized(sql: &str) -> String {
    sql.chars()
        .filter(|c| !c.is_ascii_whitespace())
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

pub(crate) fn validate_workspace(db: &Connection) -> Result<(), BaseSchemaError> {
    // All supported workspace table variants are exact legacy base plus
    // either or both flag columns, in either observed order, and the known
    // later queued_at append only after both required flags.
    // Unknown constraints/aliases/generated columns are not accepted.
    let actual: String = db.query_row(
        "SELECT sql FROM main.sqlite_schema WHERE type='table' AND name='workspace_events' COLLATE BINARY",
        [], |row| row.get(0)
    )?;
    let actual = normalized(&actual);
    let canonical = normalized(WORKSPACE_TABLE)
        .replace("createtableifnotexistsmain.", "createtable")
        .trim_end_matches(';')
        .to_owned();
    let eligible = "eligibleintegernotnulldefault0,";
    let reconciled = "reconciledintegernotnulldefault0,";
    let without_eligible = canonical.replace(eligible, "");
    let without_reconciled = canonical.replace(reconciled, "");
    let without_both = without_eligible.replace(reconciled, "");
    let reversed = canonical.replace(
        &format!("{eligible}{reconciled}"),
        &format!("{reconciled}{eligible}"),
    );
    let add_queue_time = |sql: &str| {
        sql.replacen(
            "unique(user_id,source,message_id)",
            "queued_atrealnotnulldefault0,unique(user_id,source,message_id)",
            1,
        )
    };
    let canonical_queued = add_queue_time(&canonical);
    let reversed_queued = add_queue_time(&reversed);
    if ![
        canonical,
        without_eligible,
        without_reconciled,
        without_both,
        reversed,
        canonical_queued,
        reversed_queued,
    ]
    .contains(&actual)
    {
        return Err(BaseSchemaError::IncompatibleWorkspace);
    }
    let conflict: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM main.sqlite_schema
           WHERE (type='trigger' AND tbl_name='workspace_events' COLLATE NOCASE)
              OR (name='workspace_events_user_seq_idx' COLLATE NOCASE
                  AND (type<>'index' OR tbl_name<>'workspace_events')))",
        [],
        |row| row.get(0),
    )?;
    if conflict {
        return Err(BaseSchemaError::IncompatibleWorkspace);
    }
    let index: (bool, String, bool) = db.query_row(
        r#"SELECT "unique",origin,partial FROM pragma_index_list('workspace_events','main')
            WHERE name='workspace_events_user_seq_idx' COLLATE BINARY"#,
        [],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    )?;
    if index != (false, "c".to_owned(), false)
        || index_columns(db, "workspace_events_user_seq_idx")
            .map_err(|_| BaseSchemaError::IncompatibleWorkspace)?
            != ["user_id", "seq"]
    {
        return Err(BaseSchemaError::IncompatibleWorkspace);
    }
    Ok(())
}

// Keep the fixed operations shared by separate and grouped entry points.
fn stage_workspace_events_in(phase: &Connection) -> Result<(), BaseSchemaError> {
    phase.execute_batch(WORKSPACE_TABLE)?;
    phase.execute_batch(WORKSPACE_INDEX)?;
    validate_workspace(phase)?;
    Ok(())
}

fn stage_secretary_jobs_in(phase: &Connection) -> Result<(), BaseSchemaError> {
    phase.execute_batch(SECRETARY_TABLE)?;
    phase.execute_batch(SECRETARY_INDEX)?;
    // Reuse the exact existing legacy shape and index classifier. No call to
    // the subsequent secretary migration and no root-index creation.
    inspect(phase).map_err(BaseSchemaError::IncompatibleSecretary)?;
    Ok(())
}

/// Stage only the existing workspace table and its index. The caller retains
/// the outer transaction for the intervening legacy base schema phases.
pub(crate) fn stage_workspace_events_base_schema(
    transaction: &mut Transaction<'_>,
) -> Result<(), BaseSchemaError> {
    require_isolated(transaction)?;
    let phase = transaction.savepoint()?;
    stage_workspace_events_in(&phase)?;
    phase.commit()?;
    Ok(())
}

/// Stage only the existing secretary table and its index, after the
/// intervening legacy base phases. Never commits the caller transaction.
pub(crate) fn stage_secretary_jobs_base_schema(
    transaction: &mut Transaction<'_>,
) -> Result<(), BaseSchemaError> {
    require_isolated(transaction)?;
    let phase = transaction.savepoint()?;
    stage_secretary_jobs_in(&phase)?;
    phase.commit()?;
    Ok(())
}

/// Create exactly the fixed legacy empty tables and their two ordinary
/// indexes if absent. Existing compatible tables are never rebuilt or migrated.
/// One nested savepoint ensures conflicts leave the caller transaction intact.
pub(crate) fn stage_workspace_secretary_base_schema(
    transaction: &mut Transaction<'_>,
) -> Result<(), BaseSchemaError> {
    require_isolated(transaction)?;
    let phase = transaction.savepoint()?;
    stage_workspace_events_in(&phase)?;
    stage_secretary_jobs_in(&phase)?;
    phase.commit()?;
    Ok(())
}

#[cfg(test)]
#[path = "workspace_secretary_base_schema_tests.rs"]
mod tests;
