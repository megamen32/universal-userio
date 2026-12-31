//! Rollback-only observation of the ported ordinary _data_schema subset.
//! Never a complete base, writable startup, authority, or marker receipt.
use crate::{
    account_preference_base_schema::{stage_provider_accounts_base, stage_user_preferences_base},
    contact_draft_base_schema::create_contact_draft_base,
    draft_context_base_schema::stage_draft_context_base_schema,
    ordinary_message_base_schema::{
        stage_conversations_base, stage_message_attachments_base, stage_message_base_indexes,
        stage_messages_base,
    },
    phone_alias_base_schema::stage_phone_alias_base,
    poll_observation_base_schema::stage_poll_observation_base_schema,
    reconciliation_events_base_schema::create_reconciliation_events_base,
    secretary_schema_migration::workspace_secretary_base_schema::{
        stage_secretary_jobs_base_schema, stage_workspace_events_base_schema,
    },
    workspace_policy_base_schema::stage_workspace_policy_base,
};
use rusqlite::Transaction;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum OrdinaryBaseStage {
    Conversations,
    PhoneAliases,
    Messages,
    PollObservations,
    MessageIndexes,
    WorkspaceEvents,
    SecretaryJobs,
    WorkspacePolicyEmpty,
    ContactDraft,
    ReconciliationEvents,
    DraftContext,
    ProviderAccounts,
    MessageAttachments,
    UserPreferences,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum MissingBasePhase {
    AuthOwnerBootstrapAndLegacyProof,
    UnportedBaseTablesAndIndexes,
    RemainingAdditivePolicyAndDerivedSourcePhases,
    PostBaseConstructorAndWritableCustody,
}

// These are intentional gaps, not skipped successes. No owner/bootstrap,
// contact-address aliases, claim/triage, mandate/lease, drafts index,
// identities/reply rules, account enrollments/routes, settings or summary
// tables are synthesized. The empty policy table/index definitions now
// follow exact legacy order; policy data, grants and eligibility remain
// outside this observation. Telegram state belongs to the later constructor.
const MISSING: &[MissingBasePhase] = &[
    MissingBasePhase::AuthOwnerBootstrapAndLegacyProof,
    MissingBasePhase::UnportedBaseTablesAndIndexes,
    MissingBasePhase::RemainingAdditivePolicyAndDerivedSourcePhases,
    MissingBasePhase::PostBaseConstructorAndWritableCustody,
];

/// Only emitted after an explicit successful rollback; no commit/ready variant.
#[derive(Debug)]
pub(crate) struct IncompleteOrdinaryBase {
    pub(crate) observed: Vec<OrdinaryBaseStage>,
    pub(crate) missing: &'static [MissingBasePhase],
    pub(crate) unchanged_marker: i64,
}

#[derive(Debug)]
pub(crate) enum OrdinaryBaseObservationError {
    NotIsolated,
    Storage(rusqlite::Error),
    StageFailed(OrdinaryBaseStage),
    MarkerChanged,
    RollbackFailed(rusqlite::Error),
}

impl From<rusqlite::Error> for OrdinaryBaseObservationError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error)
    }
}

fn require_isolated(tx: &Transaction<'_>) -> Result<(), OrdinaryBaseObservationError> {
    if tx.is_autocommit() {
        return Err(OrdinaryBaseObservationError::NotIsolated);
    }
    let mut statement = tx.prepare("PRAGMA database_list")?;
    let mut rows = statement.query([])?;
    let Some(row) = rows.next()? else {
        return Err(OrdinaryBaseObservationError::NotIsolated);
    };
    if row.get::<_, String>(1)? != "main"
        || !row.get::<_, String>(2)?.is_empty()
        || rows.next()?.is_some()
    {
        return Err(OrdinaryBaseObservationError::NotIsolated);
    }
    Ok(())
}

fn stage_subset(
    tx: &mut Transaction<'_>,
) -> Result<(Vec<OrdinaryBaseStage>, i64), OrdinaryBaseObservationError> {
    use OrdinaryBaseStage::*;
    require_isolated(tx)?;
    let marker: i64 = tx.query_row("PRAGMA main.user_version", [], |r| r.get(0))?;
    let mut completed = Vec::new();
    macro_rules! stage {
        ($name:ident,$call:expr) => {{
            $call.map_err(|_| OrdinaryBaseObservationError::StageFailed($name))?;
            completed.push($name);
        }};
    }
    // Exact relative order of the already ported fixed ordinary objects in
    // legacy store.py _data_schema, not a claim that the gaps are safe to skip
    // in the actual constructor.
    stage!(Conversations, stage_conversations_base(tx)); // 638
    stage!(PhoneAliases, stage_phone_alias_base(tx)); // 644
    stage!(Messages, stage_messages_base(tx)); // 652
    stage!(PollObservations, stage_poll_observation_base_schema(tx)); // 659
    stage!(MessageIndexes, stage_message_base_indexes(tx)); // 674
    stage!(WorkspaceEvents, stage_workspace_events_base_schema(tx)); // 678
    stage!(SecretaryJobs, stage_secretary_jobs_base_schema(tx)); // 724
    stage!(WorkspacePolicyEmpty, stage_workspace_policy_base(tx)); // 740-758
    stage!(ContactDraft, create_contact_draft_base(tx)); // 759
    stage!(ReconciliationEvents, create_reconciliation_events_base(tx)); // 776
    stage!(DraftContext, stage_draft_context_base_schema(tx)); // 866
    stage!(ProviderAccounts, stage_provider_accounts_base(tx)); // 887
    stage!(MessageAttachments, stage_message_attachments_base(tx)); // 901
    stage!(UserPreferences, stage_user_preferences_base(tx)); // 930
    let after: i64 = tx.query_row("PRAGMA main.user_version", [], |r| r.get(0))?;
    if marker != after {
        return Err(OrdinaryBaseObservationError::MarkerChanged);
    }
    Ok((completed, marker))
}

/// Consume the caller-owned fictional transaction and roll back all staged
/// changes, including earlier objects on late failure. An incomplete receipt
/// records what was observed, never authorizes or advances startup.
pub(crate) fn observe_ordinary_base(
    mut transaction: Transaction<'_>,
) -> Result<IncompleteOrdinaryBase, OrdinaryBaseObservationError> {
    let staged = stage_subset(&mut transaction);
    transaction
        .rollback()
        .map_err(OrdinaryBaseObservationError::RollbackFailed)?;
    let (observed, unchanged_marker) = staged?;
    Ok(IncompleteOrdinaryBase {
        observed,
        missing: MISSING,
        unchanged_marker,
    })
}

#[cfg(test)]
#[path = "ordinary_base_order_observation_tests.rs"]
mod tests;
