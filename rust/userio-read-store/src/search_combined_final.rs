//! Private combined-candidate final row checks. Only the live body-proved
//! subset may use the existing exact hit projection. An attachment index
//! match with a current attachment identity still lacks live extraction
//! evidence; keep it as a typed scoped metadata-only next gate. No raw
//! attachment bytes/text, download, public envelope or route activation.
use super::{ExactAttachmentError, ScopedCombinedExactCandidate, VerifiedAttachmentRead};
use crate::{
    search_exact_composition::{verify_exact_body_row, ExactSearchError},
    search_final_rows::{SearchFinalError, SearchFinalLocator, SearchFinalScope},
    ReadStore,
};
use rusqlite::params;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use userio_core::{
    search_normalized_terms::{prepare_normalized_query, PreparedSearchTerms},
    search_raw_normalize::normalize_search_text,
};

const PUBLIC_WEB_URL: &str = "https://msg.bezrabotnyi.com";

#[derive(Debug)]
pub(crate) enum CombinedProjectionError {
    Candidate(ExactAttachmentError),
    Final(SearchFinalError),
    Body(ExactSearchError),
    InvalidCorrelation,
    Storage(rusqlite::Error),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum CombinedRowUnavailable {
    MissingLiveRow,
    StaleIdentity,
    BodyEvidenceUnavailable,
    NoCurrentMatchingArm,
}

/// This is not a publicly serializable page. In particular a pending
/// attachment row exposes only the exact existing scoped candidate locator,
/// never a guessed snippet, ranking, policy, content or authority.
pub(crate) enum CombinedProjectionRow<'s, 'f, 'a, 'r> {
    BodyProjected {
        document_id: i64,
        hit: Value,
    },
    AttachmentEvidenceRequired(ScopedCombinedExactCandidate<'s, 'f, 'a, 'r>),
    Unavailable {
        document_id: i64,
        reason: CombinedRowUnavailable,
    },
}

/// Internal completeness status, not a serializable HTTP/MCP response.
/// Even a complete hit page still needs independently verified coverage and
/// HTTP policy (or the different MCP envelope) before it can be returned.
pub(crate) struct CombinedPrivatePage<'s, 'f, 'a, 'r> {
    store: &'s ReadStore,
    fact: &'f VerifiedAttachmentRead<'a, 'r>,
    outcome: CombinedPageOutcome<'s, 'f, 'a, 'r>,
}

pub(crate) enum CombinedPageOutcome<'s, 'f, 'a, 'r> {
    Complete {
        results: Vec<Value>,
        // Legacy MCP page metadata only. HTTP does not contain next_offset.
        next_offset: i64,
    },
    Incomplete {
        // Preserve the original unresolved slot positions; no successful
        // partial results, new offset, count or backfill is exposed.
        issues: Vec<(usize, CombinedPageIssue<'s, 'f, 'a, 'r>)>,
    },
}

pub(crate) enum CombinedPageIssue<'s, 'f, 'a, 'r> {
    Attachment(ScopedCombinedExactCandidate<'s, 'f, 'a, 'r>),
    Unavailable {
        document_id: i64,
        reason: CombinedRowUnavailable,
    },
}

impl<'s, 'f, 'a, 'r> CombinedPrivatePage<'s, 'f, 'a, 'r> {
    pub(crate) fn outcome(&self) -> &CombinedPageOutcome<'s, 'f, 'a, 'r> {
        &self.outcome
    }

    pub(crate) fn matches(&self, store: &ReadStore, fact: &VerifiedAttachmentRead<'_, '_>) -> bool {
        std::ptr::eq(self.store, store) && std::ptr::eq(self.fact, fact)
    }

    pub(crate) fn offset(&self) -> i64 {
        self.fact.offset
    }

    pub(crate) fn limit(&self) -> i64 {
        self.fact.limit
    }
}

enum Slot<'s, 'f, 'a, 'r> {
    Body(i64),
    PotentialAttachment(ScopedCombinedExactCandidate<'s, 'f, 'a, 'r>),
    Other(CombinedProjectionRow<'s, 'f, 'a, 'r>),
}

impl ReadStore {
    /// The exact same admitted fact and one read snapshot cover the combined
    /// page, current final rows, bounded routing and attachment index recheck.
    /// No replacement rows when evidence is unavailable. The body result is
    /// only the existing hit projection; coverage/analysis policy/public HTTP
    /// or MCP envelope remain separate required effects.
    pub(crate) fn project_private_combined_exact_page<'s, 'f, 'a, 'r>(
        &'s self,
        fact: &'f VerifiedAttachmentRead<'a, 'r>,
    ) -> Result<Vec<CombinedProjectionRow<'s, 'f, 'a, 'r>>, CombinedProjectionError> {
        if !fact.capabilities.read || !fact.capabilities.download {
            return Err(CombinedProjectionError::Candidate(
                ExactAttachmentError::NotAuthorized,
            ));
        }
        let snapshot = self
            .connection
            .unchecked_transaction()
            .map_err(CombinedProjectionError::Storage)?;
        let candidates = self
            .indexed_exact_combined_page(fact)
            .map_err(CombinedProjectionError::Candidate)?;
        if candidates.is_empty() {
            snapshot
                .commit()
                .map_err(CombinedProjectionError::Storage)?;
            return Ok(Vec::new());
        }
        let normalized = normalize_search_text(fact.query);
        let terms = prepare_normalized_query(&normalized)
            .map_err(|_| CombinedProjectionError::Candidate(ExactAttachmentError::InvalidQuery))?
            .ok_or(CombinedProjectionError::InvalidCorrelation)?;
        if terms.requires_unindexed() {
            return Err(CombinedProjectionError::Candidate(
                ExactAttachmentError::UnsupportedUnindexed,
            ));
        }
        let owner = fact.owner;
        let final_scope = SearchFinalScope {
            source: fact.scope.source,
            account_ref: fact.scope.account_ref,
            conversation_ids: fact.scope.conversation_ids,
        };
        let locators: Vec<_> = candidates
            .iter()
            .map(|candidate| {
                let c = candidate.locator();
                SearchFinalLocator {
                    document_id: c.document_id,
                    message_rowid: c.message_rowid,
                    source: &c.source,
                    account_ref: &c.account_ref,
                    conversation_id: &c.conversation_id,
                    message_id: &c.message_id,
                }
            })
            .collect();
        let rows = self
            .search_final_rows(owner, final_scope, &locators)
            .map_err(CombinedProjectionError::Final)?;
        drop(locators);
        let mut current = BTreeMap::new();
        for row in rows {
            if current.insert(row.document_id, row).is_some() {
                return Err(CombinedProjectionError::InvalidCorrelation);
            }
        }
        let mut slots = Vec::with_capacity(candidates.len());
        let mut body_rows = Vec::new();
        for candidate in candidates {
            let locator = candidate.locator();
            let document_id = locator.document_id;
            let unavailable = |reason| {
                Slot::Other(CombinedProjectionRow::Unavailable {
                    document_id,
                    reason,
                })
            };
            let Some(row) = current.remove(&document_id) else {
                slots.push(unavailable(CombinedRowUnavailable::MissingLiveRow));
                continue;
            };
            // The final reader correlates the exact stored identity/scope. Also
            // correlate the ordering witness and require same current owner.
            if row.admitted_owner != owner.user_id()
                || row.message_rowid != locator.message_rowid
                || row.message_id != locator.message_id
                || row.source != locator.source
                || row.account_ref != locator.account_ref
                || row.conversation_id != locator.conversation_id
                || row.received_at != locator.received_at
            {
                slots.push(unavailable(CombinedRowUnavailable::StaleIdentity));
                continue;
            }
            match verify_exact_body_row(self, owner, row, &terms.tokens) {
                Ok(Some(verified)) => {
                    body_rows.push(verified);
                    slots.push(Slot::Body(document_id));
                }
                Err(ExactSearchError::Revalidation(_)) => {
                    slots.push(unavailable(CombinedRowUnavailable::BodyEvidenceUnavailable));
                }
                Err(error) => return Err(CombinedProjectionError::Body(error)),
                // A stale body candidate is not an attachment witness. Check
                // all body-nonmatching rows together before the next gate.
                Ok(None) => slots.push(Slot::PotentialAttachment(candidate)),
            }
        }
        if !current.is_empty() {
            return Err(CombinedProjectionError::InvalidCorrelation);
        }
        let pending: Vec<_> = slots
            .iter()
            .filter_map(|slot| match slot {
                Slot::PotentialAttachment(candidate) => Some(candidate),
                _ => None,
            })
            .collect();
        let attachment_ids = self.current_attachment_index_evidence(fact, &terms, &pending)?;
        drop(pending);
        let projected = self
            .project_verified_exact_body_rows(owner, body_rows, PUBLIC_WEB_URL)
            .map_err(CombinedProjectionError::Body)?;
        let mut values = projected.into_iter();
        let mut outcomes = Vec::with_capacity(slots.len());
        for slot in slots {
            outcomes.push(match slot {
                Slot::Body(document_id) => CombinedProjectionRow::BodyProjected {
                    document_id,
                    hit: values
                        .next()
                        .ok_or(CombinedProjectionError::InvalidCorrelation)?,
                },
                Slot::PotentialAttachment(candidate) => {
                    if attachment_ids.contains(&candidate.locator().document_id) {
                        CombinedProjectionRow::AttachmentEvidenceRequired(candidate)
                    } else {
                        CombinedProjectionRow::Unavailable {
                            document_id: candidate.locator().document_id,
                            reason: CombinedRowUnavailable::NoCurrentMatchingArm,
                        }
                    }
                }
                Slot::Other(row) => row,
            });
        }
        if values.next().is_some() {
            return Err(CombinedProjectionError::InvalidCorrelation);
        }
        snapshot
            .commit()
            .map_err(CombinedProjectionError::Storage)?;
        Ok(outcomes)
    }

    /// Obtain the actual combined page and its current projections in the
    /// existing single read transaction. No caller-supplied hits or locators:
    /// the exact fact and store remain bound to the returned private status.
    pub(crate) fn complete_private_combined_exact_page<'s, 'f, 'a, 'r>(
        &'s self,
        fact: &'f VerifiedAttachmentRead<'a, 'r>,
    ) -> Result<CombinedPrivatePage<'s, 'f, 'a, 'r>, CombinedProjectionError> {
        let rows = self.project_private_combined_exact_page(fact)?;
        if rows.len() > 200 || rows.len() as i64 > fact.limit {
            return Err(CombinedProjectionError::InvalidCorrelation);
        }
        let mut results = Vec::with_capacity(rows.len());
        let mut issues = Vec::new();
        for (index, row) in rows.into_iter().enumerate() {
            match row {
                CombinedProjectionRow::BodyProjected { hit, .. } => results.push(hit),
                CombinedProjectionRow::AttachmentEvidenceRequired(candidate) => {
                    if !std::ptr::eq(self, candidate.store) || !std::ptr::eq(fact, candidate.fact) {
                        return Err(CombinedProjectionError::InvalidCorrelation);
                    }
                    issues.push((index, CombinedPageIssue::Attachment(candidate)));
                }
                CombinedProjectionRow::Unavailable {
                    document_id,
                    reason,
                } => {
                    issues.push((
                        index,
                        CombinedPageIssue::Unavailable {
                            document_id,
                            reason,
                        },
                    ));
                }
            }
        }
        let outcome = if !issues.is_empty() {
            CombinedPageOutcome::Incomplete { issues }
        } else {
            let next_offset = fact
                .offset
                .checked_add(results.len() as i64)
                .ok_or(CombinedProjectionError::InvalidCorrelation)?;
            CombinedPageOutcome::Complete {
                results,
                next_offset,
            }
        };
        Ok(CombinedPrivatePage {
            store: self,
            fact,
            outcome,
        })
    }

    /// Private GET projection only: both existing trusted GET admission and
    /// existing combined fact must bind this exact store, owner, query and
    /// page. A stored pending locator is never a successful response.
    /// MCP has distinct admission, ignored-chat and argument observations;
    /// neither this GET fact nor its coverage receipt proves those effects.
    pub(crate) fn compose_private_combined_http<'s, 'f, 'a, 'r, 'c>(
        &'s self,
        fact: &'f VerifiedAttachmentRead<'a, 'r>,
        page: &CombinedPrivatePage<'s, 'f, 'a, 'r>,
        request: crate::search_request_params::VerifiedSearchQuery<'a, 'r>,
        decoded_query: &'r [(&'r str, &'r str)],
        response: Option<crate::search_private_entry::VerifiedSearchResponseFacts<'s, 'a, 'r, 'c>>,
    ) -> crate::search_private_entry::PrivateExactSearchHttpReply {
        use crate::search_coverage_projection::project_search_coverage;
        use crate::search_private_entry::{
            finish_exact_http_envelope, http_request_error, http_unavailable, prepare_exact_search,
            SearchDownloadCapability,
        };
        use crate::workspace_chat_policy::ReadCapabilityFact;

        let prepared = match prepare_exact_search(request, decoded_query) {
            Ok(prepared) => prepared,
            Err(error) => return http_request_error(error),
        };
        let Some(response) = response else {
            return http_unavailable();
        };
        if !page.matches(self, fact)
            || !fact.capabilities.read
            || !fact.capabilities.download
            || !std::ptr::eq(fact.owner, prepared.owner)
            || !std::ptr::eq(self, response.store)
            || !std::ptr::eq(fact.owner, response.owner)
            || decoded_query != response.decoded_query
            || response.download != SearchDownloadCapability::Enabled
            || prepared.text != fact.query
            || prepared.source.as_deref() != fact.scope.source
            || prepared.account_ref != fact.scope.account_ref
            || prepared.conversation_ids.as_deref() != fact.scope.conversation_ids
            || i64::from(prepared.limit) != fact.limit
            || prepared.offset != fact.offset
        {
            return http_unavailable();
        }
        let CombinedPageOutcome::Complete { results, .. } = page.outcome() else {
            return http_unavailable();
        };
        let normalized = normalize_search_text(prepared.text);
        // Existing combined indexed page rejects unindexed and empty terms;
        // never guess a response mode from a missing/invalid query.
        if !matches!(prepare_normalized_query(&normalized), Ok(Some(terms)) if !terms.requires_unindexed())
        {
            return http_unavailable();
        }
        let coverage = match project_search_coverage(
            prepared.owner,
            response.configuration,
            prepared.conversation_ids.as_deref().unwrap_or(&[]),
            response.text,
            response.semantic,
            response.scoped,
        ) {
            Ok(coverage) => coverage,
            Err(_) => return http_unavailable(),
        };
        // The original page's read transaction already ended. Reject a
        // changed page before composing rather than treating an old receipt
        // as a durable current snapshot. Never silently substitute new hits.
        let current = match self.complete_private_combined_exact_page(fact) {
            Ok(current) => current,
            Err(_) => return http_unavailable(),
        };
        let CombinedPageOutcome::Complete {
            results: current_results,
            ..
        } = current.outcome()
        else {
            return http_unavailable();
        };
        if current_results != results {
            return http_unavailable();
        }
        finish_exact_http_envelope(
            self,
            prepared.owner,
            current_results.clone(),
            ReadCapabilityFact::Enabled,
            coverage,
            true,
        )
    }

    /// One metadata-only indexed attachment recheck, bounded by the selected
    /// page (not independently paginated). It returns document IDs only. The
    /// immutable candidate list was produced in this same snapshot; reject
    /// mismatched store/fact before SQL and never construct live text proof.
    fn current_attachment_index_evidence(
        &self,
        fact: &VerifiedAttachmentRead<'_, '_>,
        terms: &PreparedSearchTerms<'_>,
        candidates: &[&ScopedCombinedExactCandidate<'_, '_, '_, '_>],
    ) -> Result<BTreeSet<i64>, CombinedProjectionError> {
        if !fact.capabilities.read || !fact.capabilities.download {
            return Err(CombinedProjectionError::Candidate(
                ExactAttachmentError::NotAuthorized,
            ));
        }
        if candidates.is_empty() {
            return Ok(BTreeSet::new());
        }
        if candidates.len() > 200
            || candidates
                .iter()
                .any(|c| !std::ptr::eq(self, c.store) || !std::ptr::eq(fact, c.fact))
        {
            return Err(CombinedProjectionError::InvalidCorrelation);
        }
        let mut requested = BTreeSet::new();
        let mut locators = Vec::with_capacity(candidates.len());
        for candidate in candidates {
            let c = candidate.locator();
            if !requested.insert(c.document_id) {
                return Err(CombinedProjectionError::InvalidCorrelation);
            }
            locators.push(json!([
                c.document_id,
                c.conversation_id,
                c.message_rowid,
                c.message_id,
                c.received_at,
                c.source,
                c.account_ref
            ]));
        }
        let ids = fact
            .scope
            .conversation_ids
            .map(|ids| json!(ids).to_string());
        let mut stmt = self
            .connection
            .prepare(include_str!("search_attachment_recheck_page.sql"))
            .map_err(CombinedProjectionError::Storage)?;
        let rows = stmt
            .query_map(
                params![
                    fact.owner.user_id(),
                    terms.exact_match,
                    json!(terms.tokens).to_string(),
                    fact.scope.source,
                    fact.scope.account_ref,
                    ids,
                    json!(locators).to_string()
                ],
                |row| row.get::<_, i64>(0),
            )
            .map_err(CombinedProjectionError::Storage)?;
        let actual: BTreeSet<_> = rows
            .collect::<Result<_, _>>()
            .map_err(CombinedProjectionError::Storage)?;
        if !actual.is_subset(&requested) {
            return Err(CombinedProjectionError::InvalidCorrelation);
        }
        Ok(actual)
    }
}

// Only an owned synthetic fixture can demonstrate the missing extraction
// proof. The production pending outcome above is deliberately unchanged.
#[cfg(test)]
#[path = "search_combined_attachment_fixture.rs"]
mod attachment_fixture;

#[cfg(test)]
#[path = "search_combined_final_tests.rs"]
mod tests;

// Pure MCP request contract; no native MCP authority adapter is present.
#[path = "search_combined_mcp_request.rs"]
pub(crate) mod mcp_request;
