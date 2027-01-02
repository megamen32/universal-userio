//! Exact legacy latest_incoming_message selection metadata only.
//! No message body, attachment lookup, reply, route or new authority.
use crate::{AdmittedOwner, ReadStore};
use rusqlite::{params, OptionalExtension};

#[derive(Debug, Eq, PartialEq)]
pub(crate) struct LatestIncomingMetadata {
    pub(crate) source: String,
    pub(crate) message_id: String,
}

impl ReadStore {
    /// Preserve the source/message selection before legacy's separate
    /// message() body and ambiguity lookup. One same-owner alias hop and the
    /// latest nondeleted incoming row; no inferred reply permission.
    /// The native caller is not active and must retain the existing admitted
    /// owner/chat and perform any subsequent authorized lookup separately.
    pub(crate) fn latest_incoming_message_metadata(
        &self,
        owner: &AdmittedOwner<'_>,
        conversation_id: &str,
    ) -> rusqlite::Result<Option<LatestIncomingMetadata>> {
        self.connection
            .query_row(
                "SELECT source,message_id FROM main.messages
                 WHERE user_id=?1 AND conversation_id=COALESCE(
                     (SELECT canonical_id FROM main.phone_conversation_aliases WHERE user_id=?1 AND old_id=?2),?2)
                 AND direction='incoming' AND deleted_at IS NULL
                 ORDER BY received_at DESC,rowid DESC LIMIT 1",
                params![owner.user_id(),conversation_id],
                |row| Ok(LatestIncomingMetadata { source:row.get(0)?,message_id:row.get(1)? }),
            )
            .optional()
    }
}

#[cfg(test)]
#[path = "latest_incoming_message_metadata_tests.rs"]
mod tests;
