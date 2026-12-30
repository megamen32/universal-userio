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
/// The future trusted search authority must provide one fact binding the exact
/// admitted owner, both existing capabilities, immutable scope/query and page.
/// No constructor, Default, or conversion from separate request assertions is
/// supplied here. Only this module's synthetic tests construct fixture facts.
pub(crate) struct VerifiedAttachmentRead<'a, 'r> {
    owner: &'a AdmittedOwner<'a>,
    capabilities: VerifiedCapabilityMask,
    scope: ExactTextScope<'r>,
    query: &'r str,
    limit: i64,
    offset: i64,
}

/// Preserve the exact admitted fact together with the metadata locator.
/// A separately assembled fact cannot be substituted even when fields match.
pub(crate) struct ScopedExactAttachmentCandidate<'f, 'a, 'r> {
    fact: &'f VerifiedAttachmentRead<'a, 'r>,
    locator: ExactTextCandidate,
}

impl ScopedExactAttachmentCandidate<'_, '_, '_> {
    pub(crate) fn locator(&self) -> &ExactTextCandidate {
        &self.locator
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
    pub(crate) fn indexed_exact_attachment_page<'f, 'a, 'r>(
        &self,
        fact: &'f VerifiedAttachmentRead<'a, 'r>,
    ) -> Result<Vec<ScopedExactAttachmentCandidate<'f, 'a, 'r>>, ExactAttachmentError> {
        Ok(self
            .attachment_matches(fact, None)?
            .into_iter()
            .map(|locator| ScopedExactAttachmentCandidate { fact, locator })
            .collect())
    }

    /// Revalidation must consume the very same immutable admitted fact.
    /// A changed identity or removed indexed attachment is omitted; no
    /// separate capability/scope/query assertion, file fetch or backfill.
    pub(crate) fn revalidate_indexed_exact_attachment<'a, 'r>(
        &self,
        fact: &VerifiedAttachmentRead<'a, 'r>,
        candidate: &ScopedExactAttachmentCandidate<'_, 'a, 'r>,
    ) -> Result<bool, ExactAttachmentError> {
        if !std::ptr::eq(fact, candidate.fact) {
            return Err(ExactAttachmentError::NotAuthorized);
        }
        Ok(!self
            .attachment_matches(fact, Some(&candidate.locator))?
            .is_empty())
    }

    fn attachment_matches(
        &self,
        fact: &VerifiedAttachmentRead<'_, '_>,
        candidate: Option<&ExactTextCandidate>,
    ) -> Result<Vec<ExactTextCandidate>, ExactAttachmentError> {
        if !fact.capabilities.read || !fact.capabilities.download {
            return Err(ExactAttachmentError::NotAuthorized);
        }
        let owner = fact.owner;
        let scope = &fact.scope;
        if !(1..=200).contains(&fact.limit)
            || fact.offset < 0
            || scope.source.is_some_and(|s| !valid(s, 256))
            || scope.account_ref.is_some_and(|s| !valid(s, 128))
            || scope.conversation_ids.is_some_and(|ids| {
                ids.is_empty() || ids.len() > 100 || ids.iter().any(|id| !valid(id, 128))
            })
        {
            return Err(ExactAttachmentError::InvalidScopeOrPage);
        }
        let normalized = normalize_search_text(fact.query);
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
        let (limit, offset) = if candidate.is_some() {
            (1, 0)
        } else {
            (fact.limit, fact.offset)
        };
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
