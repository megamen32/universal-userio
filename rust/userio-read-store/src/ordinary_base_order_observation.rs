//! Actual staged ordinary _data_schema subset and rollback-only observation.
//! Never a complete base, writable startup, authority, or marker receipt.
use crate::{
    account_preference_base_schema::{stage_provider_accounts_base, stage_user_preferences_base},
    ai_search_settings_base_schema::stage_ai_search_settings_base,
    contact_draft_base_schema::{create_contact_draft_base, stage_drafts_conversation_index},
    conversation_summary_base_schema::stage_conversation_summary_base,
    draft_context_base_schema::stage_draft_context_base_schema,
    identity_rule_route_base_schema::{
        stage_enrollment_channel_routes_bases, stage_identity_reply_rules_bases,
    },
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
    workspace_claims_base_schema::stage_workspace_claims_base,
    workspace_policy_base_schema::stage_workspace_policy_base,
    workspace_triage_base_schema::stage_workspace_triage_base,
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
    WorkspaceClaimsEmpty,
    WorkspaceTriageEmpty,
    SecretaryJobs,
    WorkspacePolicyEmpty,
    ContactDraft,
    ReconciliationEvents,
    DraftConversationIndex,
    DraftContext,
    IdentityReplyRulesEmpty,
    ProviderAccounts,
    EnrollmentChannelRoutesEmpty,
    MessageAttachments,
    AiSearchSettingsEmpty,
    UserPreferences,
    ConversationSummariesEmpty,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum MissingBasePhase {
    AuthOwnerBootstrapAndLegacyProof,
    UnportedBaseTablesAndIndexes,
    RemainingAdditivePolicyAndDerivedSourcePhases,
    PostBaseConstructorAndWritableCustody,
}

// These are intentional gaps, not skipped successes. No owner/bootstrap,
// contact-address aliases, mandate/lease or webhook settings schema is
// synthesized here. All currently ported ordinary fixed structures follow
// exact relative legacy order; policy/rule/enrollment data, grants and
// eligibility remain outside this stage. Telegram state belongs to the
// later constructor.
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
    stage!(WorkspaceClaimsEmpty, stage_workspace_claims_base(tx)); // 688
    stage!(WorkspaceTriageEmpty, stage_workspace_triage_base(tx)); // 705
    stage!(SecretaryJobs, stage_secretary_jobs_base_schema(tx)); // 724
    stage!(WorkspacePolicyEmpty, stage_workspace_policy_base(tx)); // 740-758
    stage!(ContactDraft, create_contact_draft_base(tx)); // 759
    stage!(ReconciliationEvents, create_reconciliation_events_base(tx)); // 776
    stage!(DraftConversationIndex, stage_drafts_conversation_index(tx)); // 864
    stage!(DraftContext, stage_draft_context_base_schema(tx)); // 866
    stage!(
        IdentityReplyRulesEmpty,
        stage_identity_reply_rules_bases(tx)
    ); // 877
    stage!(ProviderAccounts, stage_provider_accounts_base(tx)); // 887
    stage!(
        EnrollmentChannelRoutesEmpty,
        stage_enrollment_channel_routes_bases(tx)
    ); // 893
    stage!(MessageAttachments, stage_message_attachments_base(tx)); // 901
    stage!(AiSearchSettingsEmpty, stage_ai_search_settings_base(tx)); // 909
    stage!(UserPreferences, stage_user_preferences_base(tx)); // 930
    stage!(
        ConversationSummariesEmpty,
        stage_conversation_summary_base(tx)
    ); // 951
    let after: i64 = tx.query_row("PRAGMA main.user_version", [], |r| r.get(0))?;
    if marker != after {
        return Err(OrdinaryBaseObservationError::MarkerChanged);
    }
    Ok((completed, marker))
}

/// A genuinely staged, but incomplete, base transaction. No commit method,
/// raw transaction accessor or readiness claim is exposed. Dropping it
/// rolls back; a future approved in-module continuation may complete the
/// remaining exact phases before any outer commit.
pub(crate) struct PendingOrdinaryBase<'a> {
    transaction: Transaction<'a>,
    observed: Vec<OrdinaryBaseStage>,
    unchanged_marker: i64,
}

impl PendingOrdinaryBase<'_> {
    pub(crate) fn missing(&self) -> &'static [MissingBasePhase] {
        MISSING
    }

    pub(crate) fn observed(&self) -> &[OrdinaryBaseStage] {
        &self.observed
    }

    pub(crate) fn rollback(self) -> Result<IncompleteOrdinaryBase, OrdinaryBaseObservationError> {
        self.transaction
            .rollback()
            .map_err(OrdinaryBaseObservationError::RollbackFailed)?;
        Ok(IncompleteOrdinaryBase {
            observed: self.observed,
            missing: MISSING,
            unchanged_marker: self.unchanged_marker,
        })
    }
}

/// Actual source stage for the exact ported ordinary base schema subset.
/// The caller supplies and transfers one transaction. Failure rolls back
/// all earlier staged objects; success holds that transaction incomplete,
/// without granting a committable or ready-state receipt.
pub(crate) fn stage_ordinary_base<'a>(
    mut transaction: Transaction<'a>,
) -> Result<PendingOrdinaryBase<'a>, OrdinaryBaseObservationError> {
    transaction.set_drop_behavior(rusqlite::DropBehavior::Rollback);
    match stage_subset(&mut transaction) {
        Ok((observed, unchanged_marker)) => Ok(PendingOrdinaryBase {
            transaction,
            observed,
            unchanged_marker,
        }),
        Err(error) => {
            transaction
                .rollback()
                .map_err(OrdinaryBaseObservationError::RollbackFailed)?;
            Err(error)
        }
    }
}

/// Historical rollback-only observation delegates to the actual stage and
/// explicitly rolls back its still-incomplete transaction before returning.
pub(crate) fn observe_ordinary_base(
    transaction: Transaction<'_>,
) -> Result<IncompleteOrdinaryBase, OrdinaryBaseObservationError> {
    stage_ordinary_base(transaction)?.rollback()
}

#[cfg(test)]
#[path = "ordinary_base_order_observation_tests.rs"]
mod tests;
