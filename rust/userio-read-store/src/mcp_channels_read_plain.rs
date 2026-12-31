//! Actual stored single-message branch of legacy primary channels.read.
//! No provider refresh, media bytes or inferred task-reply association.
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
    rowid: i64,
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
        seen_at,edited_at,provider_read,provider_reply_to,provider_thread_id,rowid
        FROM main.messages WHERE user_id=? AND message_id=?{predicate}
        AND deleted_at IS NULL ORDER BY received_at DESC LIMIT 2"
    );
    let mut stmt = db.prepare(&sql)?;
    let rows = stmt.query_map(params_from_iter(values), |r| {
        Ok(Message {
            rowid: r.get(12)?,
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

/// Exact stored metadata plus the provider-free portion of legacy
/// _include_read_media. File references are data, not download grants.
fn stored_media(
    snapshot: &Transaction<'_>,
    owner: &AdmittedOwner<'_>,
    message: &Message,
    include_images: bool,
) -> Result<(Vec<Value>, Vec<Value>), PlainReadError> {
    use PlainReadError::Unavailable;
    validate_message_attachments_read_snapshot(snapshot).map_err(|_| Unavailable)?;
    let mut statement = snapshot.prepare(
        "SELECT idx,kind,content_type,filename,size,src,attachment_id,provider_ref,
                transcript,transcription_status,transcription_model,provider_media_id
         FROM main.message_attachments
         WHERE user_id=?1 COLLATE BINARY AND source=?2 COLLATE BINARY AND message_id=?3 COLLATE BINARY
         ORDER BY idx LIMIT 101",
    )?;
    let rows = statement.query_map(
        params![owner.user_id(), &message.source, &message.id],
        |r| {
            let mut metadata = json!({
                "idx": r.get::<_, i64>(0)?,
                "kind": r.get::<_, String>(1)?,
                "content_type": r.get::<_, String>(2)?,
                "filename": r.get::<_, String>(3)?,
                "size": r.get::<_, Option<i64>>(4)?,
                "src": r.get::<_, Option<String>>(5)?,
                "attachment_id": r.get::<_, Option<String>>(6)?,
                "provider_ref": r.get::<_, Option<String>>(7)?,
                "transcript": r.get::<_, Option<String>>(8)?,
                "transcription_status": r.get::<_, Option<String>>(9)?,
                "transcription_model": r.get::<_, Option<String>>(10)?,
            });
            if let Some(media_id) = r.get::<_, Option<String>>(11)? {
                metadata["provider_media_id"] = json!(media_id);
            }
            Ok(metadata)
        },
    )?;
    let metadata = rows.collect::<rusqlite::Result<Vec<_>>>()?;
    // Never truncate the ordinary message attachment field. An unusually
    // large owned result stays unavailable until a bounded equivalent exists.
    if metadata.len() > 100 {
        return Err(Unavailable);
    }
    let delivery =
        stored_read_media_delivery(&message.source, &message.id, &metadata, include_images)?;
    Ok((metadata, delivery))
}

/// Shared legacy metadata-only delivery. Images that need actual content
/// remain unsupported, while caller opt-out and stored audio transcript facts
/// never invoke a provider or download.
pub(crate) fn stored_read_media_delivery(
    source: &str,
    message_id: &str,
    metadata: &[Value],
    include_images: bool,
) -> Result<Vec<Value>, PlainReadError> {
    use PlainReadError::{Unavailable, Unsupported};
    let adapter = source.split(':').next().unwrap_or("");
    let adapter = if matches!(adapter, "gmail" | "email") {
        "mail"
    } else {
        adapter
    };
    let mut delivery = Vec::new();
    for attachment in metadata.iter().rev() {
        let kind = attachment["kind"].as_str().ok_or(Unavailable)?;
        let mime = attachment["content_type"].as_str().ok_or(Unavailable)?;
        // MIME/kind normally use ASCII. Non-ASCII casefold parity is not
        // established, so do not mistakenly classify an image as non-media.
        if !kind.is_ascii() || !mime.is_ascii() {
            return Err(Unsupported);
        }
        let kind = kind.to_ascii_lowercase();
        let mime = mime.split(';').next().unwrap_or("").to_ascii_lowercase();
        let is_image = matches!(kind.as_str(), "image" | "photo" | "picture" | "sticker")
            || mime.starts_with("image/");
        let is_audio = matches!(kind.as_str(), "audio" | "voice") || mime.starts_with("audio/");
        if !is_image && !is_audio {
            continue;
        }
        let mut item = json!({
            "message_id": message_id,
            "attachment_idx": attachment["idx"],
            "kind": if kind.is_empty() { if is_image { "image" } else { "audio" } } else { &kind },
        });
        if !message_id.is_empty() && !adapter.is_empty() {
            item["file_ref"] = json!(format!("{adapter}:{message_id}"));
        }
        if is_image {
            // Explicit opt-out is the only supported image branch here. A
            // real default image needs its actual download/provider grant.
            if include_images {
                return Err(Unsupported);
            }
            item["image_included"] = json!(false);
            item["opted_out"] = json!(true);
            item["reason"] = json!("caller_opted_out");
        } else {
            // Legacy audio reports the transcript only, never audio bytes.
            let transcript = attachment["transcript"].as_str().map(strip).unwrap_or("");
            let available = !transcript.is_empty();
            let status = attachment["transcription_status"]
                .as_str()
                .filter(|s| !s.is_empty())
                .unwrap_or(if available { "completed" } else { "unknown" });
            item["transcription_status"] = json!(status);
            item["transcript_available"] = json!(available);
            item["transcript_in_message_body"] = json!(available);
            item["audio_bytes_included"] = json!(false);
            item["ai_input"] = json!(if available {
                "transcript_only"
            } else {
                "audio_not_sent_and_not_transcribed"
            });
            item["delivery_note"] = json!(if available {
                "В модель передан текст транскрипции; аудио не отправлено."
            } else {
                "Аудио не отправлено модели; транскрипции нет."
            });
        }
        delivery.push(item);
    }
    Ok(delivery)
}

pub(crate) struct StoredChatRead<'a> {
    pub(crate) id: &'a str,
    pub(crate) channel: Option<&'a str>,
    pub(crate) ignored: Vec<&'a str>,
    pub(crate) include_images: bool,
}

pub(crate) fn stored_adapter_source_matches(channel: Option<&str>, source: &str) -> bool {
    match channel {
        None => true,
        Some("mail") => {
            matches!(source, "mail" | "email" | "gmail")
                || source.starts_with("gmail:")
                || source.starts_with("email:")
        }
        Some("matrix") => source == "matrix" || source.starts_with("matrix:"),
        Some(channel) => source == channel,
    }
}

/// Actual StoredChannelAdapter chat branch only. Explicit provider overrides
/// and pagination require the existing provider path, never a stored fallback.
pub(crate) fn parse_stored_chat_read(args: &Value) -> Result<StoredChatRead<'_>, PlainReadError> {
    use PlainReadError::{Invalid, Unsupported};
    let ignored = match args.get("ignored_chats") {
        None => vec![],
        Some(v) => v
            .as_array()
            .filter(|v| v.len() <= 100)
            .ok_or(Invalid(
                "ignored_chats must be an array of at most 100 chat ids",
            ))?
            .iter()
            .map(|value| {
                value
                    .as_str()
                    .map(strip)
                    .filter(|s| !s.is_empty())
                    .ok_or(Invalid("ignored_chats must contain non-empty chat ids"))
            })
            .collect::<Result<Vec<_>, _>>()?,
    };
    let optional = |key| {
        args.get(key)
            .and_then(Value::as_str)
            .map(strip)
            .filter(|s| !s.is_empty())
    };
    let channel = optional("channel");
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
    let id = optional("chat_id").ok_or(Invalid("provide exactly one of chat_id or message_id"))?;
    if optional("message_id").is_some() {
        return Err(Invalid("provide exactly one of chat_id or message_id"));
    }
    if args.get("include_images").is_some_and(|v| !v.is_boolean()) {
        return Err(Invalid("include_images must be a boolean"));
    }
    Ok(StoredChatRead {
        id,
        channel,
        ignored,
        include_images: args
            .get("include_images")
            .and_then(Value::as_bool)
            .unwrap_or(true),
    })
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
        // Yandex also inherits the stored single-message path. Telegram, MAX
        // and ChatGPT select overrides; never bypass them.
        if !matches!(
            channel,
            None | Some("mail" | "whatsapp" | "matrix" | "vk" | "sms" | "yandex" | "dion")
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
        let matches = stored_adapter_source_matches(channel, &row.source);
        if !matches {
            return Err(Invalid("message not found"));
        }
        if ignored.contains(&row.conversation_id.as_str()) {
            return Err(Invalid("chat not found"));
        }
        if args.get("include_images").is_some_and(|v| !v.is_boolean()) {
            return Err(Invalid("include_images must be a boolean"));
        }
        let mut association = None;
        if row.direction == "incoming" {
            // The real _attach_task_reply_associations re-reads the exact
            // canonical message. Reuse the admitted inbox resolver for real
            // replies; reject aliases, inconsistent provider and ambiguity.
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
                || canonical[0].rowid != row.rowid
                || canonical[0].source != row.source
                || canonical[0].conversation_id != row.conversation_id
                || canonical[0].direction != "incoming"
            {
                return Err(Unsupported);
            }
            if !strip(&canonical[0].reply_to).is_empty() {
                association = Some(
                    self.owner_primary_message_reply_in_snapshot(
                        owner,
                        row.rowid,
                        &row.source,
                        &row.id,
                        &row.conversation_id,
                        snapshot,
                    )
                    .map_err(|_| Unavailable)?,
                );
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
        let include_images = args
            .get("include_images")
            .and_then(Value::as_bool)
            .unwrap_or(true);
        let (attachments, delivery) = stored_media(snapshot, owner, &row, include_images)?;
        let mut message = json!({
            "source":row.source,"message_id":row.id,"conversation_id":row.conversation_id,
            "sender":row.sender,"body":row.body.chars().take(65_536).collect::<String>(),
            "direction":row.direction,"received_at":row.received_at,"seen_at":row.seen_at,
            "edited_at":row.edited_at,"provider_read":row.provider_read,
            "provider_reply_to":row.reply_to,"provider_thread_id":row.thread_id,
        });
        if let Some(association) = association {
            message["task_reply_association"] = association;
        }
        if !attachments.is_empty() {
            message["attachments"] = json!(attachments);
        }
        Ok(json!({"ok":true,"message":message,"media_delivery":delivery}))
    }
}
