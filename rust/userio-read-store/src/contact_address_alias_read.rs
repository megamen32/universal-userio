//! Exact legacy owner-global contact-address alias metadata read.
//! No address parsing, account inference, contact binding, ingress or route.
use crate::{AdmittedOwner, ReadStore};
use rusqlite::{params, OptionalExtension};

impl ReadStore {
    /// The future native caller must retain the already admitted owner and
    /// normalized bare mail lexeme (legacy Python strip().casefold()). This
    /// source does not supply that ingress caller or normalize raw input.
    /// The historical map is owner-global; do not infer an account restriction
    /// or permission from it. Its returned ID is only alias metadata, not
    /// proof of canonical row existence or authorization to use the contact.
    pub(crate) fn conversation_id_for_normalized_contact_address(
        &self,
        owner: &AdmittedOwner<'_>,
        normalized_mail_address: &str,
    ) -> rusqlite::Result<Option<String>> {
        if normalized_mail_address.is_empty() {
            return Ok(None);
        }
        // Exactly one same-owner alias hop. A single statement retains a
        // coherent snapshot without changing the historical mapping semantics.
        self.connection
            .query_row(
                "SELECT COALESCE(
                    (SELECT a.canonical_id FROM main.phone_conversation_aliases a
                     WHERE a.user_id=c.user_id AND a.old_id=c.conversation_id),
                    c.conversation_id)
                 FROM main.contact_address_aliases c WHERE c.user_id=?1 AND c.address=?2",
                params![owner.user_id(), normalized_mail_address],
                |row| row.get(0),
            )
            .optional()
    }
}

#[path = "contact_address_alias_bind.rs"]
pub(crate) mod bind;

#[cfg(test)]
#[path = "contact_address_alias_read_tests.rs"]
mod tests;
