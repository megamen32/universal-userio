//! Durable correlation and a replayable event cursor. Telegram offsets may
//! advance only after the callback row commits; only confirmed messages publish.
use super::{Intent, Result};
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use std::io::Read;
use std::path::Path;

pub(super) struct Journal {
    db: Connection,
    scope: String,
}

pub(super) struct Request {
    pub key: String,
    pub intent: Intent,
    pub bot_id: i64,
    pub random_id: i64,
    pub attempted: bool,
    pub message: Option<i32>,
    pub locator: Option<i32>,
}

fn store<T>(result: rusqlite::Result<T>) -> Result<T> {
    result.map_err(|_| "unavailable")
}

fn entropy() -> Result<(String, i64)> {
    let mut bytes = [0; 24];
    std::fs::File::open("/dev/urandom")
        .and_then(|mut rng| rng.read_exact(&mut bytes))
        .map_err(|_| "unavailable")?;
    let key = format!(
        "uib_{}",
        bytes[..16]
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
    );
    let random_id = i64::from_le_bytes(bytes[16..].try_into().map_err(|_| "unavailable")?);
    Ok((key, random_id))
}

impl Journal {
    pub fn open(path: &Path, scope: &str) -> Result<Self> {
        use std::os::unix::fs::OpenOptionsExt;
        // The parent is the existing mode-0700, owner-only connector journal directory.
        std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .mode(0o600)
            .open(path)
            .map_err(|_| "unavailable")?;
        let db = store(Connection::open(path))?;
        store(db.execute_batch("
            CREATE TABLE IF NOT EXISTS inline_requests (
                scope TEXT NOT NULL, request TEXT NOT NULL, intent TEXT NOT NULL,
                key TEXT NOT NULL UNIQUE, bot_id INTEGER NOT NULL, random_id INTEGER NOT NULL,
                attempted INTEGER NOT NULL DEFAULT 0, locator INTEGER, message INTEGER, PRIMARY KEY(scope,request)
            );
            CREATE TABLE IF NOT EXISTS inline_taps (
                scope TEXT NOT NULL, request TEXT NOT NULL, bot_id INTEGER NOT NULL,
                tap TEXT NOT NULL, actor INTEGER NOT NULL, button TEXT NOT NULL,
                PRIMARY KEY(scope,bot_id,tap)
            );
            CREATE TABLE IF NOT EXISTS inline_stream (
                seq INTEGER PRIMARY KEY AUTOINCREMENT, scope TEXT NOT NULL,
                bot_id INTEGER NOT NULL, tap TEXT NOT NULL, UNIQUE(scope,bot_id,tap)
            );"))?;
        Ok(Self {
            db,
            scope: scope.into(),
        })
    }

    pub fn find(&self, id: &str) -> Result<Option<Request>> {
        let row: Option<(String, String, i64, i64, bool, Option<i32>, Option<i32>)> = store(self.db.query_row(
            "SELECT key,intent,bot_id,random_id,attempted,message,locator FROM inline_requests WHERE scope=?1 AND request=?2",
            params![self.scope,id], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?,r.get(5)?,r.get(6)?))
        ).optional())?;
        row.map(
            |(key, raw, bot_id, random_id, attempted, message, locator)| {
                let value = serde_json::from_str(&raw).map_err(|_| "unavailable")?;
                Ok(Request {
                    key,
                    intent: Intent::parse(&value)?,
                    bot_id,
                    random_id,
                    attempted,
                    message,
                    locator,
                })
            },
        )
        .transpose()
    }

    pub fn prepare(&self, id: &str, intent: &Intent, bot_id: i64) -> Result<Request> {
        if let Some(prior) = self.find(id)? {
            if prior.intent != *intent || prior.bot_id != bot_id {
                return Err("invalid_request");
            }
            return Ok(prior);
        }
        let (key, random_id) = entropy()?;
        store(self.db.execute(
            "INSERT INTO inline_requests(scope,request,intent,key,bot_id,random_id) VALUES(?1,?2,?3,?4,?5,?6)",
            params![self.scope,id,intent.payload().to_string(),key,bot_id,random_id]
        ))?;
        Ok(Request {
            key,
            intent: intent.clone(),
            bot_id,
            random_id,
            attempted: false,
            message: None,
            locator: None,
        })
    }

    pub fn begin(&self, id: &str) -> Result<()> {
        let changed = store(self.db.execute(
            "UPDATE inline_requests SET attempted=1 WHERE scope=?1 AND request=?2 AND attempted=0",
            params![self.scope, id],
        ))?;
        if changed != 1 {
            return Err("unknown");
        }
        Ok(())
    }

    pub fn locate(&self, id: &str, message: i32) -> Result<()> {
        store(self.db.execute(
            "UPDATE inline_requests SET locator=?3 WHERE scope=?1 AND request=?2 AND attempted=1",
            params![self.scope, id, message],
        ))?;
        Ok(())
    }

    pub fn release(&self, id: &str) -> Result<()> {
        store(self.db.execute("UPDATE inline_requests SET attempted=0 WHERE scope=?1 AND request=?2 AND message IS NULL AND locator IS NULL",
            params![self.scope,id]))?;
        Ok(())
    }

    pub fn confirm(&self, id: &str, message: i32) -> Result<()> {
        let changed = store(self.db.execute(
            "UPDATE inline_requests SET message=?3 WHERE scope=?1 AND request=?2 AND attempted=1 AND (message IS NULL OR message=?3)",
            params![self.scope,id,message]
        ))?;
        if changed != 1 {
            return Err("unknown");
        }
        Ok(())
    }

    pub fn record(&self, callback: &Value, bot_id: i64) -> Result<bool> {
        let Some((tap, actor, key, button_index)) = super::bot::callback(callback) else {
            return Ok(false);
        };
        let row: Option<(String, String)> = store(self.db.query_row(
            "SELECT request,intent FROM inline_requests WHERE scope=?1 AND key=?2 AND bot_id=?3 AND attempted=1",
            params![self.scope,key,bot_id], |r| Ok((r.get(0)?,r.get(1)?))
        ).optional())?;
        let Some((id, raw)) = row else {
            return Ok(false);
        };
        let intent = Intent::parse(&serde_json::from_str(&raw).map_err(|_| "unavailable")?)?;
        let Some(button) = intent.buttons.get(button_index) else {
            return Ok(false);
        };
        store(self.db.execute(
            "INSERT OR IGNORE INTO inline_taps(scope,request,bot_id,tap,actor,button) VALUES(?1,?2,?3,?4,?5,?6)",
            params![self.scope,id,bot_id,tap,actor,button.id]
        ))?;
        Ok(true)
    }

    pub fn events(&self, after: i64) -> Result<Value> {
        // A tap on an as-yet unverified send must not occupy a cursor position
        // that a client could advance past while polling other reminders.
        store(self.db.execute("
            INSERT INTO inline_stream(scope,bot_id,tap)
            SELECT t.scope,t.bot_id,t.tap FROM inline_taps t JOIN inline_requests r
              ON r.scope=t.scope AND r.request=t.request
            WHERE t.scope=?1 AND r.message IS NOT NULL AND NOT EXISTS (
              SELECT 1 FROM inline_stream s WHERE s.scope=t.scope AND s.bot_id=t.bot_id AND s.tap=t.tap)
            ORDER BY t.rowid
            ON CONFLICT(scope,bot_id,tap) DO NOTHING", [ &self.scope ]))?;
        let mut stmt = store(self.db.prepare("
            SELECT s.seq,t.tap,t.actor,t.button,r.request,r.message
            FROM inline_stream s JOIN inline_taps t ON s.scope=t.scope AND s.bot_id=t.bot_id AND s.tap=t.tap
            JOIN inline_requests r ON r.scope=t.scope AND r.request=t.request
            WHERE s.scope=?1 AND s.seq>?2 ORDER BY s.seq LIMIT 100"))?;
        let rows = store(stmt.query_map(params![self.scope, after], |r| {
            let seq: i64 = r.get(0)?;
            Ok((
                seq,
                json!({"event_id":r.get::<_,String>(1)?,"actor_ref":r.get::<_,i64>(2)?.to_string(),
                          "button_id":r.get::<_,String>(3)?,"request_id":r.get::<_,String>(4)?,
                          "message_ref":r.get::<_,i32>(5)?.to_string()}),
            ))
        }))?;
        let items: Vec<_> = store(rows.collect())?;
        let next = items.last().map_or(after, |(seq, _)| *seq);
        Ok(
            json!({"events":items.into_iter().map(|(_, v)| v).collect::<Vec<_>>(), "next_cursor":next}),
        )
    }
}
