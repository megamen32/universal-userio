//! Private indexed exact text page composition. Uses actual shared Rust
//! normalization and projection, existing admitted scope, no public listener,
//! authentication, attachment search, unindexed/fuzzy/semantic fallback or
//! provider action.
use crate::{
    search_exact_page::{ExactTextPageError, ExactTextScope},
    search_exact_revalidation::{
        exact_live_matches, exact_live_normalizer_input, ExactRevalidationError,
        NormalizedLiveEvidence,
    },
    search_final_rows::{SearchFinalError, SearchFinalLocator, SearchFinalRow, SearchFinalScope},
    search_private_entry::attach_search_analysis_policy,
    search_routing::{SearchRouting, SearchRoutingError, SearchRoutingLocator},
    workspace_chat_policy::ReadCapabilityFact,
    workspace_chat_policy_reader::WorkspacePolicyReadError,
    AdmittedOwner, ReadStore,
};
use serde_json::Value;
use userio_core::{
    search_hit_composition::{prepare_and_project_search_hit, SearchHitRow},
    search_normalized_terms::prepare_normalized_query,
    search_raw_normalize::normalize_search_text,
    source_projection::Routing,
};

#[derive(Debug)]
pub(crate) enum ExactSearchError {
    InvalidQuery,
    UnsupportedUnindexed,
    Candidate(ExactTextPageError),
    Final(SearchFinalError),
    Revalidation(ExactRevalidationError),
    Routing(SearchRoutingError),
    Projection(&'static str),
    Storage(rusqlite::Error),
    Policy(WorkspacePolicyReadError),
}

/// Private typed exact-body match, not owner authority. The caller must pass
/// the actual current row obtained from its same-store admitted selection.
/// Only this module constructs the match after actual native normalization.
pub(crate) struct VerifiedExactBodyRow<'s, 'a> {
    store: &'s ReadStore,
    owner: &'a AdmittedOwner<'a>,
    row: SearchFinalRow,
}

pub(crate) fn verify_exact_body_row<'s, 'a>(
    store: &'s ReadStore,
    owner: &'a AdmittedOwner<'a>,
    row: SearchFinalRow,
    tokens: &[&str],
) -> Result<Option<VerifiedExactBodyRow<'s, 'a>>, ExactSearchError> {
    Ok(
        match verify_exact_body_row_with_unmatched(store, owner, row, tokens)? {
            ExactBodyEvidence::Matched(row) => Some(row),
            ExactBodyEvidence::Unmatched(_) => None,
        },
    )
}

pub(crate) enum ExactBodyEvidence<'s, 'a> {
    Matched(VerifiedExactBodyRow<'s, 'a>),
    Unmatched(SearchFinalRow),
}

/// Preserve the same nonmatching live row without copying body bytes, for
/// the separate existing authorized attachment extraction proof.
pub(crate) fn verify_exact_body_row_with_unmatched<'s, 'a>(
    store: &'s ReadStore,
    owner: &'a AdmittedOwner<'a>,
    row: SearchFinalRow,
    tokens: &[&str],
) -> Result<ExactBodyEvidence<'s, 'a>, ExactSearchError> {
    let raw = exact_live_normalizer_input(owner, &row).map_err(ExactSearchError::Revalidation)?;
    let normalized = normalize_search_text(&raw);
    // Construct typed evidence from this live row and actual native
    // normalizer return right here. No caller assertion or index text.
    let evidence = NormalizedLiveEvidence {
        owner: &row.admitted_owner,
        document_id: row.document_id,
        message_rowid: row.message_rowid,
        source: &row.source,
        account_ref: &row.account_ref,
        conversation_id: &row.conversation_id,
        message_id: &row.message_id,
        body: &row.body,
        message_sender: row
            .message_sender
            .as_deref()
            .ok_or(ExactSearchError::Revalidation(
                ExactRevalidationError::InvalidLiveRow,
            ))?,
        normalized_text: &normalized,
    };
    if !exact_live_matches(owner, &row, tokens, Some(evidence))
        .map_err(ExactSearchError::Revalidation)?
    {
        return Ok(ExactBodyEvidence::Unmatched(row));
    }
    Ok(ExactBodyEvidence::Matched(VerifiedExactBodyRow {
        store,
        owner,
        row,
    }))
}

/// Internal ordered identity observation from the very same successfully
/// projected, revalidated read snapshot. The owning wrapper or caller closes
/// the transaction. IDs are not admission,
/// content or public wire fields. The original page wrapper consumes results.
pub(crate) struct ExactTextPageWithRank<'store> {
    store: &'store ReadStore,
    owner_id: String,
    scope: RetainedExactScope,
    terms: Vec<String>,
    trusted_base_url: String,
    results: Vec<Value>,
    selected_rowids: Vec<i64>,
    selected_locators: Vec<RetainedExactLocator>,
}

// Captured only from the actual original exact query and verified rows.
// Never reconstructed from projected JSON, a request rowid or another page.
struct RetainedExactScope {
    source: Option<String>,
    account_ref: Option<String>,
    conversation_ids: Option<Vec<String>>,
}
struct RetainedExactLocator {
    document_id: i64,
    message_rowid: i64,
    source: String,
    account_ref: String,
    conversation_id: String,
    message_id: String,
}
impl RetainedExactLocator {
    fn from_verified(row: &VerifiedExactBodyRow<'_, '_>) -> Self {
        let row = &row.row;
        Self {
            document_id: row.document_id,
            message_rowid: row.message_rowid,
            source: row.source.clone(),
            account_ref: row.account_ref.clone(),
            conversation_id: row.conversation_id.clone(),
            message_id: row.message_id.clone(),
        }
    }
    fn borrowed(&self) -> SearchFinalLocator<'_> {
        SearchFinalLocator {
            document_id: self.document_id,
            message_rowid: self.message_rowid,
            source: &self.source,
            account_ref: &self.account_ref,
            conversation_id: &self.conversation_id,
            message_id: &self.message_id,
        }
    }
}

impl ExactTextPageWithRank<'_> {
    pub(crate) fn selected_rowids(&self) -> &[i64] {
        &self.selected_rowids
    }

    /// The already-verified caller must still check its exact retained
    /// request and current read capability inside this same transaction.
    /// Re-read *only* the original selected locators; never rerun the index
    /// selection, refill or replace a missing/edited row with another.
    pub(crate) fn project_rechecked_selected_in_snapshot(
        &self,
        owner: &AdmittedOwner<'_>,
        snapshot: &rusqlite::Transaction<'_>,
        read: ReadCapabilityFact,
    ) -> Result<Vec<Value>, ExactSearchError> {
        if !std::ptr::eq(&self.store.connection, &**snapshot)
            || snapshot.is_autocommit()
            || self.owner_id != owner.user_id()
            || !matches!(read, ReadCapabilityFact::Enabled)
        {
            return Err(ExactSearchError::Revalidation(
                ExactRevalidationError::EvidenceMismatch,
            ));
        }
        if self.selected_locators.is_empty() {
            return Ok(Vec::new());
        }
        let conversations: Option<Vec<_>> = self
            .scope
            .conversation_ids
            .as_ref()
            .map(|ids| ids.iter().map(String::as_str).collect());
        let scope = SearchFinalScope {
            source: self.scope.source.as_deref(),
            account_ref: self.scope.account_ref.as_deref(),
            conversation_ids: conversations.as_deref(),
        };
        let locators: Vec<_> = self
            .selected_locators
            .iter()
            .map(RetainedExactLocator::borrowed)
            .collect();
        let rows = self
            .store
            .search_final_rows(owner, scope, &locators)
            .map_err(ExactSearchError::Final)?;
        let terms: Vec<_> = self.terms.iter().map(String::as_str).collect();
        let mut eligible = Vec::with_capacity(rows.len());
        for row in rows {
            if let Some(verified) = verify_exact_body_row(self.store, owner, row, &terms)? {
                eligible.push(verified);
            }
        }
        // Both existing ordinary routing/fields and exact scoped workspace
        // policy belong to the same current rows in the still-held snapshot.
        let policies = eligible
            .iter()
            .map(|verified| {
                self.store
                    .workspace_policy_for_search_row_in_snapshot(
                        owner,
                        &verified.row,
                        snapshot,
                        read,
                    )
                    .map_err(ExactSearchError::Policy)
            })
            .collect::<Result<Vec<_>, _>>()?;
        let mut results =
            self.store
                .project_verified_exact_body_rows(owner, eligible, &self.trusted_base_url)?;
        if results.len() != policies.len() {
            return Err(ExactSearchError::Projection("search policy correlation"));
        }
        for (hit, policy) in results.iter_mut().zip(policies) {
            attach_search_analysis_policy(hit, policy)
                .map_err(|_| ExactSearchError::Projection("search policy correlation"))?;
        }
        Ok(results)
    }
}

impl ReadStore {
    /// Bounded text-only page. Raw query belongs to the existing validated
    /// request adapter. Actual complete native normalization is required by
    /// this module at compile time, with no alternate external normalizer.
    /// No replacement rows when candidates disappear or no longer match.
    pub(crate) fn exact_search_text_page(
        &self,
        owner: &AdmittedOwner<'_>,
        scope: ExactTextScope<'_>,
        raw_query: &str,
        limit: i64,
        offset: i64,
        trusted_base_url: &str,
    ) -> Result<Vec<Value>, ExactSearchError> {
        self.exact_search_text_page_with_rank(
            owner,
            scope,
            raw_query,
            limit,
            offset,
            trusted_base_url,
        )
        .map(|page| page.results)
    }

    /// Same ordinary query path and snapshot as the existing wrapper. No
    /// second candidate query, caller-provided row IDs or additional reads.
    pub(crate) fn exact_search_text_page_with_rank<'store>(
        &'store self,
        owner: &AdmittedOwner<'_>,
        scope: ExactTextScope<'_>,
        raw_query: &str,
        limit: i64,
        offset: i64,
        trusted_base_url: &str,
    ) -> Result<ExactTextPageWithRank<'store>, ExactSearchError> {
        self.exact_search_text_page_with_rank_impl(
            owner,
            scope,
            raw_query,
            limit,
            offset,
            trusted_base_url,
            None,
        )
    }

    /// The already-admitted same-store snapshot variant. No new read open,
    /// caller-owned transaction is never committed/rolled back here.
    pub(crate) fn exact_search_text_page_with_rank_in_snapshot<'store>(
        &'store self,
        owner: &AdmittedOwner<'_>,
        scope: ExactTextScope<'_>,
        raw_query: &str,
        limit: i64,
        offset: i64,
        trusted_base_url: &str,
        snapshot: &rusqlite::Transaction<'_>,
    ) -> Result<ExactTextPageWithRank<'store>, ExactSearchError> {
        if !std::ptr::eq(&self.connection, &**snapshot) || snapshot.is_autocommit() {
            return Err(ExactSearchError::Revalidation(
                ExactRevalidationError::EvidenceMismatch,
            ));
        }
        self.exact_search_text_page_with_rank_impl(
            owner,
            scope,
            raw_query,
            limit,
            offset,
            trusted_base_url,
            Some(snapshot),
        )
    }

    fn exact_search_text_page_with_rank_impl<'store>(
        &'store self,
        owner: &AdmittedOwner<'_>,
        scope: ExactTextScope<'_>,
        raw_query: &str,
        limit: i64,
        offset: i64,
        trusted_base_url: &str,
        caller_snapshot: Option<&rusqlite::Transaction<'_>>,
    ) -> Result<ExactTextPageWithRank<'store>, ExactSearchError> {
        let retained_scope = RetainedExactScope {
            source: scope.source.map(str::to_owned),
            account_ref: scope.account_ref.map(str::to_owned),
            conversation_ids: scope
                .conversation_ids
                .map(|ids| ids.iter().map(|id| (*id).to_owned()).collect()),
        };
        let normalized_query = normalize_search_text(raw_query);
        let terms = prepare_normalized_query(&normalized_query)
            .map_err(|_| ExactSearchError::InvalidQuery)?;
        let Some(terms) = terms else {
            return Ok(ExactTextPageWithRank {
                store: self,
                owner_id: owner.user_id().to_owned(),
                scope: retained_scope,
                terms: Vec::new(),
                trusted_base_url: trusted_base_url.to_owned(),
                results: Vec::new(),
                selected_rowids: Vec::new(),
                selected_locators: Vec::new(),
            });
        };
        if terms.requires_unindexed() {
            return Err(ExactSearchError::UnsupportedUnindexed);
        }
        // One read snapshot for the candidate/final/routing reads. All values
        // are accumulated privately and only returned if every required
        // effect/projection succeeds. No writes or refresh side effects.
        let owned_snapshot = if caller_snapshot.is_none() {
            Some(
                self.connection
                    .unchecked_transaction()
                    .map_err(ExactSearchError::Storage)?,
            )
        } else {
            None
        };
        let final_scope = SearchFinalScope {
            source: scope.source,
            account_ref: scope.account_ref,
            conversation_ids: scope.conversation_ids,
        };
        let candidates = self
            .indexed_exact_text_page(owner, scope, &terms.tokens, limit, offset)
            .map_err(ExactSearchError::Candidate)?;
        let locators: Vec<_> = candidates
            .iter()
            .map(|candidate| SearchFinalLocator {
                document_id: candidate.document_id,
                message_rowid: candidate.message_rowid,
                source: &candidate.source,
                account_ref: &candidate.account_ref,
                conversation_id: &candidate.conversation_id,
                message_id: &candidate.message_id,
            })
            .collect();
        let rows = self
            .search_final_rows(owner, final_scope, &locators)
            .map_err(ExactSearchError::Final)?;
        let mut eligible = Vec::with_capacity(rows.len());
        for row in rows {
            if let Some(verified) = verify_exact_body_row(self, owner, row, &terms.tokens)? {
                eligible.push(verified);
            }
        }
        // Preserve the actual admitted/revalidated order, not original
        // index locators or projected public message IDs. No extra SQL.
        let selected_rowids = eligible
            .iter()
            .map(|verified| verified.row.message_rowid)
            .collect();
        let selected_locators = eligible
            .iter()
            .map(RetainedExactLocator::from_verified)
            .collect();
        let retained_terms = terms
            .tokens
            .iter()
            .map(|token| (*token).to_owned())
            .collect();
        let results = self.project_verified_exact_body_rows(owner, eligible, trusted_base_url)?;
        if let Some(snapshot) = owned_snapshot {
            snapshot.commit().map_err(ExactSearchError::Storage)?;
        }
        Ok(ExactTextPageWithRank {
            store: self,
            owner_id: owner.user_id().to_owned(),
            scope: retained_scope,
            terms: retained_terms,
            trusted_base_url: trusted_base_url.to_owned(),
            results,
            selected_rowids,
            selected_locators,
        })
    }

    /// The exact legacy hit fields, from actual live body proof and the
    /// existing bounded same-owner routing metadata batch. No attachment
    /// content or envelope/admission is added.
    pub(crate) fn project_verified_exact_body_rows<'s, 'a>(
        &'s self,
        owner: &'a AdmittedOwner<'a>,
        eligible: Vec<VerifiedExactBodyRow<'s, 'a>>,
        trusted_base_url: &str,
    ) -> Result<Vec<Value>, ExactSearchError> {
        if eligible.len() > 200
            || eligible.iter().any(|verified| {
                !std::ptr::eq(verified.store, self)
                    || !std::ptr::eq(verified.owner, owner)
                    || verified.row.admitted_owner != owner.user_id()
            })
        {
            return Err(ExactSearchError::Revalidation(
                ExactRevalidationError::EvidenceMismatch,
            ));
        }
        let eligible: Vec<_> = eligible.into_iter().map(|verified| verified.row).collect();
        let keys: Vec<_> = eligible
            .iter()
            .map(|row| SearchRoutingLocator {
                source: &row.source,
                message_id: &row.message_id,
            })
            .collect();
        let metadata = self
            .search_routing_batch(owner, &keys)
            .map_err(ExactSearchError::Routing)?;
        drop(keys);
        if metadata.len() != eligible.len() {
            return Err(ExactSearchError::Routing(SearchRoutingError::Unsupported));
        }
        let mut result = Vec::with_capacity(eligible.len());
        for (row, metadata) in eligible.into_iter().zip(metadata) {
            let projected = project_selected_search_hit(
                &row,
                &metadata,
                SelectedSearchKind::Exact,
                1.0,
                trusted_base_url,
            )?;
            result.push(projected);
        }
        Ok(result)
    }
}

/// Shared pure ordinary hit fields, no row selection/authority or I/O.
/// Callers still must prove the current scoped row and routing in their
/// exact private read path. No generic raw JSON or arbitrary match kind.
#[derive(Clone, Copy)]
pub(crate) enum SelectedSearchKind {
    Exact,
    Semantic,
    Fuzzy,
}
impl SelectedSearchKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Exact => "exact",
            Self::Semantic => "semantic",
            Self::Fuzzy => "fuzzy",
        }
    }
}

pub(crate) fn project_selected_search_hit(
    row: &SearchFinalRow,
    metadata: &SearchRouting,
    kind: SelectedSearchKind,
    score: f64,
    trusted_base_url: &str,
) -> Result<Value, ExactSearchError> {
    let routing = Routing {
        author_id: &metadata.author_id,
        author_name: &metadata.author_name,
        author_username: &metadata.author_username,
        author_first_name: &metadata.author_first_name,
        author_last_name: &metadata.author_last_name,
        reply_to_message_id: &metadata.reply_to_message_id,
        reply_to_msg_id: &metadata.reply_to_msg_id,
        reply_to_top_id: &metadata.reply_to_top_id,
        thread_id: &metadata.thread_id,
        forum_topic: metadata.forum_topic,
        is_exact_account_mention: metadata.is_exact_account_mention,
        is_reply_to_account: metadata.is_reply_to_account,
    };
    let received_at = row.received_at.ok_or(ExactSearchError::Revalidation(
        ExactRevalidationError::InvalidLiveRow,
    ))?;
    prepare_and_project_search_hit(SearchHitRow {
        source: &row.source,
        account_ref: &row.account_ref,
        conversation_id: &row.conversation_id,
        message_id: &row.message_id,
        peer_id: &row.peer_id,
        conversation_kind: &row.conversation_kind,
        direction: &row.direction,
        sender: &row.sender,
        sender_name: &row.sender_name,
        display_name: &row.display_name,
        received_at,
        provider_thread_id: &row.provider_thread_id,
        provider_reply_to: &row.provider_reply_to,
        routing,
        body: &row.body,
        match_type: kind.as_str(),
        score,
        trusted_base_url,
        peer_username: &row.peer_username,
    })
    .map_err(ExactSearchError::Projection)
}

#[cfg(test)]
#[path = "search_exact_composition_tests.rs"]
mod tests;
