//! Private exact conversation_secretary metadata predecessor. The existing
//! secretary route's admitted owner and verified read capability remain
//! required. No body, summary, triage text/result, worker, or route activation.
use crate::{
    owner_messages_after_metadata::{resolve_owner_alias_snapshot, OwnerMessagesAfterError},
    workspace_chat_policy::ReadCapabilityFact,
    AdmittedOwner, ReadStore,
};
use rusqlite::{params, Connection, OptionalExtension};

#[derive(Debug)]
pub(crate) enum SecretaryEventMetadataError {
    AdmissionUnavailable,
    ReadCapabilityDisabled,
    ConversationNotFound,
    IncoherentStoredFacts,
    Alias(OwnerMessagesAfterError),
    Storage(rusqlite::Error),
}
impl From<rusqlite::Error> for SecretaryEventMetadataError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error)
    }
}
impl From<OwnerMessagesAfterError> for SecretaryEventMetadataError {
    fn from(error: OwnerMessagesAfterError) -> Self {
        Self::Alias(error)
    }
}
#[derive(Debug, PartialEq)]
pub(crate) struct SecretaryEventAnchor {
    pub(crate) event_seq: i64,
    pub(crate) message_id: String,
    pub(crate) message_source: String,
    pub(crate) received_at: f64,
}
#[derive(Debug, PartialEq)]
pub(crate) struct SecretaryConversationMetadata {
    pub(crate) id: String,
    pub(crate) source: String,
    pub(crate) account_ref: String,
    pub(crate) peer_id: String,
    pub(crate) conversation_kind: String,
    pub(crate) event: Option<SecretaryEventAnchor>,
}
impl ReadStore {
    /// Existing outer read permission is checked before any DB access. This
    /// merely selects the latest event anchor from the current same-owner
    /// snapshot and cannot provide a summary, an action or a read grant.
    pub(crate) fn secretary_latest_event_metadata(
        &self,
        owner: &AdmittedOwner<'_>,
        read: ReadCapabilityFact,
        conversation_id: &str,
    ) -> Result<SecretaryConversationMetadata, SecretaryEventMetadataError> {
        read_gate(read)?;
        let snapshot = self.connection.unchecked_transaction()?;
        let result = read_event_snapshot(&snapshot, owner, conversation_id);
        snapshot.rollback()?;
        result
    }
}
fn read_gate(read: ReadCapabilityFact) -> Result<(), SecretaryEventMetadataError> {
    use SecretaryEventMetadataError::*;
    match read {
        ReadCapabilityFact::Enabled => {}
        ReadCapabilityFact::Disabled => return Err(ReadCapabilityDisabled),
        ReadCapabilityFact::Unverified => return Err(AdmissionUnavailable),
    }
    Ok(())
}
pub(super) fn read_event_snapshot(
    db: &Connection,
    owner: &AdmittedOwner<'_>,
    conversation_id: &str,
) -> Result<SecretaryConversationMetadata, SecretaryEventMetadataError> {
    use SecretaryEventMetadataError::*;
    let canonical = resolve_owner_alias_snapshot(db, owner, conversation_id)?;
    let mut metadata = db
        .query_row(
            include_str!("secretary_conversation_metadata.sql"),
            params![owner.user_id(), canonical],
            |r| {
                let kind: Option<String> = r.get(4)?;
                Ok(SecretaryConversationMetadata {
                    id: r.get(0)?,
                    source: r.get(1)?,
                    account_ref: r.get::<_, Option<String>>(2)?.unwrap_or_default(),
                    peer_id: r.get::<_, Option<String>>(3)?.unwrap_or_default(),
                    conversation_kind: kind
                        .filter(|v| !v.is_empty())
                        .unwrap_or_else(|| "unknown".into()),
                    event: None,
                })
            },
        )
        .optional()?
        .ok_or(ConversationNotFound)?;
    let event = db
        .query_row(
            include_str!("secretary_latest_event_metadata.sql"),
            params![owner.user_id(), canonical],
            |r| {
                Ok((
                    SecretaryEventAnchor {
                        event_seq: r.get(0)?,
                        message_id: r.get(1)?,
                        message_source: r.get(2)?,
                        received_at: r.get(3)?,
                    },
                    r.get::<_, String>(4)?,
                ))
            },
        )
        .optional()?;
    if let Some((event, joined_chat)) = event {
        // Do not filter the mismatch before ordering; a contradictory
        // winner refuses rather than concealing it with an older one.
        if joined_chat != metadata.id || !event.received_at.is_finite() {
            return Err(IncoherentStoredFacts);
        }
        metadata.event = Some(event);
    }
    Ok(metadata)
}
#[derive(Debug, PartialEq)]
pub(crate) struct SecretaryTriageStatus {
    pub(crate) event_seq: i64,
    pub(crate) status: String,
    pub(crate) attempts: i64,
    pub(crate) retryable: bool,
}
#[derive(Debug, PartialEq)]
pub(crate) struct SecretaryJobStatus {
    pub(crate) event_seq: i64,
    pub(crate) status: String,
    pub(crate) attempt: i64,
    pub(crate) created_at: f64,
    pub(crate) updated_at: f64,
}
#[derive(Debug, PartialEq)]
pub(crate) struct SecretaryConversationStatusMetadata {
    pub(crate) conversation: SecretaryConversationMetadata,
    pub(crate) triage: Option<SecretaryTriageStatus>,
    pub(crate) deep: Option<SecretaryJobStatus>,
}
impl ReadStore {
    /// Actual status-only precursor of existing conversation_secretary.
    /// No current incoming event means no child reads at all. Status/retryable
    /// observations are not permission to retry, claim or dispatch.
    pub(crate) fn secretary_latest_status_metadata(
        &self,
        owner: &AdmittedOwner<'_>,
        read: ReadCapabilityFact,
        conversation_id: &str,
    ) -> Result<SecretaryConversationStatusMetadata, SecretaryEventMetadataError> {
        read_gate(read)?;
        let snapshot = self.connection.unchecked_transaction()?;
        let result = (|| {
            let conversation = read_event_snapshot(&snapshot, owner, conversation_id)?;
            let (triage, deep) = if conversation.event.is_some() {
                let triage = snapshot
                    .query_row(
                        include_str!("secretary_latest_triage_status.sql"),
                        params![owner.user_id(), conversation.id],
                        |r| {
                            let status: String = r.get(1)?;
                            Ok(SecretaryTriageStatus {
                                event_seq: r.get(0)?,
                                retryable: status == "pending",
                                status,
                                attempts: r.get(2)?,
                            })
                        },
                    )
                    .optional()?;
                let deep = snapshot
                    .query_row(
                        include_str!("secretary_latest_job_status.sql"),
                        params![owner.user_id(), conversation.id],
                        |r| {
                            Ok(SecretaryJobStatus {
                                event_seq: r.get(0)?,
                                status: r.get(1)?,
                                attempt: r.get(2)?,
                                created_at: r.get(3)?,
                                updated_at: r.get(4)?,
                            })
                        },
                    )
                    .optional()?;
                if deep
                    .as_ref()
                    .is_some_and(|job| !job.created_at.is_finite() || !job.updated_at.is_finite())
                {
                    return Err(SecretaryEventMetadataError::IncoherentStoredFacts);
                }
                (triage, deep)
            } else {
                (None, None)
            };
            Ok(SecretaryConversationStatusMetadata {
                conversation,
                triage,
                deep,
            })
        })();
        snapshot.rollback()?;
        result
    }
}
#[cfg(test)]
#[path = "secretary_latest_event_metadata_tests.rs"]
mod tests;
