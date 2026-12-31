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
    search_routing::{SearchRouting, SearchRoutingError, SearchRoutingLocator},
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
        return Ok(None);
    }
    Ok(Some(VerifiedExactBodyRow { store, owner, row }))
}

/// Internal ordered identity observation from the very same successfully
/// projected, revalidated and committed read snapshot. IDs are not admission,
/// content or public wire fields. The original page wrapper consumes results.
pub(crate) struct ExactTextPageWithRank {
    results: Vec<Value>,
    selected_rowids: Vec<i64>,
}

impl ExactTextPageWithRank {
    pub(crate) fn selected_rowids(&self) -> &[i64] {
        &self.selected_rowids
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
    pub(crate) fn exact_search_text_page_with_rank(
        &self,
        owner: &AdmittedOwner<'_>,
        scope: ExactTextScope<'_>,
        raw_query: &str,
        limit: i64,
        offset: i64,
        trusted_base_url: &str,
    ) -> Result<ExactTextPageWithRank, ExactSearchError> {
        let normalized_query = normalize_search_text(raw_query);
        let terms = prepare_normalized_query(&normalized_query)
            .map_err(|_| ExactSearchError::InvalidQuery)?;
        let Some(terms) = terms else {
            return Ok(ExactTextPageWithRank {
                results: Vec::new(),
                selected_rowids: Vec::new(),
            });
        };
        if terms.requires_unindexed() {
            return Err(ExactSearchError::UnsupportedUnindexed);
        }
        // One read snapshot for the candidate/final/routing reads. All values
        // are accumulated privately and only returned if every required
        // effect/projection succeeds. No writes or refresh side effects.
        let snapshot = self
            .connection
            .unchecked_transaction()
            .map_err(ExactSearchError::Storage)?;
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
        let results = self.project_verified_exact_body_rows(owner, eligible, trusted_base_url)?;
        snapshot.commit().map_err(ExactSearchError::Storage)?;
        Ok(ExactTextPageWithRank {
            results,
            selected_rowids,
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
}
impl SelectedSearchKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Exact => "exact",
            Self::Semantic => "semantic",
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
mod tests {
    use super::*;
    use rusqlite::Connection;
    fn fixture() -> (ReadStore, Value) {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(include_str!(
            "../tests/fixtures/search_exact_composition.sql"
        ))
        .unwrap();
        db.execute_batch("PRAGMA query_only=ON;").unwrap();
        let cases: Value = Value::Array(
            [
                include_str!("../tests/fixtures/search_exact_composition.json"),
                include_str!("../tests/fixtures/search_exact_composition_filters.json"),
            ]
            .into_iter()
            .flat_map(|fixture| serde_json::from_str::<Vec<Value>>(fixture).unwrap())
            .collect(),
        );
        (ReadStore { connection: db }, cases)
    }
    fn text<'a>(v: &'a Value, k: &str) -> &'a str {
        v[k].as_str().unwrap()
    }
    #[test]
    fn exact_existing_supported_page_full_projection() {
        let (db, fixture) = fixture();
        for case in fixture.as_array().unwrap() {
            let owner = AdmittedOwner::from_admission(text(case, "owner")).unwrap();
            let ids: Option<Vec<_>> = case["conversation_ids"]
                .as_array()
                .map(|a| a.iter().map(|v| v.as_str().unwrap()).collect());
            let scope = ExactTextScope {
                source: case["source"].as_str(),
                account_ref: case["account_ref"].as_str(),
                conversation_ids: ids.as_deref(),
            };
            let result = db.exact_search_text_page(
                &owner,
                scope,
                text(case, "query"),
                case["limit"].as_i64().unwrap(),
                case["offset"].as_i64().unwrap(),
                text(case, "base_url"),
            );
            if let Some(error) = case["native_error"].as_str() {
                assert!(
                    matches!(result,Err(ExactSearchError::Projection(e)) if e==error),
                    "{}",
                    case["name"]
                );
            } else {
                assert_eq!(
                    serde_json::json!(result.unwrap()),
                    case["expected_native"],
                    "{}",
                    case["name"]
                );
            }
        }
    }
    #[test]
    fn selected_rank_ids_are_actual_same_page_and_not_foreign_alias_or_deleted() {
        let (db, _) = fixture();
        let owner = AdmittedOwner::from_admission("fixture-owner").unwrap();
        let scope = || ExactTextScope {
            source: Some("telegram"),
            account_ref: None,
            conversation_ids: None,
        };
        let page = db
            .exact_search_text_page_with_rank(
                &owner,
                scope(),
                "alpha beta",
                20,
                0,
                "https://fixture.invalid",
            )
            .unwrap();
        assert_eq!(page.selected_rowids(), &[13, 10]);
        let old_page = db
            .exact_search_text_page(
                &owner,
                scope(),
                "alpha beta",
                20,
                0,
                "https://fixture.invalid",
            )
            .unwrap();
        assert_eq!(page.results, old_page);
        let page = db
            .exact_search_text_page_with_rank(
                &owner,
                scope(),
                "alpha beta",
                1,
                1,
                "https://fixture.invalid",
            )
            .unwrap();
        assert_eq!(page.selected_rowids(), &[10]);
    }

    #[test]
    fn unsupported_short_never_falls_back_to_unindexed_database() {
        let db = ReadStore {
            connection: Connection::open_in_memory().unwrap(),
        };
        let owner = AdmittedOwner::from_admission("fixture-owner").unwrap();
        let scope = ExactTextScope {
            source: None,
            account_ref: None,
            conversation_ids: None,
        };
        assert!(matches!(
            db.exact_search_text_page(&owner, scope, "ab", 20, 0, ""),
            Err(ExactSearchError::UnsupportedUnindexed)
        ));
    }
}
