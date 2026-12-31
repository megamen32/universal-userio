//! Ordinary nonphone conversation-key lookup, preserving legacy exact key
//! and one same-owner alias hop. No route, ingress admission or account grant.
use crate::{AdmittedOwner, ReadStore};
use rusqlite::{params, OptionalExtension};
use userio_core::peer_identity::{conversation_key, PeerLexemes};

#[derive(Debug)]
pub(crate) enum ConversationKeyReadError {
    UnsupportedPhone,
    Storage(rusqlite::Error),
}

impl From<rusqlite::Error> for ConversationKeyReadError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error)
    }
}

impl ReadStore {
    /// Source/account and Python-normalized peer lexemes must be retained from
    /// the already admitted caller; no raw request or owner selection here.
    /// The future native inbound caller is still missing, so this method is
    /// not an admission path. The returned string is historical metadata, not
    /// a grant, canonical row existence proof or inferred provider identity.
    ///
    /// Nonphone legacy lookup deliberately uses only owner and persisted key.
    /// Account/source scoping follows the existing key derivation (including
    /// shared Gmail keys), not a newly added stored account predicate.
    pub(crate) fn ordinary_conversation_id_for_peer_key(
        &self,
        owner: &AdmittedOwner<'_>,
        peer: PeerLexemes<'_>,
    ) -> Result<Option<String>, ConversationKeyReadError> {
        let key = conversation_key(peer);
        if key.starts_with("phone:") {
            // Historical phone fallback needs separately admitted call/account
            // metadata and is deliberately unavailable, even for direct hits.
            return Err(ConversationKeyReadError::UnsupportedPhone);
        }

        // One statement keeps the exact owner/key and alias snapshot coherent.
        // Match legacy nonphone semantics: no second hop and no target-row
        // existence or account inference based on the alias.
        self.connection
            .query_row(
                "SELECT COALESCE(
                    (SELECT a.canonical_id FROM phone_conversation_aliases a
                     WHERE a.user_id=c.user_id AND a.old_id=c.id), c.id)
                 FROM conversations c WHERE c.user_id=?1 AND c.conversation_key=?2",
                params![owner.user_id(), key],
                |row| row.get(0),
            )
            .optional()
            .map_err(Into::into)
    }
}

#[cfg(test)]
#[path = "conversation_key_read_tests.rs"]
mod tests;
