//! Bounded local phone history read from the existing Python store contract.
//! No external provider, audio enrichment, draft expiration, or HTTP authority.
use crate::{AdmittedOwner, ReadStore};
use rusqlite::{params, Connection, OptionalExtension};

#[derive(Debug)]
pub(crate) enum PhoneHistoryError {
    InvalidCursor,
    ConversationNotFound,
    NotPhone,
    AnchorNotFound,
    Storage(rusqlite::Error),
}

impl From<rusqlite::Error> for PhoneHistoryError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error)
    }
}

#[derive(Debug, PartialEq)]
pub(crate) struct PhoneHistoryAttachment {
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
    // At the Python HTTP boundary only this null field is omitted.
    pub(crate) provider_media_id: Option<String>,
}

#[derive(Debug, PartialEq)]
pub(crate) struct PhoneHistoryMessage {
    pub(crate) source: String,
    pub(crate) message_id: String,
    pub(crate) sender: String,
    pub(crate) body: String,
    pub(crate) direction: String,
    pub(crate) received_at: f64,
    pub(crate) seen_at: Option<f64>,
    pub(crate) edited_at: Option<f64>,
    pub(crate) provider_read: Option<i64>,
    // Empty attachment list is omitted by the existing JSON projection.
    pub(crate) attachments: Vec<PhoneHistoryAttachment>,
}

#[derive(Debug, PartialEq)]
pub(crate) struct PhoneHistoryPage {
    pub(crate) conversation_id: String,
    pub(crate) messages: Vec<PhoneHistoryMessage>,
    pub(crate) oldest_id: String,
    pub(crate) has_more: bool,
}

impl ReadStore {
    /// Store-only parity with Store.phone_history_page, not the HTTP handler.
    /// Hold one read snapshot across alias resolution, anchor, page and media.
    pub(crate) fn phone_history_page(
        &self,
        owner: &AdmittedOwner<'_>,
        conversation_id: &str,
        before_message_id: &str,
        limit: i64,
    ) -> Result<PhoneHistoryPage, PhoneHistoryError> {
        let snapshot = self.connection.unchecked_transaction()?;
        let page = phone_page(
            &snapshot,
            owner.user_id(),
            conversation_id,
            before_message_id,
            limit,
        )?;
        snapshot.commit()?;
        Ok(page)
    }
}

fn phone_page(
    db: &Connection,
    user: &str,
    conversation_id: &str,
    before: &str,
    limit: i64,
) -> Result<PhoneHistoryPage, PhoneHistoryError> {
    // Existing resolve_conversation_id is a single owner-scoped alias lookup.
    let canonical: Option<String> = db
        .query_row(
            "SELECT canonical_id FROM phone_conversation_aliases WHERE user_id=?1 AND old_id=?2",
            params![user, conversation_id],
            |r| r.get(0),
        )
        .optional()?;
    let conversation_id = canonical.unwrap_or_else(|| conversation_id.to_owned());
    if !(1..=100).contains(&limit) || before.is_empty() || before.chars().count() > 256 {
        return Err(PhoneHistoryError::InvalidCursor);
    }
    let source: Option<String> = db
        .query_row(
            "SELECT source FROM conversations WHERE user_id=?1 AND id=?2",
            params![user, conversation_id],
            |r| r.get(0),
        )
        .optional()?;
    match source.as_deref() {
        None => return Err(PhoneHistoryError::ConversationNotFound),
        Some("phone") => (),
        _ => return Err(PhoneHistoryError::NotPhone),
    }
    let anchor: Option<f64> = db
        .query_row(
            "SELECT received_at FROM messages WHERE user_id=?1 AND conversation_id=?2
             AND source='phone' AND message_id=?3 AND deleted_at IS NULL",
            params![user, conversation_id, before],
            |r| r.get(0),
        )
        .optional()?;
    let anchor = anchor.ok_or(PhoneHistoryError::AnchorNotFound)?;
    let mut messages: Vec<PhoneHistoryMessage> = {
        // Match the established phone ordering, including same-timestamp IDs,
        // and exclude deleted rows. The selected conversation determines scope.
        let mut stmt = db.prepare(
            "SELECT source,message_id,sender,body,direction,received_at,seen_at,edited_at,provider_read
             FROM messages WHERE user_id=?1 AND conversation_id=?2 AND deleted_at IS NULL
             AND (received_at<?3 OR (received_at=?3 AND message_id<?4))
             ORDER BY received_at DESC,message_id DESC LIMIT ?5",
        )?;
        let rows = stmt.query_map(params![user, conversation_id, anchor, before, limit], |r| {
            Ok(PhoneHistoryMessage {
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
    {
        let mut stmt = db.prepare(
            "SELECT idx,kind,content_type,filename,size,src,attachment_id,provider_ref,
                    transcript,transcription_status,transcription_model,provider_media_id
             FROM message_attachments WHERE user_id=?1 AND source=?2 AND message_id=?3 ORDER BY idx",
        )?;
        for message in &mut messages {
            let rows = stmt.query_map(params![user, message.source, message.message_id], |r| {
                Ok(PhoneHistoryAttachment {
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
    }
    let (oldest_id, has_more) = if let Some(first) = messages.first() {
        let more = db
            .query_row(
                "SELECT 1 FROM messages WHERE user_id=?1 AND conversation_id=?2 AND deleted_at IS NULL
                 AND (received_at<?3 OR (received_at=?3 AND message_id<?4)) LIMIT 1",
                params![user, conversation_id, first.received_at, first.message_id],
                |r| r.get::<_, i64>(0),
            )
            .optional()?
            .is_some();
        (first.message_id.clone(), more)
    } else {
        (String::new(), false)
    };
    Ok(PhoneHistoryPage {
        conversation_id,
        messages,
        oldest_id,
        has_more,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> ReadStore {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE phone_conversation_aliases (user_id TEXT NOT NULL,old_id TEXT NOT NULL,
              canonical_id TEXT NOT NULL,PRIMARY KEY(user_id,old_id));
             CREATE TABLE conversations (user_id TEXT NOT NULL,id TEXT NOT NULL,source TEXT NOT NULL,
              PRIMARY KEY(user_id,id));
             CREATE TABLE messages (user_id TEXT NOT NULL,source TEXT NOT NULL,message_id TEXT NOT NULL,
              conversation_id TEXT NOT NULL,sender TEXT NOT NULL,body TEXT NOT NULL,direction TEXT NOT NULL,
              received_at REAL NOT NULL,seen_at REAL,edited_at REAL,provider_read INTEGER,deleted_at REAL,
              PRIMARY KEY(user_id,source,message_id));
             CREATE TABLE message_attachments (user_id TEXT NOT NULL,source TEXT NOT NULL,message_id TEXT NOT NULL,
              idx INTEGER NOT NULL,kind TEXT NOT NULL,content_type TEXT NOT NULL,filename TEXT NOT NULL,
              size INTEGER,src TEXT,attachment_id TEXT,provider_ref TEXT,transcript TEXT,
              transcription_status TEXT,transcription_model TEXT,provider_media_id TEXT,
              PRIMARY KEY(user_id,source,message_id,idx));
             INSERT INTO conversations VALUES ('fixture-a','canonical','phone'),('fixture-a','other','phone'),
              ('fixture-a','not-phone','sms'),('fixture-b','canonical','phone'),('fixture-b','foreign','phone');
             INSERT INTO phone_conversation_aliases VALUES ('fixture-a','old','canonical'),('fixture-b','old','foreign'),
              ('fixture-b','only-other','foreign');
             INSERT INTO messages VALUES ('fixture-b','phone','call-199','canonical','foreign','foreign', 'incoming',100,NULL,NULL,NULL,NULL),
              ('fixture-a','phone','other-id','other','fixture','other','incoming',1,NULL,NULL,NULL,NULL),
              ('fixture-a','phone','deleted','canonical','fixture','deleted','incoming',1,NULL,NULL,NULL,2),
              ('fixture-a','sms','wrong-source','canonical','fixture','wrong source anchor','incoming',300,NULL,NULL,NULL,NULL);"
        ).unwrap();
        for n in 0..225 {
            db.execute("INSERT INTO messages VALUES (?1,'phone',?2,'canonical','fixture',?3,'incoming',?4,NULL,NULL,0,NULL)",
                params!["fixture-a",format!("call-{n:03}"),format!("строка {n} 😀"),(n/2+1) as f64]).unwrap();
        }
        db.execute_batch(
            "INSERT INTO message_attachments VALUES
             ('fixture-a','phone','call-199',1,'audio','audio/wav','fixture.wav',32,NULL,'fixture-audio',NULL,'пример',NULL,NULL,NULL),
             ('fixture-a','phone','call-199',0,'file','text/plain','fixture.txt',NULL,NULL,NULL,NULL,NULL,NULL,NULL,NULL),
             ('fixture-b','phone','call-199',0,'audio','audio/wav','foreign.wav',NULL,NULL,NULL,NULL,NULL,NULL,NULL,NULL),
             ('fixture-a','sms','call-199',0,'audio','audio/wav','different-source.wav',NULL,NULL,NULL,NULL,NULL,NULL,NULL,NULL);
             PRAGMA query_only=ON;"
        ).unwrap();
        ReadStore { connection: db }
    }

    #[test]
    fn exact_paging_alias_owner_attachment_order_and_read_only() {
        let store = fixture();
        let owner = AdmittedOwner::from_admission("fixture-a").unwrap();
        let first = store
            .phone_history_page(&owner, "old", "call-200", 100)
            .unwrap();
        assert_eq!(first.conversation_id, "canonical");
        assert_eq!(first.oldest_id, "call-100");
        assert!(first.has_more);
        assert_eq!(
            first
                .messages
                .iter()
                .map(|m| m.message_id.clone())
                .collect::<Vec<_>>(),
            (100..200)
                .map(|n| format!("call-{n:03}"))
                .collect::<Vec<_>>()
        );
        let last = first.messages.last().unwrap();
        assert_eq!(last.body, "строка 199 😀");
        assert_eq!(last.provider_read, Some(0));
        assert_eq!(last.seen_at, None);
        assert_eq!(
            last.attachments
                .iter()
                .map(|a| a.filename.as_str())
                .collect::<Vec<_>>(),
            vec!["fixture.txt", "fixture.wav"]
        );
        assert_eq!(last.attachments[1].transcript.as_deref(), Some("пример"));
        assert_eq!(last.attachments[1].provider_media_id, None);
        let second = store
            .phone_history_page(&owner, "canonical", &first.oldest_id, 100)
            .unwrap();
        assert_eq!(second.oldest_id, "call-000");
        assert!(!second.has_more);
        assert_eq!(second.messages.len(), 100);
        assert_eq!(second.messages.last().unwrap().message_id, "call-099");
        let empty = store
            .phone_history_page(&owner, "canonical", "call-000", 100)
            .unwrap();
        assert!(empty.messages.is_empty());
        assert_eq!(empty.oldest_id, "");
        assert!(!empty.has_more);
    }

    #[test]
    fn refuses_wrong_owner_source_cursor_and_bounds_without_fallback() {
        let store = fixture();
        let owner = AdmittedOwner::from_admission("fixture-a").unwrap();
        let other = AdmittedOwner::from_admission("fixture-b").unwrap();
        assert!(matches!(
            store.phone_history_page(&owner, "only-other", "call-199", 100),
            Err(PhoneHistoryError::ConversationNotFound)
        ));
        assert!(matches!(
            store.phone_history_page(&other, "old", "call-199", 100),
            Err(PhoneHistoryError::AnchorNotFound)
        ));
        assert!(matches!(
            store.phone_history_page(&owner, "not-phone", "call-199", 100),
            Err(PhoneHistoryError::NotPhone)
        ));
        for cursor in ["deleted", "wrong-source", "other-id", "missing"] {
            assert!(matches!(
                store.phone_history_page(&owner, "canonical", cursor, 100),
                Err(PhoneHistoryError::AnchorNotFound)
            ));
        }
        for limit in [0, -1, 101] {
            assert!(matches!(
                store.phone_history_page(&owner, "canonical", "call-199", limit),
                Err(PhoneHistoryError::InvalidCursor)
            ));
        }
        for cursor in ["".to_owned(), "я".repeat(257)] {
            assert!(matches!(
                store.phone_history_page(&owner, "canonical", &cursor, 100),
                Err(PhoneHistoryError::InvalidCursor)
            ));
        }
        assert!(store
            .phone_history_page(&owner, "canonical", "call-199", 1)
            .is_ok());
    }
    #[test]
    fn missing_schema_is_storage_error_not_missing_owned_row() {
        let store = ReadStore {
            connection: Connection::open_in_memory().unwrap(),
        };
        let owner = AdmittedOwner::from_admission("fixture-a").unwrap();
        assert!(matches!(
            store.phone_history_page(&owner, "fixture", "call-1", 10),
            Err(PhoneHistoryError::Storage(_))
        ));
    }
}
