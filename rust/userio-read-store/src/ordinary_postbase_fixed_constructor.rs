//! Same pending ordinary transaction, fixed later constructor structure only.
//! Unported owner-bound row effects and marker/custody stay explicit.
use super::{
    require_isolated, IncompleteOrdinaryAdditives, OrdinaryBaseObservationError,
    PendingOrdinaryAdditives,
};
use crate::{
    contact_names_schema_migration::migrate_contact_names_schema,
    message_outbox_receipt_schema::stage_message_outbox_receipt,
    message_read_schema_migration::{stage_message_read_columns, stage_message_unread_index},
    search_relational_base_schema::search_structure_prefix::stage_search_structure_without_scalar,
    secretary_schema_migration::stage_current_secretary_metadata,
    semantic_trigger_stage::stage_semantic_triggers,
    semantic_v1_base_schema::stage_semantic_v1_base,
    semantic_v2_base_schema::stage_semantic_v2_base,
    sqlite_index_overhead_migration::stage_index_overhead_cleanup,
    telegram_state_schema_migration::stage_telegram_state_schema,
    workspace_batches_base_schema::stage_workspace_batches_base,
    workspace_events_additive_migration::stage_workspace_event_flags,
};
use rusqlite::Transaction;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum PostBaseStage {
    IndexCleanup,
    ContactNames,
    SecretaryCurrentMetadata,
    WorkspaceFlags,
    MessageReadColumns,
    MessageOutboxReceipt,
    UnreadIndex,
    TelegramState,
    WorkspaceBatches,
    LexicalStructure,
    SemanticV1,
    SemanticV2,
    SemanticTriggers,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum MissingPostBasePhase {
    OwnerBootstrapAndLegacyConversion,
    AccountRefRecovery,
    IndexVersionMarker,
    SecretaryLegacyRowRebuild,
    WorkspacePolicyRowsAndMarker,
    WorkspaceEventBackfillAndQueueTime,
    ConversationSummariesMaintenance,
    LexicalReadyMarkerAndExistingSchemaProof,
    WritableCustody,
}
const MISSING: &[MissingPostBasePhase] = &[
    MissingPostBasePhase::OwnerBootstrapAndLegacyConversion,
    MissingPostBasePhase::AccountRefRecovery,
    MissingPostBasePhase::IndexVersionMarker,
    MissingPostBasePhase::SecretaryLegacyRowRebuild,
    MissingPostBasePhase::WorkspacePolicyRowsAndMarker,
    MissingPostBasePhase::WorkspaceEventBackfillAndQueueTime,
    MissingPostBasePhase::ConversationSummariesMaintenance,
    MissingPostBasePhase::LexicalReadyMarkerAndExistingSchemaProof,
    MissingPostBasePhase::WritableCustody,
];

fn stage_fixed_subset(
    tx: &mut Transaction<'_>,
    unchanged_marker: i64,
) -> Result<Vec<PostBaseStage>, OrdinaryBaseObservationError> {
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
            $call.map_err(|_| OrdinaryBaseObservationError::PostBaseStageFailed($name))?;
            observed.push($name);
        }};
    }
    // Existing legacy constructor, store.py 293 onward. No global marker,
    // copy, policy classification, UPDATE, maintenance or backfill is staged.
    fixed!(IndexCleanup, stage_index_overhead_cleanup(tx));
    fixed!(ContactNames, migrate_contact_names_schema(tx));
    fixed!(
        SecretaryCurrentMetadata,
        stage_current_secretary_metadata(tx)
    );
    fixed!(WorkspaceFlags, stage_workspace_event_flags(tx));
    // Legacy workspace policy row/marker phase remains absent.
    fixed!(MessageReadColumns, stage_message_read_columns(tx));
    fixed!(MessageOutboxReceipt, stage_message_outbox_receipt(tx));
    fixed!(UnreadIndex, stage_message_unread_index(tx));
    fixed!(TelegramState, stage_telegram_state_schema(tx));
    // Workspace event backfill and queued_at row migration remain absent.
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
    Ok(observed)
}

/// Noncommittable pending stage; no SQL executor, raw transaction, readiness
/// or authority is returned. Dropping rolls back the owned base transaction.
pub(crate) struct PendingPostBase<'a> {
    additives: PendingOrdinaryAdditives<'a>,
    observed: Vec<PostBaseStage>,
}

#[derive(Debug)]
pub(crate) struct IncompletePostBase {
    pub(crate) additives: IncompleteOrdinaryAdditives,
    pub(crate) observed: Vec<PostBaseStage>,
    pub(crate) missing: &'static [MissingPostBasePhase],
}

impl<'a> PendingOrdinaryAdditives<'a> {
    pub(crate) fn stage_postbase_fixed(
        mut self,
    ) -> Result<PendingPostBase<'a>, OrdinaryBaseObservationError> {
        let marker = self.base.unchanged_marker;
        match stage_fixed_subset(&mut self.base.transaction, marker) {
            Ok(observed) => Ok(PendingPostBase {
                additives: self,
                observed,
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
        MISSING
    }
    pub(crate) fn rollback(self) -> Result<IncompletePostBase, OrdinaryBaseObservationError> {
        let additives = self.additives.rollback()?;
        Ok(IncompletePostBase {
            additives,
            observed: self.observed,
            missing: MISSING,
        })
    }
}

#[cfg(test)]
#[path = "ordinary_postbase_fixed_constructor_tests.rs"]
mod tests;
