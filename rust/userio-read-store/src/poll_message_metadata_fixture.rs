//! Test-only metadata projection: no file access, credential columns,
//! content bytes, delivery or provider call. Explicit unavailability for
//! unsupported association/media outcomes or nonempty transcript content.
use super::super::message_field::{FieldError, VerifiedMessageRead};
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};

pub(super) enum Association {
    ObserveStored,
    Unavailable,
}
pub(super) struct MetadataFact<'a> {
    pub(super) request: &'a VerifiedMessageRead<'a>,
    pub(super) include_images: bool,
    pub(super) association: Association,
}
fn storage(e: rusqlite::Error) -> FieldError {
    FieldError::Storage(super::super::PollStoreError::Storage(e))
}
fn text(v: &Value) -> Result<&str, FieldError> {
    match v {
        Value::Null => Ok(""),
        Value::String(s) => Ok(s),
        _ => Err(FieldError::Refused),
    }
}
fn py_truth(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(v) => *v,
        Value::Number(v) => v.as_f64() != Some(0.0),
        Value::String(v) => !v.is_empty(),
        Value::Array(v) => !v.is_empty(),
        Value::Object(v) => !v.is_empty(),
    }
}
fn python_trim(s: &str) -> &str {
    s.trim_matches(|c: char| c.is_whitespace() || matches!(c, '\u{001c}'..='\u{001f}'))
}
pub(super) fn project_metadata(
    tx: &Connection,
    fact: &VerifiedMessageRead<'_>,
    metadata: &MetadataFact<'_>,
    message: &mut Value,
) -> Result<Value, FieldError> {
    if !std::ptr::eq(fact, metadata.request)
        || metadata.include_images
        || !matches!(metadata.association, Association::ObserveStored)
    {
        return Err(FieldError::Refused);
    }
    if let Some(association) = super::task_association::association(tx, fact, message)? {
        message["task_reply_association"] = association;
    }
    let scope = fact.binding.scope;
    let mut stmt = tx
        .prepare(
            "SELECT idx,kind,content_type,filename,size,src,attachment_id,provider_ref,
        transcript,transcription_status,transcription_model,provider_media_id
        FROM message_attachments WHERE user_id=?1 AND source=?2 AND message_id=?3 ORDER BY idx",
        )
        .map_err(storage)?;
    let rows=stmt.query_map(params![scope.user_id,scope.channel,scope.message_id],|r|{
        let media_id:Option<String>=r.get(11)?;
        let mut row=json!({"idx":r.get::<_,i64>(0)?,"kind":r.get::<_,String>(1)?,"content_type":r.get::<_,String>(2)?,
            "filename":r.get::<_,String>(3)?,"size":r.get::<_,Option<i64>>(4)?,"src":r.get::<_,Option<String>>(5)?,
            "attachment_id":r.get::<_,Option<String>>(6)?,"provider_ref":r.get::<_,Option<String>>(7)?,
            "transcript":r.get::<_,Option<String>>(8)?,"transcription_status":r.get::<_,Option<String>>(9)?,
            "transcription_model":r.get::<_,Option<String>>(10)?});
        if let Some(id)=media_id {row["provider_media_id"]=json!(id);}
        Ok(row)
    }).map_err(storage)?;
    let attachments = rows
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(storage)?;
    // No transcript content in this metadata-only subset.
    if attachments
        .iter()
        .any(|a| a["transcript"].as_str().is_some_and(|s| !s.is_empty()))
    {
        return Err(FieldError::Refused);
    }
    let mut author = None;
    for a in &attachments {
        if a["kind"] != "telegram_routing" {
            continue;
        }
        let Ok(route) = serde_json::from_str::<Value>(text(&a["provider_ref"])?) else {
            continue;
        };
        if !route.is_object() {
            continue;
        }
        let id = python_trim(text(&route["author_id"])?);
        let name = python_trim(text(&route["author_name"])?);
        if !id.is_empty() || !name.is_empty() {
            author = Some(json!({"id":id,"name":name}));
        }
        message["addressed_to_owner"] = json!(py_truth(&route["addressed"]));
        break;
    }
    if author.is_none() && message["direction"] == "outgoing" {
        // Only display name from the exactly scoped existing account.
        let name: Option<String> = tx
            .query_row(
                "SELECT display_name FROM provider_accounts WHERE user_id=? AND id=?",
                params![scope.user_id, scope.account_ref],
                |r| r.get(0),
            )
            .optional()
            .map_err(storage)?;
        author = Some(match name {
            Some(name) => {
                json!({"id":scope.account_ref.strip_prefix("telegram:").unwrap_or(scope.account_ref),
                "name":if name.is_empty() {"Вы"} else {&name}})
            }
            None => json!({"id":"","name":"Вы"}),
        });
    } else if author.is_none() {
        if !scope.peer_id.is_ascii() {
            return Err(FieldError::Refused);
        }
        if !scope.peer_id.is_empty() && scope.peer_id.bytes().all(|b| b.is_ascii_digit()) {
            author = Some(json!({"id":scope.peer_id,"name":message["sender"]}));
        }
    }
    if let Some(author) = author {
        if let Some(name) = author["name"].as_str().filter(|s| !s.is_empty()) {
            message["sender"] = json!(name);
        }
        message["author"] = author;
    }
    let mut delivery = Vec::new();
    for a in attachments.iter().rev() {
        // Legacy casefold classification is narrower here: refuse non-ASCII kind rather than guess.
        let raw_kind = text(&a["kind"])?;
        if !raw_kind.is_ascii() {
            return Err(FieldError::Refused);
        }
        let kind = raw_kind.to_ascii_lowercase();
        let mime = text(&a["content_type"])?
            .split(';')
            .next()
            .unwrap_or("")
            .to_lowercase();
        let image = matches!(kind.as_str(), "image" | "photo" | "picture" | "sticker")
            || mime.starts_with("image/");
        let audio = matches!(kind.as_str(), "audio" | "voice") || mime.starts_with("audio/");
        let kind = if kind.is_empty() {
            if image {
                "image"
            } else if audio {
                "audio"
            } else {
                "file"
            }
        } else {
            &kind
        };
        let mut item = json!({"message_id":scope.message_id,"attachment_idx":a["idx"],"kind":kind,
            "file_ref":format!("telegram:{}",scope.message_id)});
        if image {
            item["image_included"] = json!(false);
            item["opted_out"] = json!(true);
            item["reason"] = json!("caller_opted_out");
        } else if audio {
            let status = text(&a["transcription_status"])?;
            item["transcription_status"] =
                json!(if status.is_empty() { "unknown" } else { status });
            item["transcript_available"] = json!(false);
            item["transcript_in_message_body"] = json!(false);
            item["audio_bytes_included"] = json!(false);
            item["ai_input"] = json!("audio_not_sent_and_not_transcribed");
            item["delivery_note"] = json!("Аудио не отправлено модели; транскрипции нет.");
        } else {
            continue;
        }
        delivery.push(item);
    }
    if !attachments.is_empty() {
        message["attachments"] = json!(attachments);
    }
    Ok(json!(delivery))
}
