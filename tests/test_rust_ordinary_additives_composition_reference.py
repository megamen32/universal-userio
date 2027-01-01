from pathlib import Path
import ast
import runpy
import re
import sqlite3

ROOT=Path(__file__).resolve().parents[1]
MODULE=ROOT/"rust/userio-read-store/src/ordinary_base_order_observation.rs"
RUST=ROOT/"rust/userio-read-store/src"
STORE=ROOT/"src/universal_userio/store.py"

# Anchors identify the actual top-level legacy migration steps, not source line numbers.
STAGES=[
    ("TaskEndpointMetadata","stage_task_endpoint_metadata","ADD COLUMN endpoint_id TEXT NOT NULL"),
    ("SearchLimits","stage_search_limits_additive","ALTER TABLE user_search_settings ADD COLUMN limits_json"),
    ("TaskImmutableTriggers","stage_task_immutable_triggers","CREATE TRIGGER IF NOT EXISTS task_mandates_immutable_update"),
    ("ConversationAccountRef","migrate_conversation_account_ref_schema","ALTER TABLE conversations ADD COLUMN account_ref"),
    ("ConversationAccountRefRecovery","stage_isolated_legacy_account_ref_backfill","SELECT user_id,id,source FROM conversations WHERE account_ref=''"),
    ("ConversationKindPeer","migrate_conversation_schema","ALTER TABLE conversations ADD COLUMN {column}"),
    ("WorkspaceReconciled","stage_workspace_reconciled_flag","ALTER TABLE workspace_events ADD COLUMN reconciled"),
    ("AttachmentMetadata","stage_attachment_metadata_schema","ALTER TABLE message_attachments ADD COLUMN {column}"),
    ("MessageHistoryMetadata","migrate_message_history_metadata","ALTER TABLE messages ADD COLUMN edited_at"),
    ("DraftMetadata","migrate_draft_schema","ALTER TABLE drafts ADD COLUMN browser_notified_at"),
    ("SecretaryMetadata","stage_secretary_additive_metadata","ALTER TABLE conversation_secretary_jobs ADD COLUMN {column}"),
]


def test_actual_same_transaction_additives_order_and_explicit_gaps():
    text=MODULE.read_text()
    assert "pub(crate) fn stage_additives(" in text
    assert "struct PendingOrdinaryAdditives" in text
    stage=text.split("fn stage_additive_subset(",1)[1].split("#[cfg(test)]",1)[0]
    calls=re.findall(r"additive!\s*\(\s*(\w+)\s*,\s*(\w+)\s*\(",stage)
    assert calls==[(name,fn) for name,fn,_ in STAGES]
    assert "stage_workspace_event_flags(" not in stage
    assert "transaction.commit()" not in stage and "into_transaction" not in text
    for missing in ("LaterPolicyAndDerivedPhases",):
        assert "MissingOrdinaryAdditivePhase::"+missing in text
    for resolved in ("TaskEndpointMetadata","TaskImmutableTriggers","ConversationAccountRefBackfill"):
        assert "MissingOrdinaryAdditivePhase::"+resolved not in text
    legacy=STORE.read_text()
    schema=next(node for node in ast.walk(ast.parse(legacy))
                if isinstance(node,ast.FunctionDef) and node.name=="_data_schema")
    steps=[ast.get_source_segment(legacy,statement) for statement in schema.body]
    positions=[]
    for name,_,anchor in STAGES:
        matches=[index for index,step in enumerate(steps) if anchor in step]
        assert len(matches)==1, (name,anchor,matches)
        positions.append(matches[0])
    assert positions==sorted(set(positions)), "legacy migration stages changed order"


def test_empty_initial_base_plus_exact_ported_additions_metadata_only():
    base=runpy.run_path(str(ROOT/"tests/test_rust_ordinary_base_order_observation_reference.py"))
    with sqlite3.connect(":memory:") as db:
        db.execute("PRAGMA user_version=7")
        db.execute("BEGIN")
        for _,sql in base["legacy_statements"]():
            db.execute(sql)
        # Exact fixed additions extracted from the corresponding source stages.
        files=("task_endpoint_metadata_additive.rs","ai_search_settings_base_schema.rs","conversation_schema_migration.rs",
               "workspace_events_additive_migration.rs","attachment_metadata_schema_migration.rs",
               "message_history_metadata_migration.rs","draft_schema_migration.rs",
               "secretary_metadata_additive.rs")
        additions=[]
        for file in files:
            text=(RUST/file).read_text()
            statements=re.findall(r'"(ALTER TABLE main\.[^"]+)"',text)
            if file=="workspace_events_additive_migration.rs":
                statements=[sql for sql in statements if "ADD COLUMN reconciled " in sql]
            additions.extend(statements)
        expected = [
            ("task_contact_identity_bindings","endpoint_id"),("task_contact_qualifications","endpoint_id"),
            ("user_search_settings","limits_json"),
            ("conversations","account_ref"),("conversations","conversation_kind"),("conversations","peer_id"),
            ("workspace_events","reconciled"),
            *[("message_attachments",name) for name in ("transcript","transcription_status","transcription_model","provider_media_id")],
            *[("messages",name) for name in ("edited_at","provider_reply_to","provider_thread_id")],
            *[("drafts",name) for name in ("browser_notified_at","sending_at","delivery_state","delivery_attempt_generation",
                "schedule_date","media_ids","delivery_attempts","delivery_next_check_at","delivery_last_checked_at",
                "delivery_reason","delivery_evidence_json")],
            *[("conversation_secretary_jobs",name) for name in ("source","account_ref","peer_id","message_id")],
        ]
        assert [re.search(r"ALTER TABLE main\.(\w+) ADD COLUMN (\w+)",sql).groups() for sql in additions]==expected
        workspace=(RUST/"workspace_events_additive_migration.rs").read_text()
        reconciled=workspace.split("pub(crate) fn stage_workspace_reconciled_flag(",1)[1].split("/// Stage only",1)[0]
        assert "ADD_RECONCILED" in reconciled and "ADD_ELIGIBLE" not in reconciled
        triggers=re.findall(r'r#"(CREATE TRIGGER IF NOT EXISTS main\..*? END)"#',
                            (RUST/"task_immutable_trigger_schema.rs").read_text(),re.S)
        assert len(triggers)==12
        for position,sql in enumerate(additions):
            if position==3:  # endpoint metadata, then limits, then immutable triggers
                for trigger in triggers:
                    db.execute(trigger)
            match=re.search(r"ALTER TABLE main\.(\w+) ADD COLUMN (\w+)",sql)
            if not match:
                continue
            table,column=match.groups()
            present=db.execute("SELECT EXISTS(SELECT 1 FROM pragma_table_info(?) WHERE name=?)",(table,column)).fetchone()[0]
            if not present:
                db.execute(sql)
        assert db.execute("SELECT count(*) FROM pragma_table_info('conversations') WHERE name IN ('account_ref','peer_id','conversation_kind')").fetchone()==(3,)
        assert db.execute("SELECT count(*) FROM pragma_table_info('drafts') WHERE name IN ('schedule_date','media_ids')").fetchone()==(2,)
        assert db.execute("SELECT count(*) FROM sqlite_schema WHERE type='trigger'").fetchone()==(12,)
        assert db.execute("PRAGMA user_version").fetchone()==(7,)
        db.rollback()
        assert db.execute("SELECT count(*) FROM sqlite_schema").fetchone()==(0,)
