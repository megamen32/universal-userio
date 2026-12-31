//! Fixed existing empty contact address alias schema only.
//! No address or alias values, mapping, identity merge, or authority.
use rusqlite::{Connection, OptionalExtension, Transaction};

#[derive(Debug)]
pub(crate) enum ContactAddressAliasBaseError {
    NotIsolated,
    Incompatible,
    Storage(rusqlite::Error),
}

impl From<rusqlite::Error> for ContactAddressAliasBaseError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error)
    }
}

const NAME: &str = "contact_address_aliases";
const CREATE_ALIAS: &str = "CREATE TABLE IF NOT EXISTS main.contact_address_aliases (
    user_id TEXT NOT NULL,address TEXT NOT NULL,conversation_id TEXT NOT NULL,
    PRIMARY KEY(user_id,address)
)";

fn normalized(sql: &str) -> String {
    sql.chars()
        .filter(|c| !c.is_ascii_whitespace())
        .collect::<String>()
        .to_ascii_lowercase()
}

fn validate(db: &Connection) -> Result<(), ContactAddressAliasBaseError> {
    let stored:Option<String>=db.query_row(
        "SELECT sql FROM main.sqlite_schema WHERE name=?1 COLLATE BINARY AND tbl_name=?1 COLLATE BINARY AND type='table'",
        [NAME],|r|r.get(0),
    ).optional()?;
    if !stored.as_deref().is_some_and(|sql| {
        normalized(sql) == normalized(&CREATE_ALIAS.replace("IF NOT EXISTS main.", ""))
    }) {
        return Err(ContactAddressAliasBaseError::Incompatible);
    }
    let mut statement = db.prepare(
        r#"SELECT name,type,"notnull",dflt_value,pk,hidden
        FROM pragma_table_xinfo(?1,'main') ORDER BY cid"#,
    )?;
    let fields = statement
        .query_map([NAME], |r| {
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
    let expected = [("user_id", 1), ("address", 2), ("conversation_id", 0)];
    if fields.len() != expected.len()
        || !fields.iter().zip(expected).all(|(f, (column, pk))| {
            f.0 == column
                && f.1.eq_ignore_ascii_case("TEXT")
                && f.2 == 1
                && f.3.is_none()
                && f.4 == pk
                && f.5 == 0
        })
    {
        return Err(ContactAddressAliasBaseError::Incompatible);
    }
    let pk:Option<String>=db.query_row(
        r#"SELECT name FROM pragma_index_list(?1,'main') WHERE "unique"=1 AND origin='pk' AND partial=0"#,
        [NAME],|r|r.get(0),
    ).optional()?;
    let Some(pk) = pk else {
        return Err(ContactAddressAliasBaseError::Incompatible);
    };
    let mut statement=db.prepare(
        r#"SELECT name,"desc",coll FROM pragma_index_xinfo(?1,'main') WHERE "key"=1 ORDER BY seqno"#,
    )?;
    let keys = statement
        .query_map([pk], |r| {
            Ok((
                r.get::<_, Option<String>>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, Option<String>>(2)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    if keys.len() != 2
        || keys
            .iter()
            .zip(["user_id", "address"])
            .any(|((name, desc, coll), want)| {
                name.as_deref() != Some(want) || *desc != 0 || coll.as_deref() != Some("BINARY")
            })
    {
        return Err(ContactAddressAliasBaseError::Incompatible);
    }
    Ok(())
}

fn require_isolated(tx: &Transaction<'_>) -> Result<(), ContactAddressAliasBaseError> {
    if crate::migration_stage_effect_matches(tx) {
        return Ok(());
    }
    if tx.is_autocommit() {
        return Err(ContactAddressAliasBaseError::NotIsolated);
    }
    let mut statement = tx.prepare("PRAGMA database_list")?;
    let mut rows = statement.query([])?;
    let Some(row) = rows.next()? else {
        return Err(ContactAddressAliasBaseError::NotIsolated);
    };
    if row.get::<_, String>(1)? != "main"
        || !row.get::<_, String>(2)?.is_empty()
        || rows.next()?.is_some()
    {
        return Err(ContactAddressAliasBaseError::NotIsolated);
    }
    Ok(())
}

/// Exactly one fixed legacy CREATE between phone aliases and messages.
/// The caller retains its isolated fictional outer transaction; no row
/// values or mapping operations occur.
pub(crate) fn stage_contact_address_alias_base(
    tx: &mut Transaction<'_>,
) -> Result<(), ContactAddressAliasBaseError> {
    require_isolated(tx)?;
    let phase = tx.savepoint()?;
    phase.execute_batch(CREATE_ALIAS)?;
    validate(&phase)?;
    phase.commit()?;
    Ok(())
}

#[cfg(test)]
#[path = "contact_address_alias_base_schema_tests.rs"]
mod tests;
