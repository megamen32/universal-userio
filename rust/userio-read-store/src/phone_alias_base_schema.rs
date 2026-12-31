//! Exact empty legacy phone alias base DDL only. Never read or interpret
//! alias rows; no mapping, identity merge, phone effects or activation.
//! Caller-owned isolated fictional transaction; no opening of storage.
use rusqlite::{Connection, OptionalExtension, Transaction};

#[derive(Debug)]
pub(crate) enum PhoneAliasBaseError {
    NotIsolated,
    Incompatible,
    Storage(rusqlite::Error),
}

impl From<rusqlite::Error> for PhoneAliasBaseError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error)
    }
}

const NAME: &str = "phone_conversation_aliases";
const DDL: &str = r#"CREATE TABLE IF NOT EXISTS main.phone_conversation_aliases (
                user_id TEXT NOT NULL,old_id TEXT NOT NULL,canonical_id TEXT NOT NULL,
                PRIMARY KEY(user_id,old_id)
            );"#;

fn require_isolated(tx: &Transaction<'_>) -> Result<(), PhoneAliasBaseError> {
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
        return Err(PhoneAliasBaseError::NotIsolated);
    }
    Ok(())
}

fn compatible_exists(db: &Connection) -> Result<bool, PhoneAliasBaseError> {
    let object: Option<(String, String, String, Option<String>)> = db
        .query_row(
            "SELECT name,type,tbl_name,sql FROM main.sqlite_schema WHERE name=?1 COLLATE NOCASE",
            [NAME],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()?;
    let Some((name, kind, table, sql)) = object else {
        return Ok(false);
    };
    let Some(sql) = sql else {
        return Err(PhoneAliasBaseError::Incompatible);
    };
    if name != NAME || kind != "table" || table != NAME {
        return Err(PhoneAliasBaseError::Incompatible);
    }
    let ordinary: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_list(?1)
        WHERE schema='main' AND name=?1 COLLATE BINARY AND type='table' AND wr=0 AND strict=0)",
        [NAME],
        |r| r.get(0),
    )?;
    let upper = sql.to_ascii_uppercase();
    if !ordinary
        || ["COLLATE", "CHECK", "REFERENCES", "CONFLICT"]
            .iter()
            .any(|token| upper.contains(*token))
    {
        return Err(PhoneAliasBaseError::Incompatible);
    }
    let mut statement = db.prepare(
        r#"SELECT name,type,"notnull",dflt_value,pk,hidden
        FROM pragma_table_xinfo(?1,'main') ORDER BY cid"#,
    )?;
    let mut rows = statement.query([NAME])?;
    for (column, pk) in [("user_id", 1), ("old_id", 2), ("canonical_id", 0)] {
        let Some(row) = rows.next()? else {
            return Err(PhoneAliasBaseError::Incompatible);
        };
        if row.get::<_, String>(0)? != column
            || !row.get::<_, String>(1)?.trim().eq_ignore_ascii_case("TEXT")
            || row.get::<_, i64>(2)? != 1
            || row.get::<_, Option<String>>(3)?.is_some()
            || row.get::<_, i64>(4)? != pk
            || row.get::<_, i64>(5)? != 0
        {
            return Err(PhoneAliasBaseError::Incompatible);
        }
    }
    if rows.next()?.is_some() {
        return Err(PhoneAliasBaseError::Incompatible);
    }
    let mut statement = db.prepare(
        r#"SELECT name,origin,partial
        FROM pragma_index_list(?1,'main') WHERE "unique"=1"#,
    )?;
    let mut rows = statement.query([NAME])?;
    let Some(row) = rows.next()? else {
        return Err(PhoneAliasBaseError::Incompatible);
    };
    let index: String = row.get(0)?;
    if row.get::<_, String>(1)? != "pk" || row.get::<_, i64>(2)? != 0 || rows.next()?.is_some() {
        return Err(PhoneAliasBaseError::Incompatible);
    }
    let mut statement = db.prepare(
        r#"SELECT name,desc,coll,cid
        FROM pragma_index_xinfo(?1,'main') WHERE "key"=1 ORDER BY seqno"#,
    )?;
    let mut rows = statement.query([index])?;
    for column in ["user_id", "old_id"] {
        let Some(row) = rows.next()? else {
            return Err(PhoneAliasBaseError::Incompatible);
        };
        if row.get::<_, Option<String>>(0)?.as_deref() != Some(column)
            || row.get::<_, i64>(1)? != 0
            || row.get::<_, String>(2)? != "BINARY"
            || row.get::<_, i64>(3)? < 0
        {
            return Err(PhoneAliasBaseError::Incompatible);
        }
    }
    if rows.next()?.is_some() {
        return Err(PhoneAliasBaseError::Incompatible);
    }
    Ok(true)
}

/// True only when the fixed empty definition was staged. Existing compatible
/// table is left untouched, without a read of its rows. No outer commit.
pub(crate) fn stage_phone_alias_base(
    tx: &mut Transaction<'_>,
) -> Result<bool, PhoneAliasBaseError> {
    require_isolated(tx)?;
    if compatible_exists(tx)? {
        return Ok(false);
    }
    let phase = tx.savepoint()?;
    phase.execute_batch(DDL)?;
    if !compatible_exists(&phase)? {
        return Err(PhoneAliasBaseError::Incompatible);
    }
    phase.commit()?;
    Ok(true)
}

#[cfg(test)]
#[path = "phone_alias_base_schema_tests.rs"]
mod tests;
