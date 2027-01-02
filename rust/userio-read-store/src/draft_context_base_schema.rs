//! Exact existing ordinary draft context/reply-origin empty schema.
//! No context contents, receipts, hashes, delivery or activation.
use rusqlite::{Connection, Transaction};

#[derive(Debug)]
pub(crate) enum DraftContextBaseError {
    NotIsolated,
    Incompatible(&'static str),
    Storage(rusqlite::Error),
}

impl From<rusqlite::Error> for DraftContextBaseError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error)
    }
}

const CONTEXT: &str = "draft_context_snapshots";
const ORIGIN: &str = "draft_reply_origins";
const CREATE_CONTEXT: &str = "CREATE TABLE IF NOT EXISTS main.draft_context_snapshots (
    user_id TEXT NOT NULL,draft_id TEXT NOT NULL,
    conversation_id TEXT NOT NULL,context_json TEXT NOT NULL,
    PRIMARY KEY(user_id,draft_id)
)";
const CREATE_ORIGIN: &str = "CREATE TABLE IF NOT EXISTS main.draft_reply_origins (
    user_id TEXT NOT NULL,draft_id TEXT NOT NULL,conversation_id TEXT NOT NULL,
    account_ref TEXT NOT NULL,peer_id TEXT NOT NULL,message_key TEXT NOT NULL,
    provider_message_id TEXT NOT NULL,source_body_sha256 TEXT NOT NULL,
    PRIMARY KEY(user_id,draft_id)
)";

fn normalized(sql: &str) -> String {
    // These fixed definitions contain no literals. Ignore only case and ASCII
    // whitespace, not column definitions, identifiers, collations or clauses.
    sql.chars()
        .filter(|c| !c.is_ascii_whitespace())
        .collect::<String>()
        .to_ascii_lowercase()
}

fn validate(
    db: &Connection,
    name: &'static str,
    fixed: &str,
    count: i64,
) -> Result<(), DraftContextBaseError> {
    let stored: String = db.query_row(
        "SELECT sql FROM main.sqlite_schema WHERE type='table' AND name=?1 COLLATE BINARY AND tbl_name=?1 COLLATE BINARY",
        [name],
        |r| r.get(0),
    )?;
    let expected = fixed.replace("IF NOT EXISTS main.", "");
    if normalized(&stored) != normalized(&expected) {
        return Err(DraftContextBaseError::Incompatible(name));
    }
    let metadata: (i64, i64) = db.query_row(
        "SELECT count(*), coalesce(sum(CASE WHEN type='TEXT' AND \"notnull\"=1 AND dflt_value IS NULL AND hidden=0 AND
         pk=CASE name WHEN 'user_id' THEN 1 WHEN 'draft_id' THEN 2 ELSE 0 END THEN 1 ELSE 0 END),0)
         FROM pragma_table_xinfo(?1,'main')",
        [name],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    if metadata != (count, count) {
        return Err(DraftContextBaseError::Incompatible(name));
    }
    let mut keys = db.prepare(
        r#"SELECT xi.name,xi.coll,xi."desc" FROM pragma_index_list(?1,'main') AS i,
        pragma_index_xinfo(i.name,'main') AS xi
        WHERE i.origin='pk' AND i."unique"=1 AND i.partial=0 AND xi."key"=1 ORDER BY xi.seqno"#,
    )?;
    let actual = keys
        .query_map([name], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let want = [("user_id", "BINARY", 0), ("draft_id", "BINARY", 0)];
    if actual.len() != want.len()
        || actual
            .iter()
            .zip(want)
            .any(|((name, coll, desc), (n, c, d))| {
                name.as_str() != n || coll.as_str() != c || *desc != d
            })
    {
        return Err(DraftContextBaseError::Incompatible(name));
    }
    Ok(())
}

fn require_isolated(tx: &Transaction<'_>) -> Result<(), DraftContextBaseError> {
    if crate::migration_stage_effect_matches(tx) {
        return Ok(());
    }
    if tx.is_autocommit() {
        return Err(DraftContextBaseError::NotIsolated);
    }
    let mut statement = tx.prepare("PRAGMA database_list")?;
    let mut rows = statement.query([])?;
    let Some(row) = rows.next()? else {
        return Err(DraftContextBaseError::NotIsolated);
    };
    if row.get::<_, String>(1)? != "main"
        || !row.get::<_, String>(2)?.is_empty()
        || rows.next()?.is_some()
    {
        return Err(DraftContextBaseError::NotIsolated);
    }
    Ok(())
}

/// Fixed CREATEs on a caller-owned fictional transaction only. Existing exact
/// compatible schemas are unchanged; successful inner savepoint never commits
/// outer transaction, any failure rolls back this phase.
pub(crate) fn stage_draft_context_base_schema(
    tx: &mut Transaction<'_>,
) -> Result<(), DraftContextBaseError> {
    require_isolated(tx)?;
    let phase = tx.savepoint()?;
    phase.execute_batch(CREATE_CONTEXT)?;
    validate(&phase, CONTEXT, CREATE_CONTEXT, 4)?;
    phase.execute_batch(CREATE_ORIGIN)?;
    validate(&phase, ORIGIN, CREATE_ORIGIN, 8)?;
    phase.commit()?;
    Ok(())
}

#[cfg(test)]
#[path = "draft_context_base_schema_tests.rs"]
mod tests;
