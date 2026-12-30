//! Bounded stored Telegram cursor page used by the existing adapter after
//! provider reconciliation. No refresh, receipts, author promotion or route.
use crate::{AdmittedOwner, ReadStore};
use rusqlite::{params, Connection, OptionalExtension};

#[derive(Debug)]
pub(crate) enum TelegramHistoryError {
    InvalidCursor,
    ConversationNotFound,
    InvalidStoredSource,
    Storage(rusqlite::Error),
}

impl From<rusqlite::Error> for TelegramHistoryError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error)
    }
}

#[derive(Debug, PartialEq)]
pub(crate) struct StoredAttachment {
    pub(crate) idx: i64,
    pub(crate) kind: String,
    pub(crate) content_type: String,
    pub(crate) filename: String,
    pub(crate) size: Option<i64>,
    pub(crate) src: Option<String>,
    pub(crate) attachment_id: Option<String>,
    pub(crate) provider_ref: Option<String>,
    pub(crate) transcript: Option<String>,
    pub(crate) transcription_status: Option<String>,
    pub(crate) transcription_model: Option<String>,
    // At Python response projection, omit this field when null.
    pub(crate) provider_media_id: Option<String>,
}

#[derive(Debug, PartialEq)]
pub(crate) struct StoredTelegramMessage {
    pub(crate) source: String,
    pub(crate) message_id: String,
    pub(crate) sender: String,
    pub(crate) body: String,
    pub(crate) direction: String,
    pub(crate) received_at: f64,
    pub(crate) seen_at: Option<f64>,
    pub(crate) edited_at: Option<f64>,
    pub(crate) provider_read: Option<i64>,
    // Empty attachment list is omitted in the existing response.
    pub(crate) attachments: Vec<StoredAttachment>,
}

impl ReadStore {
    /// Store-only page; the caller must carry the already-admitted exact account.
    /// No default account, wildcard, provider reconciliation or authority is
    /// implemented here. The Python store reads only owner/conversation;
    /// checking its exact account in the same snapshot preserves that scope
    /// for the future admitted connector boundary.
    pub(crate) fn telegram_history_page(
        &self,
        owner: &AdmittedOwner<'_>,
        account_ref: &str,
        conversation_id: &str,
        before_id: i64,
        limit: i64,
    ) -> Result<Vec<StoredTelegramMessage>, TelegramHistoryError> {
        // An unbound legacy row is not an explicitly admitted account. Refuse
        // before any SQL, including starting a read snapshot.
        if account_ref.is_empty() {
            return Err(TelegramHistoryError::ConversationNotFound);
        }
        let snapshot = self.connection.unchecked_transaction()?;
        let messages = telegram_page(
            &snapshot,
            owner.user_id(),
            account_ref,
            conversation_id,
            before_id,
            limit,
        )?;
        snapshot.commit()?;
        Ok(messages)
    }
}

fn telegram_page(
    db: &Connection,
    user: &str,
    account_ref: &str,
    conversation_id: &str,
    before_id: i64,
    limit: i64,
) -> Result<Vec<StoredTelegramMessage>, TelegramHistoryError> {
    let canonical: Option<String> = db
        .query_row(
            "SELECT canonical_id FROM phone_conversation_aliases WHERE user_id=?1 AND old_id=?2",
            params![user, conversation_id],
            |r| r.get(0),
        )
        .optional()?;
    let conversation_id = canonical.unwrap_or_else(|| conversation_id.to_owned());
    if !(1..=2_147_483_647).contains(&before_id) || !(1..=100).contains(&limit) {
        return Err(TelegramHistoryError::InvalidCursor);
    }
    let chat: Option<String> = db.query_row(
        "SELECT id FROM conversations WHERE user_id=?1 AND id=?2 AND source='telegram' AND account_ref=?3",
        params![user, conversation_id, account_ref], |r| r.get(0),
    ).optional()?;
    if chat.is_none() {
        return Err(TelegramHistoryError::ConversationNotFound);
    }
    // Preserve the actual numeric suffix cursor, not lexicographic IDs or
    // received_at. Existing equal-locator ordering is unspecified.
    let mut messages: Vec<StoredTelegramMessage> = {
        let mut stmt = db.prepare(
            "SELECT source,message_id,sender,body,direction,received_at,seen_at,edited_at,provider_read
             FROM messages WHERE user_id=?1 AND conversation_id=?2 AND deleted_at IS NULL
             AND CAST(substr(message_id,length(rtrim(message_id,'0123456789'))+1) AS INTEGER)>0
             AND CAST(substr(message_id,length(rtrim(message_id,'0123456789'))+1) AS INTEGER)<?3
             ORDER BY CAST(substr(message_id,length(rtrim(message_id,'0123456789'))+1) AS INTEGER) DESC LIMIT ?4",
        )?;
        let rows = stmt.query_map(params![user, conversation_id, before_id, limit], |r| {
            Ok(StoredTelegramMessage {
                source: r.get(0)?,
                message_id: r.get(1)?,
                sender: r.get(2)?,
                body: r.get(3)?,
                direction: r.get(4)?,
                received_at: r.get(5)?,
                seen_at: r.get(6)?,
                edited_at: r.get(7)?,
                provider_read: r.get(8)?,
                attachments: Vec::new(),
            })
        })?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    messages.reverse();
    // Existing Python page uses the fixed "telegram" attachment source.
    // In a malformed mixed-source mirror, refuse rather than associate media
    // from another source/account. Normal Telegram rows are unchanged.
    if messages.iter().any(|message| message.source != "telegram") {
        return Err(TelegramHistoryError::InvalidStoredSource);
    }
    let mut stmt = db.prepare(
        "SELECT idx,kind,content_type,filename,size,src,attachment_id,provider_ref,
                transcript,transcription_status,transcription_model,provider_media_id
         FROM message_attachments WHERE user_id=?1 AND source='telegram' AND message_id=?2 ORDER BY idx",
    )?;
    for message in &mut messages {
        let rows = stmt.query_map(params![user, message.message_id], |r| {
            Ok(StoredAttachment {
                idx: r.get(0)?,
                kind: r.get(1)?,
                content_type: r.get(2)?,
                filename: r.get(3)?,
                size: r.get(4)?,
                src: r.get(5)?,
                attachment_id: r.get(6)?,
                provider_ref: r.get(7)?,
                transcript: r.get(8)?,
                transcription_status: r.get(9)?,
                transcription_model: r.get(10)?,
                provider_media_id: r.get(11)?,
            })
        })?;
        message.attachments = rows.collect::<rusqlite::Result<_>>()?;
    }
    Ok(messages)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> ReadStore {
        let connection = Connection::open_in_memory().unwrap();
        connection
            .execute_batch(include_str!("../tests/fixtures/telegram_history.sql"))
            .unwrap();
        ReadStore { connection }
    }

    #[test]
    fn exact_numeric_cursor_order_fields_and_attachment_scope() {
        let store = fixture();
        let a = AdmittedOwner::from_admission("owner-a").unwrap();
        let b = AdmittedOwner::from_admission("owner-b").unwrap();
        let page = store
            .telegram_history_page(&a, "telegram:fixture-a", "alias-a", 12, 2)
            .unwrap();
        assert_eq!(
            page.iter()
                .map(|m| m.message_id.as_str())
                .collect::<Vec<_>>(),
            ["msg-9", "msg-10"]
        );
        assert_eq!(
            (
                page[0].received_at,
                page[0].seen_at,
                page[0].edited_at,
                page[0].provider_read
            ),
            (30.0, Some(31.0), Some(32.0), Some(1))
        );
        assert_eq!(page[1].body, "ten");
        assert_eq!(
            page[0]
                .attachments
                .iter()
                .map(|a| a.idx)
                .collect::<Vec<_>>(),
            [0, 2]
        );
        assert_eq!(
            page[0].attachments[0].provider_media_id.as_deref(),
            Some("provider-media")
        );
        assert_eq!(
            page[0].attachments[0].transcript.as_deref(),
            Some("fixture text")
        );
        assert_eq!(page[0].attachments[1].provider_media_id, None);
        assert!(page[1].attachments.is_empty());
        let older = store
            .telegram_history_page(&a, "telegram:fixture-a", "chat-a", 9, 100)
            .unwrap();
        assert_eq!(
            older
                .iter()
                .map(|m| m.message_id.as_str())
                .collect::<Vec<_>>(),
            ["msg-2"]
        );
        assert!(store
            .telegram_history_page(&a, "telegram:fixture-a", "chat-a", 1, 100)
            .unwrap()
            .is_empty());
        assert_eq!(
            store
                .telegram_history_page(&b, "telegram:fixture-a", "chat-a", 12, 100)
                .unwrap()[0]
                .body,
            "other owner"
        );
        assert_eq!(
            store
                .telegram_history_page(&a, "telegram:fixture-b", "chat-b", 12, 100)
                .unwrap()[0]
                .body,
            "other account"
        );
    }

    #[test]
    fn empty_account_ref_is_refused_even_for_legacy_blank_and_before_sql() {
        let store = fixture();
        let owner = AdmittedOwner::from_admission("owner-a").unwrap();
        assert!(matches!(
            store.telegram_history_page(&owner, "", "legacy-blank", 12, 10),
            Err(TelegramHistoryError::ConversationNotFound)
        ));
        let no_schema = ReadStore {
            connection: Connection::open_in_memory().unwrap(),
        };
        assert!(matches!(
            no_schema.telegram_history_page(&owner, "", "legacy-blank", 12, 10),
            Err(TelegramHistoryError::ConversationNotFound)
        ));
    }

    #[test]
    fn misses_bad_limits_and_malformed_source_fail_without_media_lookup() {
        let store = fixture();
        let a = AdmittedOwner::from_admission("owner-a").unwrap();
        for (account, chat) in [
            ("telegram:fixture-b", "chat-a"),
            ("", "chat-a"),
            ("telegram:fixture-a", "missing"),
            ("sms:fixture", "sms-chat"),
        ] {
            assert!(matches!(
                store.telegram_history_page(&a, account, chat, 12, 10),
                Err(TelegramHistoryError::ConversationNotFound)
            ));
        }
        for (before, limit) in [(0, 1), (2_147_483_648, 1), (12, 0), (12, 101)] {
            assert!(matches!(
                store.telegram_history_page(&a, "telegram:fixture-a", "chat-a", before, limit),
                Err(TelegramHistoryError::InvalidCursor)
            ));
        }
        store.connection.execute_batch("INSERT INTO messages VALUES ('owner-a','sms','msg-7','chat-a','A','malformed', 'incoming',1,NULL,NULL,NULL,NULL);").unwrap();
        assert!(matches!(
            store.telegram_history_page(&a, "telegram:fixture-a", "chat-a", 12, 100),
            Err(TelegramHistoryError::InvalidStoredSource)
        ));
        store
            .connection
            .execute_batch("DROP TABLE messages;")
            .unwrap();
        assert!(matches!(
            store.telegram_history_page(&a, "telegram:fixture-a", "chat-a", 12, 100),
            Err(TelegramHistoryError::Storage(_))
        ));
    }
}
