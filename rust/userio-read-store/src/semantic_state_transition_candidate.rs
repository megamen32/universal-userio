//! Candidate-only semantic state reduction after explicit acknowledged chunks.
//! No state write, provider, digest/body access or positive index readiness.
use super::{
    semantic_chunk_resume_plan::PriorAcknowledgedPrefix,
    semantic_index_result_reduction::{
        reduce_index_result, LegacyRowDisposition, ObservedStop, RowChunkFacts,
    },
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ObservedExistingState<'a> {
    Absent,
    Present {
        conversation_matches: bool,
        message_matches: bool,
        source_matches: bool,
        chunks: u64,
        state: &'a str,
        // Exact comparison against the desired legacy error field, not its text.
        error_matches: bool,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct StateComparison<'a> {
    pub(crate) owner: &'a str,
    pub(crate) fingerprint: &'a str,
    pub(crate) rowid: i64,
    pub(crate) existing: ObservedExistingState<'a>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct TransitionObservation<'a> {
    pub(crate) owner: &'a str,
    pub(crate) fingerprint: &'a str,
    pub(crate) rowid: i64,
    // Fresh exact same source/message/conversation observation, already verified
    // by caller; not derived from the historical diagnostic counters.
    pub(crate) current_source_matches: bool,
    pub(crate) prior_ack: Option<PriorAcknowledgedPrefix<'a>>,
    pub(crate) comparison: Option<StateComparison<'a>>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum CandidateState {
    Error,
    Partial,
    Indexed,
}

impl CandidateState {
    fn legacy_name(self) -> &'static str {
        match self {
            Self::Error => "error",
            Self::Partial => "partial",
            Self::Indexed => "indexed",
        }
    }
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) enum StateDecision {
    Untouched,
    // Legacy result counted indexed due missing totals, but ACK evidence does
    // not cover the planned source. Never turn that old label into a candidate.
    WithheldIncomplete,
    AlreadyEqual { state: CandidateState, chunks: u64 },
    Candidate { state: CandidateState, chunks: u64 },
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) struct RowStateDecision {
    pub(crate) rowid: i64,
    pub(crate) decision: StateDecision,
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) struct IncoherentTransitionFacts;

/// Reuse the exact existing legacy result reducer rather than recomputing its
/// diagnostic counters. A new indexed candidate needs complete acknowledged
/// coverage, even when the legacy diagnostic reported Indexed prematurely.
/// Comparisons are against the exact desired state and error for this row.
pub(crate) fn propose_state_decisions(
    owner: &str,
    fingerprint: &str,
    stop: ObservedStop,
    chunks: &[RowChunkFacts<'_>],
    observations: &[TransitionObservation<'_>],
) -> Result<Vec<RowStateDecision>, IncoherentTransitionFacts> {
    let legacy = reduce_index_result(owner, fingerprint, stop, chunks)
        .map_err(|_| IncoherentTransitionFacts)?;
    if observations.len() != chunks.len() {
        return Err(IncoherentTransitionFacts);
    }
    let mut result = Vec::with_capacity(chunks.len());
    for ((facts, observed), historical) in chunks.iter().zip(observations).zip(legacy.rows) {
        if observed.owner != owner
            || observed.fingerprint != fingerprint
            || observed.rowid != facts.rowid
            || !observed.current_source_matches
        {
            return Err(IncoherentTransitionFacts);
        }
        if facts.prior_chunks > 0 {
            let ack = observed.prior_ack.ok_or(IncoherentTransitionFacts)?;
            if ack.owner != owner
                || ack.fingerprint != fingerprint
                || ack.rowid != facts.rowid
                || !ack.source_matches
                || ack.chunks != facts.prior_chunks
            {
                return Err(IncoherentTransitionFacts);
            }
        }
        let count = historical.observed_chunks;
        let desired = match historical.legacy_disposition {
            LegacyRowDisposition::Untouched => None,
            LegacyRowDisposition::Error => Some(CandidateState::Error),
            LegacyRowDisposition::Partial => Some(CandidateState::Partial),
            LegacyRowDisposition::Indexed if count == facts.planned_total && count != 0 => {
                Some(CandidateState::Indexed)
            }
            LegacyRowDisposition::Indexed => None,
        };
        let decision = if let Some(state) = desired {
            let comparison = observed.comparison.ok_or(IncoherentTransitionFacts)?;
            if comparison.owner != owner
                || comparison.fingerprint != fingerprint
                || comparison.rowid != facts.rowid
            {
                return Err(IncoherentTransitionFacts);
            }
            // Exact _write_state no-op equality, scoped identity checked above.
            if matches!(comparison.existing, ObservedExistingState::Present {
                conversation_matches: true, message_matches: true, source_matches: true,
                chunks, state: old, error_matches: true,
            } if chunks == count && old == state.legacy_name())
            {
                StateDecision::AlreadyEqual {
                    state,
                    chunks: count,
                }
            } else {
                StateDecision::Candidate {
                    state,
                    chunks: count,
                }
            }
        } else if historical.legacy_disposition == LegacyRowDisposition::Indexed {
            StateDecision::WithheldIncomplete
        } else {
            StateDecision::Untouched
        };
        result.push(RowStateDecision {
            rowid: facts.rowid,
            decision,
        });
    }
    Ok(result)
}

#[cfg(test)]
#[path = "semantic_state_transition_candidate_tests.rs"]
mod tests;
