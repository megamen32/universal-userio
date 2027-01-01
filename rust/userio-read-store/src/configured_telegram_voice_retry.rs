//! Existing private inbound voice retry table. Stage only with the admitted
//! passive message writer; never downloads, transcribes or claims a job.
use super::{Error, PassiveTelegramIncoming};
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use userio_core::telegram_passive_projection::project_passive_incoming;

#[derive(PartialEq)]
struct Row {
    entry: String,
    payload: String,
    next_attempt: f64,
    attempts: i64,
}

fn table_exists(db: &Connection) -> Result<bool, Error> {
    Ok(db.query_row("SELECT EXISTS(SELECT 1 FROM main.sqlite_schema WHERE name='voice_transcription_retries' AND type='table')", [], |r|r.get(0))?)
}
fn observe(db: &Connection, key: &str) -> Result<Option<Row>, Error> {
    if !table_exists(db)? {
        return Ok(None);
    }
    let row = db.query_row("SELECT entry_json,payload_json,next_attempt,attempts FROM main.voice_transcription_retries WHERE retry_key=?1 COLLATE BINARY", [key], |r|Ok(Row{entry:r.get(0)?,payload:r.get(1)?,next_attempt:r.get(2)?,attempts:r.get(3)?})).optional()?;
    Ok(row)
}

pub(super) struct Receipt {
    key: String,
    row: Option<Row>,
}
impl Receipt {
    pub(super) fn verify(&self, db: &Connection) -> Result<(), Error> {
        if observe(db, &self.key)? != self.row {
            return Err(Error::Readback);
        }
        Ok(())
    }
}

fn validate_existing(
    row: &Row,
    user: &str,
    account: &str,
    input: &PassiveTelegramIncoming,
) -> Result<(), Error> {
    let entry: Value = serde_json::from_str(&row.entry).map_err(|_| Error::Conflict)?;
    let payload: Value = serde_json::from_str(&row.payload).map_err(|_| Error::Conflict)?;
    let prior =
        project_passive_incoming(&payload, input.received_at).map_err(|_| Error::Conflict)?;
    if entry["user_id"].as_str() != Some(user)
        || entry["account_ref"].as_str() != Some(account)
        || prior.account != account
        || prior.message_id != input.message_id
        || prior.peer != input.peer
        || prior.sender != input.sender
        || prior.received_at != input.received_at
        || prior
            .voice_retry_payload
            .as_ref()
            .map(|p| &p["event"]["message"])
            != input
                .voice_retry_payload
                .as_ref()
                .map(|p| &p["event"]["message"])
        || !row.next_attempt.is_finite()
        || !(0..8).contains(&row.attempts)
    {
        return Err(Error::Conflict);
    }
    Ok(())
}

/// The producer uses the existing legacy worker's exact owner/account pair,
/// not request-supplied entry data, a token, credential path, or media locator
/// in a public attachment. A duplicate cannot re-arm a settled/exhausted job.
pub(super) fn stage(
    db: &Connection,
    user: &str,
    account: &str,
    input: &PassiveTelegramIncoming,
    now: f64,
    accepted: bool,
    completed: bool,
) -> Result<Option<Receipt>, Error> {
    let Some(payload) = &input.voice_retry_payload else {
        return Ok(None);
    };
    if db.is_autocommit()
        || input.account != account
        || input.outgoing_origin.is_some()
        || user.contains('|')
        || account.contains('|')
        || !now.is_finite()
        || now <= 0.0
    {
        return Err(Error::Scope);
    }
    let projected =
        project_passive_incoming(payload, input.received_at).map_err(|_| Error::Scope)?;
    if projected.account != account
        || projected.message_id != input.message_id
        || projected.peer != input.peer
        || projected.sender != input.sender
        || projected.received_at != input.received_at
        || projected.voice_retry_payload.as_ref() != Some(payload)
    {
        return Err(Error::Scope);
    }
    let key = format!("{user}|{account}|{}", input.legacy_suffix);
    if accepted {
        db.execute_batch("CREATE TABLE IF NOT EXISTS main.voice_transcription_retries(retry_key TEXT PRIMARY KEY, entry_json TEXT NOT NULL, payload_json TEXT NOT NULL, next_attempt REAL NOT NULL, attempts INTEGER NOT NULL DEFAULT 0)")?;
    }
    if table_exists(db)? {
        let attempts_exists: bool = db.query_row("SELECT EXISTS(SELECT 1 FROM pragma_table_info('voice_transcription_retries') WHERE name='attempts')", [], |r|r.get(0))?;
        if !attempts_exists {
            db.execute_batch("ALTER TABLE main.voice_transcription_retries ADD COLUMN attempts INTEGER NOT NULL DEFAULT 0")?;
        }
    }
    let mut row = observe(db, &key)?;
    if let Some(existing) = &row {
        if completed {
            return Err(Error::Conflict);
        }
        validate_existing(existing, user, account, input)?;
    } else if accepted {
        let entry = json!({"user_id":user,"account_ref":account}).to_string();
        let payload = payload.to_string();
        if db.execute("INSERT INTO main.voice_transcription_retries(retry_key,entry_json,payload_json,next_attempt,attempts) VALUES(?1,?2,?3,?4,0)",params![key,entry,payload,now])? != 1 { return Err(Error::Conflict); }
        row = Some(Row {
            entry,
            payload,
            next_attempt: now,
            attempts: 0,
        });
    }
    let receipt = Receipt { key, row };
    receipt.verify(db)?;
    Ok(Some(receipt))
}
