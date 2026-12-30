//! Private mirror of GET /v1/source-cursors/{source}. The legacy route
//! applies its existing outer principal/scope gate, not a local send/read
//! capability check. No new grant, route, cursor mutation, or provider call.
//! The real authority must bind the exact raw target and selected source.
//! There is no production constructor for that fact in this module.
use crate::{private_read_target::parse_read_target, AdmittedOwner, ReadStore};
use rusqlite::{params, params_from_iter, types::Value as SqlValue, OptionalExtension};
use serde_json::{json, Value};

#[derive(Debug)]
enum SourceCursorError {
    AdmissionUnavailable,
    ScopeMismatch,
    InvalidTarget,
    SourceRequired,
    Storage(rusqlite::Error),
}

impl From<rusqlite::Error> for SourceCursorError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error)
    }
}

/// Existing verified direct-owner selection and same opened store. This is
/// not a claim from a path/query or a capability inferred from a DB row.
struct AdmittedSourceCursor<'s, 'a, 'r> {
    store: &'s ReadStore,
    owner: &'a AdmittedOwner<'a>,
    method: &'r str,
    raw_target: &'r str,
    decoded_source: &'r str,
}

// Python unquote (not unquote_plus): exactly one pass, no slash stripping,
// no lowercasing. Invalid escapes stay literal, invalid UTF-8 is replaced.
fn decode_source(path: &str) -> Option<String> {
    let source = path.strip_prefix("/v1/source-cursors/")?;
    let bytes = source.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(a), Some(b)) = (
                (bytes[i + 1] as char).to_digit(16),
                (bytes[i + 2] as char).to_digit(16),
            ) {
                decoded.push((a * 16 + b) as u8);
                i += 3;
                continue;
            }
        }
        decoded.push(bytes[i]);
        i += 1;
    }
    Some(
        String::from_utf8_lossy(&decoded)
            .trim_matches(|c: char| c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c))
            .to_owned(),
    )
}

impl ReadStore {
    fn source_cursor_metadata(
        &self,
        method: &str,
        raw_target: &str,
        fact: Option<AdmittedSourceCursor<'_, '_, '_>>,
    ) -> Result<Value, SourceCursorError> {
        // Outer authority first, including exact raw target/query identity.
        // Neither parsing nor a store lookup implies an admitted selection.
        let fact = fact.ok_or(SourceCursorError::AdmissionUnavailable)?;
        if method != "GET"
            || fact.method != method
            || fact.raw_target != raw_target
            || !std::ptr::eq(fact.store, self)
        {
            return Err(SourceCursorError::ScopeMismatch);
        }
        let target = parse_read_target(raw_target).map_err(|_| SourceCursorError::InvalidTarget)?;
        let source = decode_source(target.path).ok_or(SourceCursorError::InvalidTarget)?;
        if source != fact.decoded_source {
            return Err(SourceCursorError::ScopeMismatch);
        }
        if source.is_empty() {
            return Err(SourceCursorError::SourceRequired);
        }

        let snapshot = self.connection.unchecked_transaction()?;
        let cursor: Option<String> = snapshot
            .query_row(
                "SELECT value FROM user_preferences WHERE user_id=?1 AND key=?2",
                params![fact.owner.user_id(), format!("source_cursor:{source}")],
                |r| r.get(0),
            )
            .optional()?;
        // Exact legacy _source_filter: aliases select the conversation's
        // source, not the message source; the preference key itself remains
        // the original case-sensitive selected source. Recent IDs include
        // read/outgoing/deleted messages, and no dedup or alias exclusion.
        let mut values = vec![SqlValue::Text(fact.owner.user_id().to_owned())];
        let filter = match source.as_str() {
            "mail" | "email" | "gmail" =>
                " AND (c.source IN ('mail','email','gmail') OR c.source LIKE 'gmail:%' OR c.source LIKE 'email:%')",
            "matrix" => " AND (c.source='matrix' OR c.source LIKE 'matrix:%')",
            _ => {
                values.push(SqlValue::Text(source.clone()));
                " AND c.source=?"
            }
        };
        let sql = format!(
            "SELECT m.message_id FROM messages m JOIN conversations c
             ON c.user_id=m.user_id AND c.id=m.conversation_id
             WHERE m.user_id=? {filter}
             ORDER BY m.received_at DESC LIMIT 500"
        );
        let recent = {
            let mut statement = snapshot.prepare(&sql)?;
            let rows = statement.query_map(params_from_iter(values), |r| r.get::<_, String>(0))?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        };
        snapshot.commit()?;
        // Absent preference is JSON null; a stored empty string is distinct.
        // This is the exact body only, not a public HTTP response.
        Ok(json!({"source": source, "cursor": cursor, "recent_message_ids": recent}))
    }
}

#[cfg(test)]
#[path = "source_cursor_read_tests.rs"]
mod tests;
