//! Attach the existing pure historical key planner to the retained
//! read-only configured bootstrap observation. No new key algorithm,
//! owner selection, SQL, write, key rebind, exclusion or policy decision.
use crate::configured_owner_principal::earliest_owner_bootstrap_observation::ExistingBootstrapObservation;
use userio_core::{
    project_historical_keys, HistoricalKeyFacts, HistoricalKeyProjection,
    HistoricalKeyProjectionError,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum HistoricalProjectionBlocker {
    MissingVerifiedWriterOwner,
    MissingCompleteWriterSnapshot,
    MissingObservedOrderProof,
}

pub(crate) struct UncommittableHistoricalKeys {
    proposals: Vec<HistoricalKeyProjection>,
}
impl UncommittableHistoricalKeys {
    pub(crate) fn proposals(&self) -> &[HistoricalKeyProjection] {
        &self.proposals
    }
    pub(crate) fn missing(&self) -> [HistoricalProjectionBlocker; 3] {
        [
            HistoricalProjectionBlocker::MissingVerifiedWriterOwner,
            HistoricalProjectionBlocker::MissingCompleteWriterSnapshot,
            HistoricalProjectionBlocker::MissingObservedOrderProof,
        ]
    }
}

/// Existing configured read-only owner identity supplies the expected owner,
/// not a caller owner argument. Already projected row and order metadata
/// remain unproved as a complete writer snapshot; never a usable key bind.
pub(crate) fn propose_retained_historical_keys(
    owner: &ExistingBootstrapObservation<'_>,
    rows: &[HistoricalKeyFacts<'_>],
    observed_telegram_order: &[&str],
) -> Result<UncommittableHistoricalKeys, HistoricalKeyProjectionError> {
    let owner_id = owner.configured_facts().user_id();
    let proposals = project_historical_keys(owner_id, rows, observed_telegram_order)?;
    Ok(UncommittableHistoricalKeys { proposals })
}

#[cfg(test)]
#[path = "historical_key_retained_projection_tests.rs"]
mod tests;
