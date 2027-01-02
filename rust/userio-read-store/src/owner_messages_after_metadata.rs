//! Exact legacy owner_messages_after metadata selection, not a reply writer
//! or access to message bodies. The native caller is not active.
use crate::{
    summary_anchor_order::{parse_rowid, AnchorMetadataError},
    AdmittedOwner, ReadStore,
};
use rusqlite::{params, Connection, OptionalExtension};

const ALIAS_SQL: &str =
    "SELECT canonical_id FROM main.phone_conversation_aliases WHERE user_id=?1 AND old_id=?2";
const ANCHOR_ROWID_SQL: &str =
    "SELECT rowid FROM main.messages WHERE user_id=?1 AND conversation_id=?2 AND rowid=?3 LIMIT 2";
const ANCHOR_KEY_SQL:&str="SELECT rowid FROM main.messages WHERE user_id=?1 AND conversation_id=?2 AND message_id=?3 LIMIT 2";
const ANCHOR_SOURCE_KEY_SQL:&str="SELECT rowid FROM main.messages WHERE user_id=?1 AND conversation_id=?2 AND message_id=?3 AND source=?4 LIMIT 2";
const OUTGOING_SQL:&str="SELECT message_id,received_at,direction FROM main.messages
    WHERE user_id=?1 AND conversation_id=?2 AND direction='outgoing' AND deleted_at IS NULL
    AND (received_at,rowid)>(SELECT received_at,rowid FROM main.messages WHERE user_id=?1 AND rowid=?3)
    ORDER BY received_at DESC,rowid DESC LIMIT 5";

#[derive(Debug, PartialEq)]
pub(crate) struct OwnerOutgoingMetadata {
    pub(crate) message_id: String,
    pub(crate) received_at: f64,
    pub(crate) direction: String,
}
#[derive(Debug)]
pub(crate) enum OwnerMessagesAfterError {
    Anchor(AnchorMetadataError),
    Storage(rusqlite::Error),
}
impl From<rusqlite::Error> for OwnerMessagesAfterError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error)
    }
}

/// Shared exact one-hop legacy alias lookup inside a retained snapshot.
pub(crate) fn resolve_owner_alias_snapshot(
    db: &Connection,
    owner: &AdmittedOwner<'_>,
    conversation_id: &str,
) -> Result<String, OwnerMessagesAfterError> {
    Ok(db
        .query_row(
            ALIAS_SQL,
            params![owner.user_id(), conversation_id],
            |row| row.get::<_, String>(0),
        )
        .optional()?
        .unwrap_or_else(|| conversation_id.to_owned()))
}

/// Shared exact bounded legacy _message_anchor query. Explicit rowid wins;
/// source is applied only to message-id selection. Deleted anchors qualify.
pub(crate) fn resolve_store_anchor_snapshot(
    db: &Connection,
    owner: &AdmittedOwner<'_>,
    conversation: &str,
    message_id: &str,
    source: &str,
    explicit_rowid: Option<i64>,
) -> Result<Option<i64>, OwnerMessagesAfterError> {
    let selected_rowid = if let Some(rowid) = explicit_rowid {
        Some(rowid)
    } else if let Some(raw) = message_id.strip_prefix("rowid:") {
        let Some(rowid) = parse_rowid(raw).map_err(OwnerMessagesAfterError::Anchor)? else {
            return Ok(None);
        };
        Some(rowid)
    } else {
        None
    };
    let anchors: Vec<i64> = if let Some(rowid) = selected_rowid {
        let mut statement = db.prepare(ANCHOR_ROWID_SQL)?;
        let rows = statement.query_map(params![owner.user_id(), conversation, rowid], |row| {
            row.get(0)
        })?;
        rows.collect::<rusqlite::Result<_>>()?
    } else if source.is_empty() {
        let mut statement = db.prepare(ANCHOR_KEY_SQL)?;
        let rows = statement
            .query_map(params![owner.user_id(), conversation, message_id], |row| {
                row.get(0)
            })?;
        rows.collect::<rusqlite::Result<_>>()?
    } else {
        let mut statement = db.prepare(ANCHOR_SOURCE_KEY_SQL)?;
        let rows = statement.query_map(
            params![owner.user_id(), conversation, message_id, source],
            |row| row.get(0),
        )?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    Ok(match anchors.as_slice() {
        [anchor] => Some(*anchor),
        _ => None,
    })
}

fn read_snapshot(
    db: &Connection,
    owner: &AdmittedOwner<'_>,
    conversation_id: &str,
    message_id: &str,
) -> Result<Vec<OwnerOutgoingMetadata>, OwnerMessagesAfterError> {
    let conversation = resolve_owner_alias_snapshot(db, owner, conversation_id)?;
    let Some(anchor) =
        resolve_store_anchor_snapshot(db, owner, &conversation, message_id, "", None)?
    else {
        return Ok(Vec::new());
    };
    let mut statement = db.prepare(OUTGOING_SQL)?;
    let rows = statement.query_map(params![owner.user_id(), conversation, anchor], |row| {
        Ok(OwnerOutgoingMetadata {
            message_id: row.get(0)?,
            received_at: row.get(1)?,
            direction: row.get(2)?,
        })
    })?;
    let mut result = rows.collect::<rusqlite::Result<Vec<_>>>()?;
    result.reverse();
    Ok(result)
}

impl ReadStore {
    /// Coherent same-store read-only snapshot of only the latest five outgoing
    /// metadata rows after a unique legacy anchor. The source-less anchor/output
    /// match old owner_messages_after; no account or reply inference is made.
    /// No message body or attachment is selected.
    pub(crate) fn owner_messages_after_metadata(
        &self,
        owner: &AdmittedOwner<'_>,
        conversation_id: &str,
        message_id: &str,
    ) -> Result<Vec<OwnerOutgoingMetadata>, OwnerMessagesAfterError> {
        let snapshot = self.connection.unchecked_transaction()?;
        let result = Self::owner_messages_after_metadata_in_snapshot(
            owner,
            conversation_id,
            message_id,
            &snapshot,
        );
        snapshot.rollback()?;
        result
    }

    /// Same exact bounded legacy observation for a caller retaining one
    /// already admitted owner snapshot. This does not read message bodies.
    pub(crate) fn owner_messages_after_metadata_in_snapshot(
        owner: &AdmittedOwner<'_>,
        conversation_id: &str,
        message_id: &str,
        snapshot: &rusqlite::Transaction<'_>,
    ) -> Result<Vec<OwnerOutgoingMetadata>, OwnerMessagesAfterError> {
        read_snapshot(snapshot, owner, conversation_id, message_id)
    }
}

#[cfg(test)]
#[path = "owner_messages_after_metadata_tests.rs"]
mod tests;
