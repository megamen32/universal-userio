//! Exact legacy inbound message mutation SQL source only.
//! The real admitted writer, normalized key, occupancy and verified metadata
//! decisions must be supplied before either statement can be invoked. There
//! is no production executor, body access, ACK, commit or route here.

// Preserve all placeholders, including the never-read body parameter. A
// zero affected-row count in INSERT OR IGNORE is not a successful ingest.
pub(crate) const INSERT_MESSAGE: &str = "INSERT OR IGNORE INTO messages
    (user_id,source,message_id,conversation_id,sender,body,direction,received_at,sender_is_bot,edited_at,provider_read,outbox_receipt,provider_reply_to,provider_thread_id)
    VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?)";

// Ordinary metadata update only. Provider-specific rekey/edit-clock/SMS body
// or receipt logic and the actual value-merging decision are not this source.
pub(crate) const UPDATE_MESSAGE_METADATA: &str =
    "UPDATE messages SET direction=?,received_at=?,provider_read=?,
    sender_is_bot=?,edited_at=?,provider_reply_to=?,provider_thread_id=?
    WHERE user_id=? AND source=? AND message_id=? AND conversation_id=?";

#[cfg(test)]
#[path = "inbound_message_mutation_source_tests.rs"]
mod tests;

// Pure ordinary metadata merge; no production writer or body access.
#[path = "inbound_message_metadata_merge.rs"]
pub(crate) mod metadata_merge;
