//! Internal, indexed text-only message candidate page. An already admitted
//! owner and validated explicit filters are required. No final search response,
//! live-row verification, attachment lookup, fuzzy/semantic fallback or route.

use crate::{AdmittedOwner, ReadStore};
use rusqlite::{params_from_iter, types::Value as SqlValue};

#[derive(Debug)]
pub(crate) enum ExactTextPageError {
    InvalidScope,
    InvalidPage,
    InvalidTokens,
    UnsupportedUnindexed,
    Storage(rusqlite::Error),
    InvalidCandidate,
}

impl From<rusqlite::Error> for ExactTextPageError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error)
    }
}

/// Existing trusted scope, with explicit absence (whole admitted owner) and
/// an explicit nonempty conversation selection kept distinct. No raw WHERE
/// clauses, inferred identity, or silent widening of malformed filters.
pub(crate) struct ExactTextScope<'s> {
    pub(crate) source: Option<&'s str>,
    pub(crate) account_ref: Option<&'s str>,
    pub(crate) conversation_ids: Option<&'s [&'s str]>,
}

#[derive(Debug, PartialEq)]
pub(crate) struct ExactTextCandidate {
    pub(crate) document_id: i64,
    pub(crate) conversation_id: String,
    pub(crate) message_rowid: i64,
    pub(crate) message_id: String,
    pub(crate) received_at: Option<f64>,
    pub(crate) source: String,
    pub(crate) account_ref: String,
}

fn python_space(c: char) -> bool {
    c.is_whitespace() || matches!(c, '\u{001c}'..='\u{001f}')
}

fn valid_scope_value(value: &str, max_chars: usize) -> bool {
    !value.is_empty()
        && !value.contains('\0')
        && value.chars().count() <= max_chars
        && value.trim_matches(python_space) == value
}

/// Same indexed phrase parameter as search.fts_terms, applied only to already
/// normalized tokens. Quote every token; no caller-supplied MATCH expression.
/// Keep this narrow adapter until shared native FTS-term composition replaces
/// it. Short-only queries intentionally refuse rather than scan the owner.
fn indexed_match(tokens: &[&str]) -> Result<String, ExactTextPageError> {
    if tokens.is_empty() || tokens.len() > 128 {
        return Err(ExactTextPageError::InvalidTokens);
    }
    let mut total = tokens.len() - 1;
    let mut phrases = Vec::new();
    for token in tokens {
        if token.is_empty() || token.contains('\0') || token.chars().any(python_space) {
            return Err(ExactTextPageError::InvalidTokens);
        }
        let length = token.chars().count();
        total = total
            .checked_add(length)
            .ok_or(ExactTextPageError::InvalidTokens)?;
        if total > 256 {
            return Err(ExactTextPageError::InvalidTokens);
        }
        if length >= 3 {
            phrases.push(format!("\"{}\"", token.replace('"', "\"\"")));
        }
    }
    if phrases.is_empty() {
        return Err(ExactTextPageError::UnsupportedUnindexed);
    }
    Ok(phrases.join(" AND "))
}

fn query(
    owner: &AdmittedOwner<'_>,
    scope: &ExactTextScope<'_>,
    tokens: &[&str],
    limit: i64,
    offset: i64,
) -> Result<(String, Vec<SqlValue>), ExactTextPageError> {
    if !(1..=200).contains(&limit) || offset < 0 {
        return Err(ExactTextPageError::InvalidPage);
    }
    if scope.source.is_some_and(|s| !valid_scope_value(s, 256))
        || scope
            .account_ref
            .is_some_and(|s| !valid_scope_value(s, 128))
        || scope.conversation_ids.is_some_and(|ids| {
            ids.is_empty() || ids.len() > 100 || ids.iter().any(|id| !valid_scope_value(id, 128))
        })
    {
        return Err(ExactTextPageError::InvalidScope);
    }
    let terms = indexed_match(tokens)?;
    // Preserve the text-index candidate path, kind/deleted/live identity and
    // alias exclusions. The additional t.user_id constraint keeps matching
    // document selection owner-scoped before the outer owner join. The FTS
    // index is shared, but there is no unindexed/global table scan fallback.
    let mut sql = String::from(
        "SELECT d.id,c.id,d.message_rowid,m.message_id,m.received_at,c.source,c.account_ref
         FROM search_documents d JOIN conversations c ON c.id=d.conversation_id AND c.user_id=d.user_id
         JOIN messages m ON m.rowid=d.message_rowid AND m.user_id=d.user_id
         WHERE d.id IN (SELECT t.id FROM search_fts f CROSS JOIN search_documents t ON t.id=f.rowid
           WHERE search_fts MATCH ? AND t.user_id=?"
    );
    let mut args = vec![
        SqlValue::Text(terms),
        SqlValue::Text(owner.user_id().into()),
    ];
    for token in tokens {
        sql.push_str(" AND instr(t.text,?)>0");
        args.push(SqlValue::Text((*token).into()));
    }
    sql.push_str(
        ") AND +d.user_id=? AND +m.user_id=? AND d.kind='message' AND m.deleted_at IS NULL
          AND m.conversation_id=c.id AND NOT EXISTS (SELECT 1 FROM phone_conversation_aliases a
          WHERE a.user_id=c.user_id AND a.old_id=c.id)",
    );
    args.extend([
        SqlValue::Text(owner.user_id().into()),
        SqlValue::Text(owner.user_id().into()),
    ]);
    // Same platform families as the old message_scope.
    match scope.source {
        Some("mail" | "email" | "gmail") =>
            sql.push_str(" AND (c.source IN ('mail','email','gmail') OR c.source LIKE 'gmail:%' OR c.source LIKE 'email:%')"),
        Some("matrix") => sql.push_str(" AND (c.source='matrix' OR c.source LIKE 'matrix:%')"),
        Some(source) => {
            sql.push_str(" AND c.source=?");
            args.push(SqlValue::Text(source.into()));
        }
        None => (),
    }
    if let Some(account) = scope.account_ref {
        sql.push_str(" AND c.account_ref=?");
        args.push(SqlValue::Text(account.into()));
    }
    if let Some(ids) = scope.conversation_ids {
        sql.push_str(" AND c.id IN (");
        for (index, id) in ids.iter().enumerate() {
            if index != 0 {
                sql.push(',');
            }
            sql.push('?');
            args.push(SqlValue::Text((*id).into()));
        }
        sql.push(')');
    }
    // Same exact candidate order and SQL pagination as _exact_message_rows.
    sql.push_str(" ORDER BY m.received_at DESC,d.id DESC LIMIT ? OFFSET ?");
    args.extend([SqlValue::Integer(limit), SqlValue::Integer(offset)]);
    Ok((sql, args))
}

impl ReadStore {
    /// Returns only candidate locators/order, not message content. The final
    /// existing live-message read and matching revalidation are mandatory
    /// before any result is emitted by a future search runtime adapter.
    pub(crate) fn indexed_exact_text_page(
        &self,
        owner: &AdmittedOwner<'_>,
        scope: ExactTextScope<'_>,
        tokens: &[&str],
        limit: i64,
        offset: i64,
    ) -> Result<Vec<ExactTextCandidate>, ExactTextPageError> {
        let (sql, args) = query(owner, &scope, tokens, limit, offset)?;
        let mut stmt = self.connection.prepare(&sql)?;
        let rows = stmt
            .query_map(params_from_iter(args.iter()), |r| {
                Ok(ExactTextCandidate {
                    document_id: r.get(0)?,
                    conversation_id: r.get(1)?,
                    message_rowid: r.get(2)?,
                    message_id: r.get(3)?,
                    received_at: r.get(4)?,
                    source: r.get(5)?,
                    account_ref: r.get(6)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        if rows
            .iter()
            .any(|row| row.received_at.is_some_and(|t| !t.is_finite()))
        {
            return Err(ExactTextPageError::InvalidCandidate);
        }
        Ok(rows)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;
    use serde_json::{json, Value};

    #[test]
    fn exact_old_python_indexed_text_page_fixture() {
        let connection = Connection::open_in_memory().unwrap();
        connection
            .execute_batch(include_str!("../tests/fixtures/search_exact_page.sql"))
            .unwrap();
        let store = ReadStore { connection };
        let cases: Value =
            serde_json::from_str(include_str!("../tests/fixtures/search_exact_page.json")).unwrap();
        for case in cases.as_array().unwrap() {
            let owner = AdmittedOwner::from_admission(case["owner"].as_str().unwrap()).unwrap();
            let ids = case["ids"]
                .as_array()
                .map(|ids| ids.iter().map(|v| v.as_str().unwrap()).collect::<Vec<_>>());
            let tokens = case["tokens"]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v.as_str().unwrap())
                .collect::<Vec<_>>();
            let rows = store
                .indexed_exact_text_page(
                    &owner,
                    ExactTextScope {
                        source: case["source"].as_str(),
                        account_ref: case["account"].as_str(),
                        conversation_ids: ids.as_deref(),
                    },
                    &tokens,
                    case["limit"].as_i64().unwrap(),
                    case["offset"].as_i64().unwrap(),
                )
                .unwrap();
            let projected: Vec<_> = rows
                .iter()
                .map(|row| {
                    json!([
                        row.document_id,
                        row.conversation_id,
                        row.message_rowid,
                        row.message_id,
                        row.received_at,
                        row.source,
                        row.account_ref
                    ])
                })
                .collect();
            assert_eq!(json!(projected), case["expected"], "{}", case["name"]);
        }
    }

    #[test]
    fn malformed_explicit_scope_and_unindexed_query_refuse_before_sql() {
        let store = ReadStore {
            connection: Connection::open_in_memory().unwrap(),
        };
        let owner = AdmittedOwner::from_admission("fixture-a").unwrap();
        let whole = || ExactTextScope {
            source: None,
            account_ref: None,
            conversation_ids: None,
        };
        for scope in [
            ExactTextScope {
                source: Some(""),
                ..whole()
            },
            ExactTextScope {
                account_ref: Some(" "),
                ..whole()
            },
            ExactTextScope {
                conversation_ids: Some(&[]),
                ..whole()
            },
            ExactTextScope {
                conversation_ids: Some(&["same", ""]),
                ..whole()
            },
        ] {
            assert!(matches!(
                store.indexed_exact_text_page(&owner, scope, &["alpha"], 1, 0),
                Err(ExactTextPageError::InvalidScope)
            ));
        }
        for (limit, offset) in [(0, 0), (201, 0), (1, -1)] {
            assert!(matches!(
                store.indexed_exact_text_page(&owner, whole(), &["alpha"], limit, offset),
                Err(ExactTextPageError::InvalidPage)
            ));
        }
        assert!(matches!(
            store.indexed_exact_text_page(&owner, whole(), &["a", "be"], 1, 0),
            Err(ExactTextPageError::UnsupportedUnindexed)
        ));
        assert!(matches!(
            store.indexed_exact_text_page(&owner, whole(), &["alpha beta"], 1, 0),
            Err(ExactTextPageError::InvalidTokens)
        ));
        assert!(matches!(
            store.indexed_exact_text_page(&owner, whole(), &["alpha"], 1, 0),
            Err(ExactTextPageError::Storage(_))
        ));
    }

    #[test]
    fn bound_match_phrase_and_scope_parameters_never_become_sql() {
        let owner = AdmittedOwner::from_admission("fixture-a").unwrap();
        assert_eq!(
            indexed_match(&["a\"b", "be", "alpha"]).unwrap(),
            "\"a\"\"b\" AND \"alpha\""
        );
        let (sql, args) = query(
            &owner,
            &ExactTextScope {
                source: Some("literal' OR 1=1"),
                account_ref: Some("account'"),
                conversation_ids: Some(&["id'"]),
            },
            &["alpha"],
            2,
            1,
        )
        .unwrap();
        assert!(!sql.contains("literal' OR 1=1"));
        assert!(!sql.contains("account'"));
        assert!(args.contains(&SqlValue::Text("literal' OR 1=1".into())));
        assert!(sql.contains("t.user_id=?"));
        assert!(sql.ends_with("LIMIT ? OFFSET ?"));
    }
}
