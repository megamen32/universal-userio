//! Fixed ordinary conversation summary schema only, no summary values or AI.
use rusqlite::{Connection, Transaction};

#[derive(Debug)]
pub(crate) enum ConversationSummaryBaseError {
    NotIsolated,
    Incompatible(&'static str),
    Storage(rusqlite::Error),
}

impl From<rusqlite::Error> for ConversationSummaryBaseError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error)
    }
}

const TABLE: &str = "conversation_summaries";
const INDEX: &str = "conversation_summaries_updated_idx";
const CREATE_TABLE: &str = "CREATE TABLE IF NOT EXISTS main.conversation_summaries (
    user_id TEXT NOT NULL,
    conversation_id TEXT NOT NULL,
    summary TEXT NOT NULL,
    through_message_rowid INTEGER NOT NULL DEFAULT 0,
    through_message_id TEXT NOT NULL DEFAULT '',
    summarized_message_count INTEGER NOT NULL DEFAULT 0,
    updated_at REAL NOT NULL,
    PRIMARY KEY(user_id,conversation_id)
)";
const CREATE_INDEX: &str = "CREATE INDEX IF NOT EXISTS main.conversation_summaries_updated_idx
    ON conversation_summaries(user_id,updated_at)";

fn normalized(sql: &str) -> String {
    // All literals in this fixed schema are empty or numeric; normalize only
    // ASCII spacing/case, never accept or execute a stored definition.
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
) -> Result<(), ConversationSummaryBaseError> {
    let stored:String=db.query_row(
        "SELECT sql FROM main.sqlite_schema WHERE type=?1 AND name=?2 COLLATE BINARY AND tbl_name=?3 COLLATE BINARY",
        [kind,name,TABLE], |r|r.get(0),
    )?;
    if normalized(&stored) != normalized(&fixed.replace("IF NOT EXISTS main.", "")) {
        return Err(ConversationSummaryBaseError::Incompatible(name));
    }
    Ok(())
}

fn validate_table(db: &Connection) -> Result<(), ConversationSummaryBaseError> {
    validate_definition(db, "table", TABLE, CREATE_TABLE)?;
    let mut statement = db.prepare(
        r#"SELECT name,type,"notnull",dflt_value,pk,hidden
        FROM pragma_table_xinfo(?1,'main') ORDER BY cid"#,
    )?;
    let fields = statement
        .query_map([TABLE], |r| {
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
        ("user_id", "TEXT", None, 1),
        ("conversation_id", "TEXT", None, 2),
        ("summary", "TEXT", None, 0),
        ("through_message_rowid", "INTEGER", Some("0"), 0),
        ("through_message_id", "TEXT", Some("''"), 0),
        ("summarized_message_count", "INTEGER", Some("0"), 0),
        ("updated_at", "REAL", None, 0),
    ];
    if fields.len() != expected.len()
        || !fields
            .iter()
            .zip(expected)
            .all(|(f, (name, ty, default, pk))| {
                f.0 == name
                    && f.1.eq_ignore_ascii_case(ty)
                    && f.2 == 1
                    && f.3.as_deref() == default
                    && f.4 == pk
                    && f.5 == 0
            })
    {
        return Err(ConversationSummaryBaseError::Incompatible(TABLE));
    }
    Ok(())
}

fn validate_index(db: &Connection) -> Result<(), ConversationSummaryBaseError> {
    validate_definition(db, "index", INDEX, CREATE_INDEX)?;
    let mut statement=db.prepare(
        r#"SELECT name,"desc",coll FROM pragma_index_xinfo(?1,'main') WHERE "key"=1 ORDER BY seqno"#,
    )?;
    let keys = statement
        .query_map([INDEX], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, String>(2)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    if keys.len() != 2
        || keys
            .iter()
            .zip(["user_id", "updated_at"])
            .any(|((name, desc, coll), want)| {
                name.as_str() != want || *desc != 0 || coll.as_str() != "BINARY"
            })
    {
        return Err(ConversationSummaryBaseError::Incompatible(INDEX));
    }
    Ok(())
}

fn require_isolated(tx: &Transaction<'_>) -> Result<(), ConversationSummaryBaseError> {
    if crate::migration_stage_effect_matches(tx) {
        return Ok(());
    }
    if tx.is_autocommit() {
        return Err(ConversationSummaryBaseError::NotIsolated);
    }
    let mut statement = tx.prepare("PRAGMA database_list")?;
    let mut rows = statement.query([])?;
    let Some(row) = rows.next()? else {
        return Err(ConversationSummaryBaseError::NotIsolated);
    };
    if row.get::<_, String>(1)? != "main"
        || !row.get::<_, String>(2)?.is_empty()
        || rows.next()?.is_some()
    {
        return Err(ConversationSummaryBaseError::NotIsolated);
    }
    Ok(())
}

/// Exactly two fixed CREATEs on the caller's fictional isolated transaction.
/// Preserve compatible existing schema and never read or write summary rows.
pub(crate) fn stage_conversation_summary_base(
    tx: &mut Transaction<'_>,
) -> Result<(), ConversationSummaryBaseError> {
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
#[path = "conversation_summary_base_schema_tests.rs"]
mod tests;
