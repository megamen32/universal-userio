//! Exact legacy message-search rank/paging plan. The only production entry
//! is from the actual same-request Qdrant response receipt. It cannot emit
//! a message: live-row, coverage and hybrid text-selection proofs remain
//! required. Pure rank inputs below are metadata, not trusted row receipts.
use super::{BoundQdrantCandidateResponse, QdrantPostError, UntrustedQdrantCandidate};
use crate::{
    read_process_startup::trusted_composition::configured_search_admission::configured_semantic_admission::BoundHybridExactSelection,
    search_request_params::SemanticMessageMode,
};
use std::collections::BTreeSet;
use userio_core::semantic_live_candidate::CandidateQueryScope;

#[path = "semantic_live_row_observation.rs"]
mod live_row_observation;
use crate::{
    search_exact_composition::{project_selected_search_hit, ExactSearchError, SelectedSearchKind},
    search_final_rows::{SearchFinalError, SearchFinalScope},
    search_private_entry::attach_search_analysis_policy,
    search_routing::{SearchRoutingError, SearchRoutingLocator},
    workspace_chat_policy::ReadCapabilityFact,
    workspace_chat_policy_reader::WorkspacePolicyReadError,
    AdmittedOwner,
};
use live_row_observation::{
    observe_current_row, select_current_display_locator, CandidateRowObservation,
    RowObservationError,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum RankPlanError {
    InvalidPaging,
    InvalidScore,
    MissingHybridTextSelection,
    Changed,
}

fn bounds(offset: i64, limit: u16) -> Result<(usize, usize), RankPlanError> {
    if offset < 0 || !(1..=200).contains(&limit) {
        return Err(RankPlanError::InvalidPaging);
    }
    Ok((
        usize::try_from(offset).unwrap_or(usize::MAX),
        usize::from(limit),
    ))
}

/// Legacy computes fresh candidate positions after excluding only exact
/// rowids. Fuzzy rows don't mutate seen. Page before current-row checks;
/// a rejected row must not cause a replacement candidate to be added.
fn pending_candidate_positions(
    candidates: &[UntrustedQdrantCandidate],
    already_exact: &[i64],
    offset: i64,
    limit: u16,
) -> Result<Vec<usize>, RankPlanError> {
    let (offset, limit) = bounds(offset, limit)?;
    let seen: BTreeSet<String> = already_exact.iter().map(i64::to_string).collect();
    if candidates
        .iter()
        .any(|candidate| !candidate.score.is_finite())
    {
        return Err(RankPlanError::InvalidScore);
    }
    Ok(candidates
        .iter()
        .enumerate()
        .filter(|(_, candidate)| !seen.contains(&candidate.message_rowid))
        .skip(offset)
        .take(limit)
        .map(|(index, _)| index)
        .collect())
}

/// Only pointers into the already-held untrusted response, no row, score,
/// ID getter or final result. This fact deliberately has no positive
/// emission API. A future caller must obtain independently verified rows.
struct PendingSemanticPage<'a> {
    candidates: &'a [UntrustedQdrantCandidate],
    positions: Vec<usize>,
}

impl BoundQdrantCandidateResponse<'_, '_, '_, '_, '_, '_, '_, '_, '_, '_, '_> {
    // Actual same-request source; no arbitrary owner, mode, page or filter.
    // Hybrid requires a previously selected exact-text leg from that same
    // retained proof, never a post-provider replacement query. The caller
    // must have executed the supported text leg first.
    fn plan_private_semantic_page(
        &self,
        hybrid_exact: Option<&BoundHybridExactSelection<'_, '_, '_>>,
    ) -> Result<PendingSemanticPage<'_>, RankPlanError> {
        self.recheck()
            .map_err(|_: QdrantPostError| RankPlanError::Changed)?;
        let retained = self
            .embedding
            .request
            .agents
            .tls
            .client
            .custody
            .embedding
            .request;
        let (_, params) = retained
            .bound
            .rechecked_metadata_inputs(retained.runtime)
            .map_err(|_| RankPlanError::Changed)?;
        let exact_ids = match (params.mode, hybrid_exact) {
            (SemanticMessageMode::Semantic, None) => &[][..],
            (SemanticMessageMode::Hybrid, Some(selected)) => selected
                .rechecked_rowids_for(retained.runtime, retained.bound)
                .map_err(|_| RankPlanError::Changed)?,
            (SemanticMessageMode::Hybrid, None) => {
                return Err(RankPlanError::MissingHybridTextSelection)
            }
            (SemanticMessageMode::Semantic, Some(_)) => return Err(RankPlanError::Changed),
        };
        let positions =
            pending_candidate_positions(&self.candidates, exact_ids, params.offset, params.limit)?;
        self.recheck()
            .map_err(|_: QdrantPostError| RankPlanError::Changed)?;
        Ok(PendingSemanticPage {
            candidates: &self.candidates,
            positions,
        })
    }
}

#[derive(Debug)]
enum RowCheckStageError {
    Plan(RankPlanError),
    Changed,
    Storage(rusqlite::Error),
    Row(RowObservationError),
    Final(SearchFinalError),
    Routing(SearchRoutingError),
    Projection(ExactSearchError),
    Policy(WorkspacePolicyReadError),
}

/// Opaque checks in candidate page order, tied to the exact same response.
/// No content, result/owner/row/hash getter or admission; the snapshot is
/// closed, so even non-refused checks are not a current display-row receipt.
struct BoundSemanticRowChecks<'a> {
    page: PendingSemanticPage<'a>,
    checks: Vec<CandidateRowObservation>,
}

impl BoundQdrantCandidateResponse<'_, '_, '_, '_, '_, '_, '_, '_, '_, '_, '_> {
    // Dormant actual retained source. Candidate IDs come only from the
    // previously prepared same-request provider receipt, never raw request
    // owner/row IDs. No transport route calls this.
    fn observe_private_semantic_row_checks(
        &self,
        hybrid_exact: Option<&BoundHybridExactSelection<'_, '_, '_>>,
    ) -> Result<BoundSemanticRowChecks<'_>, RowCheckStageError> {
        let page = self
            .plan_private_semantic_page(hybrid_exact)
            .map_err(RowCheckStageError::Plan)?;
        let retained = self
            .embedding
            .request
            .agents
            .tls
            .client
            .custody
            .embedding
            .request;
        let (verified, params) = retained
            .bound
            .rechecked_metadata_inputs(retained.runtime)
            .map_err(|_| RowCheckStageError::Changed)?;
        let (runtime, _) = retained.runtime.retained_pair();
        let store = runtime.service().store();
        let snapshot = store
            .connection
            .unchecked_transaction()
            .map_err(RowCheckStageError::Storage)?;
        // The existing full capability/request recheck owns its own SQLite
        // snapshot, so do not call it inside this read transaction. The exact
        // configured identity is checked again inside, and full retained
        // request/config/capability rechecks bracket the entire observation.
        // This is a negative observation, not an atomic public read grant.
        let observed: Result<Vec<CandidateRowObservation>, RowCheckStageError> = (|| {
            let identity = verified
                .current_identity(store)
                .map_err(|_| RowCheckStageError::Changed)?;
            let conversations: Vec<_> =
                params.conversation_ids.iter().map(String::as_str).collect();
            let scope = CandidateQueryScope {
                owner: identity.user_id(),
                source: params.source.as_deref(),
                account_ref: params.account_ref.as_deref(),
                conversation_ids: &conversations,
            };
            let mut checks = Vec::with_capacity(page.positions.len());
            for &position in &page.positions {
                let candidate = page
                    .candidates
                    .get(position)
                    .ok_or(RowCheckStageError::Changed)?;
                checks.push(
                    observe_current_row(&snapshot, &scope, candidate)
                        .map_err(RowCheckStageError::Row)?,
                );
            }
            verified
                .current_identity(store)
                .map_err(|_| RowCheckStageError::Changed)?;
            Ok(checks)
        })();
        snapshot.rollback().map_err(RowCheckStageError::Storage)?;
        let checks = observed?;
        self.recheck().map_err(|_| RowCheckStageError::Changed)?;
        Ok(BoundSemanticRowChecks { page, checks })
    }
}

/// Private bounded JSON hit batch for semantic-only or exact-only hybrid,
/// not a complete HTTP envelope. Coverage/semantic status and actual
/// request orchestration remain required; no public result getter.
struct BoundSemanticHitBatch<'a> {
    page: PendingSemanticPage<'a>,
    hits: Vec<serde_json::Value>,
    mode_used: ModeUsed,
}

impl BoundQdrantCandidateResponse<'_, '_, '_, '_, '_, '_, '_, '_, '_, '_, '_> {
    /// Actual same-request retained source. No active caller or arbitrary
    /// owner, candidate ID, capability, policy, content or URL input.
    fn prepare_private_semantic_hit_batch(
        &self,
        hybrid_exact: Option<&BoundHybridExactSelection<'_, '_, '_>>,
    ) -> Result<BoundSemanticHitBatch<'_>, RowCheckStageError> {
        let page = self
            .plan_private_semantic_page(hybrid_exact)
            .map_err(RowCheckStageError::Plan)?;
        let retained = self
            .embedding
            .request
            .agents
            .tls
            .client
            .custody
            .embedding
            .request;
        let (runtime, _) = retained.runtime.retained_pair();
        let store = runtime.service().store();
        let snapshot = store
            .connection
            .unchecked_transaction()
            .map_err(RowCheckStageError::Storage)?;
        let projected: Result<_, RowCheckStageError> = (|| {
            // The very same retained Transaction now observes all bound
            // capability values, configured owner, current rows, routing and
            // workspace policy. No synthetic read-enabled bit or nested query.
            let (identity, params) = retained
                .bound
                .rechecked_snapshot_metadata_inputs(retained.runtime, &snapshot)
                .map_err(|_| RowCheckStageError::Changed)?;
            let owner = AdmittedOwner::from_admission(identity.user_id())
                .ok_or(RowCheckStageError::Changed)?;
            let conversations: Vec<_> =
                params.conversation_ids.iter().map(String::as_str).collect();
            let scope = CandidateQueryScope {
                owner: identity.user_id(),
                source: params.source.as_deref(),
                account_ref: params.account_ref.as_deref(),
                conversation_ids: &conversations,
            };
            // Only the original exact selected locators are reread here.
            // Earlier rowids have already suppressed the semantic slice;
            // dropping a stale exact row must not reopen that slice or refill.
            let exact_hits = match (params.mode, hybrid_exact) {
                (SemanticMessageMode::Semantic, None) => Vec::new(),
                (SemanticMessageMode::Hybrid, Some(exact)) => exact
                    .project_rechecked_current_exact_hits(
                        retained.runtime,
                        retained.bound,
                        &snapshot,
                        &owner,
                    )
                    .map_err(|_| RowCheckStageError::Changed)?,
                _ => return Err(RowCheckStageError::Changed),
            };
            if exact_hits.len() > usize::from(params.limit) {
                return Err(RowCheckStageError::Changed);
            }
            let mut selected = Vec::with_capacity(page.positions.len());
            // The legacy slice was chosen before these checks. Refused
            // candidates are dropped; no refill or replacement query.
            for &position in &page.positions {
                let candidate = page
                    .candidates
                    .get(position)
                    .ok_or(RowCheckStageError::Changed)?;
                if let Some(locator) = select_current_display_locator(&snapshot, &scope, candidate)
                    .map_err(RowCheckStageError::Row)?
                {
                    selected.push(locator);
                }
            }
            let locators: Vec<_> = selected
                .iter()
                .map(|locator| locator.final_locator())
                .collect();
            let final_scope = SearchFinalScope {
                source: scope.source,
                account_ref: scope.account_ref,
                conversation_ids: (!conversations.is_empty()).then_some(conversations.as_slice()),
            };
            let rows = store
                .search_final_rows(&owner, final_scope, &locators)
                .map_err(RowCheckStageError::Final)?;
            if rows.len() != selected.len()
                || !rows
                    .iter()
                    .zip(&selected)
                    .all(|(row, locator)| locator.matches_display_row(&snapshot, row))
            {
                return Err(RowCheckStageError::Changed);
            }
            let exact_count = exact_hits.len();
            let mut observations: Vec<_> = exact_hits
                .iter()
                .map(|_| RankObservation {
                    kind: Kind::Exact,
                    score: 1.0,
                })
                .collect();
            observations.extend(selected.iter().map(|row| RankObservation {
                kind: Kind::Semantic,
                score: row.score(),
            }));
            let rank = rank_preview(params.mode, true, &observations, params.limit)
                .map_err(RowCheckStageError::Plan)?;
            let mode_used = rank.mode_used;
            // Only the semantic rows making the final ranked page need
            // routing/policy/hit projection. The full selected list still
            // determines mode_used, including semantic hits pushed out of
            // a full exact page, exactly as legacy _mode_used.
            let semantic_positions: Vec<_> = rank
                .positions
                .iter()
                .filter_map(|&index| index.checked_sub(exact_count))
                .collect();
            let mut keys = Vec::with_capacity(semantic_positions.len());
            for &index in &semantic_positions {
                let row = rows.get(index).ok_or(RowCheckStageError::Changed)?;
                keys.push(SearchRoutingLocator {
                    source: &row.source,
                    message_id: &row.message_id,
                });
            }
            let routing = store
                .search_routing_batch(&owner, &keys)
                .map_err(RowCheckStageError::Routing)?;
            if routing.len() != semantic_positions.len() {
                return Err(RowCheckStageError::Changed);
            }
            let mut semantic_routing = routing.iter();
            let mut exact_hits = exact_hits.into_iter().map(Some).collect::<Vec<_>>();
            let mut hits = Vec::with_capacity(rank.positions.len());
            for index in rank.positions {
                if index < exact_count {
                    hits.push(
                        exact_hits
                            .get_mut(index)
                            .and_then(Option::take)
                            .ok_or(RowCheckStageError::Changed)?,
                    );
                    continue;
                }
                let index = index - exact_count;
                let row = rows.get(index).ok_or(RowCheckStageError::Changed)?;
                let metadata = semantic_routing.next().ok_or(RowCheckStageError::Changed)?;
                let mut hit = project_selected_search_hit(
                    row,
                    metadata,
                    SelectedSearchKind::Semantic,
                    selected
                        .get(index)
                        .ok_or(RowCheckStageError::Changed)?
                        .score(),
                    "https://msg.bezrabotnyi.com",
                )
                .map_err(RowCheckStageError::Projection)?;
                let policy = store
                    .workspace_policy_for_search_row_in_snapshot(
                        &owner,
                        row,
                        &snapshot,
                        ReadCapabilityFact::Enabled,
                    )
                    .map_err(RowCheckStageError::Policy)?;
                attach_search_analysis_policy(&mut hit, policy)
                    .map_err(|_| RowCheckStageError::Changed)?;
                hits.push(hit);
            }
            if semantic_routing.next().is_some() {
                return Err(RowCheckStageError::Changed);
            }
            retained
                .bound
                .rechecked_snapshot_metadata_inputs(retained.runtime, &snapshot)
                .map_err(|_| RowCheckStageError::Changed)?;
            Ok((hits, mode_used))
        })();
        snapshot.rollback().map_err(RowCheckStageError::Storage)?;
        let (hits, mode_used) = projected?;
        self.recheck().map_err(|_| RowCheckStageError::Changed)?;
        Ok(BoundSemanticHitBatch {
            page,
            hits,
            mode_used,
        })
    }
}

/// Pure terminal sort of already selected observations. These ordinary
/// ranking metadata are not row identities or permission. No public result
/// builder invokes this until independently verified selected row custody.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
enum Kind {
    Exact,
    Semantic,
    Fuzzy,
}

#[derive(Clone, Copy)]
struct RankObservation {
    kind: Kind,
    score: f64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ModeUsed {
    Text,
    Semantic,
    Hybrid,
}

struct RankPreview {
    positions: Vec<usize>,
    mode_used: ModeUsed,
}

fn rank_preview(
    requested: SemanticMessageMode,
    semantic_available: bool,
    observations: &[RankObservation],
    limit: u16,
) -> Result<RankPreview, RankPlanError> {
    let (_, limit) = bounds(0, limit)?;
    if observations.iter().any(|row| !row.score.is_finite()) {
        return Err(RankPlanError::InvalidScore);
    }
    // Legacy _mode_used sees the whole selected list, before truncation.
    let has_exact = observations.iter().any(|row| row.kind == Kind::Exact);
    let has_semantic = observations.iter().any(|row| row.kind == Kind::Semantic);
    let mode_used = if !semantic_available {
        ModeUsed::Text
    } else if requested == SemanticMessageMode::Hybrid && has_exact && has_semantic {
        ModeUsed::Hybrid
    } else if has_semantic {
        ModeUsed::Semantic
    } else {
        ModeUsed::Text
    };
    let mut positions: Vec<_> = (0..observations.len()).collect();
    // Stable sort preserves selected order on equal score, including +0/-0.
    positions.sort_by(|&left, &right| {
        let left = observations[left];
        let right = observations[right];
        left.kind.cmp(&right.kind).then_with(|| {
            right
                .score
                .partial_cmp(&left.score)
                .expect("finite scores checked")
        })
    });
    positions.truncate(limit);
    Ok(RankPreview {
        positions,
        mode_used,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn candidate(row: &str, score: f64) -> UntrustedQdrantCandidate {
        UntrustedQdrantCandidate {
            message_rowid: row.into(),
            score,
            conversation_id: "fictional-conversation".into(),
            message_id: "fictional-message".into(),
            body_sha256: String::new(),
        }
    }

    #[test]
    fn exact_seen_only_before_offset_no_refill_after_current_row_recheck() {
        let candidates = [
            candidate("10", 0.9),
            candidate("20", 0.8),
            candidate("30", 0.7),
            candidate("40", 0.6),
            candidate("50", 0.5),
        ];
        // Exact 10 excluded. Fuzzy 20 is NOT put in seen. Offset discards 20.
        // If later candidate 30 is refused, 50 must not refill the page.
        assert_eq!(
            pending_candidate_positions(&candidates, &[10], 1, 2).unwrap(),
            [2, 3]
        );
        assert!(pending_candidate_positions(&candidates, &[], i64::MAX, 1)
            .unwrap()
            .is_empty());
        assert!(pending_candidate_positions(&candidates, &[], -1, 1).is_err());
    }

    #[test]
    fn exact_then_semantic_then_fuzzy_stable_ties_and_mode_before_truncation() {
        let rows = [
            RankObservation {
                kind: Kind::Exact,
                score: 1.0,
            },
            RankObservation {
                kind: Kind::Fuzzy,
                score: 0.9,
            },
            RankObservation {
                kind: Kind::Semantic,
                score: 0.4,
            },
            RankObservation {
                kind: Kind::Semantic,
                score: 0.8,
            },
            RankObservation {
                kind: Kind::Semantic,
                score: 0.8,
            },
        ];
        let preview = rank_preview(SemanticMessageMode::Hybrid, true, &rows, 3).unwrap();
        assert_eq!(preview.positions, [0, 3, 4]);
        assert_eq!(preview.mode_used, ModeUsed::Hybrid);
        // Visible page contains only exact, but selected set has semantic.
        let preview = rank_preview(SemanticMessageMode::Hybrid, true, &rows, 1).unwrap();
        assert_eq!(preview.positions, [0]);
        assert_eq!(preview.mode_used, ModeUsed::Hybrid);
        let preview = rank_preview(SemanticMessageMode::Semantic, false, &[], 1).unwrap();
        assert!(preview.positions.is_empty());
        assert_eq!(preview.mode_used, ModeUsed::Text);
        let invalid = [RankObservation {
            kind: Kind::Semantic,
            score: f64::NAN,
        }];
        assert!(rank_preview(SemanticMessageMode::Semantic, true, &invalid, 1).is_err());
    }
}
