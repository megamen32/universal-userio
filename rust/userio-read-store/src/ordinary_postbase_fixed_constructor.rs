//! Same pending ordinary transaction, later constructor subset with real secretary row rebuild.
//! Remaining owner-bound effects and marker/custody stay explicit.
use super::{
    require_isolated, IncompleteOrdinaryAdditives, OrdinaryBaseObservationError,
    PendingOrdinaryAdditives, RollbackSnapshotScope,
};
use crate::{
    contact_names_schema_migration::migrate_contact_names_schema,
    message_outbox_receipt_schema::stage_message_outbox_receipt,
    message_read_schema_migration::{stage_message_read_columns, stage_message_unread_index},
    search_relational_base_schema::search_structure_prefix::stage_lexical_initialization,
    secretary_schema_migration::{stage_secretary_schema, SecretaryMigrationOutcome},
    semantic_trigger_stage::stage_semantic_triggers,
    semantic_v1_base_schema::stage_semantic_v1_base,
    semantic_v2_base_schema::stage_semantic_v2_base,
    sqlite_index_overhead_migration::stage_index_cleanup_with_marker,
    telegram_state_schema_migration::stage_telegram_state_schema,
    workspace_batches_base_schema::stage_workspace_batches_base,
    workspace_events_additive_migration::{
        stage_workspace_event_flags,
        workspace_event_backfill_effect::{
            stage_isolated_workspace_event_backfill, stage_isolated_workspace_queue_time,
        },
        workspace_policy_effect::{stage_isolated_workspace_policy, WorkspacePolicyEffectError},
        workspace_queued_at_migration::{
            stage_workspace_queued_at_metadata, QueuedAtMetadataStage,
        },
    },
};
use rusqlite::Transaction;
#[path="summary_maintenance_effect.rs"]
pub(crate) mod summary_maintenance_effect;
use summary_maintenance_effect::{stage_isolated_summary_maintenance,SummaryEffectError};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum PostBaseStage {
    IndexCleanup,
    ContactNames,
    SecretaryLegacyRebuildOrCurrent,
    WorkspaceFlags,
    WorkspacePolicyRows,
    MessageReadColumns,
    MessageOutboxReceipt,
    UnreadIndex,
    TelegramState,
    WorkspaceEventBackfill,
    WorkspaceQueuedAtMetadata,
    WorkspaceQueueTimeAssignment,
    WorkspaceBatches,
    ConversationSummariesMaintenance,
    LexicalStructure,
    SemanticV1,
    SemanticV2,
    SemanticTriggers,
    AutoReplyRules,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum MissingPostBasePhase {
    OwnerBootstrapAndLegacyConversion,
    WritableCustody,
}
const MISSING: &[MissingPostBasePhase] = &[
    MissingPostBasePhase::OwnerBootstrapAndLegacyConversion,
    MissingPostBasePhase::WritableCustody,
];

fn stage_fixed_subset(
    tx: &mut Transaction<'_>,
    unchanged_marker: i64,
    snapshot_scope: Option<&RollbackSnapshotScope>,
) -> Result<(Vec<PostBaseStage>, QueuedAtMetadataStage), OrdinaryBaseObservationError> {
    use PostBaseStage::*;
    require_isolated(tx)?;
    let before: i64 = tx.query_row("PRAGMA main.user_version", [], |row| row.get(0))?;
    if before != unchanged_marker {
        return Err(OrdinaryBaseObservationError::MarkerChanged);
    }
    let mut observed = Vec::new();
    macro_rules! fixed {
        (LexicalStructure, $call:expr) => {{
            $call.map_err(OrdinaryBaseObservationError::PostBaseLexicalFailed)?;
            observed.push(LexicalStructure);
        }};
        ($name:ident, $call:expr) => {{
            let outcome =
                $call.map_err(|_| OrdinaryBaseObservationError::PostBaseStageFailed($name))?;
            observed.push($name);
            outcome
        }};
    }
    // Existing legacy constructor, store.py 293 onward. Exact secretary
    // rebuild and workspace policy/event rows participate in this isolated
    // transaction; only the legacy index-maintenance marker is advanced here,
    // not whole-runtime readiness, deployment or write custody.
    let expected_marker = fixed!(IndexCleanup, stage_index_cleanup_with_marker(tx, unchanged_marker));
    fixed!(ContactNames, migrate_contact_names_schema(tx));
    let secretary = fixed!(
        SecretaryLegacyRebuildOrCurrent,
        stage_secretary_schema(tx)
    );
    if secretary == SecretaryMigrationOutcome::Rebuilt {
        if let Some(scope) = snapshot_scope {
            scope.after_known_rename(tx)?;
        }
    }
    let flags = fixed!(WorkspaceFlags, stage_workspace_event_flags(tx));
    fixed!(WorkspacePolicyRows, stage_isolated_workspace_policy(tx,&flags,|| {
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)
            .map(|value|value.as_secs_f64()).map_err(|_|WorkspacePolicyEffectError::InvalidClock)
    }));
    fixed!(MessageReadColumns, stage_message_read_columns(tx));
    fixed!(MessageOutboxReceipt, stage_message_outbox_receipt(tx));
    fixed!(UnreadIndex, stage_message_unread_index(tx));
    fixed!(TelegramState, stage_telegram_state_schema(tx));
    // Actual legacy event rows/marker only after the isolated observed
    // prior policy marker. A missing marker after that phase is an error.
    let backfill = stage_isolated_workspace_event_backfill(tx)
        .map_err(|_| OrdinaryBaseObservationError::PostBaseStageFailed(WorkspaceEventBackfill))?;
    if !backfill.completed() {
        return Err(OrdinaryBaseObservationError::PostBaseStageFailed(WorkspaceEventBackfill));
    }
    observed.push(WorkspaceEventBackfill);
    let queued_at = fixed!(
        WorkspaceQueuedAtMetadata,
        stage_workspace_queued_at_metadata(tx)
    );
    let sampled_at = if queued_at.added() {
        Some(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)
            .map_err(|_| OrdinaryBaseObservationError::PostBaseStageFailed(WorkspaceQueueTimeAssignment))?
            .as_secs_f64())
    } else {
        None
    };
    stage_isolated_workspace_queue_time(tx, &queued_at, backfill, sampled_at)
        .map_err(|_| OrdinaryBaseObservationError::PostBaseStageFailed(WorkspaceQueueTimeAssignment))?;
    observed.push(WorkspaceQueueTimeAssignment);
    fixed!(WorkspaceBatches, stage_workspace_batches_base(tx));
    fixed!(ConversationSummariesMaintenance, stage_isolated_summary_maintenance(tx, || {
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)
            .map(|value|value.as_secs_f64()).map_err(|_|SummaryEffectError::Incoherent)
    }));
    // Actual legacy lexical initialization, not corpus backfill or activation.
    fixed!(LexicalStructure, stage_lexical_initialization(tx));
    fixed!(SemanticV1, stage_semantic_v1_base(tx));
    fixed!(SemanticV2, stage_semantic_v2_base(tx));
    fixed!(SemanticTriggers, stage_semantic_triggers(tx));
    // Legacy AutoReplyRules service initialization follows the store constructor.
    fixed!(AutoReplyRules, crate::auto_reply_schema::stage_auto_reply_schema(tx));
    let after: i64 = tx.query_row("PRAGMA main.user_version", [], |row| row.get(0))?;
    if after != expected_marker {
        return Err(OrdinaryBaseObservationError::MarkerChanged);
    }
    Ok((observed, queued_at))
}

/// Noncommittable pending stage; no SQL executor, raw transaction, readiness
/// or authority is returned. Dropping rolls back the owned base transaction.
pub(crate) struct PendingPostBase<'a> {
    additives: PendingOrdinaryAdditives<'a>,
    observed: Vec<PostBaseStage>,
    queued_at: QueuedAtMetadataStage,
}

#[derive(Debug)]
pub(crate) struct IncompletePostBase {
    pub(crate) additives: IncompleteOrdinaryAdditives,
    pub(crate) observed: Vec<PostBaseStage>,
    pub(crate) missing: &'static [MissingPostBasePhase],
    pub(crate) queued_at_metadata_was_added: bool,
}

impl<'a> PendingOrdinaryAdditives<'a> {
    pub(crate) fn stage_postbase_fixed(
        mut self,
    ) -> Result<PendingPostBase<'a>, OrdinaryBaseObservationError> {
        let marker = self.base.unchanged_marker;
        match stage_fixed_subset(
            &mut self.base.transaction, marker, self.base.snapshot_scope.as_ref(),
        ) {
            Ok((observed, queued_at)) => Ok(PendingPostBase {
                additives: self,
                observed,
                queued_at,
            }),
            Err(error) => {
                self.base
                    .transaction
                    .rollback()
                    .map_err(OrdinaryBaseObservationError::RollbackFailed)?;
                Err(error)
            }
        }
    }
}

impl PendingPostBase<'_> {
    pub(crate) fn observed(&self) -> &[PostBaseStage] {
        &self.observed
    }
    pub(crate) fn missing(&self) -> &'static [MissingPostBasePhase] {
        if self.additives.base.owner_legacy.is_some(){&MISSING[1..]}else{MISSING}
    }
    pub(crate) fn queued_at_metadata(&self) -> &QueuedAtMetadataStage {
        &self.queued_at
    }
    /// Commit only on the real protected staged file, after every owner,
    /// legacy data, additive, policy, marker and lexical phase succeeded.
    /// The private migration scope owns this very transaction and scalar.
    /// This is not a deployment publisher or new owner admission.
    pub(crate) fn commit_selected_stage(self, expected_owner_id: &str) -> Result<i64, OrdinaryBaseObservationError> {
        let tx = &self.additives.base.transaction;
        let checked = (|| {
            if self.missing() != &[MissingPostBasePhase::WritableCustody]
                || !crate::migration_stage_file_matches(tx)
                || !crate::migration_stage_scalar_owned(tx)
            {
                return Err(OrdinaryBaseObservationError::NotIsolated);
            }
            self.additives.base.owner_legacy.as_ref().ok_or(OrdinaryBaseObservationError::NotIsolated)?
                .recheck_owner(tx, expected_owner_id).map_err(OrdinaryBaseObservationError::OwnerLegacyFailed)?;
            let marker = tx.query_row("PRAGMA main.user_version", [], |r| r.get::<_, i64>(0))?;
            if marker != self.additives.base.unchanged_marker.max(1) {
                return Err(OrdinaryBaseObservationError::MarkerChanged);
            }
            Ok(marker)
        })();
        match checked {
            Ok(marker) => {
                self.additives.base.transaction.commit()?;
                Ok(marker)
            }
            Err(error) => {
                self.additives.base.transaction.rollback().map_err(OrdinaryBaseObservationError::RollbackFailed)?;
                Err(error)
            }
        }
    }

    pub(crate) fn rollback(self) -> Result<IncompletePostBase, OrdinaryBaseObservationError> {
        let missing = self.missing();
        let additives = self.additives.rollback()?;
        Ok(IncompletePostBase {
            additives,
            observed: self.observed,
            missing,
            queued_at_metadata_was_added: self.queued_at.added(),
        })
    }
}

#[cfg(test)]
#[path = "ordinary_postbase_fixed_constructor_tests.rs"]
mod tests;
