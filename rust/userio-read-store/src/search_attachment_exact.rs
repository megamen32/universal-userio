//! Private indexed attachment-only candidate selection and matching recheck.
//! The existing verified owner AND read/download mask are mandatory.
//! No raw attachment/source/path/transcript output, download, provider,
//! writing, public route or permission creation. Indexed text is only used
//! in a bound predicate; live message/attachment identity must still exist.
//! This is an attachment arm, NOT a merged body/attachment page. The eventual
//! exact search composer must UNION the arms before applying global paging.
use crate::{
    search_exact_page::{ExactTextCandidate, ExactTextScope},
    verified_read_admission::VerifiedCapabilityMask,
    AdmittedOwner, ReadStore,
};
use rusqlite::params;
use serde_json::json;
use userio_core::{
    search_normalized_terms::prepare_normalized_query, search_raw_normalize::normalize_search_text,
};

#[derive(Debug)]
pub(crate) enum ExactAttachmentError {
    NotAuthorized,
    InvalidScopeOrPage,
    InvalidQuery,
    UnsupportedUnindexed,
    Storage(rusqlite::Error),
    InvalidCandidate,
}

impl From<rusqlite::Error> for ExactAttachmentError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error)
    }
}
const QUERY: &str = include_str!("search_attachment_exact.sql");

fn valid(value: &str, max_chars: usize) -> bool {
    !value.is_empty()
        && !value.contains('\0')
        && value.chars().count() <= max_chars
        && value.trim_matches(|c: char| c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c))
            == value
}

impl ReadStore {
    pub(crate) fn indexed_exact_attachment_page(
        &self,
        owner: &AdmittedOwner<'_>,
        mask: &VerifiedCapabilityMask,
        scope: &ExactTextScope<'_>,
        raw_query: &str,
        limit: i64,
        offset: i64,
    ) -> Result<Vec<ExactTextCandidate>, ExactAttachmentError> {
        self.attachment_matches(owner, mask, scope, raw_query, None, limit, offset)
    }

    /// The caller must retain the same admitted owner, mask and scope through
    /// the final read. A changed identity or removed indexed attachment is
    /// omitted; the component does not fetch files or backfill another hit.
    pub(crate) fn revalidate_indexed_exact_attachment(
        &self,
        owner: &AdmittedOwner<'_>,
        mask: &VerifiedCapabilityMask,
        scope: &ExactTextScope<'_>,
        raw_query: &str,
        candidate: &ExactTextCandidate,
    ) -> Result<bool, ExactAttachmentError> {
        Ok(!self
            .attachment_matches(owner, mask, scope, raw_query, Some(candidate), 1, 0)?
            .is_empty())
    }

    fn attachment_matches(
        &self,
        owner: &AdmittedOwner<'_>,
        mask: &VerifiedCapabilityMask,
        scope: &ExactTextScope<'_>,
        raw_query: &str,
        candidate: Option<&ExactTextCandidate>,
        limit: i64,
        offset: i64,
    ) -> Result<Vec<ExactTextCandidate>, ExactAttachmentError> {
        if !mask.read || !mask.download {
            return Err(ExactAttachmentError::NotAuthorized);
        }
        if !(1..=200).contains(&limit)
            || offset < 0
            || scope.source.is_some_and(|s| !valid(s, 256))
            || scope.account_ref.is_some_and(|s| !valid(s, 128))
            || scope.conversation_ids.is_some_and(|ids| {
                ids.is_empty() || ids.len() > 100 || ids.iter().any(|id| !valid(id, 128))
            })
        {
            return Err(ExactAttachmentError::InvalidScopeOrPage);
        }
        let normalized = normalize_search_text(raw_query);
        let Some(terms) = prepare_normalized_query(&normalized)
            .map_err(|_| ExactAttachmentError::InvalidQuery)?
        else {
            return Ok(Vec::new());
        };
        if terms.requires_unindexed() {
            return Err(ExactAttachmentError::UnsupportedUnindexed);
        }
        if candidate.is_some_and(|c| c.received_at.is_some_and(|t| !t.is_finite())) {
            return Err(ExactAttachmentError::InvalidCandidate);
        }
        let tokens = json!(terms.tokens).to_string();
        let ids = scope.conversation_ids.map(|ids| json!(ids).to_string());
        let locator = candidate.map(|c| {
            json!([
                c.document_id,
                c.conversation_id,
                c.message_rowid,
                c.message_id,
                c.received_at,
                c.source,
                c.account_ref
            ])
            .to_string()
        });
        let mut stmt = self.connection.prepare(QUERY)?;
        let rows = stmt
            .query_map(
                params![
                    owner.user_id(),
                    terms.exact_match,
                    tokens,
                    scope.source,
                    scope.account_ref,
                    ids,
                    locator,
                    limit,
                    offset
                ],
                |r| {
                    Ok(ExactTextCandidate {
                        document_id: r.get(0)?,
                        conversation_id: r.get(1)?,
                        message_rowid: r.get(2)?,
                        message_id: r.get(3)?,
                        received_at: r.get(4)?,
                        source: r.get(5)?,
                        account_ref: r.get(6)?,
                    })
                },
            )?
            .collect::<Result<Vec<_>, _>>()?;
        if rows
            .iter()
            .any(|c| c.received_at.is_some_and(|t| !t.is_finite()))
        {
            return Err(ExactAttachmentError::InvalidCandidate);
        }
        Ok(rows)
    }
}

#[cfg(test)]
#[path = "search_attachment_exact_tests.rs"]
mod tests;
