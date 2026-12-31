//! Actual ordinary selected MAX/VK attachment metadata only. The caller retains
//! the complete ordered canonical provider attachment set, never raw tokens
//! or binary bytes. Exact owner/message/peer scope and full row readback.
use super::{message, CompleteTextIngressRow, InboundWriteError, SelectedIngressAccount};
use crate::attachment_upsert_source::{
    prepare_attachment_for_owner, AttachmentDefaultLexemes, AttachmentScope, UPSERT_ATTACHMENT,
};
use rusqlite::{params, Connection};

/// Fields produced by selected MAX/VK descriptor projections. Ordinal derives
/// from the exact selected message; VK reference is the native attachment id.
pub(in crate::configured_owner_principal) struct MaxIngressAttachment<'a> {
    pub(in crate::configured_owner_principal) kind: &'a str,
    pub(in crate::configured_owner_principal) content_type: Option<&'a str>,
    pub(in crate::configured_owner_principal) filename: Option<&'a str>,
    pub(in crate::configured_owner_principal) size: Option<i64>,
    pub(in crate::configured_owner_principal) src: Option<&'a str>,
    pub(in crate::configured_owner_principal) attachment_id: Option<&'a str>,
}
#[derive(Clone, PartialEq)]
pub(super) struct AttachmentState {
    idx: i64,
    kind: String,
    content_type: String,
    filename: String,
    size: Option<i64>,
    src: Option<String>,
    attachment_id: Option<String>,
    provider_ref: Option<String>,
    transcript: Option<String>,
    transcription_status: Option<String>,
    transcription_model: Option<String>,
    provider_media_id: Option<String>,
}
impl AttachmentState {
    fn enriched(&self) -> bool {
        self.transcript.as_ref().is_some_and(|v| !v.is_empty())
            || self.transcription_status.is_some()
            || self.transcription_model.is_some()
            || self.provider_media_id.is_some()
    }
}
fn read_attachments(
    db: &Connection,
    owner: &str,
    source: &str,
    id: &str,
) -> Result<Vec<AttachmentState>, InboundWriteError> {
    let mut statement=db.prepare("SELECT idx,kind,content_type,filename,size,src,attachment_id,provider_ref,transcript,transcription_status,transcription_model,provider_media_id FROM main.message_attachments WHERE user_id=?1 COLLATE BINARY AND source=?2 COLLATE BINARY AND message_id=?3 COLLATE BINARY ORDER BY idx")?;
    let rows = statement.query_map(params![owner, source, id], |r| {
        Ok(AttachmentState {
            idx: r.get(0)?,
            kind: r.get(1)?,
            content_type: r.get(2)?,
            filename: r.get(3)?,
            size: r.get(4)?,
            src: r.get(5)?,
            attachment_id: r.get(6)?,
            provider_ref: r.get(7)?,
            transcript: r.get(8)?,
            transcription_status: r.get(9)?,
            transcription_model: r.get(10)?,
            provider_media_id: r.get(11)?,
        })
    })?;
    let result = rows.collect::<Result<Vec<_>, _>>()?;
    if result.iter().any(|a| a.idx < 0) || result.windows(2).any(|p| p[0].idx >= p[1].idx) {
        return Err(InboundWriteError::Conflict);
    }
    Ok(result)
}
fn public_sticker_src(value: &str) -> bool {
    let Some(suffix) = value.strip_prefix("https://i.oneme.ru/getSmile") else {
        return false;
    };
    if suffix.is_empty() {
        return true;
    }
    let Some(query) = suffix.strip_prefix('?') else {
        return false;
    };
    let mut keys = std::collections::BTreeSet::new();
    !query.is_empty()
        && query.split('&').all(|field| {
            let Some((key, value)) = field.split_once('=') else {
                return false;
            };
            matches!(key, "smileId" | "smileType")
                && keys.insert(key)
                && !value.is_empty()
                && value
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b'~'))
        })
}
/// Native VK attachment identifiers are not arbitrary media locators.
fn vk_attachment_reference(kind: &str, value: &str) -> bool {
    let prefix = match kind {
        "image" => "photo",
        "doc" => "doc",
        _ => return false,
    };
    let Some(rest) = value.strip_prefix(prefix) else {
        return false;
    };
    let mut parts = rest.splitn(3, '_');
    let Some(owner) = parts.next() else {
        return false;
    };
    let Some(id) = parts.next() else { return false };
    owner.parse::<i64>().is_ok_and(|v| v.to_string() == owner)
        && id.parse::<u64>().is_ok_and(|v| v.to_string() == id)
        && parts.next().map_or(true, |v| {
            !v.is_empty()
                && v.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        })
        && value.len() <= 256
}
/// Only the exact legacy unauthenticated native file CDN authority; no URL
/// is followed by the ingress writer. Reject ambiguous URL syntax.
pub(in crate::configured_owner_principal) fn vk_native_media_url(value: &str) -> bool {
    if value.len() > 4096
        || value
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || c == '\\')
    {
        return false;
    }
    let Some(rest) = value.strip_prefix("https://") else {
        return false;
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = authority.strip_suffix(":443").unwrap_or(authority);
    if host.is_empty()
        || host.split('.').any(|label| {
            label.is_empty()
                || !label
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
    {
        return false;
    }
    let host = host.to_ascii_lowercase();
    [
        "vk.com",
        "vk.ru",
        "userapi.com",
        "vkuser.net",
        "vkuserphoto.ru",
        "vkuseraudio.net",
    ]
    .iter()
    .any(|domain| {
        host == *domain
            || host
                .strip_suffix(*domain)
                .is_some_and(|head| head.ends_with('.'))
    })
}
pub(super) struct AttachmentPlan {
    prior: Vec<AttachmentState>,
    expected: Vec<AttachmentState>,
}
pub(super) fn prepare_attachment_page(
    db: &Connection,
    owner: &str,
    account: SelectedIngressAccount<'_>,
    cid: &str,
    row: &CompleteTextIngressRow<'_>,
) -> Result<AttachmentPlan, InboundWriteError> {
    use InboundWriteError::{Conflict, Scope, Unsupported};
    let msg = &row.message;
    let source = account.source();
    let prior = read_attachments(db, owner, source, msg.message_id)?;
    let parent = message(db, owner, source, msg.message_id)?;
    if parent.as_ref().is_some_and(|p| p.conversation != cid)
        || parent.is_none() && !prior.is_empty()
    {
        return Err(Conflict);
    }
    if matches!(
        account,
        SelectedIngressAccount::Gmail { .. }
            | SelectedIngressAccount::Matrix { .. }
            | SelectedIngressAccount::Sms
            | SelectedIngressAccount::Yandex{..}
    ) {
        if msg.attachments_present || !row.attachments.is_empty() {
            return Err(Unsupported);
        }
        return Ok(AttachmentPlan {
            expected: prior.clone(),
            prior,
        });
    }
    if msg.attachments_present == row.attachments.is_empty()
        || !account.valid_key(msg.peer_id, msg.message_id)
    {
        return Err(Scope);
    }
    let vk = matches!(account, SelectedIngressAccount::Vk { .. });
    let prefix = format!("{}|{}:", account.account_ref(), msg.peer_id);
    let native_id = msg.message_id.strip_prefix(&prefix).ok_or(Scope)?;
    // Both lexemes already have exact canonical numeric MAX scope; Python
    // str(provider_ref) then renders this fixed two-key mapping in this order.
    let provider_ref = format!(
        "{{'chat_id': '{}', 'message_id': '{}'}}",
        msg.peer_id, native_id
    );
    let mut expected = Vec::new();
    for (ordinal, att) in row.attachments.iter().enumerate() {
        let idx = i64::try_from(ordinal).map_err(|_| Scope)?;
        if att.kind.is_empty()
            || att.kind.len() > 64
            || att.kind != att.kind.to_lowercase()
            || att.kind.chars().any(char::is_control)
            || att
                .attachment_id
                .is_some_and(|v| v.is_empty() || v.len() > 256 || v.chars().any(char::is_control))
            || if vk {
                !att.attachment_id
                    .is_some_and(|v| vk_attachment_reference(att.kind, v))
                    || att.src.is_some_and(|v| !vk_native_media_url(v))
            } else {
                att.src
                    .is_some_and(|v| att.kind != "sticker" || !public_sticker_src(v))
            }
        {
            return Err(Unsupported);
        }
        let prepared = prepare_attachment_for_owner(
            owner,
            AttachmentScope {
                owner,
                source,
                message_id: msg.message_id,
                conversation_id: cid,
                idx,
            },
            AttachmentDefaultLexemes {
                kind: Some(att.kind),
                content_type: att.content_type,
                filename: att.filename,
                size: att.size,
            },
        )
        .map_err(|_| Scope)?;
        expected.push(AttachmentState {
            idx,
            kind: prepared.kind.to_owned(),
            content_type: prepared.content_type.to_owned(),
            filename: prepared.filename,
            size: prepared.size,
            src: att.src.map(str::to_owned),
            attachment_id: att.attachment_id.map(str::to_owned),
            provider_ref: if vk {
                att.attachment_id.map(str::to_owned)
            } else {
                Some(provider_ref.clone())
            },
            transcript: None,
            transcription_status: None,
            transcription_model: None,
            provider_media_id: None,
        });
    }
    if vk {
        // Unlike MAX, legacy VK upserts only supplied ordinals; stale media
        // remain as historical metadata.
        let untouched = prior
            .iter()
            .filter(|old| !expected.iter().any(|next| next.idx == old.idx))
            .cloned()
            .collect::<Vec<_>>();
        expected.extend(untouched);
        expected.sort_by_key(|row| row.idx);
    }
    // Ordinary MAX metadata does not carry the separate enriched transcript
    // contract. Refuse replacing/removing any such row rather than erase
    // prior data or manufacture transcript/clock evidence and advance cursor.
    for old in &prior {
        if old.enriched() && expected.iter().find(|r| r.idx == old.idx) != Some(old) {
            return Err(Unsupported);
        }
    }
    Ok(AttachmentPlan { prior, expected })
}
fn invalidate_summary(
    db: &Connection,
    owner: &str,
    source: &str,
    id: &str,
) -> Result<(), InboundWriteError> {
    db.execute("DELETE FROM conversation_summaries WHERE user_id=?1 AND EXISTS (SELECT 1 FROM messages m WHERE m.user_id=?1 AND m.source=?2 AND m.message_id=?3 AND m.conversation_id=conversation_summaries.conversation_id AND m.rowid<=conversation_summaries.through_message_rowid)",params![owner,source,id])?;
    let stale:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM conversation_summaries WHERE user_id=?1 AND EXISTS (SELECT 1 FROM messages m WHERE m.user_id=?1 AND m.source=?2 AND m.message_id=?3 AND m.conversation_id=conversation_summaries.conversation_id AND m.rowid<=conversation_summaries.through_message_rowid))",params![owner,source,id],|r|r.get(0))?;
    if stale {
        return Err(InboundWriteError::Readback);
    }
    Ok(())
}
pub(super) fn apply_attachment_page(
    db: &Connection,
    owner: &str,
    account: SelectedIngressAccount<'_>,
    cid: &str,
    id: &str,
    plan: AttachmentPlan,
) -> Result<Vec<AttachmentState>, InboundWriteError> {
    use InboundWriteError::{Conflict, Readback};
    let source = account.source();
    let parent = message(db, owner, source, id)?.ok_or(Conflict)?;
    if parent.conversation != cid || read_attachments(db, owner, source, id)? != plan.prior {
        return Err(Conflict);
    }
    if matches!(
        account,
        SelectedIngressAccount::Max { .. } | SelectedIngressAccount::Vk { .. }
    ) {
        for next in &plan.expected {
            if plan.prior.iter().find(|v| v.idx == next.idx) == Some(next) {
                continue;
            }
            invalidate_summary(db, owner, source, id)?;
            if db.execute(
                UPSERT_ATTACHMENT,
                params![
                    owner,
                    source,
                    id,
                    next.idx,
                    next.kind,
                    next.content_type,
                    next.filename,
                    next.size,
                    next.src,
                    next.attachment_id,
                    next.provider_ref,
                    next.transcript,
                    next.transcription_status,
                    next.transcription_model,
                    next.provider_media_id
                ],
            )? != 1
            {
                return Err(Conflict);
            }
        }
        // Legacy MAX removes only stale ordinals of this exact message, never
        // another owner/provider. Unchanged rows avoid REPLACE side effects.
        for old in &plan.prior {
            if !plan.expected.iter().any(|next| next.idx == old.idx) {
                if db.execute(
                    include_str!("inbound_attachment_stale_delete.sql"),
                    params![owner, id, old.idx],
                )? != 1
                {
                    return Err(Conflict);
                }
            }
        }
    }
    if read_attachments(db, owner, source, id)? != plan.expected {
        return Err(Readback);
    }
    Ok(plan.expected)
}
pub(super) fn verify_attachment_page(
    db: &Connection,
    owner: &str,
    source: &str,
    id: &str,
    expected: &[AttachmentState],
) -> Result<(), InboundWriteError> {
    if read_attachments(db, owner, source, id)?.as_slice() != expected {
        return Err(InboundWriteError::Readback);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_public_sticker_query_unreserved_only() {
        assert!(public_sticker_src(
            "https://i.oneme.ru/getSmile?smileId=a~b&smileType=x"
        ));
        assert!(!public_sticker_src(
            "https://i.oneme.ru/getSmile?smileId=a/b"
        ));
        assert!(!public_sticker_src(
            "https://i.oneme.ru/getSmile?token=hidden"
        ));
        assert!(!public_sticker_src(
            "https://i.oneme.ru/getSmile?smileId=a&smileId=b"
        ));
    }
}
