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
