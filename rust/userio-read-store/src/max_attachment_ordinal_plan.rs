//! Candidate-only legacy MAX attachment ordinal sequence. No DELETE or writer.
//! The caller must retain the exact message and complete prior snapshot, and
//! separately observe every ordered upsert before stale ordinals are reported.
use super::{
    AttachmentFactsError, AttachmentObservation, AttachmentProposal, ObservedAttachment,
    PreparedAttachment,
};
use crate::AdmittedOwner;
use std::collections::{BTreeSet, HashSet};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct MaxMessageScope<'a> {
    pub(crate) owner: &'a str,
    pub(crate) source: &'a str,
    pub(crate) message_id: &'a str,
    pub(crate) conversation_id: &'a str,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct CompletePriorOrdinals<'a> {
    pub(crate) scope: MaxMessageScope<'a>,
    pub(crate) exact_parent_verified: bool,
    pub(crate) complete: bool,
    pub(crate) indices: &'a [i64],
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) struct OrderedOrdinalProposal {
    pub(crate) idx: i64,
    pub(crate) action: AttachmentProposal,
}

#[derive(Debug)]
pub(crate) struct MaxAttachmentSequence<'a> {
    scope: MaxMessageScope<'a>,
    prior: BTreeSet<i64>,
    incoming: HashSet<i64>,
    ordered: Vec<OrderedOrdinalProposal>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ObservedOrdinalEffect {
    Unchanged,
    Inserted,
    ReplacedWithCompleteSnapshot,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct OrdinalEffectObservation<'a> {
    pub(crate) scope: MaxMessageScope<'a>,
    pub(crate) idx: i64,
    // Existing trusted producer must verify exact intended metadata and
    // effect/readback for this ordinal. No producer or writer provided here.
    pub(crate) exact_intended_state_verified: bool,
    pub(crate) effect: ObservedOrdinalEffect,
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) struct StaleOrdinalCandidates(pub(crate) Vec<i64>);

#[derive(Debug, Eq, PartialEq)]
pub(crate) enum MaxOrdinalError {
    MissingSnapshot,
    IncoherentSnapshot,
    MissingUpsertObservations,
    IncoherentUpsertObservations,
    AttachmentFacts(AttachmentFactsError),
}

/// Legacy MAX reads old indices only when the parent was inserted or the
/// exact previous parent exists. The parent proof and complete snapshot must
/// already exist; do not infer them from an unverified descriptor.
pub(crate) fn plan_max_attachment_sequence<'a>(
    owner: &AdmittedOwner<'_>,
    scope: MaxMessageScope<'a>,
    prior: Option<CompletePriorOrdinals<'a>>,
    incoming: &[PreparedAttachment<'_>],
    observations: &[AttachmentObservation<'_>],
) -> Result<MaxAttachmentSequence<'a>, MaxOrdinalError> {
    use MaxOrdinalError::*;
    let prior = prior.ok_or(MissingSnapshot)?;
    if scope.owner != owner.user_id()
        || scope.source != "max"
        || scope.message_id.is_empty()
        || scope.conversation_id.is_empty()
        || prior.scope != scope
        || !prior.complete
        || !prior.exact_parent_verified
        || incoming.len() != observations.len()
    {
        return Err(IncoherentSnapshot);
    }
    let prior_set: BTreeSet<_> = prior.indices.iter().copied().collect();
    if prior_set.len() != prior.indices.len() {
        return Err(IncoherentSnapshot);
    }
    let mut incoming_set = HashSet::new();
    let mut ordered = Vec::with_capacity(incoming.len());
    for (prepared, observed) in incoming.iter().zip(observations) {
        let s = prepared.scope;
        if s.owner != scope.owner
            || s.source != scope.source
            || s.message_id != scope.message_id
            || s.conversation_id != scope.conversation_id
            || !incoming_set.insert(s.idx)
        {
            // Duplicate incoming ordinals need sequential state observations
            // after each upsert; one pre-loop snapshot cannot prove those.
            return Err(IncoherentSnapshot);
        }
        let present = matches!(observed.existing, ObservedAttachment::Present { .. });
        if present != prior_set.contains(&s.idx) {
            return Err(IncoherentSnapshot);
        }
        let action = prepared
            .propose(true, Some(*observed))
            .map_err(AttachmentFacts)?;
        ordered.push(OrderedOrdinalProposal { idx: s.idx, action });
    }
    Ok(MaxAttachmentSequence {
        scope,
        prior: prior_set,
        incoming: incoming_set,
        ordered,
    })
}

impl MaxAttachmentSequence<'_> {
    pub(crate) fn ordered_upserts(&self) -> &[OrderedOrdinalProposal] {
        &self.ordered
    }

    /// The actual writer is absent. Only complete, already verified ordered
    /// observations can justify the stale *candidate* set. No DELETE, SQL
    /// executor or authority follows even when these facts match.
    pub(crate) fn stale_after_observed_upserts(
        &self,
        observed: Option<&[OrdinalEffectObservation<'_>]>,
    ) -> Result<StaleOrdinalCandidates, MaxOrdinalError> {
        use MaxOrdinalError::*;
        let observed = observed.ok_or(MissingUpsertObservations)?;
        if observed.len() != self.ordered.len() {
            return Err(IncoherentUpsertObservations);
        }
        for (planned, receipt) in self.ordered.iter().zip(observed) {
            if receipt.scope != self.scope
                || receipt.idx != planned.idx
                || !receipt.exact_intended_state_verified
                || !matches!(
                    (&planned.action, receipt.effect),
                    (
                        AttachmentProposal::Unchanged,
                        ObservedOrdinalEffect::Unchanged
                    ) | (
                        AttachmentProposal::InsertCandidate { .. },
                        ObservedOrdinalEffect::Inserted
                    ) | (
                        AttachmentProposal::ReplacementRequiresCompleteSnapshot { .. },
                        ObservedOrdinalEffect::ReplacedWithCompleteSnapshot
                    )
                )
            {
                return Err(IncoherentUpsertObservations);
            }
        }
        // Exact sorted legacy prior minus incoming set, after all upserts.
        Ok(StaleOrdinalCandidates(
            self.prior
                .iter()
                .filter(|idx| !self.incoming.contains(*idx))
                .copied()
                .collect(),
        ))
    }
}

#[cfg(test)]
#[path = "max_attachment_ordinal_plan_tests.rs"]
mod tests;

// Fixed stale ordinal DELETE source only; actual writer unavailable.
#[path = "max_stale_attachment_delete_source.rs"]
mod delete_source;
