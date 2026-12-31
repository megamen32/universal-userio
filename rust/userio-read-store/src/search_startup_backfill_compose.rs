//! Compose the existing exact lexical constructor observation and bounded
//! candidate plan inside exclusive fictional scalar custody. The retained
//! read-only configured owner is only metadata, not proof of the same
//! writer, corpus snapshot, index changes or an actual complete marker.

use super::{
    search_existing_init_observation::{
        ExistingSearchInitializationBranch, ExistingSearchInitializationError,
        ExistingSearchInitializationObservation, ObservedLegacyMarker, WriterNeededReason,
    },
    SearchNormalizationCustody,
};
use crate::{
    configured_owner_principal::earliest_owner_bootstrap_observation::ExistingBootstrapObservation,
    search_backfill_private_plan::{
        plan as plan_backfill, Candidate, Contact, ExistingDocument, Message, Name, Plan, Profile,
    },
};

/// Projected fictional rows only, not a corpus query or verified snapshot.
pub(crate) struct ProjectedLexicalBackfillFacts<'a> {
    pub(crate) requested_limit: i64,
    pub(crate) contacts: &'a [Contact<'a>],
    pub(crate) names: &'a [Name<'a>],
    pub(crate) profiles: &'a [Profile<'a>],
    pub(crate) messages: &'a [Message<'a>],
    pub(crate) existing_documents: &'a [ExistingDocument<'a>],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum LexicalStartupBlocker {
    MissingSameStoreWriterOwnerProof,
    MissingCompleteGlobalCorpus,
    MissingObservedContactOrderProof,
    MissingConfirmedWriterEffects,
    MissingActualMarkerWriterProof,
}
const MISSING: [LexicalStartupBlocker; 5] = [
    LexicalStartupBlocker::MissingSameStoreWriterOwnerProof,
    LexicalStartupBlocker::MissingCompleteGlobalCorpus,
    LexicalStartupBlocker::MissingObservedContactOrderProof,
    LexicalStartupBlocker::MissingConfirmedWriterEffects,
    LexicalStartupBlocker::MissingActualMarkerWriterProof,
];

pub(crate) enum LexicalStartupBranch {
    WriterNeeded(WriterNeededReason),
    ExistingMarkerObservedNoWork,
    Candidates {
        effective_limit: usize,
        candidates: Vec<Candidate>,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum LexicalMarkerDisposition {
    NoWriteNeedsStructureWriter,
    ExistingOneObservedNoWrite,
    WithheldUntilCompleteGlobalCorpusAndConfirmedEffects,
}

/// There is deliberately no variant that proposes or confirms a complete
/// marker. Short candidates do not prove global exhaustion or the actual
/// inserted count. Legacy reports completion only after real writer effects.
pub(crate) struct UncommittableLexicalStartup {
    pub(crate) initialization: ExistingSearchInitializationObservation,
    pub(crate) branch: LexicalStartupBranch,
    pub(crate) marker: LexicalMarkerDisposition,
    pub(crate) missing: [LexicalStartupBlocker; 5],
}

#[derive(Debug)]
pub(crate) enum LexicalStartupCompositionError {
    Initialization(ExistingSearchInitializationError),
    IncoherentProjection,
    UnexpectedCandidatePlan,
}

impl SearchNormalizationCustody<'_> {
    /// Observe the real same-transaction structure/marker branch first,
    /// then reuse the existing pure bounded candidate plan only for literal
    /// marker zero. The supplied owner identifies a row scope, not this
    /// transaction or a write/corpus authorization. No corpus fetch occurs.
    pub(crate) fn propose_existing_lexical_backfill(
        &self,
        owner: &ExistingBootstrapObservation<'_>,
        facts: &ProjectedLexicalBackfillFacts<'_>,
    ) -> Result<UncommittableLexicalStartup, LexicalStartupCompositionError> {
        use ExistingSearchInitializationBranch::*;
        use LexicalStartupCompositionError::*;
        let initialization = self
            .observe_existing_initialization()
            .map_err(Initialization)?;
        let (branch, marker) =
            match initialization.branch {
                WriterNeeded(reason) => (
                    LexicalStartupBranch::WriterNeeded(reason),
                    LexicalMarkerDisposition::NoWriteNeedsStructureWriter,
                ),
                LegacyStructureSkip(ObservedLegacyMarker::ExactOne) => (
                    LexicalStartupBranch::ExistingMarkerObservedNoWork,
                    LexicalMarkerDisposition::ExistingOneObservedNoWrite,
                ),
                LegacyStructureSkip(ObservedLegacyMarker::ExactZero) => {
                    let owner_id = owner.configured_facts().user_id();
                    let effective_limit = facts.requested_limit.clamp(1, 10_000) as usize;
                    let planned = plan_backfill(
                        owner_id,
                        Some("0"),
                        facts.requested_limit,
                        facts.contacts,
                        facts.names,
                        facts.profiles,
                        facts.messages,
                        facts.existing_documents,
                    )
                    .map_err(|_| IncoherentProjection)?;
                    let Plan::Candidates(candidates) = planned else {
                        return Err(UnexpectedCandidatePlan);
                    };
                    if candidates.len() > effective_limit {
                        return Err(UnexpectedCandidatePlan);
                    }
                    (LexicalStartupBranch::Candidates {effective_limit,candidates},
                    LexicalMarkerDisposition::WithheldUntilCompleteGlobalCorpusAndConfirmedEffects)
                }
            };
        Ok(UncommittableLexicalStartup {
            initialization,
            branch,
            marker,
            missing: MISSING,
        })
    }
}

#[cfg(test)]
#[path = "search_startup_backfill_compose_tests.rs"]
mod tests;
