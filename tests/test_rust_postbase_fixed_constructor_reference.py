"""Source linkage and exact legacy order; no native execution is implied."""
from pathlib import Path
import re
ROOT=Path(__file__).resolve().parents[1]
RUST=ROOT/"rust/userio-read-store/src"
ORDER=[
 ("IndexCleanup","stage_index_cleanup_with_marker"),
 ("ContactNames","migrate_contact_names_schema"),
 ("SecretaryLegacyRebuildOrCurrent","stage_secretary_schema"),
 ("WorkspaceFlags","stage_workspace_event_flags"),
 ("WorkspacePolicyRows","stage_isolated_workspace_policy"),
 ("MessageReadColumns","stage_message_read_columns"),
 ("MessageOutboxReceipt","stage_message_outbox_receipt"),
 ("UnreadIndex","stage_message_unread_index"),
 ("TelegramState","stage_telegram_state_schema"),
 ("WorkspaceQueuedAtMetadata","stage_workspace_queued_at_metadata"),
 ("WorkspaceBatches","stage_workspace_batches_base"),
 ("ConversationSummariesMaintenance","stage_isolated_summary_maintenance"),
 ("LexicalStructure","stage_lexical_initialization"),
 ("SemanticV1","stage_semantic_v1_base"),
 ("SemanticV2","stage_semantic_v2_base"),
 ("SemanticTriggers","stage_semantic_triggers"),
]

def assert_selected_file_commit_only(text):
    """The rollback-only path cannot use the selected-file commit operation."""
    before, selected = text.split("pub(crate) fn commit_selected_stage(", 1)
    selected, after = selected.split("pub(crate) fn rollback(", 1)
    assert "transaction.commit()" not in before + after
    assert selected.count("transaction.commit()") == 1
    commit = selected.index("transaction.commit()")
    for guard in (
        "!crate::migration_stage_file_matches(tx)",
        "!crate::migration_stage_scalar_owned(tx)",
        "recheck_owner(tx, expected_owner_id)",
        "OrdinaryBaseObservationError::MarkerChanged",
    ):
        assert selected.index(guard) < commit
    assert "migration_stage_effect_matches(tx)" not in selected
    assert "Err(error)" in selected[commit:] and "transaction.rollback()" in selected[commit:]
    native = (RUST / "ordinary_postbase_fixed_constructor_tests.rs").read_text()
    assert "actual_legacy_secretary_snapshot_with_owner_cannot_commit_selected_stage" in native


def test_actual_pending_constructor_fixed_phase_order_and_gap_receipt():
    parent=(RUST/"ordinary_base_order_observation.rs").read_text()
    assert 'mod postbase;' in parent
    text=(RUST/"ordinary_postbase_fixed_constructor.rs").read_text()
    body=text.split("fn stage_fixed_subset(",1)[1].split("pub(crate) struct PendingPostBase",1)[0]
    assert re.findall(r"fixed!\s*\(\s*(\w+)\s*,\s*(\w+)\s*\(",body)==ORDER
    assert "impl<'a> PendingOrdinaryAdditives<'a>" in text
    assert "self.base.transaction" in text
    assert ".rollback()" in text
    assert_selected_file_commit_only(text)
    for gap in ("OwnerBootstrapAndLegacyConversion","WritableCustody"):
        assert "MissingPostBasePhase::"+gap in text

def test_real_legacy_relative_order():
    text=(ROOT/"src/universal_userio/store.py").read_text()
    body=text.split("            self._data_schema()",1)[1].split("            attach_triggers(self)",1)[0]
    phrases=["self._sqlite_index_overhead_migration()", "self._contact_names_migration()", "self._conversation_secretary_jobs_migration()", "self._workspace_policy_migration()", "ADD COLUMN direction", "ADD COLUMN sender_is_bot", '("provider_read", "INTEGER")', '("deleted_at", "REAL")', '("outbox_receipt",', "messages_unread_conversation_idx", "CREATE TABLE IF NOT EXISTS telegram_read_state", "CREATE TABLE IF NOT EXISTS telegram_history_state", "self._backfill_workspace_events()", "ADD COLUMN queued_at", "CREATE TABLE IF NOT EXISTS workspace_batches", "self.maintain_conversation_summaries()", "initialize_search(self)", "initialize_semantic_index(self)"]
    offsets=[body.index(p) for p in phrases]
    assert offsets==sorted(offsets)


def test_actual_legacy_secretary_rebuild_is_bound_to_existing_pending_stage():
    text=(RUST/"ordinary_postbase_fixed_constructor.rs").read_text()
    assert "stage_secretary_schema(tx)" in text
    assert "stage_current_secretary_metadata(tx)" not in text
    assert "MissingPostBasePhase::SecretaryLegacyRowRebuild" not in text
    assert "MissingPostBasePhase::AccountRefRecovery" not in text
    assert "MissingPostBasePhase::WritableCustody" in text
    assert_selected_file_commit_only(text)
