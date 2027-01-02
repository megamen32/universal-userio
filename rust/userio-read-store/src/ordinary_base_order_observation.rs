//! Actual staged all 52 initial ordinary _data_schema CREATE objects.
//! Complete fixed base definitions are not complete legacy startup,
//! writable custody, authority, or a marker receipt.
use crate::{
    account_preference_base_schema::{stage_provider_accounts_base, stage_user_preferences_base},
    ai_search_settings_base_schema::{stage_ai_search_settings_base, stage_search_limits_additive},
    attachment_metadata_schema_migration::stage_attachment_metadata_schema,
    contact_address_alias_base_schema::stage_contact_address_alias_base,
    contact_draft_base_schema::{create_contact_draft_base, stage_drafts_conversation_index},
    conversation_schema_migration::{
        legacy_account_ref_effect::stage_isolated_legacy_account_ref_backfill,
        migrate_conversation_account_ref_schema, migrate_conversation_schema,
    },
    conversation_summary_base_schema::stage_conversation_summary_base,
    draft_context_base_schema::stage_draft_context_base_schema,
    draft_schema_migration::migrate_draft_schema,
    identity_rule_route_base_schema::{
        stage_enrollment_channel_routes_bases, stage_identity_reply_rules_bases,
    },
    message_read_schema_migration::history_metadata::migrate_message_history_metadata,
    ordinary_message_base_schema::{
        stage_conversations_base, stage_message_attachments_base, stage_message_base_indexes,
        stage_messages_base,
    },
    phone_alias_base_schema::stage_phone_alias_base,
    poll_observation_base_schema::stage_poll_observation_base_schema,
    reconciliation_events_base_schema::create_reconciliation_events_base,
    reconciliation_lease_base_schema::stage_reconciliation_lease_base,
    secretary_schema_migration::secretary_metadata_additive::stage_secretary_additive_metadata,
    secretary_schema_migration::workspace_secretary_base_schema::{
        stage_secretary_jobs_base_schema, stage_workspace_events_base_schema,
    },
    task_mandate_operations_base_schema::{
        qualification_claims::{
            stage_task_endpoint_metadata, stage_task_immutable_triggers,
            stage_task_mandate_qualification_claims_base,
        },
        stage_task_mandate_operations_base,
    },
    webhook_settings_base_schema::stage_webhook_settings_base,
    workspace_claims_base_schema::stage_workspace_claims_base,
    workspace_events_additive_migration::stage_workspace_reconciled_flag,
    workspace_policy_base_schema::stage_workspace_policy_base,
    workspace_triage_base_schema::stage_workspace_triage_base,
};
use rusqlite::Transaction;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum OrdinaryBaseStage {
    Conversations,
    PhoneAliases,
    ContactAddressAliasesEmpty,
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
    ReconciliationLeaseEmpty,
    TaskMandateOperationsEmpty,
    TaskQualificationClaimsEmpty,
    DraftConversationIndex,
    DraftContext,
    IdentityReplyRulesEmpty,
    ProviderAccounts,
    EnrollmentChannelRoutesEmpty,
    MessageAttachments,
    AiSearchSettingsEmpty,
    UserPreferences,
    WebhookSettingsEmpty,
    ConversationSummariesEmpty,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum MissingBasePhase {
    AuthOwnerBootstrapAndLegacyProof,
    RemainingAdditivePolicyAndDerivedSourcePhases,
    PostBaseConstructorAndWritableCustody,
}

// All 52 initial fixed _data_schema declarations are staged in exact order.
// The remaining gaps are outside that fixed base block: owner bootstrap and
// legacy row migration, later additive/policy/derived phases, and completed
// constructor/writer custody. No policy/rule/enrollment/mandate data, grants
// or eligibility is derived. Telegram state belongs to the later constructor.
#[path="owner_legacy_conversion_effect.rs"]
mod owner_legacy_conversion_effect;
use owner_legacy_conversion_effect::{
    stage_existing_owner_bootstrap,prepare_legacy_conversion,finish_legacy_conversion,
    LegacyConversionCompletion,OwnerLegacyEffectError,
};

#[path = "ordinary_rollback_snapshot_scope.rs"]
mod rollback_snapshot_scope;
use rollback_snapshot_scope::RollbackSnapshotScope;

pub(crate) fn rollback_snapshot_matches(db: &rusqlite::Connection) -> bool {
    rollback_snapshot_scope::matches(db)
}

fn begin_snapshot_scope(
    tx: &Transaction<'_>,
) -> Result<Option<RollbackSnapshotScope>, OrdinaryBaseObservationError> {
    if crate::migration_stage_file_matches(tx) {
        return Ok(None);
    }
    RollbackSnapshotScope::begin(tx).map(Some)
}

const MISSING: &[MissingBasePhase] = &[
    MissingBasePhase::AuthOwnerBootstrapAndLegacyProof,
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
    AdditiveStageFailed(OrdinaryAdditiveStage),
    PostBaseStageFailed(postbase::PostBaseStage),
    PostBaseLexicalFailed(
        crate::search_relational_base_schema::search_structure_prefix::SearchStructureError,
    ),
    OwnerLegacyFailed(OwnerLegacyEffectError),
    MarkerChanged,
    RollbackFailed(rusqlite::Error),
}

impl From<rusqlite::Error> for OrdinaryBaseObservationError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error)
    }
}

fn require_isolated(tx: &Transaction<'_>) -> Result<(), OrdinaryBaseObservationError> {
    if crate::migration_stage_effect_matches(tx) {
        return Ok(());
    }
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
    // Exact order of all 52 initial ordinary CREATE objects in legacy
    // store.py _data_schema. No later migration or constructor proof implied.
    stage!(Conversations, stage_conversations_base(tx)); // 638
    stage!(PhoneAliases, stage_phone_alias_base(tx)); // 644
    stage!(
        ContactAddressAliasesEmpty,
        stage_contact_address_alias_base(tx)
    ); // 648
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
    stage!(
        ReconciliationLeaseEmpty,
        stage_reconciliation_lease_base(tx)
    ); // 786
    stage!(
        TaskMandateOperationsEmpty,
        stage_task_mandate_operations_base(tx)
    ); // 790
    stage!(
        TaskQualificationClaimsEmpty,
        stage_task_mandate_qualification_claims_base(tx)
    ); // 809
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
    stage!(WebhookSettingsEmpty, stage_webhook_settings_base(tx)); // 937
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

/// A staged complete initial base block within an incomplete constructor. No commit method,
/// raw transaction accessor or readiness claim is exposed. Dropping it
/// rolls back; a future approved in-module continuation may complete the
/// remaining exact phases before any outer commit.
pub(crate) struct PendingOrdinaryBase<'a> {
    transaction: Transaction<'a>,
    observed: Vec<OrdinaryBaseStage>,
    unchanged_marker: i64,
    owner_legacy:Option<LegacyConversionCompletion>,
    snapshot_scope: Option<RollbackSnapshotScope>,
}

impl PendingOrdinaryBase<'_> {
    pub(crate) fn missing(&self) -> &'static [MissingBasePhase] {
        if self.owner_legacy.is_some(){&MISSING[1..]}else{MISSING}
    }

    pub(crate) fn observed(&self) -> &[OrdinaryBaseStage] {
        &self.observed
    }

    pub(crate) fn rollback(self) -> Result<IncompleteOrdinaryBase, OrdinaryBaseObservationError> {
        let missing=self.missing();
        self.transaction
            .rollback()
            .map_err(OrdinaryBaseObservationError::RollbackFailed)?;
        Ok(IncompleteOrdinaryBase {
            observed: self.observed,
            missing,
            unchanged_marker: self.unchanged_marker,
        })
    }
}

/// Actual source stage for all fixed initial ordinary base definitions.
/// The caller supplies and transfers one transaction. Failure rolls back
/// all earlier staged objects; success holds that transaction incomplete,
/// without granting a committable or ready-state receipt.
pub(crate) fn stage_ordinary_base<'a>(
    mut transaction: Transaction<'a>,
) -> Result<PendingOrdinaryBase<'a>, OrdinaryBaseObservationError> {
    transaction.set_drop_behavior(rusqlite::DropBehavior::Rollback);
    let result = (|| {
        let snapshot_scope = begin_snapshot_scope(&transaction)?;
        let (observed, unchanged_marker) = stage_subset(&mut transaction)?;
        Ok((observed, unchanged_marker, snapshot_scope))
    })();
    match result {
        Ok((observed, unchanged_marker, snapshot_scope)) => Ok(PendingOrdinaryBase {
            transaction,
            observed,
            unchanged_marker,
            owner_legacy:None,
            snapshot_scope,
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

/// Real existing-owner prebase path on the same retained constructor
/// transaction. The caller supplies its actual selected persisted owner ID;
/// exact durable owner identity is rechecked before/after conversion.
pub(crate) fn stage_ordinary_base_with_owner<'a>(
    mut transaction:Transaction<'a>, expected_owner_id:&str,
)->Result<PendingOrdinaryBase<'a>,OrdinaryBaseObservationError>{
    transaction.set_drop_behavior(rusqlite::DropBehavior::Rollback);
    let result=(||{
        let snapshot_scope = begin_snapshot_scope(&transaction)?;
        require_isolated(&transaction)?;
        let owner=stage_existing_owner_bootstrap(&transaction,expected_owner_id)
            .map_err(OrdinaryBaseObservationError::OwnerLegacyFailed)?;
        let prepared=prepare_legacy_conversion(&transaction,owner)
            .map_err(OrdinaryBaseObservationError::OwnerLegacyFailed)?;
        if prepared.renamed() {
            if let Some(scope) = &snapshot_scope {
                scope.after_known_rename(&transaction)?;
            }
        }
        let (observed,unchanged_marker)=stage_subset(&mut transaction)?;
        let completion=finish_legacy_conversion(&transaction,prepared)
            .map_err(OrdinaryBaseObservationError::OwnerLegacyFailed)?;
        Ok((observed,unchanged_marker,completion,snapshot_scope))
    })();
    match result {
        Ok((observed,unchanged_marker,completion,snapshot_scope))=>Ok(PendingOrdinaryBase{
            transaction,observed,unchanged_marker,owner_legacy:Some(completion),snapshot_scope,
        }),
        Err(error)=>{
            transaction.rollback().map_err(OrdinaryBaseObservationError::RollbackFailed)?;
            Err(error)
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum OrdinaryAdditiveStage {
    TaskEndpointMetadata,
    SearchLimits,
    TaskImmutableTriggers,
    ConversationAccountRef,
    ConversationAccountRefRecovery,
    ConversationKindPeer,
    WorkspaceReconciled,
    AttachmentMetadata,
    MessageHistoryMetadata,
    DraftMetadata,
    SecretaryMetadata,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum MissingOrdinaryAdditivePhase {
    LaterPolicyAndDerivedPhases,
}

const MISSING_ADDITIVES: &[MissingOrdinaryAdditivePhase] = &[
    MissingOrdinaryAdditivePhase::LaterPolicyAndDerivedPhases,
];

fn stage_additive_subset(
    tx: &mut Transaction<'_>,
    unchanged_marker: i64,
) -> Result<Vec<OrdinaryAdditiveStage>, OrdinaryBaseObservationError> {
    use OrdinaryAdditiveStage::*;
    require_isolated(tx)?;
    let before: i64 = tx.query_row("PRAGMA main.user_version", [], |row| row.get(0))?;
    if before != unchanged_marker {
        return Err(OrdinaryBaseObservationError::MarkerChanged);
    }
    let mut completed = Vec::new();
    macro_rules! additive {
        ($name:ident,$call:expr) => {{
            $call.map_err(|_| OrdinaryBaseObservationError::AdditiveStageFailed($name))?;
            completed.push($name);
        }};
    }
    // Exact relative order of fixed ordinary _data_schema metadata
    // additions, immutable trigger declarations and exact isolated
    // account-ref recovery. No authority or constructor completion implied.
    additive!(TaskEndpointMetadata, stage_task_endpoint_metadata(tx)); // 968
    additive!(SearchLimits, stage_search_limits_additive(tx)); // 979
    additive!(TaskImmutableTriggers, stage_task_immutable_triggers(tx)); // 980
    additive!(
        ConversationAccountRef,
        migrate_conversation_account_ref_schema(tx)
    ); // 1030
    additive!(ConversationAccountRefRecovery, stage_isolated_legacy_account_ref_backfill(tx)); // 1036–1066 isolated only
    additive!(ConversationKindPeer, migrate_conversation_schema(tx)); // 1067
    additive!(WorkspaceReconciled, stage_workspace_reconciled_flag(tx)); // 1071
    additive!(AttachmentMetadata, stage_attachment_metadata_schema(tx)); // 1079
    additive!(MessageHistoryMetadata, migrate_message_history_metadata(tx)); // 1085
    additive!(DraftMetadata, migrate_draft_schema(tx)); // 1093
    additive!(SecretaryMetadata, stage_secretary_additive_metadata(tx)); // 1120
    let after: i64 = tx.query_row("PRAGMA main.user_version", [], |row| row.get(0))?;
    if after != unchanged_marker {
        return Err(OrdinaryBaseObservationError::MarkerChanged);
    }
    Ok(completed)
}

/// Same noncommittable owned base transaction with the exact ported additive
/// metadata staged. No arbitrary connection accessor or authority receipt.
pub(crate) struct PendingOrdinaryAdditives<'a> {
    base: PendingOrdinaryBase<'a>,
    observed: Vec<OrdinaryAdditiveStage>,
}

#[derive(Debug)]
pub(crate) struct IncompleteOrdinaryAdditives {
    pub(crate) base: IncompleteOrdinaryBase,
    pub(crate) observed: Vec<OrdinaryAdditiveStage>,
    pub(crate) missing: &'static [MissingOrdinaryAdditivePhase],
}

impl<'a> PendingOrdinaryBase<'a> {
    /// Actual continuation of our still-incomplete base transaction. Any
    /// failure rolls back the entire base and additive transaction, never
    /// leaves an early successful schema or an authority-ready connection.
    pub(crate) fn stage_additives(
        mut self,
    ) -> Result<PendingOrdinaryAdditives<'a>, OrdinaryBaseObservationError> {
        match stage_additive_subset(&mut self.transaction, self.unchanged_marker) {
            Ok(observed) => Ok(PendingOrdinaryAdditives {
                base: self,
                observed,
            }),
            Err(error) => {
                self.transaction
                    .rollback()
                    .map_err(OrdinaryBaseObservationError::RollbackFailed)?;
                Err(error)
            }
        }
    }
}

impl PendingOrdinaryAdditives<'_> {
    pub(crate) fn observed(&self) -> &[OrdinaryAdditiveStage] {
        &self.observed
    }
    pub(crate) fn missing(&self) -> &'static [MissingOrdinaryAdditivePhase] {
        MISSING_ADDITIVES
    }
    pub(crate) fn rollback(
        self,
    ) -> Result<IncompleteOrdinaryAdditives, OrdinaryBaseObservationError> {
        let base = self.base.rollback()?;
        Ok(IncompleteOrdinaryAdditives {
            base,
            observed: self.observed,
            missing: MISSING_ADDITIVES,
        })
    }
}

#[cfg(test)]
#[path = "ordinary_base_order_observation_tests.rs"]
mod tests;

#[path = "ordinary_postbase_fixed_constructor.rs"]
pub(crate) mod postbase;
