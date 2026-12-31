//! Exact bounded dialog history, text and media metadata projection.
use super::{cursor, peer_id, position, Error, ObservedVkDialogPage, RetainedVkPersonal};
use super::super::configured_inbound_write::page::{vk_native_media_url, MaxIngressAttachment};
use rusqlite::params;
use serde_json::Value;

pub(super) struct DialogScope {
    pub(super) peer: i64,
    pub(super) kind: &'static str,
    pub(super) title: String,
    in_read: Option<u64>,
    pub(super) latest: u64,
    pub(super) prior_raw: Option<String>,
    pub(super) previous: u64,
}
pub(super) struct VkMedia {
    kind: &'static str,
    mime: &'static str,
    filename: String,
    size: Option<i64>,
    source: Option<String>,
    reference: String,
}
impl VkMedia {
    pub(super) fn descriptor(&self) -> MaxIngressAttachment<'_> {
        MaxIngressAttachment {
            kind: self.kind,
            content_type: Some(self.mime),
            filename: Some(&self.filename),
            size: self.size,
            src: self.source.as_deref(),
            attachment_id: Some(&self.reference),
        }
    }
}
/// Finite, common exact Python mimetypes mappings. A document with an
/// unreviewed suffix is not advanced past with an invented MIME.
fn document_mime(name: &str) -> Result<&'static str, Error> {
    let Some((_, suffix)) = name.rsplit_once('.') else {
        return Ok("application/octet-stream");
    };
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
        _ => Err(Error::ObservationFailed),
    }
}
fn media_source(value: Option<&Value>) -> Result<Option<String>, Error> {
    match value {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(v)) if v.is_empty() => Ok(None),
        Some(Value::String(v)) if vk_native_media_url(v) => Ok(Some(v.clone())),
        _ => Err(Error::ObservationFailed),
    }
}
fn project_vk_attachment(attachment: &Value) -> Result<VkMedia, Error> {
    let kind = attachment
        .get("type")
        .and_then(Value::as_str)
        .ok_or(Error::ObservationFailed)?;
    if !matches!(kind, "photo" | "doc") {
        return Err(Error::ObservationFailed);
    }
    let value = attachment
        .get(kind)
        .filter(|v| v.is_object())
        .ok_or(Error::ObservationFailed)?;
    let owner = value
        .get("owner_id")
        .and_then(Value::as_i64)
        .ok_or(Error::ObservationFailed)?;
    let id = value
        .get("id")
        .and_then(Value::as_u64)
        .ok_or(Error::ObservationFailed)?;
    let mut reference = format!("{kind}{owner}_{id}");
    match value.get("access_key") {
        None | Some(Value::Null) => {}
        Some(Value::String(key)) if key.is_empty() => {}
        Some(Value::String(key))
            if key
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-')) =>
        {
            reference.push('_');
            reference.push_str(key);
        }
        _ => return Err(Error::ObservationFailed),
    }
    if reference.len() > 256 {
        return Err(Error::ObservationFailed);
    }
    let size = match value.get("size") {
        None | Some(Value::Null) => None,
        Some(v) => Some(
            v.as_i64()
                .filter(|v| *v >= 0)
                .ok_or(Error::ObservationFailed)?,
        ),
    };
    let (kind, mime, filename, source) = if kind == "photo" {
        let mut best: Option<(u64, &Value)> = None;
        if let Some(sizes) = value.get("sizes").filter(|v| !v.is_null()) {
            for item in sizes.as_array().ok_or(Error::ObservationFailed)? {
                if !item.is_object()
                    || item
                        .get("url")
                        .is_none_or(|v| v.is_null() || v.as_str() == Some(""))
                {
                    continue;
                }
                let dimension = |k| -> Result<u64, Error> {
                    match item.get(k) {
                        None => Ok(0),
                        Some(v) => v.as_u64().ok_or(Error::ObservationFailed),
                    }
                };
                let area = dimension("width")?
                    .checked_mul(dimension("height")?)
                    .ok_or(Error::ObservationFailed)?;
                if best.is_none_or(|(old, _)| area > old) {
                    best = Some((area, item));
                }
            }
        }
        (
            "image",
            "image/jpeg",
            format!("photo-{id}.jpg"),
            media_source(best.and_then(|(_, v)| v.get("url")))?,
        )
    } else {
        let filename = match value.get("title") {
            None | Some(Value::Null) => format!("file-{id}"),
            Some(Value::String(v)) if v.is_empty() => format!("file-{id}"),
            Some(Value::String(v)) => v.clone(),
            _ => return Err(Error::ObservationFailed),
        };
        let mime = document_mime(&filename)?;
        ("doc", mime, filename, media_source(value.get("url"))?)
    };
    if filename.len() > 1024 || filename.chars().any(char::is_control) {
        return Err(Error::ObservationFailed);
    }
    Ok(VkMedia {
        kind,
        mime,
        filename,
        source,
        size,
        reference,
    })
}
pub(super) struct TextRow {
    pub(super) id: u64,
    pub(super) sender: String,
    pub(super) sender_name: String,
    pub(super) body: String,
    pub(super) received_at: f64,
    pub(super) direction: &'static str,
    pub(super) provider_read: Option<bool>,
    pub(super) edited_at: Option<f64>,
    pub(super) attachments: Vec<VkMedia>,
}
fn text_row(desc: &DialogScope, value: &Value) -> Result<TextRow, Error> {
    let id = value
        .get("id")
        .and_then(Value::as_u64)
        .filter(|v| *v > 0)
        .ok_or(Error::ObservationFailed)?;
    if value
        .get("peer_id")
        .is_some_and(|v| v.as_i64() != Some(desc.peer))
    {
        return Err(Error::Scope);
    }
    let attachments = match value.get("attachments") {
        None | Some(Value::Null) => Vec::new(),
        Some(v) => v
            .as_array()
            .ok_or(Error::ObservationFailed)?
            .iter()
            .map(project_vk_attachment)
            .collect::<Result<Vec<_>, _>>()?,
    };
    let text = match value.get("text") {
        None | Some(Value::Null) => "",
        Some(v) => v.as_str().ok_or(Error::ObservationFailed)?,
    };
    let body = if !text.is_empty() {
        text
    } else if !attachments.is_empty() {
        "[Вложение VK]"
    } else {
        return Err(Error::ObservationFailed);
    }
    .chars()
    .take(50_000)
    .collect();
    let received = value
        .get("date")
        .and_then(Value::as_u64)
        .filter(|v| (1..=9_007_199_254_740_991).contains(v))
        .ok_or(Error::ObservationFailed)?;
    let outgoing = match value.get("out") {
        None | Some(Value::Null) | Some(Value::Bool(false)) => false,
        Some(Value::Bool(true)) => true,
        Some(v) if v.as_u64() == Some(0) => false,
        Some(v) if v.as_u64() == Some(1) => true,
        _ => return Err(Error::ObservationFailed),
    };
    let from = value.get("from_id").and_then(Value::as_i64);
    if value
        .get("from_id")
        .is_some_and(|v| !v.is_null() && from.is_none())
        || from == Some(0)
    {
        return Err(Error::ObservationFailed);
    }
    let sender = from.unwrap_or(desc.peer).to_string();
    let sender_name = if from == Some(desc.peer) {
        desc.title.clone()
    } else {
        String::new()
    };
    let edited_at = match value.get("update_time") {
        None | Some(Value::Null) => None,
        Some(v) => {
            let n = v
                .as_f64()
                .filter(|v| v.is_finite() && *v >= 0.)
                .ok_or(Error::ObservationFailed)?;
            (n != 0.).then_some(n)
        }
    };
    Ok(TextRow {
        id,
        sender,
        sender_name,
        body,
        received_at: received as f64,
        direction: if outgoing { "outgoing" } else { "incoming" },
        provider_read: if outgoing {
            None
        } else {
            desc.in_read.map(|r| id <= r)
        },
        edited_at,
        attachments,
    })
}
/// Exact legacy history cap/catch-up; prove ordered unique raw IDs, only
/// project eligible newer rows and refuse unsupported items before cursor.
fn assemble_history(
    desc: &DialogScope,
    mut read: impl FnMut(u64) -> Result<Vec<Value>, Error>,
) -> Result<(Vec<TextRow>, u64), Error> {
    let mut previous_id = None;
    let mut selected = Vec::new();
    let mut newest = None;
    for page_number in 0..5u64 {
        let page = read(page_number * 40)?;
        if page.len() > 40 {
            return Err(Error::ObservationFailed);
        }
        let mut reached = false;
        for value in &page {
            let id = value
                .get("id")
                .and_then(Value::as_u64)
                .filter(|v| *v > 0)
                .ok_or(Error::ObservationFailed)?;
            if previous_id.is_some_and(|v| v <= id) {
                return Err(Error::ObservationFailed);
            }
            previous_id = Some(id);
            if newest.is_none() {
                newest = Some(id);
            }
            if id <= desc.previous {
                reached = true;
                continue;
            }
            selected.push(text_row(desc, value)?);
        }
        if desc.previous == 0 || reached || page.len() < 40 {
            let candidate = newest
                .filter(|v| *v >= desc.latest && *v > desc.previous)
                .ok_or(Error::ObservationFailed)?;
            if selected.is_empty() {
                return Err(Error::ObservationFailed);
            }
            selected.reverse();
            return Ok((selected, candidate));
        }
    }
    // A full fifth page without the prior cursor is still an unproved gap.
    Err(Error::ObservationFailed)
}
impl RetainedVkPersonal<'_, '_, '_> {
    pub(super) fn dialog_scope(
        &self,
        page: &ObservedVkDialogPage,
        index: usize,
    ) -> Result<DialogScope, Error> {
        self.verify_page(page)?;
        let item = page.items.get(index).ok_or(Error::Scope)?;
        let peer = peer_id(item)?;
        let conversation = item
            .get("conversation")
            .and_then(Value::as_object)
            .ok_or(Error::ObservationFailed)?;
        let peer_type = conversation
            .get("peer")
            .and_then(|v| v.get("type"))
            .and_then(Value::as_str)
            .unwrap_or("");
        let kind = match peer_type {
            "chat" => "group",
            "user" | "group" => "direct",
            _ => {
                if peer >= 2_000_000_000 {
                    "group"
                } else {
                    "direct"
                }
            }
        };
        let latest = item
            .get("last_message")
            .and_then(|v| v.get("id"))
            .and_then(Value::as_u64)
            .filter(|v| *v > 0)
            .or_else(|| {
                conversation
                    .get("last_message_id")
                    .and_then(Value::as_u64)
                    .filter(|v| *v > 0)
            })
            .ok_or(Error::ObservationFailed)?;
        let in_read = match conversation.get("in_read") {
            None | Some(Value::Null) => None,
            Some(v) => Some(v.as_u64().ok_or(Error::ObservationFailed)?),
        };
        let chat_title = conversation
            .get("chat_settings")
            .and_then(|v| v.get("title"))
            .and_then(Value::as_str)
            .filter(|v| !v.is_empty());
        let title = if let Some(title) = chat_title {
            title.to_owned()
        } else {
            let mut matching = page
                .profiles
                .iter()
                .filter(|p| p.get("id").and_then(Value::as_i64) == Some(peer));
            let name = matching.next().map(|p| {
                format!(
                    "{} {}",
                    p.get("first_name").and_then(Value::as_str).unwrap_or(""),
                    p.get("last_name").and_then(Value::as_str).unwrap_or("")
                )
                .trim()
                .chars()
                .take(120)
                .collect::<String>()
            });
            if matching.next().is_some() {
                return Err(Error::ObservationFailed);
            }
            name.unwrap_or_else(|| format!("VK {peer}"))
        };
        let prior_raw = cursor(&self.store.connection, &self.row.user, &self.peer_key(peer))?;
        let previous = position(prior_raw.as_deref())?;
        let scope = DialogScope {
            peer,
            kind,
            title,
            in_read,
            latest,
            prior_raw,
            previous,
        };
        self.verify_dialog_scope(
            &self.store.connection,
            &scope,
            scope.prior_raw.as_deref(),
            false,
        )?;
        Ok(scope)
    }
    /// Existing mismatched kinds require the separate legacy whole-chat
    /// workspace invalidation effect; never rotate past an unported update.
    pub(super) fn verify_dialog_scope(
        &self,
        db: &rusqlite::Connection,
        desc: &DialogScope,
        expected: Option<&str>,
        require_room: bool,
    ) -> Result<(), Error> {
        if cursor(db, &self.row.user, &self.peer_key(desc.peer))?.as_deref() != expected {
            return Err(Error::Changed);
        }
        let key = format!("vk:{}:{}", self.row.account, desc.peer);
        let mut statement=db.prepare("SELECT source,account_ref,peer_id,conversation_kind,conversation_key FROM main.conversations WHERE user_id=?1 COLLATE BINARY AND ((source='vk' COLLATE BINARY AND account_ref=?2 COLLATE BINARY AND peer_id=?3 COLLATE BINARY) OR conversation_key=?4 COLLATE BINARY) LIMIT 2").map_err(|_|Error::SourceUnavailable)?;
        let mut rows = statement
            .query(params![
                self.row.user,
                self.row.account,
                desc.peer.to_string(),
                key
            ])
            .map_err(|_| Error::SourceUnavailable)?;
        if let Some(row) = rows.next().map_err(|_| Error::SourceUnavailable)? {
            let (source, account, peer, kind, actual_key): (
                String,
                String,
                String,
                String,
                String,
            ) = (
                row.get(0).map_err(|_| Error::Scope)?,
                row.get(1).map_err(|_| Error::Scope)?,
                row.get(2).map_err(|_| Error::Scope)?,
                row.get(3).map_err(|_| Error::Scope)?,
                row.get(4).map_err(|_| Error::Scope)?,
            );
            if rows.next().map_err(|_| Error::Scope)?.is_some()
                || source != "vk"
                || account != self.row.account
                || peer != desc.peer.to_string()
                || kind != desc.kind
                || actual_key != key
            {
                return Err(Error::Scope);
            }
        } else if require_room {
            return Err(Error::Changed);
        }
        Ok(())
    }
    pub(super) fn observe_history(
        &mut self,
        page: &ObservedVkDialogPage,
        index: usize,
        desc: &DialogScope,
    ) -> Result<(Vec<TextRow>, u64), Error> {
        assemble_history(desc, |offset| {
            self.verify_dialog_scope(
                &self.store.connection,
                desc,
                desc.prior_raw.as_deref(),
                false,
            )?;
            let result = self.read_dialog_history(page, index, offset)?;
            self.verify_dialog_scope(
                &self.store.connection,
                desc,
                desc.prior_raw.as_deref(),
                false,
            )?;
            Ok(result)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn actual_bounded_vk_history_text_cursor_and_gap_refusal() {
        let desc = DialogScope {
            peer: 111,
            kind: "direct",
            title: "Fictional Peer".into(),
            in_read: Some(11),
            latest: 12,
            prior_raw: Some("10".into()),
            previous: 10,
        };
        let row = |id: i64| json!({"id":id,"date":1000+id,"peer_id":111,"from_id":111,"out":0,"text":"  fictional  "});
        let (rows, candidate) = assemble_history(&desc, |offset| {
            assert_eq!(offset, 0);
            Ok(vec![row(12), row(11), row(10)])
        })
        .unwrap();
        assert_eq!(candidate, 12);
        assert_eq!(rows.iter().map(|r| r.id).collect::<Vec<_>>(), [11, 12]);
        assert_eq!(rows[0].body, "  fictional  ");
        assert_eq!(rows[0].provider_read, Some(true));
        let mut bad = row(12);
        bad["attachments"] = json!([{"type":"photo"}]);
        assert!(assemble_history(&desc, |_| Ok(vec![bad.clone(), row(10)])).is_err());
        let gap = DialogScope {
            latest: 500,
            ..desc
        };
        assert!(assemble_history(&gap, |offset| Ok((461 - offset as i64
            ..=500 - offset as i64)
            .rev()
            .map(row)
            .collect()))
        .is_err());
    }

    #[test]
    fn actual_vk_photo_doc_metadata_and_unsupported_refusal() {
        let photo = json!({"type":"photo","photo":{"owner_id":-7,"id":2,"access_key":"synthetic_key","sizes":[{"width":10,"height":10,"url":"https://fixture.userapi.com/small.jpg"},{"width":20,"height":20,"url":"https://fixture.userapi.com/large.jpg"}]}});
        let projected = project_vk_attachment(&photo).unwrap();
        assert_eq!(projected.reference, "photo-7_2_synthetic_key");
        assert_eq!(projected.filename, "photo-2.jpg");
        assert_eq!(
            projected.source.as_deref(),
            Some("https://fixture.userapi.com/large.jpg")
        );
        let doc = json!({"type":"doc","doc":{"owner_id":111,"id":3,"title":"fixture.pdf","url":"https://fixture.vk.com/file.pdf","size":123}});
        let projected = project_vk_attachment(&doc).unwrap();
        assert_eq!(projected.reference, "doc111_3");
        assert_eq!(projected.mime, "application/pdf");
        assert_eq!(projected.size, Some(123));
        let mut foreign = doc.clone();
        foreign["doc"]["url"] = json!("https://fixture.vk.com@foreign.invalid/file.pdf");
        assert!(project_vk_attachment(&foreign).is_err());
        assert!(project_vk_attachment(&json!({"type":"video"})).is_err());
        let desc = DialogScope {
            peer: 111,
            kind: "direct",
            title: String::new(),
            in_read: None,
            latest: 21,
            prior_raw: None,
            previous: 0,
        };
        let row = text_row(
            &desc,
            &json!({"id":21,"date":1001,"from_id":111,"text":"","attachments":[photo,doc]}),
        )
        .unwrap();
        assert_eq!(row.body, "[Вложение VK]");
        assert_eq!(row.attachments.len(), 2);
    }
}
