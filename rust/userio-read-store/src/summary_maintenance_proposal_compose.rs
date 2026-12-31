//! Compose legacy summary maintenance on projected fictional order/settings
//! and text only. No actual user content is queried or shared, no models,
//! writer, summary update, deletion, marker, global owner enumeration or
//! positive maintenance completion is exposed.

use super::{stale_candidates, ConversationMetadata, ProjectedOwnerSettings, SummaryMetadata};
use crate::configured_owner_principal::earliest_owner_bootstrap_observation::ExistingBootstrapObservation;
use std::collections::BTreeSet;
use userio_core::prefix_for_tokens;

/// Separate fictional text observation; its order need not match the
/// earlier metadata query. This is not a trusted persisted text snapshot.
pub(crate) struct SummaryTextFacts<'a> {
    pub(crate) owner: &'a str,
    pub(crate) conversation: &'a str,
    pub(crate) summary: &'a str,
}

pub(crate) struct SummaryMaintenanceSnapshot<'a> {
    pub(crate) settings: ProjectedOwnerSettings<'a>,
    pub(crate) sampled_now: Option<f64>,
    pub(crate) summaries: &'a [SummaryMetadata<'a>],
    pub(crate) texts: &'a [SummaryTextFacts<'a>],
    pub(crate) conversations: &'a [ConversationMetadata<'a>],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum SummaryMaintenanceError {
    ForeignOwner,
    InvalidContextProjection,
    InvalidTimeSample,
    DuplicateOrMissingMetadata,
    RetentionPlanRefused,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum SummaryMaintenanceBlocker {
    MissingGlobalOwnerEnumeration,
    MissingVerifiedWriterOwner,
    MissingCompleteWriterSnapshot,
    MissingVerifiedContextProjection,
    MissingObservedBodyOrderProof,
    MissingActualMaintenanceReadback,
}

const MISSING: [SummaryMaintenanceBlocker; 6] = [
    SummaryMaintenanceBlocker::MissingGlobalOwnerEnumeration,
    SummaryMaintenanceBlocker::MissingVerifiedWriterOwner,
    SummaryMaintenanceBlocker::MissingCompleteWriterSnapshot,
    SummaryMaintenanceBlocker::MissingVerifiedContextProjection,
    SummaryMaintenanceBlocker::MissingObservedBodyOrderProof,
    SummaryMaintenanceBlocker::MissingActualMaintenanceReadback,
];

/// Fictional descriptive trim candidate. No serialization or effect API;
/// a future writer needs independently verified same-snapshot text identity.
pub(crate) struct UncommittableSummaryTrim<'a> {
    pub(crate) owner: &'a str,
    pub(crate) conversation: &'a str,
    pub(crate) expected_summary: &'a str,
    pub(crate) proposed_summary: &'a str,
}

pub(crate) struct UncommittableSummaryMaintenance<'a> {
    // Exact legacy order: text trim candidates first, even for stale rows,
    // then stale IDs in the earlier metadata observation order.
    pub(crate) trim_first: Vec<UncommittableSummaryTrim<'a>>,
    pub(crate) stale_after: Vec<&'a str>,
    pub(crate) missing: [SummaryMaintenanceBlocker; 6],
}

// Python str.strip includes U+001C..U+001F as well as Unicode whitespace.
// The existing core receives the already stripped valid text lexeme.
pub(crate) fn python_strip(text: &str) -> &str {
    text.trim_matches(|c: char| c.is_whitespace() || matches!(c, '\u{1c}'..='\u{1f}'))
}

/// Legacy constructor invokes this maintenance for all owners; this pure
/// composition is deliberately a one-owner fictional proposal. Retention
/// zero does not even sample time. Any actual settings/body/readback and
/// writer proof must come from the future retained same-store mechanism.
pub(crate) fn compose_summary_maintenance_proposals<'a>(
    owner: &ExistingBootstrapObservation<'_>,
    snapshot: &SummaryMaintenanceSnapshot<'a>,
) -> Result<UncommittableSummaryMaintenance<'a>, SummaryMaintenanceError> {
    use SummaryMaintenanceError::*;
    let owner_id = owner.configured_facts().user_id();
    if snapshot.settings.owner != owner_id {
        return Err(ForeignOwner);
    }
    let context = snapshot
        .settings
        .context_projection
        .get("context")
        .ok_or(InvalidContextProjection)?;
    let limit = context
        .get("summary_token_budget")
        .and_then(|value| value.as_u64())
        .filter(|value| (64..=4096).contains(value))
        .ok_or(InvalidContextProjection)? as usize;
    let retention = context
        .get("summary_retention_days")
        .and_then(|value| value.as_u64())
        .filter(|value| *value <= 3650)
        .ok_or(InvalidContextProjection)?;
    // No dummy clock sample is accepted when retention is disabled. Pass
    // an inert finite value only to the existing stale helper, whose zero
    // retention branch does not compute or use a cutoff.
    let now = match (retention, snapshot.sampled_now) {
        (0, None) => 0.0,
        (0, Some(_)) => return Err(InvalidTimeSample),
        (_, Some(value)) if value.is_finite() => value,
        _ => return Err(InvalidTimeSample),
    };

    let mut metadata_ids = BTreeSet::new();
    for row in snapshot.summaries {
        if row.owner != owner_id {
            return Err(ForeignOwner);
        }
        if row.conversation.is_empty() || !metadata_ids.insert(row.conversation) {
            return Err(DuplicateOrMissingMetadata);
        }
    }
    let mut body_ids = BTreeSet::new();
    let mut trim_first = Vec::new();
    for row in snapshot.texts {
        if row.owner != owner_id {
            return Err(ForeignOwner);
        }
        if !metadata_ids.contains(row.conversation) || !body_ids.insert(row.conversation) {
            return Err(DuplicateOrMissingMetadata);
        }
        let bounded = prefix_for_tokens(python_strip(row.summary), limit);
        if bounded != row.summary {
            trim_first.push(UncommittableSummaryTrim {
                owner: row.owner,
                conversation: row.conversation,
                expected_summary: row.summary,
                proposed_summary: bounded,
            });
        }
    }
    if body_ids != metadata_ids {
        return Err(DuplicateOrMissingMetadata);
    }

    let stale_after = stale_candidates(
        owner_id,
        &snapshot.settings,
        now,
        snapshot.summaries,
        snapshot.conversations,
    )
    .map_err(|_| RetentionPlanRefused)?;
    Ok(UncommittableSummaryMaintenance {
        trim_first,
        stale_after,
        missing: MISSING,
    })
}

#[cfg(test)]
#[path = "summary_maintenance_proposal_compose_tests.rs"]
mod tests;
