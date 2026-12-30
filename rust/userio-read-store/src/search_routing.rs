//! Scoped search attachment routing metadata: the sole attachment input used
//! by existing Python search._hit. No attachment bytes or unrelated columns,
//! public route, auth constructor or provider effects. The caller supplies the
//! already-admitted owner and exact stored source/message locator.
use crate::{AdmittedOwner, ReadStore};
use rusqlite::params;
use serde_json::{Map, Value};

const MAX_REFS: usize = 4096;
const MAX_REF_BYTES: i64 = 256 * 1024;

#[derive(Debug)]
pub(crate) enum SearchRoutingError {
    Storage(rusqlite::Error),
    Unsupported,
}

impl From<rusqlite::Error> for SearchRoutingError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error)
    }
}

/// Shape is fixed to the exact public projection's existing routing lexemes,
/// not arbitrary provider_ref keys. No raw metadata is returned.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct SearchRouting {
    pub(crate) author_id: String,
    pub(crate) author_name: String,
    pub(crate) author_username: String,
    pub(crate) author_first_name: String,
    pub(crate) author_last_name: String,
    pub(crate) reply_to_message_id: String,
    pub(crate) reply_to_msg_id: String,
    pub(crate) reply_to_top_id: String,
    pub(crate) thread_id: String,
    pub(crate) forum_topic: bool,
    pub(crate) is_exact_account_mention: bool,
    pub(crate) is_reply_to_account: bool,
}

fn lexeme(value: Option<&Value>) -> Result<String, SearchRoutingError> {
    match value {
        None | Some(Value::Null | Value::Bool(false)) => Ok(String::new()),
        Some(Value::Bool(true)) => Ok("True".into()),
        Some(Value::String(s)) => Ok(s.clone()),
        Some(Value::Number(n)) => {
            if let Some(i) = n.as_i64() {
                Ok(if i == 0 { String::new() } else { i.to_string() })
            } else if let Some(i) = n.as_u64() {
                Ok(if i == 0 { String::new() } else { i.to_string() })
            } else if n.as_f64() == Some(0.0) {
                Ok(String::new())
            } else {
                // Python float repr and arbitrary precision integer conversion
                // cannot be inferred from serde_json's binary approximation.
                Err(SearchRoutingError::Unsupported)
            }
        }
        Some(Value::Array(a)) if a.is_empty() => Ok(String::new()),
        Some(Value::Object(o)) if o.is_empty() => Ok(String::new()),
        // Python repr of nonempty arrays/objects is not JSON serialization.
        _ => Err(SearchRoutingError::Unsupported),
    }
}

fn normalize(value: &Map<String, Value>) -> Result<SearchRouting, SearchRoutingError> {
    Ok(SearchRouting {
        author_id: lexeme(value.get("author_id"))?,
        author_name: lexeme(value.get("author_name"))?,
        author_username: lexeme(value.get("author_username"))?,
        author_first_name: lexeme(value.get("author_first_name"))?,
        author_last_name: lexeme(value.get("author_last_name"))?,
        reply_to_message_id: lexeme(value.get("reply_to_message_id"))?,
        reply_to_msg_id: lexeme(value.get("reply_to_msg_id"))?,
        reply_to_top_id: lexeme(value.get("reply_to_top_id"))?,
        thread_id: lexeme(value.get("thread_id"))?,
        forum_topic: value.get("forum_topic") == Some(&Value::Bool(true)),
        is_exact_account_mention: value.get("is_exact_account_mention") == Some(&Value::Bool(true)),
        is_reply_to_account: value.get("is_reply_to_account") == Some(&Value::Bool(true)),
    })
}

fn candidate(raw: &str) -> Result<Option<SearchRouting>, SearchRoutingError> {
    let trimmed = raw.trim_matches([' ', '\t', '\r', '\n']);
    // These are demonstrably empty/non-object or invalid in Python as well.
    // Python accepts NaN/Infinity as non-object roots.
    if trimmed.is_empty() || matches!(trimmed, "NaN" | "Infinity" | "-Infinity") {
        return Ok(None);
    }
    let first = trimmed.as_bytes()[0];
    if !matches!(
        first,
        b'{' | b'[' | b'"' | b'-' | b'0'..=b'9' | b't' | b'f' | b'n' | b'N' | b'I'
    ) {
        return Ok(None);
    }
    // A generic serde_json parse failure is not proof of invalid Python JSON:
    // e.g. lone surrogate, nested nonfinite numbers, arbitrary precision or
    // nesting limits. Refuse rather than skip a possibly first-valid object.
    // Ordinary obviously invalid initial tokens above are safely skipped.
    let parsed: Value = serde_json::from_str(raw).map_err(|_| SearchRoutingError::Unsupported)?;
    match parsed {
        Value::Object(map) if !map.is_empty() => normalize(&map).map(Some),
        _ => Ok(None),
    }
}

impl ReadStore {
    /// Existing first nonempty telegram_routing object in attachment idx order.
    /// Only the exact scoped routing ref is selected; no raw output. Bounds
    /// refuse unsupported input rather than selecting a later object or
    /// returning an apparently missing author. No database or caller-owned
    /// identifier is inferred from this metadata.
    pub(crate) fn search_routing(
        &self,
        owner: &AdmittedOwner<'_>,
        source: &str,
        message_id: &str,
    ) -> Result<SearchRouting, SearchRoutingError> {
        let mut stmt = self.connection.prepare(
            "SELECT typeof(provider_ref), length(CAST(provider_ref AS BLOB)),
                CASE WHEN typeof(provider_ref)='text'
                     AND length(CAST(provider_ref AS BLOB))<=?4 THEN provider_ref END
             FROM message_attachments
             WHERE user_id=?1 AND source=?2 AND message_id=?3 AND kind='telegram_routing'
             ORDER BY idx LIMIT ?5",
        )?;
        let mut rows = stmt.query(params![
            owner.user_id(),
            source,
            message_id,
            MAX_REF_BYTES,
            (MAX_REFS + 1) as i64
        ])?;
        let mut count = 0;
        while let Some(row) = rows.next()? {
            count += 1;
            if count > MAX_REFS {
                return Err(SearchRoutingError::Unsupported);
            }
            let kind: String = row.get(0)?;
            if kind == "null" {
                continue;
            }
            let length: Option<i64> = row.get(1)?;
            if kind != "text" || !length.is_some_and(|n| (0..=MAX_REF_BYTES).contains(&n)) {
                return Err(SearchRoutingError::Unsupported);
            }
            let raw: String = row.get(2)?;
            if let Some(result) = candidate(&raw)? {
                return Ok(result);
            }
        }
        Ok(SearchRouting::default())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;

    #[test]
    fn exact_scoped_reference_and_explicit_refusal() {
        let connection = Connection::open_in_memory().unwrap();
        connection
            .execute_batch(include_str!("../tests/fixtures/search_routing.sql"))
            .unwrap();
        let db = ReadStore { connection };
        let cases: Value =
            serde_json::from_str(include_str!("../tests/fixtures/search_routing.json")).unwrap();
        for case in cases.as_array().unwrap() {
            let owner = AdmittedOwner::from_admission(case["owner"].as_str().unwrap()).unwrap();
            let result = db.search_routing(
                &owner,
                case["source"].as_str().unwrap(),
                case["message"].as_str().unwrap(),
            );
            if case["native_refuses"].as_bool().unwrap() {
                assert!(
                    matches!(result, Err(SearchRoutingError::Unsupported)),
                    "{}",
                    case["name"]
                );
            } else {
                let value = result.unwrap();
                let expected = &case["expected"];
                assert_eq!(
                    value.author_id,
                    expected["author_id"].as_str().unwrap(),
                    "{}",
                    case["name"]
                );
                assert_eq!(
                    value.author_name,
                    expected["author_name"].as_str().unwrap(),
                    "{}",
                    case["name"]
                );
                assert_eq!(
                    value.author_username,
                    expected["author_username"].as_str().unwrap(),
                    "{}",
                    case["name"]
                );
                assert_eq!(
                    value.author_first_name,
                    expected["author_first_name"].as_str().unwrap(),
                    "{}",
                    case["name"]
                );
                assert_eq!(
                    value.author_last_name,
                    expected["author_last_name"].as_str().unwrap(),
                    "{}",
                    case["name"]
                );
                assert_eq!(
                    value.reply_to_message_id,
                    expected["reply_to_message_id"].as_str().unwrap(),
                    "{}",
                    case["name"]
                );
                assert_eq!(
                    value.reply_to_msg_id,
                    expected["reply_to_msg_id"].as_str().unwrap(),
                    "{}",
                    case["name"]
                );
                assert_eq!(
                    value.reply_to_top_id,
                    expected["reply_to_top_id"].as_str().unwrap(),
                    "{}",
                    case["name"]
                );
                assert_eq!(
                    value.thread_id,
                    expected["thread_id"].as_str().unwrap(),
                    "{}",
                    case["name"]
                );
                assert_eq!(
                    value.forum_topic,
                    expected["forum_topic"].as_bool().unwrap(),
                    "{}",
                    case["name"]
                );
                assert_eq!(
                    value.is_exact_account_mention,
                    expected["is_exact_account_mention"].as_bool().unwrap(),
                    "{}",
                    case["name"]
                );
                assert_eq!(
                    value.is_reply_to_account,
                    expected["is_reply_to_account"].as_bool().unwrap(),
                    "{}",
                    case["name"]
                );
            }
        }
    }

    #[test]
    fn bounded_refusal_and_storage_failure_not_empty_success() {
        let connection = Connection::open_in_memory().unwrap();
        connection
            .execute_batch(include_str!("../tests/fixtures/search_routing.sql"))
            .unwrap();
        let db = ReadStore { connection };
        let owner = AdmittedOwner::from_admission("owner-a").unwrap();
        db.connection.execute("INSERT INTO message_attachments(user_id,source,message_id,idx,kind,content_type,filename,provider_ref) VALUES ('owner-a','telegram','oversize',0,'telegram_routing','','',?1)",
            params!["x".repeat(MAX_REF_BYTES as usize+1)]).unwrap();
        assert!(matches!(
            db.search_routing(&owner, "telegram", "oversize"),
            Err(SearchRoutingError::Unsupported)
        ));
        db.connection.execute_batch("WITH RECURSIVE seq(x) AS (SELECT 0 UNION ALL SELECT x+1 FROM seq WHERE x<4096)
            INSERT INTO message_attachments(user_id,source,message_id,idx,kind,content_type,filename,provider_ref)
            SELECT 'owner-a','telegram','too-many',x,'telegram_routing','','','{}' FROM seq").unwrap();
        assert!(matches!(
            db.search_routing(&owner, "telegram", "too-many"),
            Err(SearchRoutingError::Unsupported)
        ));
        db.connection
            .execute_batch("DROP TABLE message_attachments")
            .unwrap();
        assert!(matches!(
            db.search_routing(&owner, "telegram", "message"),
            Err(SearchRoutingError::Storage(_))
        ));
    }
}

const MAX_BATCH_MESSAGES: usize = 200;
const MAX_BATCH_REFS: usize = 8192;
const MAX_BATCH_BYTES: i64 = 8 * 1024 * 1024;

/// Selected already-admitted live locator; no authority or attachment key
/// from the request can be constructed here.
pub(crate) struct SearchRoutingLocator<'a> {
    pub(crate) source: &'a str,
    pub(crate) message_id: &'a str,
}

// First cap only narrow index locators, not raw ref payload. The subsequent
// payload budget is calculated from bounded candidates in deterministic slot
// and idx order. Large/invalid refs never enter the returned payload; refs
// after a resolved first object are not parsed. The total scan cap is an
// explicit conservative page refusal, not an apparently empty later result.
const BATCH_QUERY: &str = "WITH selected AS MATERIALIZED (
 SELECT CAST(loc.key AS INTEGER) AS slot,a.rowid AS rid,a.idx AS idx
 FROM json_each(?2) loc CROSS JOIN message_attachments a
 WHERE a.rowid IN (SELECT b.rowid FROM message_attachments b
 WHERE b.user_id=?1 AND b.source=json_extract(loc.value,'$[0]')
 AND b.message_id=json_extract(loc.value,'$[1]') AND b.kind='telegram_routing'
 ORDER BY b.idx LIMIT ?6)
 ORDER BY slot,idx LIMIT ?3
 ), sized AS MATERIALIZED (
 SELECT s.slot,s.idx,s.rid,typeof(a.provider_ref) AS ref_type,
 length(CAST(a.provider_ref AS BLOB)) AS ref_length
 FROM selected s JOIN message_attachments a ON a.rowid=s.rid
 ), bounded AS (
 SELECT *,SUM(CASE WHEN ref_type='text' AND ref_length BETWEEN 0 AND ?4
 THEN ref_length ELSE 0 END) OVER (ORDER BY slot,idx ROWS UNBOUNDED PRECEDING) AS used_bytes
 FROM sized
 )
 SELECT b.slot,b.ref_type,b.ref_length,
 CASE WHEN b.ref_type='text' AND b.ref_length BETWEEN 0 AND ?4 AND b.used_bytes<=?5
 THEN a.provider_ref END
 FROM bounded b JOIN message_attachments a ON a.rowid=b.rid
 ORDER BY b.slot,b.idx";

impl ReadStore {
    /// One scoped routing query for the final eligible page, preserving input
    /// order, exact selected message pairs and per-message first valid object.
    /// No raw output or partial result, no query for an empty page.
    pub(crate) fn search_routing_batch(
        &self,
        owner: &AdmittedOwner<'_>,
        locators: &[SearchRoutingLocator<'_>],
    ) -> Result<Vec<SearchRouting>, SearchRoutingError> {
        if locators.len() > MAX_BATCH_MESSAGES {
            return Err(SearchRoutingError::Unsupported);
        }
        if locators.is_empty() {
            return Ok(Vec::new());
        }
        let mut keys = std::collections::HashSet::new();
        if locators
            .iter()
            .any(|key| key.source.is_empty() || !keys.insert((key.source, key.message_id)))
        {
            return Err(SearchRoutingError::Unsupported);
        }
        let data: Vec<_> = locators
            .iter()
            .map(|key| serde_json::json!([key.source, key.message_id]))
            .collect();
        let loc_json = serde_json::json!(data).to_string();
        let mut statement = self.connection.prepare(BATCH_QUERY)?;
        let mut rows = statement.query(params![
            owner.user_id(),
            loc_json,
            (MAX_BATCH_REFS + 1) as i64,
            MAX_REF_BYTES,
            MAX_BATCH_BYTES,
            (MAX_REFS + 1) as i64
        ])?;
        let mut result: Vec<Option<SearchRouting>> = (0..locators.len()).map(|_| None).collect();
        let mut counts = vec![0usize; locators.len()];
        let mut total = 0usize;
        while let Some(row) = rows.next()? {
            total += 1;
            if total > MAX_BATCH_REFS {
                return Err(SearchRoutingError::Unsupported);
            }
            let slot = usize::try_from(row.get::<_, i64>(0)?)
                .map_err(|_| SearchRoutingError::Unsupported)?;
            if slot >= locators.len() {
                return Err(SearchRoutingError::Unsupported);
            }
            // Exactly the previous per-row short circuit: irrelevant later
            // malformed/oversize candidates cannot change a resolved result.
            if result[slot].is_some() {
                continue;
            }
            counts[slot] += 1;
            if counts[slot] > MAX_REFS {
                return Err(SearchRoutingError::Unsupported);
            }
            let kind: String = row.get(1)?;
            if kind == "null" {
                continue;
            }
            let length: Option<i64> = row.get(2)?;
            if kind != "text" || !length.is_some_and(|n| (0..=MAX_REF_BYTES).contains(&n)) {
                return Err(SearchRoutingError::Unsupported);
            }
            // SQL returns NULL when the page byte budget would be exceeded.
            // Never interpret that as missing/no metadata.
            let raw: Option<String> = row.get(3)?;
            let raw = raw.ok_or(SearchRoutingError::Unsupported)?;
            if let Some(value) = candidate(&raw)? {
                result[slot] = Some(value);
            }
        }
        Ok(result.into_iter().map(Option::unwrap_or_default).collect())
    }
}

#[cfg(test)]
mod batch_tests {
    use super::*;
    use rusqlite::Connection;
    fn fixture() -> ReadStore {
        let connection = Connection::open_in_memory().unwrap();
        connection
            .execute_batch(include_str!("../tests/fixtures/search_routing.sql"))
            .unwrap();
        ReadStore { connection }
    }
    fn key<'a>(source: &'a str, message_id: &'a str) -> SearchRoutingLocator<'a> {
        SearchRoutingLocator { source, message_id }
    }
    #[test]
    fn supported_batch_equals_prior_per_row_in_exact_input_order() {
        let db = fixture();
        let owner = AdmittedOwner::from_admission("owner-a").unwrap();
        let foreign = AdmittedOwner::from_admission("owner-b").unwrap();
        for owner in [&owner, &foreign] {
            let keys = [
                key("vk", "message"),
                key("telegram", "unknown-first"),
                key("telegram", "message"),
                key("telegram", "foreign-only"),
                key("telegram", "duplicate"),
                key("telegram", "other-message"),
                key("telegram", "nonexistent"),
                key("telegram", "numeric-zero"),
                key("telegram", "missing"),
            ];
            let expected: Vec<_> = keys
                .iter()
                .map(|k| db.search_routing(owner, k.source, k.message_id).unwrap())
                .collect();
            assert_eq!(db.search_routing_batch(owner, &keys).unwrap(), expected);
        }
        assert!(db.search_routing_batch(&owner, &[]).unwrap().is_empty());
    }
    #[test]
    fn first_object_short_circuits_trailing_invalid_but_needed_error_refuses_page() {
        let db = fixture();
        let owner = AdmittedOwner::from_admission("owner-a").unwrap();
        db.connection.execute("INSERT INTO message_attachments(user_id,source,message_id,idx,kind,content_type,filename,provider_ref) VALUES ('owner-a','telegram','message',100,'telegram_routing','','','{bad}')",[]).unwrap();
        let keys = [key("telegram", "message"), key("telegram", "duplicate")];
        assert_eq!(
            db.search_routing_batch(&owner, &keys).unwrap(),
            keys.iter()
                .map(|k| db.search_routing(&owner, k.source, k.message_id).unwrap())
                .collect::<Vec<_>>()
        );
        for malformed in [
            "complex",
            "float",
            "ambiguous-json",
            "nested-nonfinite",
            "bigint",
        ] {
            assert!(matches!(
                db.search_routing_batch(
                    &owner,
                    &[key("telegram", "message"), key("telegram", malformed)]
                ),
                Err(SearchRoutingError::Unsupported)
            ));
        }
        assert!(matches!(
            db.search_routing_batch(
                &owner,
                &[key("telegram", "message"), key("telegram", "message")]
            ),
            Err(SearchRoutingError::Unsupported)
        ));
    }
    #[test]
    fn total_bounds_are_explicit_and_never_partial() {
        let db = fixture();
        let owner = AdmittedOwner::from_admission("owner-a").unwrap();
        db.connection.execute_batch("WITH RECURSIVE seq(x) AS (SELECT 0 UNION ALL SELECT x+1 FROM seq WHERE x<2730)
            INSERT INTO message_attachments(user_id,source,message_id,idx,kind,content_type,filename,provider_ref)
            SELECT 'owner-a','telegram','batch-'||g.value,x,'telegram_routing','','','{}' FROM seq CROSS JOIN json_each('[1,2,3]') g").unwrap();
        assert!(matches!(
            db.search_routing_batch(
                &owner,
                &[
                    key("telegram", "batch-1"),
                    key("telegram", "batch-2"),
                    key("telegram", "batch-3")
                ]
            ),
            Err(SearchRoutingError::Unsupported)
        ));
        let oversized_budget = " ".repeat(MAX_REF_BYTES as usize);
        for i in 0..33 {
            db.connection.execute("INSERT INTO message_attachments(user_id,source,message_id,idx,kind,content_type,filename,provider_ref) VALUES ('owner-a','telegram','byte-budget',?1,'telegram_routing','','',?2)",params![i,&oversized_budget]).unwrap();
        }
        assert!(matches!(
            db.search_routing_batch(&owner, &[key("telegram", "byte-budget")]),
            Err(SearchRoutingError::Unsupported)
        ));
    }
}
