//! Fixed empty poll observation base table only. The caller owns an isolated
//! synthetic transaction. No observations, provider effects or row changes.

use rusqlite::{Connection, OptionalExtension, Transaction};

#[derive(Debug)]
pub(crate) enum PollObservationBaseError {
    NotIsolatedTransaction,
    IncompatibleMessages,
    IncompatibleObservationTable,
    Storage(rusqlite::Error),
}

impl From<rusqlite::Error> for PollObservationBaseError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error)
    }
}
const CREATE: &str = r#"CREATE TABLE IF NOT EXISTS main.poll_observations_v1 (
                user_id TEXT NOT NULL,
                channel TEXT NOT NULL,
                message_id TEXT NOT NULL,
                conversation_id TEXT NOT NULL,
                account_ref TEXT NOT NULL,
                peer_id TEXT NOT NULL,
                provider_message_id TEXT NOT NULL,
                message_at REAL NOT NULL CHECK (message_at > 0),
                observed_at REAL NOT NULL CHECK (observed_at > 0),
                aggregate_json TEXT NOT NULL CHECK (json_valid(aggregate_json)),
                PRIMARY KEY (user_id, channel, message_id),
                FOREIGN KEY (user_id, channel, message_id)
                  REFERENCES messages (user_id, source, message_id) ON DELETE CASCADE
            );"#;

fn require_isolated(transaction: &Transaction<'_>) -> Result<(), PollObservationBaseError> {
    if crate::migration_stage_effect_matches(transaction) {
        return Ok(());
    }
    if transaction.is_autocommit() {
        return Err(PollObservationBaseError::NotIsolatedTransaction);
    }
    let mut statement = transaction.prepare("PRAGMA database_list")?;
    let mut rows = statement.query([])?;
    let Some(row) = rows.next()? else {
        return Err(PollObservationBaseError::NotIsolatedTransaction);
    };
    let schema: String = row.get(1)?;
    let filename: String = row.get(2)?;
    if schema != "main" || !filename.is_empty() || rows.next()?.is_some() {
        return Err(PollObservationBaseError::NotIsolatedTransaction);
    }
    Ok(())
}

type KeyColumn = (String, String, i64, i64, Option<String>, i64);
fn columns(db: &Connection, table: &str) -> rusqlite::Result<Vec<KeyColumn>> {
    let mut statement=db.prepare(
        r#"SELECT name,type,"notnull",pk,dflt_value,hidden FROM pragma_table_xinfo(?1,'main') ORDER BY cid"#)?;
    let mapped = statement.query_map([table], |row| {
        Ok((
            row.get(0)?,
            row.get(1)?,
            row.get(2)?,
            row.get(3)?,
            row.get(4)?,
            row.get(5)?,
        ))
    })?;
    mapped.collect()
}

fn validate_message_key(db: &Connection) -> Result<(), PollObservationBaseError> {
    use PollObservationBaseError::IncompatibleMessages;
    let table:Option<String>=db.query_row(
        "SELECT type FROM pragma_table_list('messages') WHERE schema='main' AND name='messages' COLLATE BINARY",
        [],|r|r.get(0)).optional()?;
    if table.as_deref() != Some("table") {
        return Err(IncompatibleMessages);
    }
    let columns = columns(db, "messages")?;
    let mut key: Vec<_> = columns.iter().filter(|c| c.3 > 0).collect();
    key.sort_by_key(|c| c.3);
    if key.len() != 3
        || !key
            .iter()
            .zip(["user_id", "source", "message_id"])
            .enumerate()
            .all(|(i, (column, name))| {
                column.0 == name
                    && column.1.eq_ignore_ascii_case("TEXT")
                    && column.2 == 1
                    && column.3 == (i + 1) as i64
                    && column.4.is_none()
                    && column.5 == 0
            })
    {
        return Err(IncompatibleMessages);
    }
    let index:Option<String>=db.query_row(
        r#"SELECT name FROM pragma_index_list('messages','main') WHERE origin='pk' AND "unique"=1 AND partial=0"#,
        [],|r|r.get(0)).optional()?;
    let Some(index) = index else {
        return Err(IncompatibleMessages);
    };
    let mut statement=db.prepare(
        r#"SELECT name,coll,"desc" FROM pragma_index_xinfo(?1,'main') WHERE "key"=1 ORDER BY seqno"#)?;
    let mapped = statement.query_map([index], |r| {
        Ok((
            r.get::<_, Option<String>>(0)?,
            r.get::<_, Option<String>>(1)?,
            r.get::<_, i64>(2)?,
        ))
    })?;
    let actual = mapped.collect::<rusqlite::Result<Vec<_>>>()?;
    if actual.len() != 3
        || !actual.iter().zip(["user_id", "source", "message_id"]).all(
            |((name, collation, desc), expected)| {
                name.as_deref() == Some(expected)
                    && collation.as_deref() == Some("BINARY")
                    && *desc == 0
            },
        )
    {
        return Err(IncompatibleMessages);
    }
    Ok(())
}

fn normalized(sql: &str) -> String {
    sql.chars()
        .filter(|c| !c.is_ascii_whitespace())
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

fn verify_observation_table(db: &Connection) -> Result<(), PollObservationBaseError> {
    use PollObservationBaseError::IncompatibleObservationTable;
    // Exact known definition includes all checks, FK actions and defaults.
    // The DDL is fixed and only metadata is compared; never execute stored SQL.
    let actual:Option<String>=db.query_row(
        "SELECT sql FROM main.sqlite_schema WHERE type='table' AND name='poll_observations_v1' COLLATE BINARY",
        [],|r|r.get(0)).optional()?;
    let expected = normalized(CREATE).replace("createtableifnotexistsmain.", "createtable");
    if actual.as_deref().map(normalized).as_deref() != Some(expected.trim_end_matches(';')) {
        return Err(IncompatibleObservationTable);
    }
    let cols = columns(db, "poll_observations_v1")?;
    let expected_columns = [
        ("user_id", "TEXT", 1),
        ("channel", "TEXT", 2),
        ("message_id", "TEXT", 3),
        ("conversation_id", "TEXT", 0),
        ("account_ref", "TEXT", 0),
        ("peer_id", "TEXT", 0),
        ("provider_message_id", "TEXT", 0),
        ("message_at", "REAL", 0),
        ("observed_at", "REAL", 0),
        ("aggregate_json", "TEXT", 0),
    ];
    if cols.len() != expected_columns.len()
        || !cols
            .iter()
            .zip(expected_columns)
            .all(|(column, (name, ty, pk))| {
                column.0 == name
                    && column.1.eq_ignore_ascii_case(ty)
                    && column.2 == 1
                    && column.3 == pk
                    && column.4.is_none()
                    && column.5 == 0
            })
    {
        return Err(IncompatibleObservationTable);
    }
    let mut statement=db.prepare(
        r#"SELECT id,seq,"table","from","to",on_update,on_delete,"match" FROM pragma_foreign_key_list('poll_observations_v1','main') ORDER BY id,seq"#)?;
    let mapped = statement.query_map([], |r| {
        Ok((
            r.get::<_, i64>(0)?,
            r.get::<_, i64>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, String>(3)?,
            r.get::<_, String>(4)?,
            r.get::<_, String>(5)?,
            r.get::<_, String>(6)?,
            r.get::<_, String>(7)?,
        ))
    })?;
    let foreign = mapped.collect::<rusqlite::Result<Vec<_>>>()?;
    let columns = [
        ("user_id", "user_id"),
        ("channel", "source"),
        ("message_id", "message_id"),
    ];
    if foreign.len() != 3
        || !foreign
            .iter()
            .zip(columns)
            .enumerate()
            .all(|(i, (fk, (from, to)))| {
                fk.0 == 0
                    && fk.1 == i as i64
                    && fk.2 == "messages"
                    && fk.3 == from
                    && fk.4 == to
                    && fk.5 == "NO ACTION"
                    && fk.6 == "CASCADE"
                    && fk.7 == "NONE"
            })
    {
        return Err(IncompatibleObservationTable);
    }
    Ok(())
}

/// Create only the fixed legacy empty table after observing the exact existing
/// parent message key. Existing compatible tables are left untouched. The
/// nested savepoint rolls this phase back on error, retaining caller custody.
pub(crate) fn stage_poll_observation_base_schema(
    transaction: &mut Transaction<'_>,
) -> Result<(), PollObservationBaseError> {
    require_isolated(transaction)?;
    let phase = transaction.savepoint()?;
    validate_message_key(&phase)?;
    phase.execute_batch(CREATE)?;
    verify_observation_table(&phase)?;
    phase.commit()?;
    Ok(())
}

#[cfg(test)]
#[path = "poll_observation_base_schema_tests.rs"]
mod tests;
