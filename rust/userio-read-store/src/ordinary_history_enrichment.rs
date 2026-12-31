//! Private stored ordinary-history response slice, no complete GET response.
//! Same immutable admitted owner, raw alias and SQLite snapshot for every
//! selected message/header. No expiry, draft response, provider edit, audio,
//! attachment download, read acknowledgement, or new authority.
use super::{OrdinaryStoredHistory, OrdinaryStoredMessage};
use crate::{workspace_chat_policy::ReadCapabilityFact, AdmittedOwner, ReadStore};
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};

#[derive(Debug)]
enum OrdinaryEnrichmentError {
    ReadCapabilityDisabled,
    ReadCapabilityUnverified,
    InvalidStoredFacts,
    Storage(rusqlite::Error),
}

impl From<rusqlite::Error> for OrdinaryEnrichmentError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error)
    }
}

/// Existing exact owner, read capability and raw conversation selection.
/// Only this module's fictional fixtures can construct it for now.
struct AdmittedOrdinaryHistory<'a, 'r> {
    owner: &'a AdmittedOwner<'a>,
    read: ReadCapabilityFact,
    raw_conversation_id: &'r str,
}

#[derive(Debug, PartialEq)]
enum EnrichedStoredHistory {
    Missing,
    UnsupportedPhone,
    Stored {
        /// Legacy static conversation fields and Telegram stored history
        /// status only. Deliberately excludes drafts and HTTP-only effects.
        header: Value,
        messages: Vec<Value>,
    },
}

struct Header {
    id: String,
    route_id: String,
    response_mode: String,
    identity_id: Option<String>,
    source: String,
    sender: String,
    account_ref: String,
    peer_id: String,
    kind: String,
}

fn python_trim(value: &str) -> &str {
    value.trim_matches(|c: char| c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c))
}

fn read_header(
    db: &Connection,
    owner: &AdmittedOwner<'_>,
    id: &str,
) -> Result<Header, OrdinaryEnrichmentError> {
    db.query_row(
        "SELECT id,route_id,response_mode,identity_id,source,sender,
                COALESCE(account_ref,''),COALESCE(peer_id,''),COALESCE(NULLIF(conversation_kind,''),'unknown')
         FROM conversations WHERE user_id=?1 AND id=?2",
        params![owner.user_id(), id],
        |r| Ok(Header {
            id: r.get(0)?, route_id: r.get(1)?, response_mode: r.get(2)?,
            identity_id: r.get(3)?, source: r.get(4)?, sender: r.get(5)?,
            account_ref: r.get(6)?, peer_id: r.get(7)?, kind: r.get(8)?,
        }),
    ).optional()?.ok_or(OrdinaryEnrichmentError::InvalidStoredFacts)
}

fn display_name(
    db: &Connection,
    owner: &AdmittedOwner<'_>,
    header: &Header,
) -> Result<String, OrdinaryEnrichmentError> {
    let chat_key = if matches!(header.source.as_str(), "max" | "phone" | "vk" | "yandex")
        && !header.account_ref.is_empty()
        && !header.peer_id.is_empty()
    {
        format!("chat:{}:{}", header.account_ref, header.peer_id)
    } else {
        header.sender.clone()
    };
    let name: Option<(String, i64)> = db.query_row(
        "SELECT name,is_explicit FROM contact_names WHERE user_id=?1 AND source=?2 AND sender=?3",
        params![owner.user_id(), &header.source, chat_key],
        |r| Ok((r.get(0)?, r.get(1)?)),
    ).optional()?;
    if let Some((explicit, explicit_flag)) = &name {
        if *explicit_flag != 0 && !explicit.is_empty() {
            return Ok(explicit.clone());
        }
    }
    if header.source == "telegram" {
        type Profile = (
            Option<String>,
            Option<String>,
            Option<String>,
            Option<String>,
        );
        let profile: Option<Profile> = db.query_row(
            "SELECT username,first_name,last_name,phone FROM search_profiles WHERE user_id=?1 AND conversation_id=?2",
            params![owner.user_id(), &header.id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        ).optional()?;
        if let Some((username, first, last, phone)) = profile {
            let names = [
                first.as_deref().unwrap_or(""),
                last.as_deref().unwrap_or(""),
            ];
            let profile_name = names
                .iter()
                .map(|name| python_trim(name))
                .filter(|name| !name.is_empty())
                .collect::<Vec<_>>()
                .join(" ");
            if !profile_name.is_empty() {
                return Ok(profile_name);
            }
            let username = python_trim(username.as_deref().unwrap_or(""));
            if !username.is_empty() {
                return Ok(format!("@{}", username.trim_start_matches('@')));
            }
            let phone = python_trim(phone.as_deref().unwrap_or(""));
            if !phone.is_empty() {
                return Ok(phone.to_owned());
            }
        }
    }
    Ok(name.map(|(stored, _)| stored).unwrap_or_default())
}

fn project_header(
    db: &Connection,
    owner: &AdmittedOwner<'_>,
    header: &Header,
) -> Result<Value, OrdinaryEnrichmentError> {
    let display = display_name(db, owner, header)?;
    let mut value = json!({
        "id": header.id, "route_id": header.route_id, "response_mode": header.response_mode,
        "identity_id": header.identity_id, "source": header.source, "sender": header.sender,
        "account_ref": header.account_ref, "peer_id": header.peer_id,
        "conversation_kind": header.kind, "display_name": display,
    });
    if header.source == "telegram" {
        let history: Option<(i64, i64, i64)> =
            if header.account_ref.is_empty() || header.peer_id.is_empty() {
                None
            } else {
                db.query_row(
                    "SELECT oldest_id,complete,fetched_count FROM telegram_history_state
                 WHERE user_id=?1 AND account_ref=?2 AND peer_id=?3",
                    params![owner.user_id(), &header.account_ref, &header.peer_id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()?
            };
        value["history"] = match history {
            Some((oldest, complete, fetched)) => json!({
                "status": if complete != 0 { "complete" } else { "partial" },
                "oldest_id": oldest, "fetched_count": fetched,
            }),
            None => json!({"status":"unverified"}),
        };
    }
    Ok(value)
}

fn stored_attachments(
    db: &Connection,
    owner: &AdmittedOwner<'_>,
    message: &OrdinaryStoredMessage,
) -> Result<Vec<Value>, OrdinaryEnrichmentError> {
    let mut stmt = db.prepare(
        "SELECT idx,kind,content_type,filename,size,src,attachment_id,provider_ref,
                transcript,transcription_status,transcription_model,provider_media_id
         FROM message_attachments WHERE user_id=?1 AND source=?2 AND message_id=?3 ORDER BY idx",
    )?;
    let rows = stmt.query_map(params![owner.user_id(), &message.source, &message.message_id], |r| {
        let mut metadata = json!({
            "idx": r.get::<_, i64>(0)?, "kind": r.get::<_, String>(1)?,
            "content_type": r.get::<_, String>(2)?, "filename": r.get::<_, String>(3)?,
            "size": r.get::<_, Option<i64>>(4)?, "src": r.get::<_, Option<String>>(5)?,
            "attachment_id": r.get::<_, Option<String>>(6)?, "provider_ref": r.get::<_, Option<String>>(7)?,
            "transcript": r.get::<_, Option<String>>(8)?, "transcription_status": r.get::<_, Option<String>>(9)?,
            "transcription_model": r.get::<_, Option<String>>(10)?,
        });
        if let Some(provider_id) = r.get::<_, Option<String>>(11)? {
            metadata["provider_media_id"] = json!(provider_id);
        }
        Ok(metadata)
    })?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

fn matched_sms_receipt(
    db: &Connection,
    owner: &AdmittedOwner<'_>,
    header: &Header,
    message: &OrdinaryStoredMessage,
) -> Result<Option<String>, OrdinaryEnrichmentError> {
    // All non-SMS receipts are omitted without even selecting their values.
    if message.source != "sms" {
        return Ok(None);
    }
    let raw: Option<Option<String>> = db
        .query_row(
            "SELECT outbox_receipt FROM messages WHERE user_id=?1 AND conversation_id=?2
         AND source=?3 AND message_id=?4 AND deleted_at IS NULL",
            params![
                owner.user_id(),
                &header.id,
                &message.source,
                &message.message_id
            ],
            |r| r.get(0),
        )
        .optional()?;
    let Some(receipt) = raw
        .ok_or(OrdinaryEnrichmentError::InvalidStoredFacts)?
        .filter(|value| !value.is_empty())
    else {
        return Ok(None);
    };
    // Existing match_sms_receipt: only the exact approved draft and
    // same-owner conversation/account/sender/body can expose the receipt.
    // No outgoing operation, status change, retry, or raw receipt fallback.
    Ok(db
        .query_row(
            "SELECT d.outbox_receipt FROM drafts d JOIN conversations c
         ON c.user_id=d.user_id AND c.id=d.conversation_id
         WHERE d.user_id=?1 AND d.status='approved' AND d.outbox_receipt=?2 AND d.body=?3
          AND c.source='sms' AND c.account_ref=?4 AND c.sender=?5",
            params![
                owner.user_id(),
                receipt,
                &message.body,
                &header.account_ref,
                &message.sender
            ],
            |r| r.get(0),
        )
        .optional()?)
}

fn project_message(
    db: &Connection,
    owner: &AdmittedOwner<'_>,
    header: &Header,
    message: OrdinaryStoredMessage,
) -> Result<Value, OrdinaryEnrichmentError> {
    if !message.received_at.is_finite()
        || message.seen_at.is_some_and(|v| !v.is_finite())
        || message.edited_at.is_some_and(|v| !v.is_finite())
    {
        return Err(OrdinaryEnrichmentError::InvalidStoredFacts);
    }
    let mut value = json!({
        "source": message.source, "message_id": message.message_id,
        "sender": message.sender, "body": message.body, "direction": message.direction,
        "received_at": message.received_at, "seen_at": message.seen_at,
        "edited_at": message.edited_at, "provider_read": message.provider_read,
    });
    if matches!(header.source.as_str(), "max" | "yandex")
        && matches!(header.kind.as_str(), "group" | "channel")
    {
        let author: Option<String> = db
            .query_row(
                "SELECT name FROM contact_names WHERE user_id=?1 AND source=?2 AND sender=?3",
                params![owner.user_id(), &header.source, &message.sender],
                |r| r.get(0),
            )
            .optional()?;
        value["sender_name"] = json!(author.unwrap_or_default());
    }
    if let Some(receipt) = matched_sms_receipt(db, owner, header, &message)? {
        value["outbox_receipt"] = json!(receipt);
    }
    let attachments = stored_attachments(db, owner, &message)?;
    if !attachments.is_empty() {
        value["attachments"] = json!(attachments);
    }
    Ok(value)
}

impl ReadStore {
    /// Not the HTTP GET. The legacy GET first expires owner-wide drafts and
    /// further enriches draft records, Telegram edit and call audio facts.
    /// This method only completes the stored header/message fields; it
    /// cannot claim those additional effects occurred or return fake drafts.
    fn ordinary_enriched_history(
        &self,
        admitted: &AdmittedOrdinaryHistory<'_, '_>,
    ) -> Result<EnrichedStoredHistory, OrdinaryEnrichmentError> {
        require_read(admitted)?;
        let snapshot = self.connection.unchecked_transaction()?;
        let result = enriched_history_in_snapshot(&snapshot, admitted)?;
        snapshot.commit()?;
        Ok(result)
    }
}

fn require_read(admitted: &AdmittedOrdinaryHistory<'_, '_>) -> Result<(), OrdinaryEnrichmentError> {
    match admitted.read {
        ReadCapabilityFact::Enabled => {}
        ReadCapabilityFact::Disabled => {
            return Err(OrdinaryEnrichmentError::ReadCapabilityDisabled)
        }
        ReadCapabilityFact::Unverified => {
            return Err(OrdinaryEnrichmentError::ReadCapabilityUnverified)
        }
    }
    Ok(())
}

fn enriched_history_in_snapshot(
    connection: &Connection,
    admitted: &AdmittedOrdinaryHistory<'_, '_>,
) -> Result<EnrichedStoredHistory, OrdinaryEnrichmentError> {
    enriched_detail_in_snapshot(connection, admitted, false)
}
fn enriched_mcp_history_in_snapshot(
    connection: &Connection,
    admitted: &AdmittedOrdinaryHistory<'_, '_>,
) -> Result<EnrichedStoredHistory, OrdinaryEnrichmentError> {
    enriched_detail_in_snapshot(connection, admitted, true)
}
fn enriched_detail_in_snapshot(
    connection: &Connection,
    admitted: &AdmittedOrdinaryHistory<'_, '_>,
    include_phone: bool,
) -> Result<EnrichedStoredHistory, OrdinaryEnrichmentError> {
    let result = match super::stored_history_in_snapshot(
        connection,
        admitted.owner,
        admitted.raw_conversation_id,
        include_phone,
    )? {
        OrdinaryStoredHistory::Missing => EnrichedStoredHistory::Missing,
        OrdinaryStoredHistory::UnsupportedPhone => EnrichedStoredHistory::UnsupportedPhone,
        OrdinaryStoredHistory::Stored {
            conversation_id,
            messages,
        } => {
            let header = read_header(connection, admitted.owner, &conversation_id)?;
            if (header.source == "phone" && !include_phone) || header.id != conversation_id {
                return Err(OrdinaryEnrichmentError::InvalidStoredFacts);
            }
            let mut projected_header = project_header(connection, admitted.owner, &header)?;
            if header.source == "phone" {
                let cursor = match messages.first() {
                    None => json!({"oldest_id":"","has_more":false}),
                    Some(first) => {
                        if !first.received_at.is_finite() || first.message_id.is_empty() {
                            return Err(OrdinaryEnrichmentError::InvalidStoredFacts);
                        }
                        let more=connection.query_row("SELECT 1 FROM main.messages WHERE user_id=?1 AND conversation_id=?2 AND deleted_at IS NULL AND (received_at<?3 OR (received_at=?3 AND message_id<?4)) LIMIT 1",
                            params![admitted.owner.user_id(),conversation_id,first.received_at,first.message_id],|_|Ok(())).optional()?.is_some();
                        json!({"oldest_id":first.message_id,"has_more":more})
                    }
                };
                projected_header
                    .as_object_mut()
                    .ok_or(OrdinaryEnrichmentError::InvalidStoredFacts)?
                    .insert("phone_history".into(), cursor);
            }
            let messages = messages
                .into_iter()
                .map(|message| project_message(connection, admitted.owner, &header, message))
                .collect::<Result<Vec<_>, _>>()?;
            EnrichedStoredHistory::Stored {
                header: projected_header,
                messages,
            }
        }
    };
    Ok(result)
}

#[path = "ordinary_history_completion.rs"]
pub(crate) mod completion;

#[cfg(test)]
#[path = "ordinary_history_enrichment_tests.rs"]
mod tests;
