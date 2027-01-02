//! Fixed empty reconciliation lease table metadata only. No acquisition,
//! renewal, release, identity selection, lease row read/write or scheduling.
//! Caller-owned isolated fictional transaction, no database opening.
use rusqlite::{Connection, OptionalExtension, Transaction};

#[derive(Debug)]
pub(crate) enum ReconciliationLeaseBaseError {
    NotIsolated,
    Incompatible,
    Storage(rusqlite::Error),
}

impl From<rusqlite::Error> for ReconciliationLeaseBaseError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error)
    }
}

const NAME: &str = "draft_delivery_reconciliation_leases";
const DDL: &str = r#"CREATE TABLE IF NOT EXISTS main.draft_delivery_reconciliation_leases (
                user_id TEXT NOT NULL,draft_id TEXT NOT NULL,worker_id TEXT NOT NULL,
                lease_until REAL NOT NULL,PRIMARY KEY(user_id,draft_id)
            );"#;

fn require_isolated(tx: &Transaction<'_>) -> Result<(), ReconciliationLeaseBaseError> {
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
        return Err(ReconciliationLeaseBaseError::NotIsolated);
    }
    Ok(())
}

// The exact fixed statement has no quoted values. Preserve token boundaries,
// case and every constraint, ignoring only whitespace between tokens.
fn tokens(sql: &str) -> Vec<String> {
    let mut chars = sql.chars().peekable();
    let mut result = Vec::new();
    while let Some(ch) = chars.next() {
        if ch.is_ascii_whitespace() {
            continue;
        }
        let mut token = String::from(ch);
        if ch.is_ascii_alphanumeric() || ch == '_' {
            while chars
                .peek()
                .is_some_and(|next| next.is_ascii_alphanumeric() || *next == '_')
            {
                token.push(chars.next().expect("peeked character"));
            }
        }
        result.push(token);
    }
    if result.last().is_some_and(|token| token == ";") {
        result.pop();
    }
    result
}

fn compatible_exists(db: &Connection) -> Result<bool, ReconciliationLeaseBaseError> {
    let stored: Option<(String, String, String, Option<String>)> = db
        .query_row(
            "SELECT name,type,tbl_name,sql FROM main.sqlite_schema WHERE name=?1 COLLATE NOCASE",
            [NAME],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()?;
    let Some((name, kind, table, sql)) = stored else {
        return Ok(false);
    };
    let Some(sql) = sql else {
        return Err(ReconciliationLeaseBaseError::Incompatible);
    };
    let canonical = DDL.replacen("IF NOT EXISTS main.", "", 1);
    if name != NAME || kind != "table" || table != NAME || tokens(&sql) != tokens(&canonical) {
        return Err(ReconciliationLeaseBaseError::Incompatible);
    }
    let ordinary: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_list(?1)
        WHERE schema='main' AND name=?1 COLLATE BINARY AND type='table' AND wr=0 AND strict=0)",
        [NAME],
        |r| r.get(0),
    )?;
    if !ordinary {
        return Err(ReconciliationLeaseBaseError::Incompatible);
    }
    Ok(true)
}

/// Exact base definition after reconciliation events, before later legacy
/// objects. Existing compatible table is unchanged; no outer commit.
pub(crate) fn stage_reconciliation_lease_base(
    tx: &mut Transaction<'_>,
) -> Result<bool, ReconciliationLeaseBaseError> {
    require_isolated(tx)?;
    if compatible_exists(tx)? {
        return Ok(false);
    }
    let phase = tx.savepoint()?;
    phase.execute_batch(DDL)?;
    if !compatible_exists(&phase)? {
        return Err(ReconciliationLeaseBaseError::Incompatible);
    }
    phase.commit()?;
    Ok(true)
}

#[cfg(test)]
#[path = "reconciliation_lease_base_schema_tests.rs"]
mod tests;
