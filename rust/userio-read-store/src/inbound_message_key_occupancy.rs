//! Local ordinary inbound message identity occupancy metadata only.
//! No message body, revision, rekey, write, ACK or ingress admission.
use crate::{AdmittedOwner, ReadStore};
use rusqlite::params;

#[derive(Clone, Copy, Debug)]
pub(crate) struct InboundMessageKey<'a> {
    // The future caller must retain the exact already normalized source and
    // final key; this method does not perform provider-specific rekeying.
    pub(crate) source: &'a str,
    pub(crate) message_id: &'a str,
    pub(crate) selected_conversation: &'a str,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum MessageKeyOccupancy {
    AbsentNeedsInsertCandidate,
    SameConversationReplay,
    ConflictingConversation,
}

#[derive(Debug)]
pub(crate) enum MessageKeyOccupancyError {
    InvalidSelection,
    IncoherentStoredMetadata,
    Storage(rusqlite::Error),
}

impl From<rusqlite::Error> for MessageKeyOccupancyError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error)
    }
}

impl ReadStore {
    /// The legacy previous-message lookup uses owner/source/id/conversation
    /// but the unique message key is owner/source/id. A different conversation
    /// with the same key can therefore make INSERT OR IGNORE silently do
    /// nothing. Observe only that metadata; never claim an inserted message,
    /// replay success or permission to write on the basis of this read.
    /// The native admitted ingress caller and writer remain absent.
    pub(crate) fn observe_inbound_message_key(
        &self,
        owner: &AdmittedOwner<'_>,
        key: InboundMessageKey<'_>,
    ) -> Result<MessageKeyOccupancy, MessageKeyOccupancyError> {
        use MessageKeyOccupancy::*;
        use MessageKeyOccupancyError::*;
        if key.source.is_empty()
            || key.message_id.is_empty()
            || key.selected_conversation.is_empty()
        {
            return Err(InvalidSelection);
        }
        let mut statement = self.connection.prepare(
            "SELECT conversation_id FROM main.messages
             WHERE user_id=?1 AND source=?2 AND message_id=?3 LIMIT 2",
        )?;
        let mut rows = statement.query(params![owner.user_id(), key.source, key.message_id])?;
        let Some(row) = rows.next()? else {
            return Ok(AbsentNeedsInsertCandidate);
        };
        let conversation: String = row.get(0)?;
        if conversation.is_empty() || rows.next()?.is_some() {
            return Err(IncoherentStoredMetadata);
        }
        // Do not return or infer the unrelated conversation's ID.
        Ok(if conversation == key.selected_conversation {
            SameConversationReplay
        } else {
            ConflictingConversation
        })
    }
}

#[cfg(test)]
#[path = "inbound_message_key_occupancy_tests.rs"]
mod tests;

// Fixed private mutation statements; no executable writer.
#[path = "inbound_message_mutation_source.rs"]
mod mutation_source;
