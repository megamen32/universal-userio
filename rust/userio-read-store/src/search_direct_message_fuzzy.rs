//! Legacy message fuzzy window on the current retained read transaction.
//! The shared deadline restores the reader before another request can use it.
use crate::{
    conversation_search_exact::{fuzzy::Deadline, ConversationSearchError as Error},
    search_exact_composition::{project_selected_search_hit, SelectedSearchKind},
    search_exact_revalidation::exact_live_normalizer_input,
    search_final_rows::{SearchFinalLocator, SearchFinalScope},
    search_request_params::PreparedTextMessageSearch,
    search_routing::SearchRoutingLocator,
    ReadStore,
};
use rusqlite::params;
use serde_json::{json, Value};
use std::time::Duration;
use userio_core::{
    search_distance::fuzzy_score, search_normalized_terms::PreparedSearchTerms,
    search_raw_normalize::normalize_search_text,
};

const ROWS:&str="SELECT d.id,d.message_rowid,c.id,m.message_id,c.source,COALESCE(c.account_ref,''),CASE WHEN length(CAST(d.text AS BLOB))<=131072 THEN d.text END
 FROM search_documents d CROSS JOIN conversations c ON c.id=d.conversation_id AND c.user_id=d.user_id
 LEFT JOIN messages m ON m.rowid=d.message_rowid AND m.user_id=d.user_id AND m.conversation_id=c.id AND m.source=c.source AND m.deleted_at IS NULL
 WHERE +d.user_id=?1 AND d.kind='message'
 AND NOT EXISTS(SELECT 1 FROM phone_conversation_aliases pa WHERE pa.user_id=c.user_id AND pa.old_id=c.id)
 AND (?2 IS NULL OR CASE WHEN ?2 IN ('mail','email','gmail') THEN
 (c.source IN ('mail','email','gmail') OR c.source LIKE 'gmail:%' OR c.source LIKE 'email:%')
 WHEN ?2='matrix' THEN (c.source='matrix' OR c.source LIKE 'matrix:%') ELSE c.source=?2 END)
 AND (?3 IS NULL OR c.account_ref=?3) AND (?4 IS NULL OR c.id IN (SELECT value FROM json_each(?4)))";
struct Candidate {
    doc: i64,
    row: i64,
    chat: String,
    id: String,
    source: String,
    account: String,
    distance: usize,
}
impl Candidate {
    fn locator(&self) -> SearchFinalLocator<'_> {
        SearchFinalLocator {
            document_id: self.doc,
            message_rowid: self.row,
            source: &self.source,
            account_ref: &self.account,
            conversation_id: &self.chat,
            message_id: &self.id,
        }
    }
}
fn score(tokens: &[&str], text: &str) -> Option<usize> {
    let exact: Vec<_> = tokens.iter().map(|token| text.contains(*token)).collect();
    let words: Vec<_> = text.split_whitespace().collect();
    fuzzy_score(tokens, &exact, &words)
}

pub(super) fn complete_page(
    store: &ReadStore,
    request: &PreparedTextMessageSearch<'_, '_>,
    terms: &PreparedSearchTerms<'_>,
    exact: &[Value],
) -> Result<Vec<Value>, Error> {
    let db = &store.connection;
    if db.is_autocommit() {
        return Err(Error::Unavailable);
    }
    let deadline = Deadline::start(db, Duration::from_secs(2))?;
    let result = (|| {
        let wanted = request
            .offset
            .checked_add(i64::from(request.limit))
            .ok_or(Error::Unavailable)?;
        let mut left = 2000 * (2 + wanted / 50).clamp(4, 64);
        let mut ids = Vec::new();
        if !terms.fuzzy_match.is_empty() {
            // The legacy query ranks globally before applying the owner
            // filter to each 250-id chunk. Never read a foreign row's text.
            let mut statement =
                db.prepare("SELECT rowid FROM search_fts WHERE search_fts MATCH ? ORDER BY rank")?;
            let mut rows = statement.query([&terms.fuzzy_match])?;
            while let Some(row) = rows.next()? {
                deadline.check()?;
                if ids.len() >= 250_000 {
                    return Err(Error::Unavailable);
                }
                ids.push(row.get::<_, i64>(0)?);
            }
        }
        let conv = request
            .conversation_ids
            .as_ref()
            .map(|ids| json!(ids).to_string());
        let mut found = Vec::new();
        let mut taken = 0;
        let mut before = i64::MAX;
        while (found.len() as i64) < wanted && left > 0 {
            deadline.check()?;
            let size = left.min(250);
            let page = if terms.fuzzy_match.is_empty() {
                None
            } else {
                let end = (taken + 250).min(ids.len());
                if end == taken {
                    break;
                }
                let page = json!(&ids[taken..end]).to_string();
                taken = end;
                Some(page)
            };
            let sql = if page.is_some() {
                format!("{ROWS} AND d.id IN(SELECT value FROM json_each(?5))")
            } else {
                format!("{ROWS} AND d.id<?5 ORDER BY d.id DESC LIMIT ?6")
            };
            let mut stmt = db.prepare(&sql)?;
            let mut rows = if let Some(page) = page.as_ref() {
                stmt.query(params![
                    request.owner.user_id(),
                    request.source,
                    request.account_ref,
                    conv,
                    page
                ])?
            } else {
                stmt.query(params![
                    request.owner.user_id(),
                    request.source,
                    request.account_ref,
                    conv,
                    before,
                    size
                ])?
            };
            let mut count = 0;
            while let Some(row) = rows.next()? {
                deadline.check()?;
                count += 1;
                let doc: i64 = row.get(0)?;
                if page.is_none() {
                    before = doc;
                }
                let message_row: i64 = row.get(1)?;
                let chat: String = row.get(2)?;
                let id: String = row.get(3)?;
                let source: String = row.get(4)?;
                let account: String = row.get(5)?;
                if exact.iter().any(|hit| {
                    hit["message_id"].as_str() == Some(&id)
                        && hit["source"].as_str() == Some(&source)
                }) {
                    continue;
                }
                let text: String = row.get(6)?;
                if let Some(distance) = score(&terms.tokens, &text) {
                    found.push(Candidate {
                        doc,
                        row: message_row,
                        chat,
                        id,
                        source,
                        account,
                        distance,
                    });
                }
            }
            left -= count;
            if page.is_none() && count < size {
                break;
            }
        }
        found.sort_by(|a, b| a.distance.cmp(&b.distance).then(b.doc.cmp(&a.doc)));
        let selected: Vec<_> = found
            .into_iter()
            .skip(request.offset as usize)
            .take(request.limit as usize)
            .collect();
        let locators: Vec<_> = selected.iter().map(Candidate::locator).collect();
        let rows = store
            .search_final_rows(
                request.owner,
                SearchFinalScope {
                    source: request.source.as_deref(),
                    account_ref: request.account_ref,
                    conversation_ids: request.conversation_ids.as_deref(),
                },
                &locators,
            )
            .map_err(|_| Error::Unavailable)?;
        if rows.len() != selected.len() {
            return Err(Error::Unavailable);
        }
        let keys: Vec<_> = rows
            .iter()
            .map(|r| SearchRoutingLocator {
                source: &r.source,
                message_id: &r.message_id,
            })
            .collect();
        let metadata = store
            .search_routing_batch(request.owner, &keys)
            .map_err(|_| Error::Unavailable)?;
        if metadata.len() != rows.len() {
            return Err(Error::Unavailable);
        }
        let mut results = Vec::new();
        for ((row, candidate), routing) in rows.iter().zip(selected).zip(metadata) {
            deadline.check()?;
            if row.document_id != candidate.doc
                || row.message_rowid != candidate.row
                || row.body.len() > 131072
            {
                return Err(Error::Unavailable);
            }
            let raw =
                exact_live_normalizer_input(request.owner, row).map_err(|_| Error::Unavailable)?;
            let normalized = normalize_search_text(&raw);
            if normalized.len() > 131072
                || score(&terms.tokens, &normalized) != Some(candidate.distance)
            {
                return Err(Error::Unavailable);
            }
            results.push(
                project_selected_search_hit(
                    row,
                    &routing,
                    SelectedSearchKind::Fuzzy,
                    1.0 / (1.0 + candidate.distance as f64),
                    "https://msg.bezrabotnyi.com",
                )
                .map_err(|_| Error::Unavailable)?,
            );
        }
        Ok(results)
    })();
    deadline.finish(result)
}
