//! Candidate-only legacy `index_rows` contiguous checkpoint reduction.
//! Observation producers must bind the exact owner, namespace, ordered input
//! and fresh state comparison. This code cannot read or advance a checkpoint.
use std::collections::HashSet;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct ScopedInputRow<'a> {
    pub(crate) owner: &'a str,
    pub(crate) rowid: i64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct ObservedCheckpoint<'a> {
    pub(crate) owner: &'a str,
    pub(crate) fingerprint: &'a str,
    // Observed absent namespace row means zero, as in scope_checkpoint.
    // Failed observations must be represented by an absent receipt, not None here.
    pub(crate) value: Option<i64>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ObservedIndexState<'a> {
    Absent,
    Present {
        state: &'a str,
        // Exact fresh source/state equality already evaluated by caller.
        identity_matches: bool,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct ScopedStateObservation<'a> {
    pub(crate) owner: &'a str,
    pub(crate) fingerprint: &'a str,
    pub(crate) rowid: i64,
    pub(crate) state: ObservedIndexState<'a>,
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) struct CheckpointCandidate {
    pub(crate) frontier: i64,
    // Number of consecutive matching observations, not proof of completeness.
    pub(crate) matched_prefix: usize,
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) struct IncoherentCheckpointFacts;

/// The source row order is authoritative, never sorted or filled in. Observed
/// state must be the exact consumed prefix, ending at the first mismatch or
/// the end of the rows. No state observed after that mismatch is needed.
pub(crate) fn checkpoint_candidate(
    advance: bool,
    owner: &str,
    fingerprint: &str,
    checkpoint: Option<ObservedCheckpoint<'_>>,
    rows: &[ScopedInputRow<'_>],
    observations: &[ScopedStateObservation<'_>],
) -> Result<Option<CheckpointCandidate>, IncoherentCheckpointFacts> {
    if !advance {
        return Ok(None);
    }
    let old = checkpoint.ok_or(IncoherentCheckpointFacts)?;
    if owner.is_empty()
        || fingerprint.is_empty()
        || old.owner != owner
        || old.fingerprint != fingerprint
        || observations.len() > rows.len()
    {
        return Err(IncoherentCheckpointFacts);
    }
    let mut keys = HashSet::new();
    if rows
        .iter()
        .any(|r| r.owner != owner || !keys.insert(r.rowid))
    {
        return Err(IncoherentCheckpointFacts);
    }
    let mut frontier = old.value.unwrap_or(0);
    let mut matched_prefix = 0;
    for (position, row) in rows.iter().enumerate() {
        let observation = observations
            .get(position)
            .ok_or(IncoherentCheckpointFacts)?;
        if observation.owner != owner
            || observation.fingerprint != fingerprint
            || observation.rowid != row.rowid
        {
            return Err(IncoherentCheckpointFacts);
        }
        if !matches!(
            observation.state,
            ObservedIndexState::Present {
                state: "indexed",
                identity_matches: true
            }
        ) {
            if observations.len() != position + 1 {
                return Err(IncoherentCheckpointFacts);
            }
            break;
        }
        frontier = frontier.max(row.rowid);
        matched_prefix += 1;
    }
    Ok(Some(CheckpointCandidate {
        frontier,
        matched_prefix,
    }))
}

#[cfg(test)]
#[path = "semantic_checkpoint_frontier_tests.rs"]
mod tests;
