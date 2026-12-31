//! Exact legacy message() metadata-only ambiguity selection before body and
//! attachment reads. No route, reply, source admission or owner inference.
use crate::{AdmittedOwner, ReadStore};
use rusqlite::{params_from_iter, types::Value};

const SELECT_METADATA: &str =
    "SELECT source,message_id,conversation_id FROM main.messages WHERE user_id=? AND message_id=?";
const MAIL_FAMILY: &str =
    " AND (source IN ('mail','email','gmail') OR source LIKE 'gmail:%' OR source LIKE 'email:%')";
const EXACT_SOURCE: &str = " AND source=?";
const ACTIVE_ORDER_LIMIT: &str = " AND deleted_at IS NULL ORDER BY received_at DESC LIMIT 2";

#[derive(Debug, Eq, PartialEq)]
pub(crate) struct SelectedMessageMetadata {
    pub(crate) source: String,
    pub(crate) message_id: String,
    pub(crate) conversation_id: String,
}

#[derive(Debug)]
pub(crate) enum MessageMetadataReadError {
    Ambiguous,
    ConversationMismatch,
    Storage(rusqlite::Error),
}

impl From<rusqlite::Error> for MessageMetadataReadError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error)
    }
}

impl ReadStore {
    /// Retain the already admitted owner and exact source selection from the
    /// existing caller (including owner-wide selection when source omitted).
    /// The native caller is not active. This metadata result is not body
    /// access, reply authority, or permission to infer a different chat.
    ///
    /// The existing lookup rejects ambiguity before returning any result.
    /// A separately retained expected conversation must therefore be checked
    /// after ambiguity detection, never used to hide a second matching row.
    pub(crate) fn select_message_metadata(
        &self,
        owner: &AdmittedOwner<'_>,
        message_id: &str,
        source: Option<&str>,
        expected_conversation: Option<&str>,
    ) -> Result<Option<SelectedMessageMetadata>, MessageMetadataReadError> {
        let mut values = vec![
            Value::Text(owner.user_id().to_owned()),
            Value::Text(message_id.to_owned()),
        ];
        let filter = match source {
            Some("mail" | "email" | "gmail") => MAIL_FAMILY,
            Some(s) if !s.is_empty() => {
                values.push(Value::Text(s.to_owned()));
                EXACT_SOURCE
            }
            _ => "",
        };
        let sql = format!("{SELECT_METADATA}{filter}{ACTIVE_ORDER_LIMIT}");
        let mut statement = self.connection.prepare(&sql)?;
        let mut rows = statement.query(params_from_iter(values))?;
        let Some(row) = rows.next()? else {
            return Ok(None);
        };
        let found = SelectedMessageMetadata {
            source: row.get(0)?,
            message_id: row.get(1)?,
            conversation_id: row.get(2)?,
        };
        if rows.next()?.is_some() {
            return Err(MessageMetadataReadError::Ambiguous);
        }
        if expected_conversation.is_some_and(|id| id != found.conversation_id) {
            return Err(MessageMetadataReadError::ConversationMismatch);
        }
        Ok(Some(found))
    }
}

#[cfg(test)]
#[path = "message_metadata_ambiguity_read_tests.rs"]
mod tests;
