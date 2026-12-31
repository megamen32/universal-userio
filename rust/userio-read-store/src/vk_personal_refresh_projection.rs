//! Ordinary read-only VK Messenger source projection. Raw rows have already
//! been obtained by the admitted account-bound provider. No reads, writes,
//! downloads, access grants, identity inference from request or cursor.
use serde_json::{json, Value};

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum VkReadProjectionError {
    WrongPeer,
    MalformedRow,
    UnsupportedDocumentMime,
}

type Result<T> = std::result::Result<T, VkReadProjectionError>;

fn bad() -> VkReadProjectionError {
    VkReadProjectionError::MalformedRow
}

fn positive(v: &Value) -> Result<u64> {
    v.as_u64().filter(|n| *n != 0).ok_or_else(bad)
}

fn integer(v: &Value) -> Option<String> {
    v.as_i64()
        .map(|n| n.to_string())
        .or_else(|| v.as_u64().map(|n| n.to_string()))
}

fn strings(v: &Value) -> Result<&str> {
    match v {
        Value::Null => Ok(""),
        Value::String(s) => Ok(s),
        _ => Err(bad()),
    }
}

fn document_mime(filename: &str) -> Result<&'static str> {
    let Some((_, suffix)) = filename.rsplit_once('.') else {
        return Ok("application/octet-stream");
    };
    // These are the ordinary mappings verified in the existing native VK
    // path. Do not invent a MIME for a platform-dependent legacy guess.
    match suffix.to_ascii_lowercase().as_str() {
        "pdf" => Ok("application/pdf"),
        "txt" => Ok("text/plain"),
        "jpg" | "jpeg" => Ok("image/jpeg"),
        "png" => Ok("image/png"),
        "gif" => Ok("image/gif"),
        "zip" => Ok("application/zip"),
        "doc" => Ok("application/msword"),
        "docx" => Ok("application/vnd.openxmlformats-officedocument.wordprocessingml.document"),
        "xls" => Ok("application/vnd.ms-excel"),
        "xlsx" => Ok("application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"),
        _ => Err(VkReadProjectionError::UnsupportedDocumentMime),
    }
}

fn attachment_ref(kind: &str, value: &Value) -> Result<(String, u64)> {
    let owner = integer(&value["owner_id"]).ok_or_else(bad)?;
    let id = value["id"].as_u64().ok_or_else(bad)?;
    let mut reference = format!("{kind}{owner}_{id}");
    let key = strings(&value["access_key"])?;
    if !key.is_empty() {
        if !key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        {
            return Err(bad());
        }
        reference.push('_');
        reference.push_str(key);
    }
    Ok((reference, id))
}

fn photo_src(value: &Value) -> Result<&str> {
    let sizes = match &value["sizes"] {
        Value::Null => return Ok(""),
        Value::Array(sizes) => sizes,
        _ => return Err(bad()),
    };
    let mut best: Option<(u64, &str)> = None;
    for item in sizes {
        if !item.is_object() {
            continue;
        }
        let url = strings(&item["url"])?;
        if url.is_empty() {
            continue;
        }
        let dimension = |key| match item.get(key) {
            None => Ok(0),
            Some(v) => v.as_u64().ok_or_else(bad),
        };
        let area = dimension("width")?
            .checked_mul(dimension("height")?)
            .ok_or_else(bad)?;
        if best.is_none_or(|(old, _)| area > old) {
            best = Some((area, url));
        }
    }
    Ok(best.map(|(_, url)| url).unwrap_or(""))
}

fn media(attachments: &[Value]) -> Result<Vec<Value>> {
    let mut result = Vec::new();
    for attachment in attachments {
        let kind = strings(&attachment["type"])?;
        if !matches!(kind, "photo" | "doc") {
            continue; // existing legacy projection ignores unsupported media kinds
        }
        let value = &attachment[kind];
        let (reference, id) = attachment_ref(kind, value)?;
        let (out_kind, name, mime, src) = if kind == "photo" {
            (
                "image",
                format!("photo-{id}.jpg"),
                "image/jpeg",
                photo_src(value)?,
            )
        } else {
            let name = strings(&value["title"])?;
            let name = if name.is_empty() {
                format!("file-{id}")
            } else {
                name.to_owned()
            };
            let mime = document_mime(&name)?;
            ("doc", name, mime, strings(&value["url"])?)
        };
        let size = &value["size"];
        if !size.is_null() && size.as_u64().is_none() {
            return Err(bad());
        }
        // This is source metadata only; no URL is used for network access.
        result.push(
            json!({"idx":result.len(),"kind":out_kind,"attachment_id":reference,
            "provider_ref":reference,"filename":name,"content_type":mime,"src":src,"size":size}),
        );
    }
    Ok(result)
}

pub(crate) fn project_row(
    account: &str,
    peer: &str,
    conversation: &str,
    row: &Value,
) -> Result<Value> {
    if !row.is_object() {
        return Err(bad());
    }
    let raw_peer = integer(&row["peer_id"]).or_else(|| row["peer_id"].as_str().map(str::to_owned));
    if raw_peer.as_deref() != Some(peer) {
        return Err(VkReadProjectionError::WrongPeer);
    }
    let peer_id = peer.parse::<i64>().map_err(|_| bad())?;
    let id = positive(&row["id"])?;
    let at = positive(&row["date"])? as f64;
    let attachments = match &row["attachments"] {
        Value::Null => &[][..],
        Value::Array(v) => v.as_slice(),
        _ => return Err(bad()),
    };
    let text = strings(&row["text"])?;
    let text = if !text.is_empty() {
        text
    } else if !attachments.is_empty() {
        "[Вложение VK]"
    } else {
        return Err(bad());
    }
    .chars()
    .take(50_000)
    .collect::<String>();
    let outgoing = row["out"].as_bool() == Some(true) || row["out"].as_f64() == Some(1.0);
    let direction = if outgoing { "outgoing" } else { "incoming" };
    let sender = integer(&row["from_id"]).unwrap_or_else(|| peer.to_owned());
    let edited = row["update_time"].as_f64().unwrap_or(0.0);
    let reaction_id = match &row["reaction_id"] {
        Value::Null | Value::Bool(false) => 0,
        v => v.as_u64().ok_or_else(bad)?,
    };
    let reactions = match &row["reactions"] {
        Value::Null | Value::Bool(false) => &[][..],
        Value::Array(v) => v.as_slice(),
        _ => return Err(bad()),
    };
    Ok(json!({
        "source":{"account_ref":account,"peer_id":peer,"conversation_id":conversation,
            "provider_message_id":id.to_string(),"message_id":format!("{account}|{peer}:{id}"),
            "channel":"vk","direction":direction,
            "conversation_kind":if peer_id>=2_000_000_000 {"group"} else {"direct"},
            "thread_id":"","reply_to_provider_message_id":"",
            "invocation":{"mention":false,"reply":false}},
        "author":{"id":sender,"name":"","username":"","role":if outgoing {"owner"} else {"interlocutor"}},
        "text":text,"at":at,"edited_at":edited,"media":media(attachments)?,
        "reaction_info":{"own_reaction_id":reaction_id,"reactions":reactions},
        "reaction_readback":{"status":"ready"}
    }))
}
