//! Existing owner-admitted local conversation list query, no provider effects.
//! The caller still owns grant filtering and display/placeholder enrichment.
use crate::{AdmittedOwner, ReadStore};
use rusqlite::{params_from_iter, types::Value};

#[derive(Debug)]
pub(crate) enum ConversationListError {
    InvalidLimit,
    TooManyIds,
    Storage(rusqlite::Error),
}

impl From<rusqlite::Error> for ConversationListError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error)
    }
}

#[derive(Debug, PartialEq)]
pub(crate) struct ConversationListRow {
    pub(crate) id: String,
    pub(crate) source: String,
    pub(crate) sender: String,
    pub(crate) identity_id: Option<String>,
    pub(crate) updated_at: f64,
    pub(crate) account_ref: String,
    pub(crate) peer_id: String,
    pub(crate) preview: Option<String>,
    pub(crate) last_at: Option<f64>,
    pub(crate) unread_count: i64,
    pub(crate) unread_source: String,
    pub(crate) unread_observed_at: Option<f64>,
    pub(crate) display_name: Option<String>,
    // This historical field is explicitly source-wide *within this owner*,
    // not limited to account_ref. Never expose it from a new delegated grant.
    pub(crate) account_last_at: Option<f64>,
}

impl ReadStore {
    /// Store.conversations pure query, bounded for the established callers
    /// (which all use at most 100 results). The optional filters select rows;
    /// they are not a substitute for caller-owned admission/grant policy.
    pub(crate) fn conversations(
        &self,
        owner: &AdmittedOwner<'_>,
        source: Option<&str>,
        exact_source: bool,
        limit: i64,
        account_ref: Option<&str>,
        conversation_ids: Option<&[String]>,
    ) -> Result<Vec<ConversationListRow>, ConversationListError> {
        if let Some(ids) = conversation_ids {
            if ids.is_empty() {
                return Ok(Vec::new());
            }
            if ids.len() > 100 {
                return Err(ConversationListError::TooManyIds);
            }
        }
        if !(1..=100).contains(&limit) {
            return Err(ConversationListError::InvalidLimit);
        }
        let mut filters = String::new();
        let mut values = vec![Value::Text(owner.user_id().to_owned())];
        if let Some(source) = source.filter(|s| !s.is_empty()) {
            match (exact_source, source) {
                (false, "mail" | "email" | "gmail") => filters.push_str(
                    " AND (c.source IN ('mail','email','gmail') OR c.source LIKE 'gmail:%' OR c.source LIKE 'email:%')"
                ),
                (false, "matrix") => filters.push_str(" AND (c.source='matrix' OR c.source LIKE 'matrix:%')"),
                _ => {
                    filters.push_str(" AND c.source=?");
                    values.push(Value::Text(source.to_owned()));
                }
            }
        }
        if let Some(account) = account_ref.filter(|s| !s.is_empty()) {
            filters.push_str(" AND c.account_ref=?");
            values.push(Value::Text(account.to_owned()));
        }
        if let Some(ids) = conversation_ids {
            // Only literal placeholder count enters SQL; all IDs are values.
            filters.push_str(" AND c.id IN (");
            for (index, id) in ids.iter().enumerate() {
                if index != 0 {
                    filters.push(',');
                }
                filters.push('?');
                values.push(Value::Text(id.clone()));
            }
            filters.push(')');
        }
        values.push(Value::Integer(limit));
        // Preserve the established query exactly, including rowid tie-break
        // inside preview and unspecified *outer* ties with equal timestamps
        // and updated_at (do not silently add an ID tie-break here).
        let sql = format!(
            r#"
SELECT c.id,c.source,c.sender,c.identity_id,c.updated_at,c.account_ref,c.peer_id,
                       (SELECT body FROM messages WHERE user_id=c.user_id AND conversation_id=c.id AND deleted_at IS NULL
                        ORDER BY received_at DESC,rowid DESC LIMIT 1) AS preview,
                       (SELECT received_at FROM messages WHERE user_id=c.user_id AND conversation_id=c.id AND deleted_at IS NULL
                        ORDER BY received_at DESC,rowid DESC LIMIT 1) AS last_at,
                       COALESCE(
                        CASE WHEN c.source='telegram' THEN trs.unread_count END,
                        (SELECT COUNT(*) FROM messages WHERE user_id=c.user_id
                         AND conversation_id=c.id AND direction='incoming' AND deleted_at IS NULL
                         AND COALESCE(provider_read,seen_at IS NOT NULL)=0)) AS unread_count,
                       CASE WHEN c.source='telegram' AND trs.unread_count IS NOT NULL
                         THEN 'telegram' ELSE 'local_mirror' END AS unread_source,
                       trs.unread_observed_at AS unread_observed_at,
                       CASE WHEN c.source='telegram' AND c.account_ref LIKE 'telegram:%'
                                  AND c.peer_id=substr(c.account_ref,10) THEN 'Избранное'
                         WHEN c.source='telegram' THEN COALESCE(
                           NULLIF((SELECT name FROM contact_names WHERE user_id=c.user_id
                            AND source=c.source AND sender=c.sender AND is_explicit=1),''),
                           NULLIF(trim(COALESCE(sp.first_name,'')||' '||COALESCE(sp.last_name,'')),''),
                           NULLIF('@'||sp.username,'@'), NULLIF(sp.phone,''),
                           NULLIF((SELECT name FROM contact_names WHERE user_id=c.user_id
                            AND source=c.source AND sender=c.sender),''),
                           NULLIF(linked.display_name,''), NULLIF(c.sender,''))
                         ELSE COALESCE(
                           NULLIF((SELECT name FROM contact_names WHERE user_id=c.user_id
                            AND source=c.source AND sender=
                              CASE WHEN c.source IN ('max','phone','vk','yandex') AND c.account_ref!='' AND c.peer_id!='' THEN 'chat:'||c.account_ref||':'||c.peer_id ELSE c.sender END),''),
                           NULLIF(trim(COALESCE(sp.first_name,'')||' '||COALESCE(sp.last_name,'')),''),
                           NULLIF('@'||sp.username,'@'), NULLIF(sp.phone,''),
                           NULLIF(c.sender,'')) END AS display_name,
                       (SELECT MAX(m.received_at) FROM messages m
                        WHERE m.user_id=c.user_id AND m.source=c.source) AS account_last_at
                FROM conversations c LEFT JOIN telegram_read_state trs
                  ON trs.user_id=c.user_id AND trs.account_ref=c.account_ref
                  AND trs.peer_id=c.peer_id AND c.source='telegram'
                LEFT JOIN search_profiles sp ON sp.user_id=c.user_id AND sp.conversation_id=c.id
                LEFT JOIN provider_accounts linked ON linked.user_id=c.user_id
                  AND linked.provider='telegram' AND linked.id='telegram:'||c.peer_id
                WHERE c.user_id=? {filters}
                  AND NOT EXISTS (SELECT 1 FROM phone_conversation_aliases a WHERE a.user_id=c.user_id AND a.old_id=c.id)
                ORDER BY last_at DESC, c.updated_at DESC LIMIT ?
        "#
        );
        let mut stmt = self.connection.prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(values), |r| {
            Ok(ConversationListRow {
                id: r.get(0)?,
                source: r.get(1)?,
                sender: r.get(2)?,
                identity_id: r.get(3)?,
                updated_at: r.get(4)?,
                account_ref: r.get(5)?,
                peer_id: r.get(6)?,
                preview: r.get(7)?,
                last_at: r.get(8)?,
                unread_count: r.get(9)?,
                unread_source: r.get(10)?,
                unread_observed_at: r.get(11)?,
                display_name: r.get(12)?,
                account_last_at: r.get(13)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;

    fn fixture() -> ReadStore {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE conversations(user_id TEXT,id TEXT,source TEXT,sender TEXT,identity_id TEXT,
               updated_at REAL,account_ref TEXT,peer_id TEXT,PRIMARY KEY(user_id,id));
             CREATE TABLE messages(user_id TEXT,source TEXT,message_id TEXT,conversation_id TEXT,body TEXT,
               received_at REAL,direction TEXT,deleted_at REAL,provider_read INTEGER,seen_at REAL,
               PRIMARY KEY(user_id,source,message_id));
             CREATE TABLE telegram_read_state(user_id TEXT,account_ref TEXT,peer_id TEXT,unread_count INTEGER,
               unread_observed_at REAL,PRIMARY KEY(user_id,account_ref,peer_id));
             CREATE TABLE contact_names(user_id TEXT,source TEXT,sender TEXT,name TEXT,is_explicit INTEGER,
               PRIMARY KEY(user_id,source,sender));
             CREATE TABLE search_profiles(user_id TEXT,conversation_id TEXT,first_name TEXT,last_name TEXT,
               username TEXT,phone TEXT,PRIMARY KEY(user_id,conversation_id));
             CREATE TABLE provider_accounts(user_id TEXT,id TEXT,provider TEXT,display_name TEXT,
               PRIMARY KEY(user_id,id));
             CREATE TABLE phone_conversation_aliases(user_id TEXT,old_id TEXT,canonical_id TEXT,
               PRIMARY KEY(user_id,old_id));
             INSERT INTO conversations VALUES
               ('a','t-old','telegram','sender-a',NULL,1000,'telegram:10','20'),
               ('a','t-new','telegram','sender-b','identity',1,'telegram:11','20'),
               ('a','saved','telegram','saved-name',NULL,2,'telegram:10','10'),
               ('a','mail','mail','mail',NULL,3,'mail:a','mail'),
               ('a','gmail','gmail:fixture','gmail',NULL,4,'gmail:a','gmail'),
               ('a','matrix','matrix:fixture','matrix',NULL,5,'matrix:a','matrix'),
               ('a','phone','phone','phone',NULL,6,'phone:a','person'),
               ('a','old-phone','phone','old',NULL,7,'phone:a','person'),
               ('a','blank','sms','',NULL,8,'sms:a',''),
               ('b','t-old','telegram','foreign',NULL,1,'telegram:10','20');
             INSERT INTO messages VALUES
               ('a','telegram','t1','t-old','old preview',10,'incoming',NULL,NULL,NULL),
               ('a','telegram','t2','t-new','prior same tick',30,'incoming',NULL,1,NULL),
               ('a','telegram','t3','t-new','latest same tick 😀',30,'outgoing',NULL,NULL,NULL),
               ('a','telegram','t4','t-new','deleted',999,'incoming',1,NULL,NULL),
               ('a','telegram','t5','saved','saved',20,'incoming',NULL,0,1),
               ('a','mail','m1','mail','mail',12,'incoming',NULL,NULL,1),
               ('a','gmail:fixture','g1','gmail','gmail',14,'incoming',NULL,NULL,NULL),
               ('a','matrix:fixture','x1','matrix','matrix',15,'incoming',NULL,NULL,NULL),
               ('a','phone','p1','phone','phone',16,'incoming',NULL,NULL,NULL),
               ('a','phone','p2','old-phone','excluded',1000,'incoming',NULL,NULL,NULL),
               ('b','telegram','foreign','t-old','foreign',5000,'incoming',NULL,NULL,NULL);
             INSERT INTO phone_conversation_aliases VALUES ('a','old-phone','phone'),('b','t-old','foreign');
             INSERT INTO telegram_read_state VALUES ('a','telegram:10','20',77,11),('b','telegram:11','20',999,5000);
             INSERT INTO contact_names VALUES ('a','telegram','sender-a','Explicit',1),
               ('a','telegram','sender-b','Legacy non-explicit',0),('a','phone','chat:phone:a:person','Phone person',1),
               ('b','telegram','sender-b','Foreign name',1);
             INSERT INTO search_profiles VALUES ('a','t-old','Profile','Wins only without explicit','handle',''),
               ('a','t-new','Profile','Name','handle',''),('b','t-new','Foreign','Profile','bad','');
             INSERT INTO provider_accounts VALUES ('a','telegram:20','telegram','Linked fallback');
             PRAGMA query_only=ON;"
        ).unwrap();
        ReadStore { connection: db }
    }

    fn ids(rows: &[ConversationListRow]) -> Vec<&str> {
        rows.iter().map(|r| r.id.as_str()).collect()
    }

    #[test]
    fn exact_preview_unread_name_and_owner_account_filters_before_limit() {
        let store = fixture();
        let owner = AdmittedOwner::from_admission("a").unwrap();
        let rows = store
            .conversations(&owner, Some("telegram"), false, 100, None, None)
            .unwrap();
        assert_eq!(ids(&rows), vec!["t-new", "saved", "t-old"]);
        assert_eq!(rows[0].preview.as_deref(), Some("latest same tick 😀"));
        assert_eq!(rows[0].last_at, Some(30.0));
        assert_eq!(rows[0].identity_id.as_deref(), Some("identity"));
        assert_eq!(rows[0].display_name.as_deref(), Some("Profile Name"));
        assert_eq!(rows[0].unread_count, 0);
        assert_eq!(rows[0].unread_source, "local_mirror");
        assert_eq!(rows[0].unread_observed_at, None);
        // Existing source-wide max includes deleted rows, not foreign owner.
        assert_eq!(rows[0].account_last_at, Some(999.0));
        assert_eq!(rows[1].display_name.as_deref(), Some("Избранное"));
        assert_eq!(rows[1].unread_count, 1);
        assert_eq!(rows[2].display_name.as_deref(), Some("Explicit"));
        assert_eq!(rows[2].unread_count, 77);
        assert_eq!(rows[2].unread_source, "telegram");
        assert_eq!(rows[2].unread_observed_at, Some(11.0));
        let filtered = store
            .conversations(
                &owner,
                Some("telegram"),
                true,
                1,
                Some("telegram:10"),
                Some(&["t-old".into(), "t-old".into()]),
            )
            .unwrap();
        assert_eq!(ids(&filtered), vec!["t-old"]);
    }

    #[test]
    fn source_alias_empty_selection_bounds_and_no_cross_owner_alias() {
        let store = fixture();
        let owner = AdmittedOwner::from_admission("a").unwrap();
        for source in ["mail", "email", "gmail"] {
            assert_eq!(
                ids(&store
                    .conversations(&owner, Some(source), false, 100, None, None)
                    .unwrap()),
                vec!["gmail", "mail"]
            );
        }
        assert_eq!(
            ids(&store
                .conversations(&owner, Some("mail"), true, 100, None, None)
                .unwrap()),
            vec!["mail"]
        );
        assert_eq!(
            ids(&store
                .conversations(&owner, Some("matrix"), false, 100, None, None)
                .unwrap()),
            vec!["matrix"]
        );
        assert!(store
            .conversations(&owner, Some("matrix"), true, 100, None, None)
            .unwrap()
            .is_empty());
        let phone = store
            .conversations(&owner, Some("phone"), false, 100, None, None)
            .unwrap();
        assert_eq!(ids(&phone), vec!["phone"]);
        assert_eq!(phone[0].display_name.as_deref(), Some("Phone person"));
        let all = store
            .conversations(&owner, Some(""), true, 100, Some(""), None)
            .unwrap();
        assert_eq!(
            ids(&all),
            vec!["t-new", "saved", "phone", "matrix", "gmail", "mail", "t-old", "blank"]
        );
        assert_eq!(all.last().unwrap().preview, None);
        assert_eq!(all.last().unwrap().display_name, None);
        let foreign = AdmittedOwner::from_admission("b").unwrap();
        assert!(store
            .conversations(&foreign, None, false, 100, None, None)
            .unwrap()
            .is_empty());
        assert!(store
            .conversations(&owner, None, false, 100, None, Some(&[]))
            .unwrap()
            .is_empty());
        assert!(matches!(
            store.conversations(&owner, None, false, 100, None, Some(&vec!["x".into(); 101])),
            Err(ConversationListError::TooManyIds)
        ));
        for limit in [0, -1, 101] {
            assert!(matches!(
                store.conversations(&owner, None, false, limit, None, None),
                Err(ConversationListError::InvalidLimit)
            ));
        }
        assert!(store
            .conversations(&owner, Some("' OR 1=1 --"), true, 100, None, None)
            .unwrap()
            .is_empty());
    }
    #[test]
    fn missing_schema_is_storage_error_not_empty_owned_list() {
        let store = ReadStore {
            connection: rusqlite::Connection::open_in_memory().unwrap(),
        };
        let owner = AdmittedOwner::from_admission("fixture-owner").unwrap();
        assert!(matches!(
            store.conversations(&owner, None, false, 10, None, None),
            Err(ConversationListError::Storage(_))
        ));
    }
}
