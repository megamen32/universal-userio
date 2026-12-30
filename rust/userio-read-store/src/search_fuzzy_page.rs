//! Internal indexed message fuzzy *candidate batch*, not ranked search output.
//! The old route materializes global FTS rowids before filtering. This slice
//! selects already-admitted owner/account/conversation scope in SQL before
//! the bounded LIMIT. Relative rank and deterministic doc-id ties among
//! eligible rows are preserved; global cutoff, deadline, score budget,
//! exact-hit suppression, unindexed branch and final live revalidation are
//! intentionally not implemented here.

use crate::{AdmittedOwner, ReadStore};
use rusqlite::{params_from_iter, types::Value as SqlValue};
use std::collections::BTreeSet;

const MAX_BATCH: i64 = 250; // Existing FUZZY_PAGE.
const MAX_WINDOW: i64 = 128_000; // Maximum existing per-query score budget.
const MAX_ROW_BYTES: usize = 128 * 1024;
const MAX_BATCH_BYTES: usize = 16 * 1024 * 1024;

#[derive(Debug)]
pub(crate) enum FuzzyPageError {
    InvalidScope,
    InvalidPage,
    InvalidTokens,
    UnsupportedUnindexed,
    ResourceLimit,
    InvalidCandidate,
    Storage(rusqlite::Error),
}

impl From<rusqlite::Error> for FuzzyPageError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error)
    }
}

/// Trusted, already normalized filter. None is explicit owner-wide selection;
/// empty provided selection is never silently widened.
pub(crate) struct FuzzyTextScope<'a> {
    pub(crate) source: Option<&'a str>,
    pub(crate) account_ref: Option<&'a str>,
    pub(crate) conversation_ids: Option<&'a [&'a str]>,
}

#[derive(Debug, PartialEq)]
pub(crate) struct FuzzyTextCandidate {
    pub(crate) document_id: i64,
    pub(crate) message_rowid: i64,
    pub(crate) conversation_id: String,
    pub(crate) message_id: String,
    pub(crate) source: String,
    pub(crate) account_ref: String,
    /// Existing normalized index text only, for the future native distance
    /// scorer. Not a current body, result snippet, or user-facing response.
    pub(crate) indexed_text: String,
    pub(crate) rank: f64,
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

/// Existing search.fts_terms fuzzy parameter over already-normalized tokens.
/// Only literals generated from bounded trigrams can reach MATCH. This narrow
/// helper will be replaced by shared native term composition; no raw MATCH
/// syntax or all-short unindexed path is admitted here.
fn fuzzy_match(tokens: &[&str]) -> Result<String, FuzzyPageError> {
    if tokens.is_empty() || tokens.len() > 128 {
        return Err(FuzzyPageError::InvalidTokens);
    }
    let mut total = tokens.len() - 1;
    let mut trigrams = BTreeSet::new();
    for token in tokens {
        if token.is_empty() || token.contains('\0') || token.chars().any(python_space) {
            return Err(FuzzyPageError::InvalidTokens);
        }
        let length = token.chars().count();
        total = total
            .checked_add(length)
            .ok_or(FuzzyPageError::InvalidTokens)?;
        if total > 256 {
            return Err(FuzzyPageError::InvalidTokens);
        }
        if length >= 6 {
            let chars: Vec<_> = token.chars().collect();
            for window in chars.windows(3) {
                trigrams.insert(window.iter().collect::<String>());
            }
        }
    }
    if trigrams.is_empty() {
        return Err(FuzzyPageError::UnsupportedUnindexed);
    }
    Ok(trigrams
        .iter()
        .map(|term| format!("\"{}\"", term.replace('"', "\"\"")))
        .collect::<Vec<_>>()
        .join(" OR "))
}

fn query(
    owner: &AdmittedOwner<'_>,
    scope: &FuzzyTextScope<'_>,
    tokens: &[&str],
    limit: i64,
    offset: i64,
) -> Result<(String, Vec<SqlValue>), FuzzyPageError> {
    if !(1..=MAX_BATCH).contains(&limit)
        || offset < 0
        || offset.checked_add(limit).is_none_or(|end| end > MAX_WINDOW)
    {
        return Err(FuzzyPageError::InvalidPage);
    }
    if scope.source.is_some_and(|s| !valid_scope_value(s, 256))
        || scope
            .account_ref
            .is_some_and(|s| !valid_scope_value(s, 128))
        || scope.conversation_ids.is_some_and(|ids| {
            ids.is_empty() || ids.len() > 100 || ids.iter().any(|id| !valid_scope_value(id, 128))
        })
    {
        return Err(FuzzyPageError::InvalidScope);
    }
    // Shared FTS index supplies matches but no global rowid list is read by
    // the caller. Canonical and live identity constraints are tighter than
    // the old preliminary index page. Equal rank has an explicit ID tie.
    // Oversized normalized scorer input is an explicit unavailable batch,
    // never silently truncated, skipped, or returned as a partial page.
    let mut sql = String::from(
        "SELECT d.id,d.message_rowid,c.id,m.message_id,c.source,c.account_ref,
         CASE WHEN length(CAST(d.text AS BLOB))<=? THEN d.text ELSE NULL END,f.rank
         FROM search_fts f CROSS JOIN search_documents d ON d.id=f.rowid
         JOIN conversations c ON c.id=d.conversation_id AND c.user_id=d.user_id
         JOIN messages m ON m.rowid=d.message_rowid AND m.user_id=d.user_id
         WHERE search_fts MATCH ? AND +d.user_id=? AND +m.user_id=? AND d.kind='message'
          AND m.deleted_at IS NULL AND m.conversation_id=c.id AND m.source=c.source
          AND NOT EXISTS (SELECT 1 FROM phone_conversation_aliases a
            WHERE a.user_id=c.user_id AND a.old_id=c.id)",
    );
    let mut args = vec![
        SqlValue::Integer(MAX_ROW_BYTES as i64),
        SqlValue::Text(fuzzy_match(tokens)?),
        SqlValue::Text(owner.user_id().into()),
        SqlValue::Text(owner.user_id().into()),
    ];
    match scope.source {
        Some("mail" | "email" | "gmail") =>
            sql.push_str(" AND (c.source IN ('mail','email','gmail') OR c.source LIKE 'gmail:%' OR c.source LIKE 'email:%')"),
        Some("matrix")=>sql.push_str(" AND (c.source='matrix' OR c.source LIKE 'matrix:%')"),
        Some(source)=>{sql.push_str(" AND c.source=?");args.push(SqlValue::Text(source.into()));}
        None=>(),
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
    sql.push_str(" ORDER BY f.rank,d.id LIMIT ? OFFSET ?");
    args.extend([SqlValue::Integer(limit), SqlValue::Integer(offset)]);
    Ok((sql, args))
}

fn checked_text_bytes(total: usize, row: usize) -> Result<usize, FuzzyPageError> {
    if row > MAX_ROW_BYTES {
        return Err(FuzzyPageError::ResourceLimit);
    }
    total
        .checked_add(row)
        .filter(|n| *n <= MAX_BATCH_BYTES)
        .ok_or(FuzzyPageError::ResourceLimit)
}

impl ReadStore {
    /// An offset is an eligible rank-batch offset, not a final fuzzy results
    /// offset. The future orchestrator must enforce the existing deadline,
    /// score/suppress exact hits, re-read live content, and report coverage.
    pub(crate) fn indexed_fuzzy_text_page(
        &self,
        owner: &AdmittedOwner<'_>,
        scope: FuzzyTextScope<'_>,
        tokens: &[&str],
        limit: i64,
        offset: i64,
    ) -> Result<Vec<FuzzyTextCandidate>, FuzzyPageError> {
        let (sql, args) = query(owner, &scope, tokens, limit, offset)?;
        let mut stmt = self.connection.prepare(&sql)?;
        let mut rows = stmt.query(params_from_iter(args.iter()))?;
        let mut result = Vec::new();
        let mut total = 0;
        while let Some(row) = rows.next()? {
            let Some(text) = row.get::<_, Option<String>>(6)? else {
                return Err(FuzzyPageError::ResourceLimit);
            };
            total = checked_text_bytes(total, text.len())?;
            let rank: f64 = row.get(7)?;
            if !rank.is_finite() {
                return Err(FuzzyPageError::InvalidCandidate);
            }
            result.push(FuzzyTextCandidate {
                document_id: row.get(0)?,
                message_rowid: row.get(1)?,
                conversation_id: row.get(2)?,
                message_id: row.get(3)?,
                source: row.get(4)?,
                account_ref: row.get(5)?,
                indexed_text: text,
                rank,
            });
        }
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;
    use serde_json::{json, Value};

    fn fixture() -> ReadStore {
        let connection = Connection::open_in_memory().unwrap();
        connection
            .execute_batch(include_str!("../tests/fixtures/search_fuzzy_page.sql"))
            .unwrap();
        ReadStore { connection }
    }
    #[test]
    fn exact_synthetic_legacy_eligible_rank_page() {
        let store = fixture();
        let cases: Value =
            serde_json::from_str(include_str!("../tests/fixtures/search_fuzzy_page.json")).unwrap();
        for case in cases.as_array().unwrap() {
            let owner = AdmittedOwner::from_admission(case["owner"].as_str().unwrap()).unwrap();
            let ids = case["ids"].as_array().map(|ids| {
                ids.iter()
                    .map(|id| id.as_str().unwrap())
                    .collect::<Vec<_>>()
            });
            let tokens = case["tokens"]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v.as_str().unwrap())
                .collect::<Vec<_>>();
            let page = store
                .indexed_fuzzy_text_page(
                    &owner,
                    FuzzyTextScope {
                        source: case["source"].as_str(),
                        account_ref: case["account"].as_str(),
                        conversation_ids: ids.as_deref(),
                    },
                    &tokens,
                    case["limit"].as_i64().unwrap(),
                    case["offset"].as_i64().unwrap(),
                )
                .unwrap();
            assert!(page.windows(2).all(|p| p[0].rank < p[1].rank
                || (p[0].rank == p[1].rank && p[0].document_id < p[1].document_id)));
            assert_eq!(
                json!(page
                    .iter()
                    .map(|r| json!([
                        r.document_id,
                        r.message_rowid,
                        r.conversation_id,
                        r.message_id,
                        r.source,
                        r.account_ref,
                        r.indexed_text
                    ]))
                    .collect::<Vec<_>>()),
                case["expected"],
                "{}",
                case["name"]
            );
        }
    }

    #[test]
    fn invalid_scope_page_unindexed_and_missing_index_refuse() {
        let store = ReadStore {
            connection: Connection::open_in_memory().unwrap(),
        };
        let owner = AdmittedOwner::from_admission("fixture-a").unwrap();
        let whole = || FuzzyTextScope {
            source: None,
            account_ref: None,
            conversation_ids: None,
        };
        for scope in [
            FuzzyTextScope {
                source: Some(""),
                ..whole()
            },
            FuzzyTextScope {
                account_ref: Some(" "),
                ..whole()
            },
            FuzzyTextScope {
                conversation_ids: Some(&[]),
                ..whole()
            },
        ] {
            assert!(matches!(
                store.indexed_fuzzy_text_page(&owner, scope, &["alphanum"], 1, 0),
                Err(FuzzyPageError::InvalidScope)
            ));
        }
        for (limit, offset) in [(0, 0), (251, 0), (1, -1), (250, 127_999)] {
            assert!(matches!(
                store.indexed_fuzzy_text_page(&owner, whole(), &["alphanum"], limit, offset),
                Err(FuzzyPageError::InvalidPage)
            ));
        }
        assert!(matches!(
            store.indexed_fuzzy_text_page(&owner, whole(), &["alpha"], 1, 0),
            Err(FuzzyPageError::UnsupportedUnindexed)
        ));
        assert!(matches!(
            store.indexed_fuzzy_text_page(&owner, whole(), &["alpha beta"], 1, 0),
            Err(FuzzyPageError::InvalidTokens)
        ));
        assert!(matches!(
            store.indexed_fuzzy_text_page(&owner, whole(), &["alphanum"], 1, 0),
            Err(FuzzyPageError::Storage(_))
        ));
    }

    #[test]
    fn scorer_budget_refuses_large_rows_and_batch_without_truncating() {
        assert_eq!(checked_text_bytes(0, MAX_ROW_BYTES).unwrap(), MAX_ROW_BYTES);
        assert!(matches!(
            checked_text_bytes(0, MAX_ROW_BYTES + 1),
            Err(FuzzyPageError::ResourceLimit)
        ));
        assert!(matches!(
            checked_text_bytes(MAX_BATCH_BYTES, 1),
            Err(FuzzyPageError::ResourceLimit)
        ));
        let store = fixture();
        let owner = AdmittedOwner::from_admission("fixture-a").unwrap();
        let huge = format!("alphanum {}", "x".repeat(MAX_ROW_BYTES));
        store
            .connection
            .execute(
                "UPDATE search_documents SET text=?1 WHERE id=101",
                rusqlite::params![huge],
            )
            .unwrap();
        // Keep the synthetic FTS match identity, but the live indexed text is oversized.
        assert!(matches!(
            store.indexed_fuzzy_text_page(
                &owner,
                FuzzyTextScope {
                    source: Some("telegram"),
                    account_ref: Some("telegram:10"),
                    conversation_ids: None
                },
                &["alphanum"],
                5,
                0
            ),
            Err(FuzzyPageError::ResourceLimit)
        ));
    }
}
