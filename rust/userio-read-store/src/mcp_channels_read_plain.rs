//! Actual stored single-message branch of legacy primary channels.read.
//! No provider refresh, media retrieval or inferred task-reply association.
use crate::{
    ordinary_message_base_schema::validate_message_attachments_read_snapshot, AdmittedOwner,
    ReadStore,
};
use rusqlite::{
    params, params_from_iter, types::Value as SqlValue, Connection, OptionalExtension, Transaction,
};
use serde_json::{json, Value};

pub(crate) enum PlainReadError {
    Invalid(&'static str),
    Unsupported,
    Unavailable,
}

impl From<rusqlite::Error> for PlainReadError {
    fn from(_: rusqlite::Error) -> Self {
        Self::Unavailable
    }
}

fn strip(value: &str) -> &str {
    value.trim_matches(|c: char| c.is_whitespace() || matches!(c, '\u{1c}'..='\u{1f}'))
}

struct Message {
    source: String,
    id: String,
    conversation_id: String,
    sender: String,
    body: String,
    direction: String,
    received_at: f64,
    seen_at: Option<f64>,
    edited_at: Option<f64>,
    provider_read: Option<i64>,
    reply_to: String,
    thread_id: String,
}

// The actual store.message query applies one owner and a literal selected
// source; mail alone has its existing family selector. Limit two detects
// ambiguity before any record/attachment can be returned.
fn message_rows(
    db: &Connection,
    owner: &AdmittedOwner<'_>,
    id: &str,
    source: Option<&str>,
) -> Result<Vec<Message>, PlainReadError> {
    let mut values = vec![
        SqlValue::Text(owner.user_id().into()),
        SqlValue::Text(id.into()),
    ];
    let predicate = match source {
        None => "",
        Some("mail" | "email" | "gmail") =>
            " AND (source IN ('mail','email','gmail') OR source LIKE 'gmail:%' OR source LIKE 'email:%')",
        Some(s) => { values.push(SqlValue::Text(s.into())); " AND source=?" }
    };
    let sql = format!(
        "SELECT source,message_id,conversation_id,sender,body,direction,received_at,
        seen_at,edited_at,provider_read,provider_reply_to,provider_thread_id
        FROM main.messages WHERE user_id=? AND message_id=?{predicate}
        AND deleted_at IS NULL ORDER BY received_at DESC LIMIT 2"
    );
    let mut stmt = db.prepare(&sql)?;
    let rows = stmt.query_map(params_from_iter(values), |r| {
        Ok(Message {
            source: r.get(0)?,
            id: r.get(1)?,
            conversation_id: r.get(2)?,
            sender: r.get(3)?,
            body: r.get(4)?,
            direction: r.get(5)?,
            received_at: r.get(6)?,
            seen_at: r.get(7)?,
            edited_at: r.get(8)?,
            provider_read: r.get(9)?,
            reply_to: r.get(10)?,
            thread_id: r.get(11)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

impl ReadStore {
    pub(crate) fn owner_primary_channel_message_in_snapshot(
        &self,
        owner: &AdmittedOwner<'_>,
        args: &Value,
        snapshot: &Transaction<'_>,
    ) -> Result<Value, PlainReadError> {
        use PlainReadError::{Invalid, Unavailable, Unsupported};
        // Fixed schema normalization occurred in the primary admitted
        // receiver. Preserve ordinary argument error order without inferring
        // unsupported live/chat routes or media from a caller's flags.
        let ignored = match args.get("ignored_chats") {
            None => &[][..],
            Some(v) => v.as_array().filter(|v| v.len() <= 100).ok_or(Invalid(
                "ignored_chats must be an array of at most 100 chat ids",
            ))?,
        };
        let ignored = ignored
            .iter()
            .map(|value| {
                value
                    .as_str()
                    .map(strip)
                    .filter(|s| !s.is_empty())
                    .ok_or(Invalid("ignored_chats must contain non-empty chat ids"))
            })
            .collect::<Result<Vec<_>, _>>()?;
        let channel = args
            .get("channel")
            .and_then(Value::as_str)
            .map(strip)
            .filter(|s| !s.is_empty());
        // UnifiedChannels(None) inherits StoredChannelAdapter::read.
        // Telegram, MAX and ChatGPT select overrides; never bypass them.
        if !matches!(
            channel,
            None | Some("mail" | "whatsapp" | "matrix" | "vk" | "sms" | "dion")
        ) {
            return Err(Unsupported);
        }
        if args.get("before_id").is_some_and(|v| !v.is_null())
            || args.get("history_limit").is_some_and(|v| !v.is_null())
        {
            return Err(Invalid("history pagination requires channel=telegram"));
        }
        let optional = |key| {
            args.get(key)
                .and_then(Value::as_str)
                .map(strip)
                .filter(|s| !s.is_empty())
        };
        let chat = optional("chat_id");
        let message = optional("message_id");
        if chat.is_some() == message.is_some() {
            return Err(Invalid("provide exactly one of chat_id or message_id"));
        }
        let id = message.ok_or(Unsupported)?;
        if !std::ptr::eq(&self.connection, &**snapshot)
            || snapshot.is_autocommit()
            || !self.connection.is_readonly("main")?
            || !snapshot.query_row("PRAGMA query_only", [], |row| row.get::<_, bool>(0))?
            || !self
                .inspect_core_read_schema()
                .map_err(|_| Unavailable)?
                .issues()
                .is_empty()
        {
            return Err(Unavailable);
        }
        let mut rows = message_rows(snapshot, owner, id, channel)?;
        if rows.len() > 1 {
            return Err(Invalid("message_id is ambiguous; provide channel"));
        }
        let row = rows.pop().ok_or(Invalid("message not found"))?;
        let matches = match channel {
            None => true,
            Some("mail") => {
                matches!(row.source.as_str(), "mail" | "email" | "gmail")
                    || row.source.starts_with("gmail:")
                    || row.source.starts_with("email:")
            }
            Some("matrix") => row.source == "matrix" || row.source.starts_with("matrix:"),
            Some(channel) => row.source == channel,
        };
        if !matches {
            return Err(Invalid("message not found"));
        }
        if ignored.contains(&row.conversation_id.as_str()) {
            return Err(Invalid("chat not found"));
        }
        if args.get("include_images").is_some_and(|v| !v.is_boolean()) {
            return Err(Invalid("include_images must be a boolean"));
        }
        // Prove no owned attachments rather than claiming caller opt-out
        // eliminates legacy attachment metadata, transcripts, or media.
        validate_message_attachments_read_snapshot(snapshot).map_err(|_| Unavailable)?;
        let attachments: bool = snapshot.query_row(
            "SELECT EXISTS(SELECT 1 FROM main.message_attachments
              WHERE user_id=?1 COLLATE BINARY AND source=?2 COLLATE BINARY AND message_id=?3 COLLATE BINARY)",
            params![owner.user_id(),&row.source,&row.id],|r|r.get(0),
        )?;
        if attachments {
            return Err(Unsupported);
        }
        if row.direction == "incoming" {
            // The real _attach_task_reply_associations re-reads the exact
            // canonical message; only its proven no-reply branch is handled
            // here. Refuse aliases, inconsistent provider, or ambiguous
            // canonical lookup, never fabricate absent reply metadata.
            let conv: Option<(String, bool)> = snapshot
                .query_row(
                    "SELECT source,EXISTS(SELECT 1 FROM main.phone_conversation_aliases
                 WHERE user_id=?1 AND old_id=?2)
                 FROM main.conversations WHERE user_id=?1 AND id=?2",
                    params![owner.user_id(), &row.conversation_id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            if !matches!(conv,Some((ref source,false)) if source==&row.source && source.is_ascii()
                && source.to_ascii_lowercase()==*source)
            {
                return Err(Unavailable);
            }
            let canonical = message_rows(snapshot, owner, &row.id, Some(&row.source))?;
            if canonical.len() != 1
                || canonical[0].source != row.source
                || canonical[0].conversation_id != row.conversation_id
                || canonical[0].direction != "incoming"
                || !strip(&canonical[0].reply_to).is_empty()
            {
                return Err(Unsupported);
            }
        } else if row.direction != "outgoing" {
            return Err(Unavailable);
        }
        if !row.received_at.is_finite()
            || row.seen_at.is_some_and(|v| !v.is_finite())
            || row.edited_at.is_some_and(|v| !v.is_finite())
        {
            return Err(Unavailable);
        }
        Ok(json!({"ok":true,"message":{
            "source":row.source,"message_id":row.id,"conversation_id":row.conversation_id,
            "sender":row.sender,"body":row.body.chars().take(65_536).collect::<String>(),
            "direction":row.direction,"received_at":row.received_at,"seen_at":row.seen_at,
            "edited_at":row.edited_at,"provider_read":row.provider_read,
            "provider_reply_to":row.reply_to,"provider_thread_id":row.thread_id,
        },"media_delivery":[]}))
    }
}
