//! Exact/fuzzy text search final live display-row read. Candidate index data
//! supplies an ordered list of locators, not display content or authority.
//! No semantic hash/refresh effects, attachment reads, credentials, listener or
//! provider navigation. The caller must supply already-admitted owner/scope.
use crate::{AdmittedOwner, ReadStore};
use rusqlite::params;
use serde_json::json;
use std::collections::HashSet;

const MAX_PAGE: usize = 200;

pub(crate) struct SearchFinalScope<'a> {
    pub(crate) source: Option<&'a str>,
    pub(crate) account_ref: Option<&'a str>,
    /// Already normalized caller-authorized conversation filter. None means
    /// absent filter; empty Some refuses rather than becoming owner-wide.
    pub(crate) conversation_ids: Option<&'a [&'a str]>,
}

pub(crate) struct SearchFinalLocator<'a> {
    pub(crate) document_id: i64,
    pub(crate) message_rowid: i64,
    pub(crate) source: &'a str,
    pub(crate) account_ref: &'a str,
    pub(crate) conversation_id: &'a str,
    pub(crate) message_id: &'a str,
}

#[derive(Debug, PartialEq)]
pub(crate) struct SearchFinalRow {
    pub(crate) admitted_owner: String,
    // Only internal normalized-live evidence; not additional public fields.
    pub(crate) body_present: bool,
    pub(crate) message_sender: Option<String>,
    pub(crate) document_id: i64,
    pub(crate) conversation_id: String,
    pub(crate) message_rowid: i64,
    pub(crate) message_id: String,
    pub(crate) body: String,
    pub(crate) received_at: Option<f64>,
    pub(crate) source: String,
    pub(crate) sender: String,
    pub(crate) account_ref: String,
    pub(crate) peer_id: String,
    pub(crate) conversation_kind: String,
    pub(crate) direction: String,
    pub(crate) provider_thread_id: String,
    pub(crate) provider_reply_to: String,
    pub(crate) sender_name: String,
    pub(crate) peer_username: String,
    pub(crate) display_name: String,
}

#[derive(Debug)]
pub(crate) enum SearchFinalError {
    InvalidScopeOrLocators,
    Storage(rusqlite::Error),
}

impl From<rusqlite::Error> for SearchFinalError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error)
    }
}
fn python_space(c: char) -> bool {
    c.is_whitespace() || matches!(c, '\u{1c}'..='\u{1f}')
}

fn valid(scope: &SearchFinalScope<'_>, locators: &[SearchFinalLocator<'_>]) -> bool {
    if scope.source.is_some_and(str::is_empty)
        || scope.account_ref.is_some_and(str::is_empty)
        || scope.conversation_ids.is_some_and(|ids| {
            ids.is_empty()
                || ids.len() > 100
                || ids
                    .iter()
                    .any(|id| id.is_empty() || id.trim_matches(python_space) != *id)
        })
        || locators.len() > MAX_PAGE
    {
        return false;
    }
    let mut docs = HashSet::new();
    let mut rows = HashSet::new();
    locators.iter().all(|l| {
        !l.conversation_id.is_empty()
            && !l.source.is_empty()
            && docs.insert(l.document_id)
            && rows.insert(l.message_rowid)
    })
}

/// Exact existing MESSAGE_SELECT public fields and _message_scope predicates.
/// Extra locator correlation refuses stale/reused index identity or corrupt
/// mixed-source association, rather than returning an unrelated live message.
const QUERY: &str = "SELECT d.id,c.id,d.message_rowid,
 m.message_id,m.body,m.received_at,c.source,c.sender,c.account_ref,c.peer_id,
 c.conversation_kind,m.direction,m.provider_thread_id,m.provider_reply_to,'' AS sender_name,
 COALESCE(p.username,'') AS peer_username,
 COALESCE(NULLIF((SELECT name FROM contact_names x WHERE x.user_id=c.user_id
   AND x.source=c.source AND x.sender=c.sender AND x.is_explicit=1),''),
   NULLIF(trim(COALESCE(p.first_name,'')||' '||COALESCE(p.last_name,'')),''),
   NULLIF('@'||p.username,'@'),NULLIF(p.phone,''),NULLIF(n.name,''),'') AS display_name,m.sender
 FROM json_each(?2) loc
 CROSS JOIN search_documents d ON d.id=json_extract(loc.value,'$[0]')
 JOIN conversations c ON c.id=d.conversation_id AND c.user_id=d.user_id
 JOIN messages m ON m.rowid=d.message_rowid AND m.user_id=d.user_id
 LEFT JOIN search_profiles p ON p.user_id=c.user_id AND p.conversation_id=c.id
 LEFT JOIN contact_names n ON n.user_id=c.user_id AND n.source=c.source AND n.sender=
  CASE WHEN c.source IN ('max','phone','vk','yandex') AND c.account_ref!='' AND c.peer_id!=''
  THEN 'chat:'||c.account_ref||':'||c.peer_id ELSE c.sender END
 WHERE d.user_id=?1 AND m.user_id=?1 AND d.kind='message' AND m.deleted_at IS NULL
 AND m.conversation_id=c.id
 AND NOT EXISTS (SELECT 1 FROM phone_conversation_aliases a WHERE a.user_id=c.user_id AND a.old_id=c.id)
 AND d.message_rowid=json_extract(loc.value,'$[1]')
 AND c.source=json_extract(loc.value,'$[2]') AND m.source=c.source
 AND COALESCE(c.account_ref,'')=json_extract(loc.value,'$[3]')
 AND c.id=json_extract(loc.value,'$[4]') AND m.message_id=json_extract(loc.value,'$[5]')
 AND (?3 IS NULL OR CASE
    WHEN ?3 IN ('mail','email','gmail') THEN
        (c.source IN ('mail','email','gmail') OR c.source LIKE 'gmail:%' OR c.source LIKE 'email:%')
    WHEN ?3='matrix' THEN (c.source='matrix' OR c.source LIKE 'matrix:%')
    ELSE c.source=?3 END)
 AND (?4 IS NULL OR c.account_ref=?4)
 AND (?5 IS NULL OR c.id IN (SELECT value FROM json_each(?5)))
 ORDER BY loc.key";

impl ReadStore {
    /// One bounded SQL statement preserves the selected page order. Missing,
    /// deleted, aliased or mismatched identities are omitted, not backfilled.
    /// No ranking or semantic effects. Caller retains the original admitted
    /// scope and must correlate result IDs before attaching other metadata.
    pub(crate) fn search_final_rows(
        &self,
        owner: &AdmittedOwner<'_>,
        scope: SearchFinalScope<'_>,
        locators: &[SearchFinalLocator<'_>],
    ) -> Result<Vec<SearchFinalRow>, SearchFinalError> {
        if !valid(&scope, locators) {
            return Err(SearchFinalError::InvalidScopeOrLocators);
        }
        if locators.is_empty() {
            return Ok(Vec::new());
        }
        let data: Vec<_> = locators
            .iter()
            .map(|l| {
                json!([
                    l.document_id,
                    l.message_rowid,
                    l.source,
                    l.account_ref,
                    l.conversation_id,
                    l.message_id
                ])
            })
            .collect();
        let loc_json = json!(data).to_string();
        let conv_json = scope.conversation_ids.map(|ids| json!(ids).to_string());
        let mut stmt = self.connection.prepare(QUERY)?;
        let rows = stmt.query_map(
            params![
                owner.user_id(),
                loc_json,
                scope.source,
                scope.account_ref,
                conv_json
            ],
            |r| {
                let optional = |i: usize| -> rusqlite::Result<String> {
                    Ok(r.get::<_, Option<String>>(i)?.unwrap_or_default())
                };
                let body: Option<String> = r.get(4)?;
                Ok(SearchFinalRow {
                    admitted_owner: owner.user_id().to_owned(),
                    body_present: body.is_some(),
                    message_sender: r.get(17)?,
                    document_id: r.get(0)?,
                    conversation_id: r.get(1)?,
                    message_rowid: r.get(2)?,
                    message_id: optional(3)?,
                    body: body.unwrap_or_default(),
                    received_at: r.get(5)?,
                    source: r.get(6)?,
                    sender: r.get(7)?,
                    account_ref: optional(8)?,
                    peer_id: optional(9)?,
                    conversation_kind: optional(10)?,
                    direction: optional(11)?,
                    provider_thread_id: optional(12)?,
                    provider_reply_to: optional(13)?,
                    sender_name: r.get(14)?,
                    peer_username: r.get(15)?,
                    display_name: r.get(16)?,
                })
            },
        )?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;
    use serde_json::Value;

    fn fixture() -> ReadStore {
        let connection = Connection::open_in_memory().unwrap();
        connection
            .execute_batch(include_str!("../tests/fixtures/search_final_rows.sql"))
            .unwrap();
        ReadStore { connection }
    }
    fn text<'a>(v: &'a Value, k: &str) -> &'a str {
        v[k].as_str().unwrap()
    }
    fn row_json(r: SearchFinalRow) -> Value {
        json!({
            "document_id":r.document_id,"conversation_id":r.conversation_id,
            "message_rowid":r.message_rowid,"message_id":r.message_id,"body":r.body,
            "received_at":r.received_at,"source":r.source,"sender":r.sender,
            "account_ref":r.account_ref,"peer_id":r.peer_id,"conversation_kind":r.conversation_kind,
            "direction":r.direction,"provider_thread_id":r.provider_thread_id,
            "provider_reply_to":r.provider_reply_to,"sender_name":r.sender_name,
            "peer_username":r.peer_username,"display_name":r.display_name
        })
    }
    fn locator(v: &Value) -> SearchFinalLocator<'_> {
        SearchFinalLocator {
            document_id: v["document_id"].as_i64().unwrap(),
            message_rowid: v["message_rowid"].as_i64().unwrap(),
            source: text(v, "source"),
            account_ref: text(v, "account_ref"),
            conversation_id: text(v, "conversation_id"),
            message_id: text(v, "message_id"),
        }
    }
    #[test]
    fn exact_python_final_rows_and_conservative_identity_checks() {
        let db = fixture();
        let cases: Vec<Value> = [
            include_str!("../tests/fixtures/search_final_rows.json"),
            include_str!("../tests/fixtures/search_final_rows_scope.json"),
            include_str!("../tests/fixtures/search_final_rows_revalidation.json"),
        ]
        .into_iter()
        .flat_map(|fixture| serde_json::from_str::<Vec<Value>>(fixture).unwrap())
        .collect();
        for case in &cases {
            let owner = AdmittedOwner::from_admission(text(case, "owner")).unwrap();
            let ids: Option<Vec<&str>> = case["conversation_ids"]
                .as_array()
                .map(|a| a.iter().map(|v| v.as_str().unwrap()).collect());
            let scope = SearchFinalScope {
                source: case["source"].as_str(),
                account_ref: case["account_ref"].as_str(),
                conversation_ids: ids.as_deref(),
            };
            let locators: Vec<_> = case["locators"]
                .as_array()
                .unwrap()
                .iter()
                .map(locator)
                .collect();
            let rows = db
                .search_final_rows(&owner, scope, &locators)
                .unwrap()
                .into_iter()
                .map(row_json)
                .collect::<Vec<_>>();
            assert_eq!(json!(rows), case["expected_native"], "{}", case["name"]);
        }
    }
    #[test]
    fn invalid_scope_and_duplicate_locators_fail_closed() {
        let db = fixture();
        let owner = AdmittedOwner::from_admission("owner-a").unwrap();
        let scope = SearchFinalScope {
            source: None,
            account_ref: None,
            conversation_ids: Some(&[]),
        };
        assert!(matches!(
            db.search_final_rows(&owner, scope, &[]),
            Err(SearchFinalError::InvalidScopeOrLocators)
        ));
        let v = json!({"document_id":1,"message_rowid":10,"source":"telegram","account_ref":"acc-a","conversation_id":"a","message_id":"m"});
        let scope = SearchFinalScope {
            source: None,
            account_ref: None,
            conversation_ids: None,
        };
        assert!(matches!(
            db.search_final_rows(&owner, scope, &[locator(&v), locator(&v)]),
            Err(SearchFinalError::InvalidScopeOrLocators)
        ));
    }
}
