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
        assert_eq!(
            pending_candidate_positions(&candidates, &[], i64::MAX, 1).unwrap(),
            []
        );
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
        assert_eq!(preview.positions, []);
        assert_eq!(preview.mode_used, ModeUsed::Text);
        let invalid = [RankObservation {
            kind: Kind::Semantic,
            score: f64::NAN,
        }];
        assert!(rank_preview(SemanticMessageMode::Semantic, true, &invalid, 1).is_err());
    }
}
