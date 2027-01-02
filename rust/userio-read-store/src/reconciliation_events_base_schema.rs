//! Fixed existing reconciliation event schema and index only.
//! No event values, lease, receipt interpretation or delivery operation.
use rusqlite::{Connection, Transaction};

#[derive(Debug)]
pub(crate) enum ReconciliationEventsBaseError {
    NotIsolated,
    Incompatible(&'static str),
    Storage(rusqlite::Error),
}

impl From<rusqlite::Error> for ReconciliationEventsBaseError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error)
    }
}

const TABLE: &str = "draft_delivery_reconciliation_events";
const INDEX: &str = "draft_delivery_reconciliation_events_idx";
const CREATE_TABLE: &str = "CREATE TABLE IF NOT EXISTS main.draft_delivery_reconciliation_events (
    event_id INTEGER PRIMARY KEY AUTOINCREMENT,
    user_id TEXT NOT NULL,draft_id TEXT NOT NULL,checked_at REAL NOT NULL,
    automatic INTEGER NOT NULL,previous_status TEXT NOT NULL,
    previous_delivery_state TEXT NOT NULL,new_status TEXT NOT NULL,
    new_delivery_state TEXT NOT NULL,resolution TEXT NOT NULL,reason TEXT NOT NULL,
    evidence_json TEXT NOT NULL
)";
const CREATE_INDEX: &str =
    "CREATE INDEX IF NOT EXISTS main.draft_delivery_reconciliation_events_idx
    ON draft_delivery_reconciliation_events(user_id,draft_id,checked_at)";

fn normalized(sql: &str) -> String {
    // Fixed legacy DDL has no string literals. SQLite stores CREATE without
    // IF NOT EXISTS and the schema qualifier; ignore whitespace and case only.
    sql.chars()
        .filter(|c| !c.is_ascii_whitespace())
        .collect::<String>()
        .to_ascii_lowercase()
}

fn validate_definition(
    db: &Connection,
    kind: &str,
    name: &'static str,
    fixed: &str,
) -> Result<(), ReconciliationEventsBaseError> {
    let stored: String = db.query_row(
        "SELECT sql FROM main.sqlite_schema WHERE type=?1 AND name=?2 COLLATE BINARY AND tbl_name=?3 COLLATE BINARY",
        [kind,name,TABLE], |r| r.get(0),
    )?;
    let expected = fixed.replace("IF NOT EXISTS main.", "");
    if normalized(&stored) != normalized(&expected) {
        return Err(ReconciliationEventsBaseError::Incompatible(name));
    }
    Ok(())
}

fn validate_table(db: &Connection) -> Result<(), ReconciliationEventsBaseError> {
    validate_definition(db, "table", TABLE, CREATE_TABLE)?;
    let count: i64 = db.query_row(
        "SELECT count(*) FROM pragma_table_xinfo(?1,'main')",
        [TABLE],
        |r| r.get(0),
    )?;
    let key: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_xinfo(?1,'main')
            WHERE name='event_id' COLLATE BINARY AND type='INTEGER' AND pk=1 AND hidden=0)",
        [TABLE],
        |r| r.get(0),
    )?;
    if count != 12 || !key {
        return Err(ReconciliationEventsBaseError::Incompatible(TABLE));
    }
    Ok(())
}

fn validate_index(db: &Connection) -> Result<(), ReconciliationEventsBaseError> {
    validate_definition(db, "index", INDEX, CREATE_INDEX)?;
    let mut statement = db.prepare(
        r#"SELECT name,"desc",coll FROM pragma_index_xinfo(?1,'main') WHERE "key"=1 ORDER BY seqno"#,
    )?;
    let columns = statement
        .query_map([INDEX], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, String>(2)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let expected = ["user_id", "draft_id", "checked_at"];
    if columns.len() != expected.len()
        || columns
            .iter()
            .zip(expected)
            .any(|((name, desc, coll), want)| {
                name.as_str() != want || *desc != 0 || coll.as_str() != "BINARY"
            })
    {
        return Err(ReconciliationEventsBaseError::Incompatible(INDEX));
    }
    Ok(())
}

fn require_isolated(tx: &Transaction<'_>) -> Result<(), ReconciliationEventsBaseError> {
    if crate::migration_stage_effect_matches(tx) {
        return Ok(());
    }
    if tx.is_autocommit() {
        return Err(ReconciliationEventsBaseError::NotIsolated);
    }
    let mut statement = tx.prepare("PRAGMA database_list")?;
    let mut rows = statement.query([])?;
    let Some(row) = rows.next()? else {
        return Err(ReconciliationEventsBaseError::NotIsolated);
    };
    if row.get::<_, String>(1)? != "main"
        || !row.get::<_, String>(2)?.is_empty()
        || rows.next()?.is_some()
    {
        return Err(ReconciliationEventsBaseError::NotIsolated);
    }
    Ok(())
}

/// Exactly two fixed CREATE statements on the caller's fictional isolated
/// transaction. The savepoint preserves caller ownership and rolls back on error.
pub(crate) fn create_reconciliation_events_base(
    tx: &mut Transaction<'_>,
) -> Result<(), ReconciliationEventsBaseError> {
    require_isolated(tx)?;
    let phase = tx.savepoint()?;
    phase.execute_batch(CREATE_TABLE)?;
    validate_table(&phase)?;
    phase.execute_batch(CREATE_INDEX)?;
    validate_index(&phase)?;
    phase.commit()?;
    Ok(())
}

#[cfg(test)]
#[path = "reconciliation_events_base_schema_tests.rs"]
mod tests;
