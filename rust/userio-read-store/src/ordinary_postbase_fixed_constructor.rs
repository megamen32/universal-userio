//! Same pending ordinary transaction, later constructor subset with real secretary row rebuild.
//! Remaining owner-bound effects and marker/custody stay explicit.
use super::{
    require_isolated, IncompleteOrdinaryAdditives, OrdinaryBaseObservationError,
    PendingOrdinaryAdditives,
};
use crate::{
    contact_names_schema_migration::migrate_contact_names_schema,
    message_outbox_receipt_schema::stage_message_outbox_receipt,
    message_read_schema_migration::{stage_message_read_columns, stage_message_unread_index},
    search_relational_base_schema::search_structure_prefix::stage_search_structure_without_scalar,
    secretary_schema_migration::stage_secretary_schema,
    semantic_trigger_stage::stage_semantic_triggers,
    semantic_v1_base_schema::stage_semantic_v1_base,
    semantic_v2_base_schema::stage_semantic_v2_base,
    sqlite_index_overhead_migration::stage_index_overhead_cleanup,
    telegram_state_schema_migration::stage_telegram_state_schema,
    workspace_batches_base_schema::stage_workspace_batches_base,
    workspace_events_additive_migration::{
        stage_workspace_event_flags,
        workspace_event_backfill_effect::{
            stage_isolated_workspace_event_backfill, stage_isolated_workspace_queue_time,
        },
        workspace_queued_at_migration::{
            stage_workspace_queued_at_metadata, QueuedAtMetadataStage,
        },
    },
};
use rusqlite::Transaction;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum PostBaseStage {
    IndexCleanup,
    ContactNames,
    SecretaryLegacyRebuildOrCurrent,
    WorkspaceFlags,
    MessageReadColumns,
    MessageOutboxReceipt,
    UnreadIndex,
    TelegramState,
    WorkspaceEventBackfill,
    WorkspaceQueuedAtMetadata,
    WorkspaceQueueTimeAssignment,
    WorkspaceBatches,
    LexicalStructure,
    SemanticV1,
    SemanticV2,
    SemanticTriggers,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum MissingPostBasePhase {
    OwnerBootstrapAndLegacyConversion,
    IndexVersionMarker,
    WorkspacePolicyRowsAndMarker,
    WorkspaceEventBackfillAndQueueTime,
    ConversationSummariesMaintenance,
    LexicalReadyMarkerAndExistingSchemaProof,
    WritableCustody,
}
const MISSING: &[MissingPostBasePhase] = &[
    MissingPostBasePhase::OwnerBootstrapAndLegacyConversion,
    MissingPostBasePhase::IndexVersionMarker,
    MissingPostBasePhase::WorkspacePolicyRowsAndMarker,
    MissingPostBasePhase::WorkspaceEventBackfillAndQueueTime,
    MissingPostBasePhase::ConversationSummariesMaintenance,
    MissingPostBasePhase::LexicalReadyMarkerAndExistingSchemaProof,
    MissingPostBasePhase::WritableCustody,
];

// Only the isolated legacy skip branch with an existing policy marker and
// actual event marker/queue readback can omit that backfill gap. The policy
// migration itself remains unported, and this is not writer authority.
const MISSING_AFTER_EVENT_BACKFILL: &[MissingPostBasePhase] = &[
    MissingPostBasePhase::OwnerBootstrapAndLegacyConversion,
    MissingPostBasePhase::IndexVersionMarker,
    MissingPostBasePhase::WorkspacePolicyRowsAndMarker,
    MissingPostBasePhase::ConversationSummariesMaintenance,
    MissingPostBasePhase::LexicalReadyMarkerAndExistingSchemaProof,
    MissingPostBasePhase::WritableCustody,
];

fn stage_fixed_subset(
    tx: &mut Transaction<'_>,
    unchanged_marker: i64,
) -> Result<(Vec<PostBaseStage>, QueuedAtMetadataStage, bool), OrdinaryBaseObservationError> {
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
    // Existing legacy constructor, store.py 293 onward. Existing exact
    // secretary rebuild now participates in this same isolated transaction.
    // No global marker, policy classification, eligibility or later backfill.
    fixed!(IndexCleanup, stage_index_overhead_cleanup(tx));
    fixed!(ContactNames, migrate_contact_names_schema(tx));
    fixed!(
        SecretaryLegacyRebuildOrCurrent,
        stage_secretary_schema(tx)
    );
    fixed!(WorkspaceFlags, stage_workspace_event_flags(tx));
    // Legacy workspace policy row/marker phase remains absent.
    fixed!(MessageReadColumns, stage_message_read_columns(tx));
    fixed!(MessageOutboxReceipt, stage_message_outbox_receipt(tx));
    fixed!(UnreadIndex, stage_message_unread_index(tx));
    fixed!(TelegramState, stage_telegram_state_schema(tx));
    // Actual legacy event rows/marker only after the isolated observed
    // prior policy marker. Fresh policy migration is still missing.
    let backfill = stage_isolated_workspace_event_backfill(tx)
        .map_err(|_| OrdinaryBaseObservationError::PostBaseStageFailed(WorkspaceEventBackfill))?;
    if backfill.completed() {
        observed.push(WorkspaceEventBackfill);
    }
    let queued_at = fixed!(
        WorkspaceQueuedAtMetadata,
        stage_workspace_queued_at_metadata(tx)
    );
    let sampled_at = if backfill.completed() && queued_at.added() {
        Some(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)
            .map_err(|_| OrdinaryBaseObservationError::PostBaseStageFailed(WorkspaceQueueTimeAssignment))?
            .as_secs_f64())
    } else {
        None
    };
    stage_isolated_workspace_queue_time(tx, &queued_at, backfill, sampled_at)
        .map_err(|_| OrdinaryBaseObservationError::PostBaseStageFailed(WorkspaceQueueTimeAssignment))?;
    if backfill.completed() {
        observed.push(WorkspaceQueueTimeAssignment);
    }
    fixed!(WorkspaceBatches, stage_workspace_batches_base(tx));
    // Summary maintenance remains absent. Fresh lexical structure only,
    // no marker and no prior-registration replacement.
    fixed!(LexicalStructure, stage_search_structure_without_scalar(tx));
    fixed!(SemanticV1, stage_semantic_v1_base(tx));
    fixed!(SemanticV2, stage_semantic_v2_base(tx));
    fixed!(SemanticTriggers, stage_semantic_triggers(tx));
    let after: i64 = tx.query_row("PRAGMA main.user_version", [], |row| row.get(0))?;
    if after != unchanged_marker {
        return Err(OrdinaryBaseObservationError::MarkerChanged);
    }
    Ok((observed, queued_at, backfill.completed()))
}

/// Noncommittable pending stage; no SQL executor, raw transaction, readiness
/// or authority is returned. Dropping rolls back the owned base transaction.
pub(crate) struct PendingPostBase<'a> {
    additives: PendingOrdinaryAdditives<'a>,
    observed: Vec<PostBaseStage>,
    queued_at: QueuedAtMetadataStage,
    event_backfill_completed: bool,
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
        match stage_fixed_subset(&mut self.base.transaction, marker) {
            Ok((observed, queued_at, event_backfill_completed)) => Ok(PendingPostBase {
                additives: self,
                observed,
                queued_at,
                event_backfill_completed,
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
        if self.event_backfill_completed {
            MISSING_AFTER_EVENT_BACKFILL
        } else {
            MISSING
        }
    }
    pub(crate) fn queued_at_metadata(&self) -> &QueuedAtMetadataStage {
        &self.queued_at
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
