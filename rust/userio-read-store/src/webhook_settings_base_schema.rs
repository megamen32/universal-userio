//! Fixed existing empty webhook settings schema only.
//! No URLs, secret values, settings rows, delivery, or activation.
use rusqlite::{Connection, OptionalExtension, Transaction};

#[derive(Debug)]
pub(crate) enum WebhookSettingsBaseError {
    NotIsolated,
    Incompatible,
    Storage(rusqlite::Error),
}

impl From<rusqlite::Error> for WebhookSettingsBaseError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error)
    }
}

const NAME: &str = "user_webhook_settings";
const CREATE_WEBHOOK_SETTINGS: &str = "CREATE TABLE IF NOT EXISTS main.user_webhook_settings (
    user_id TEXT PRIMARY KEY,
    enabled INTEGER NOT NULL DEFAULT 0,
    endpoint TEXT NOT NULL,
    secret_ref TEXT NOT NULL,
    include_message_text INTEGER NOT NULL DEFAULT 0,
    cursor INTEGER NOT NULL DEFAULT 0,
    attempt_count INTEGER NOT NULL DEFAULT 0,
    next_attempt_at REAL NOT NULL DEFAULT 0,
    last_attempt_at REAL,
    last_success_at REAL,
    last_error TEXT NOT NULL DEFAULT '',
    updated_at REAL NOT NULL
)";

fn normalized(sql: &str) -> String {
    sql.chars()
        .filter(|c| !c.is_ascii_whitespace())
        .collect::<String>()
        .to_ascii_lowercase()
}

fn validate(db: &Connection) -> Result<(), WebhookSettingsBaseError> {
    let stored:Option<String>=db.query_row(
        "SELECT sql FROM main.sqlite_schema WHERE name=?1 COLLATE BINARY AND tbl_name=?1 COLLATE BINARY AND type='table'",
        [NAME],|r|r.get(0),
    ).optional()?;
    if !stored.as_deref().is_some_and(|sql| {
        normalized(sql) == normalized(&CREATE_WEBHOOK_SETTINGS.replace("IF NOT EXISTS main.", ""))
    }) {
        return Err(WebhookSettingsBaseError::Incompatible);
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
    let expected = [
        ("user_id", "TEXT", 0, None, 1),
        ("enabled", "INTEGER", 1, Some("0"), 0),
        ("endpoint", "TEXT", 1, None, 0),
        ("secret_ref", "TEXT", 1, None, 0),
        ("include_message_text", "INTEGER", 1, Some("0"), 0),
        ("cursor", "INTEGER", 1, Some("0"), 0),
        ("attempt_count", "INTEGER", 1, Some("0"), 0),
        ("next_attempt_at", "REAL", 1, Some("0"), 0),
        ("last_attempt_at", "REAL", 0, None, 0),
        ("last_success_at", "REAL", 0, None, 0),
        ("last_error", "TEXT", 1, Some("''"), 0),
        ("updated_at", "REAL", 1, None, 0),
    ];
    if fields.len() != expected.len()
        || !fields
            .iter()
            .zip(expected)
            .all(|(f, (column, ty, nn, default, pk))| {
                f.0 == column
                    && f.1.eq_ignore_ascii_case(ty)
                    && f.2 == nn
                    && f.3.as_deref() == default
                    && f.4 == pk
                    && f.5 == 0
            })
    {
        return Err(WebhookSettingsBaseError::Incompatible);
    }
    Ok(())
}

fn require_isolated(tx: &Transaction<'_>) -> Result<(), WebhookSettingsBaseError> {
    if crate::migration_stage_effect_matches(tx) {
        return Ok(());
    }
    if tx.is_autocommit() {
        return Err(WebhookSettingsBaseError::NotIsolated);
    }
    let mut statement = tx.prepare("PRAGMA database_list")?;
    let mut rows = statement.query([])?;
    let Some(row) = rows.next()? else {
        return Err(WebhookSettingsBaseError::NotIsolated);
    };
    if row.get::<_, String>(1)? != "main"
        || !row.get::<_, String>(2)?.is_empty()
        || rows.next()?.is_some()
    {
        return Err(WebhookSettingsBaseError::NotIsolated);
    }
    Ok(())
}

/// Exactly one fixed legacy CREATE between preferences and summaries.
/// The caller retains the fictional isolated outer transaction.
/// The endpoint and secret reference are column declarations only.
pub(crate) fn stage_webhook_settings_base(
    tx: &mut Transaction<'_>,
) -> Result<(), WebhookSettingsBaseError> {
    require_isolated(tx)?;
    let phase = tx.savepoint()?;
    phase.execute_batch(CREATE_WEBHOOK_SETTINGS)?;
    validate(&phase)?;
    phase.commit()?;
    Ok(())
}

#[cfg(test)]
#[path = "webhook_settings_base_schema_tests.rs"]
mod tests;

// Existing owner-bound display status; no secret reference or delivery.
#[path = "webhook_status_read.rs"]
mod status_read;
