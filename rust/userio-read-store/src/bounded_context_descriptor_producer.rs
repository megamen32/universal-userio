//! Actual retained same-store body-empty context metadata producer.
//! Selects only non-body sender and allowed descriptor metadata from the
//! original owner-scoped window in one read-only snapshot. No live caller,
//! file access, model, route, authority or content query.
use crate::{
    bounded_context_metadata_window::{
        read_snapshot, BoundedContextSelection, ContextMetadataRow, ContextWindowError,
        ObservedContextLimits,
    },
    bounded_context_metadata_wire::{
        context_metadata_wire, AttachmentMetadata, ContextMetadataObservation, WireError,
    },
    owner_context_preference::{read_owner_context_window_limits, ContextPreferenceError},
    owner_messages_after_metadata::resolve_owner_alias_snapshot,
    workspace_chat_policy::ReadCapabilityFact,
    workspace_chat_policy_reader::{require_verified_read, WorkspacePolicyReadError},
    AdmittedOwner, ReadStore,
};
use rusqlite::{params, Connection};

const SENDER_SQL: &str = "SELECT sender FROM main.messages WHERE user_id=?1 AND conversation_id=?2
    AND rowid=?3 AND source=?4 AND message_id=?5 AND deleted_at IS NULL";
const DESCRIPTOR_SQL: &str = "SELECT idx,kind,content_type,filename,size,attachment_id
    FROM main.message_attachments WHERE user_id=?1 AND source=?2 AND message_id=?3 ORDER BY idx";

#[derive(Debug)]
pub(crate) enum DescriptorProducerError {
    Window(ContextWindowError),
    Storage(rusqlite::Error),
    Wire(WireError),
    Read(WorkspacePolicyReadError),
    Preference(ContextPreferenceError),
}
impl From<ContextWindowError> for DescriptorProducerError {
    fn from(error: ContextWindowError) -> Self {
        Self::Window(error)
    }
}
impl From<rusqlite::Error> for DescriptorProducerError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error)
    }
}
impl From<WireError> for DescriptorProducerError {
    fn from(error: WireError) -> Self {
        Self::Wire(error)
    }
}

#[derive(Debug)]
pub(crate) struct DescriptorWireRow {
    pub(crate) selected: ContextMetadataRow,
    pub(crate) sender_lexeme: String,
    pub(crate) attachment_list_nonempty: bool,
    pub(crate) metadata_wire: String,
}

#[derive(Debug)]
pub(crate) struct DescriptorWireWindow {
    pub(crate) owner: String,
    pub(crate) conversation_id: String,
    pub(crate) rows: Vec<DescriptorWireRow>,
}

type Descriptor = (
    i64,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<i64>,
    Option<String>,
);

fn observe_row(
    db: &Connection,
    owner: &AdmittedOwner<'_>,
    chat: &str,
    selected: ContextMetadataRow,
) -> Result<DescriptorWireRow, DescriptorProducerError> {
    let sender: String = db.query_row(
        SENDER_SQL,
        params![
            owner.user_id(),
            chat,
            selected.rowid,
            selected.source,
            selected.message_id
        ],
        |r| r.get(0),
    )?;
    let mut statement = db.prepare(DESCRIPTOR_SQL)?;
    let records: Vec<Descriptor> = statement
        .query_map(
            params![owner.user_id(), selected.source, selected.message_id],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                ))
            },
        )?
        .collect::<rusqlite::Result<_>>()?;
    let attachments: Vec<_> = records
        .iter()
        .map(|r| AttachmentMetadata {
            idx: r.0,
            kind: r.1.as_deref(),
            content_type: r.2.as_deref(),
            filename: r.3.as_deref(),
            size: r.4,
            attachment_id: r.5.as_deref(),
        })
        .collect();
    let observation = ContextMetadataObservation {
        owner: owner.user_id(),
        conversation_id: chat,
        rowid: selected.rowid,
        source: &selected.source,
        message_id: &selected.message_id,
        direction: &selected.direction,
        received_at: selected.received_at,
        timestamp_lexeme: None,
        sender_lexeme: Some(&sender),
        attachments: Some(&attachments),
    };
    let metadata_wire = context_metadata_wire(owner, chat, &selected, &observation)?;
    Ok(DescriptorWireRow {
        selected,
        sender_lexeme: sender,
        attachment_list_nonempty: !attachments.is_empty(),
        metadata_wire,
    })
}

impl ReadStore {
    /// Retain the exact selected window and body-empty metadata together.
    /// No complete budget result: actual source body lexemes remain missing.
    pub(crate) fn bounded_context_descriptor_wire(
        &self,
        owner: &AdmittedOwner<'_>,
        selection: BoundedContextSelection<'_>,
        limits: Option<ObservedContextLimits<'_>>,
    ) -> Result<DescriptorWireWindow, DescriptorProducerError> {
        let snapshot = self.connection.unchecked_transaction()?;
        let result = read_descriptor_snapshot(&snapshot, owner, selection, limits);
        snapshot.rollback()?;
        result
    }
}
pub(crate) fn read_descriptor_snapshot(
    db: &Connection,
    owner: &AdmittedOwner<'_>,
    selection: BoundedContextSelection<'_>,
    limits: Option<ObservedContextLimits<'_>>,
) -> Result<DescriptorWireWindow, DescriptorProducerError> {
    let selected = read_snapshot(db, owner, selection, limits)?;
    // Same raw input, same one-hop result in this identical snapshot,
    // not a second alias hop on the canonical result.
    let conversation = resolve_owner_alias_snapshot(db, owner, selection.conversation_id)
        .map_err(ContextWindowError::from)?;
    let rows = selected
        .into_iter()
        .map(|row| observe_row(db, owner, &conversation, row))
        .collect::<Result<Vec<_>, DescriptorProducerError>>()?;
    Ok(DescriptorWireWindow {
        owner: owner.user_id().to_owned(),
        conversation_id: conversation,
        rows,
    })
}
#[derive(Debug)]
pub(crate) struct RetainedContextDescriptorWindow {
    pub(crate) window: DescriptorWireWindow,
    pub(crate) message_limit: usize,
    pub(crate) token_limit: usize,
}
impl ReadStore {
    /// Actual selected descriptor window and effective limits retained from
    /// the same owner preferences and messages snapshot. Caller cannot supply
    /// observed defaults/maxima, and the existing verified read gate is
    /// required first. Body lexemes and final context still unavailable.
    pub(crate) fn bounded_context_descriptor_wire_from_owner_settings(
        &self,
        owner: &AdmittedOwner<'_>,
        read: ReadCapabilityFact,
        selection: BoundedContextSelection<'_>,
    ) -> Result<RetainedContextDescriptorWindow, DescriptorProducerError> {
        require_verified_read(read).map_err(DescriptorProducerError::Read)?;
        let snapshot = self.connection.unchecked_transaction()?;
        let result = (|| {
            let limits = read_owner_context_window_limits(&snapshot, owner)
                .map_err(DescriptorProducerError::Preference)?;
            let window = read_descriptor_snapshot(&snapshot, owner, selection, Some(limits))?;
            // read_snapshot already validated the exact selected limits.
            let message_limit =
                usize::try_from(selection.message_limit.unwrap_or(limits.message_count))
                    .map_err(|_| ContextWindowError::InvalidMessageLimit)?;
            let token_limit = usize::try_from(selection.token_limit.unwrap_or(limits.token_budget))
                .map_err(|_| ContextWindowError::InvalidTokenLimit)?;
            Ok(RetainedContextDescriptorWindow {
                window,
                message_limit,
                token_limit,
            })
        })();
        snapshot.rollback()?;
        result
    }
}
#[cfg(test)]
#[path = "bounded_context_descriptor_producer_tests.rs"]
mod tests;
