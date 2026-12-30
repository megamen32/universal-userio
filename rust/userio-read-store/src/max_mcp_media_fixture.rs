//! Test-only no-content MAX MCP stored-read finalizer. It never downloads,
//! transcribes, creates provider associations or calls a configured adapter.
use super::super::{db, Fixture, Unavailable, VerifiedMaxRead};
use super::{project, VerifiedStoredFallback};
use serde_json::{json, Value};

struct VerifiedMediaRequest<'a> {
    request: &'a VerifiedMaxRead<'a>,
    // The existing admitted caller's immutable decoded flag; None means
    // absent, while Some(null) is the legacy invalid value.
    include_images: Option<&'a Value>,
}
#[derive(Debug, PartialEq)]
enum MediaError {
    Projection(Unavailable),
    InvalidIncludeImages(&'static str),
    RequiresContentEffect,
    UnsupportedMetadata,
}

fn finalizer(
    f: &VerifiedMaxRead<'_>,
    media: &VerifiedMediaRequest<'_>,
    mut result: Value,
) -> Result<Value, MediaError> {
    if !std::ptr::eq(f, media.request) {
        return Err(MediaError::Projection(Unavailable::Refused));
    }
    let include_images = match media.include_images {
        None => true,
        Some(Value::Bool(v)) => *v,
        _ => {
            return Err(MediaError::InvalidIncludeImages(
                "include_images must be a boolean",
            ))
        }
    };
    let message = &result["message"];
    if message["source"] != "max"
        || message["message_id"].as_str() != Some(f.message)
        || message["conversation_id"].as_str() != Some(f.conversation)
    {
        return Err(MediaError::Projection(Unavailable::Refused));
    }
    let mut delivery = Vec::new();
    if let Some(attachments) = message.get("attachments") {
        let attachments = attachments
            .as_array()
            .ok_or(MediaError::UnsupportedMetadata)?;
        for attachment in attachments.iter().rev() {
            let kind = attachment["kind"]
                .as_str()
                .ok_or(MediaError::UnsupportedMetadata)?;
            let mime = attachment["content_type"]
                .as_str()
                .ok_or(MediaError::UnsupportedMetadata)?;
            if !kind.is_ascii() || !mime.is_ascii() {
                return Err(MediaError::UnsupportedMetadata);
            }
            let kind = kind.to_ascii_lowercase();
            let mime = mime.split(';').next().unwrap_or("").to_ascii_lowercase();
            let is_image = matches!(kind.as_str(), "image" | "photo" | "picture" | "sticker")
                || mime.starts_with("image/");
            let is_audio = matches!(kind.as_str(), "audio" | "voice") || mime.starts_with("audio/");
            let kind = if kind.is_empty() {
                if is_image {
                    "image"
                } else if is_audio {
                    "audio"
                } else {
                    "file"
                }
            } else {
                &kind
            };
            let idx = attachment["idx"]
                .as_i64()
                .ok_or(MediaError::UnsupportedMetadata)?;
            let mut item = json!({"message_id":f.message,"attachment_idx":idx,"kind":kind,
                "file_ref":format!("max:{}",f.message)});
            if is_image {
                // Legacy attempts a download when true/default. No effect or
                // guessed disposition here, including when another item was
                // already projected.
                if include_images {
                    return Err(MediaError::RequiresContentEffect);
                }
                item["image_included"] = json!(false);
                item["opted_out"] = json!(true);
                item["reason"] = json!("caller_opted_out");
            } else if is_audio {
                if !matches!(&attachment["transcript"], Value::Null)
                    && attachment["transcript"].as_str() != Some("")
                {
                    return Err(MediaError::RequiresContentEffect);
                }
                let status = match &attachment["transcription_status"] {
                    Value::Null => "unknown",
                    Value::String(s) if s.is_empty() => "unknown",
                    Value::String(s) => s.as_str(),
                    _ => return Err(MediaError::UnsupportedMetadata),
                };
                item["transcription_status"] = json!(status);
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
    }
    // Always a list, never null; no _mcp_content_blocks when no media bytes.
    result["media_delivery"] = json!(delivery);
    Ok(result)
}
impl Fixture {
    fn mcp_metadata(
        &self,
        f: &VerifiedMaxRead<'_>,
        fallback: &VerifiedStoredFallback<'_>,
        media: &VerifiedMediaRequest<'_>,
    ) -> Result<Value, MediaError> {
        let query_only: i64 = db(self.db.query_row("PRAGMA query_only", [], |r| r.get(0)))
            .map_err(MediaError::Projection)?;
        if query_only != 1 {
            return Err(MediaError::Projection(Unavailable::Refused));
        }
        let tx = db(self.db.unchecked_transaction()).map_err(MediaError::Projection)?;
        let base = project(&tx, f, fallback).map_err(MediaError::Projection)?;
        let result = finalizer(f, media, base)?;
        db(tx.commit()).map_err(MediaError::Projection)?;
        Ok(result)
    }
}

#[test]
fn no_content_metadata_explicit_flag_default_and_exact_dispositions() {
    use super::super::seed;
    use crate::AdmittedOwner;
    let owner = AdmittedOwner::from_admission("fixture-owner").unwrap();
    let f = VerifiedMaxRead {
        owner: &owner,
        tool: "userio.channels.read",
        source: "max",
        account: "max:fixture",
        conversation: "fixture-chat",
        peer: "peer",
        message: "fixture-in",
        timestamp: 123.0,
        read_allowed: true,
        ignored: false,
    };
    let fallback = VerifiedStoredFallback {
        request: &f,
        configured_read_absent: true,
    };
    let fixture = Fixture::new_projection().unwrap();
    seed(&fixture, "fixture-owner", false, true);
    fixture.db.execute_batch("INSERT INTO message_attachments(user_id,source,message_id,idx,kind,content_type,filename,size,transcription_status) VALUES ('fixture-owner','max','fixture-in',7,'voice','audio/ogg','audio.ogg',44,'pending'); PRAGMA query_only=ON;").unwrap();
    let opt_out = json!(false);
    let mut media = VerifiedMediaRequest {
        request: &f,
        include_images: Some(&opt_out),
    };
    let complete = fixture.mcp_metadata(&f, &fallback, &media).unwrap();
    let expected: Value =
        serde_json::from_str(include_str!("../tests/fixtures/max_mcp_media.json")).unwrap();
    assert_eq!(complete, expected);
    media.include_images = None;
    assert_eq!(
        fixture.mcp_metadata(&f, &fallback, &media),
        Err(MediaError::RequiresContentEffect)
    );
    let invalid = json!(null);
    media.include_images = Some(&invalid);
    assert_eq!(
        fixture.mcp_metadata(&f, &fallback, &media),
        Err(MediaError::InvalidIncludeImages(
            "include_images must be a boolean"
        ))
    );
    let no_images = Fixture::new_projection().unwrap();
    no_images
        .db
        .execute_batch("DELETE FROM message_attachments WHERE kind='image'; PRAGMA query_only=ON;")
        .unwrap();
    media.include_images = None;
    assert_eq!(
        no_images.mcp_metadata(&f, &fallback, &media).unwrap()["media_delivery"],
        json!([])
    );
    let audio_only = Fixture::new_projection().unwrap();
    audio_only.db.execute_batch("DELETE FROM message_attachments WHERE kind='image'; INSERT INTO message_attachments(user_id,source,message_id,idx,kind,content_type,filename,size,transcription_status) VALUES ('fixture-owner','max','fixture-in',7,'voice','audio/ogg','audio.ogg',44,'pending'); PRAGMA query_only=ON;").unwrap();
    let default_audio = audio_only.mcp_metadata(&f, &fallback, &media).unwrap();
    assert_eq!(
        default_audio["media_delivery"][0]["audio_bytes_included"],
        json!(false)
    );
    assert_eq!(
        default_audio["media_delivery"][0]["transcription_status"],
        json!("pending")
    );
}
