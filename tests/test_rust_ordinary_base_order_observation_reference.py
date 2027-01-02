"""Legacy relative ordinary base DDL order and rollback-only fixture."""
import ast
import re
import sqlite3
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
LEGACY = ast.parse((ROOT / "src/universal_userio/store.py").read_text())
RUST = (ROOT / "rust/userio-read-store/src/ordinary_base_order_observation.rs").read_text()

STAGES = [
    ("Conversations", ("conversations",)),
    ("PhoneAliases", ("phone_conversation_aliases",)),
    ("ContactAddressAliasesEmpty", ("contact_address_aliases",)),
    ("Messages", ("messages",)),
    ("PollObservations", ("poll_observations_v1",)),
    ("MessageIndexes", ("messages_conversation_idx", "messages_source_freshness_idx")),
    ("WorkspaceEvents", ("workspace_events", "workspace_events_user_seq_idx")),
    ("WorkspaceClaimsEmpty", ("workspace_claims", "workspace_claims_user_status_idx", "workspace_claim_log", "workspace_claim_log_event_idx")),
    ("WorkspaceTriageEmpty", ("workspace_triage_settings", "workspace_triage", "workspace_triage_status_idx")),
    ("SecretaryJobs", ("conversation_secretary_jobs", "conversation_secretary_jobs_status_idx")),
    ("WorkspacePolicyEmpty", ("workspace_exclusions", "workspace_exclusions_user_source_idx", "workspace_policy_defaults", "workspace_chat_rules")),
    ("ContactDraft", ("contact_names", "drafts")),
    ("ReconciliationEvents", ("draft_delivery_reconciliation_events", "draft_delivery_reconciliation_events_idx")),
    ("ReconciliationLeaseEmpty", ("draft_delivery_reconciliation_leases",)),
    ("TaskMandateOperationsEmpty", ("task_mandates", "task_mandates_active_idx", "task_mandate_operations", "task_mandate_operations_count_idx")),
    ("TaskQualificationClaimsEmpty", ("task_contact_identity_bindings", "task_contact_qualifications", "task_contact_qualification_identity_idx", "task_mandate_qualifications", "task_mandate_draft_claims", "task_mandate_draft_claim_operation_idx")),
    ("DraftConversationIndex", ("drafts_conversation_idx",)),
    ("DraftContext", ("draft_context_snapshots", "draft_reply_origins")),
    ("IdentityReplyRulesEmpty", ("identities", "reply_rules")),
    ("ProviderAccounts", ("provider_accounts",)),
    ("EnrollmentChannelRoutesEmpty", ("legacy_default_account_enrollments", "channel_routes")),
    ("MessageAttachments", ("message_attachments",)),
    ("AiSearchSettingsEmpty", ("user_ai_settings", "user_search_settings")),
    ("UserPreferences", ("user_preferences",)),
    ("WebhookSettingsEmpty", ("user_webhook_settings",)),
    ("ConversationSummariesEmpty", ("conversation_summaries", "conversation_summaries_updated_idx")),
]


def legacy_statements():
    f=next(n for n in ast.walk(LEGACY) if isinstance(n,ast.FunctionDef) and n.name=="_data_schema")
    sql=next(n.value for n in ast.walk(f) if isinstance(n,ast.Constant) and isinstance(n.value,str) and "CREATE TABLE IF NOT EXISTS conversations" in n.value)
    result=[]
    stmt=""
    for ch in sql:
        stmt+=ch
        if ch==";" and sqlite3.complete_statement(stmt):
            match=re.match(r"\s*CREATE (?:UNIQUE )?(?:TABLE|INDEX) IF NOT EXISTS (\w+)",stmt)
            if match:
                result.append((match.group(1),stmt))
            stmt=""
    return result


def test_source_stages_match_exact_relative_legacy_order():
    calls=re.findall(r"stage!\s*\(\s*(\w+)\s*,",RUST)
    assert calls==[stage for stage,_ in STAGES]
    expected=[name for _,names in STAGES for name in names]
    assert len(expected)==52
    assert [name for name,_ in legacy_statements()]==expected
    assert "transaction.rollback()" in "".join(RUST.split())
    assert "stage_telegram_state_schema(" not in RUST
    assert "stage_workspace_policy_base(tx)" in RUST
    assert "WorkspacePolicyExactEmptyDdlOrder" not in RUST
    for gap in ("AuthOwnerBootstrapAndLegacyProof", "RemainingAdditivePolicyAndDerivedSourcePhases", "PostBaseConstructorAndWritableCustody"):
        assert "MissingBasePhase::"+gap in RUST


def test_exact_legacy_subset_on_empty_fixture_rolls_back():
    expected={name for _,names in STAGES for name in names}
    db=sqlite3.connect(":memory:")
    db.execute("PRAGMA user_version=7")
    before=db.execute("SELECT name,sql FROM sqlite_schema").fetchall()
    db.execute("BEGIN")
    for name,stmt in legacy_statements():
        if name in expected:
            db.execute(stmt)
    actual={r[0] for r in db.execute("SELECT name FROM sqlite_schema")}
    assert expected <= actual
    assert not {"telegram_read_state","search_index_state"} & actual
    for name in ("workspace_exclusions", "workspace_policy_defaults", "workspace_chat_rules"):
        assert db.execute("SELECT count(*) FROM "+name).fetchone()==(0,)
    actual_order=[r[0] for r in db.execute("SELECT name FROM sqlite_schema WHERE name IN ("+",".join("?" for _ in expected)+") ORDER BY rowid",tuple(expected))]
    assert actual_order==[name for _,names in STAGES for name in names]
    assert db.execute("PRAGMA user_version").fetchone()==(7,)
    db.rollback()
    assert db.execute("SELECT name,sql FROM sqlite_schema").fetchall()==before
    assert db.execute("PRAGMA user_version").fetchone()==(7,)



def test_actual_stage_keeps_incomplete_transaction_private_and_rolls_back_on_error():
    assert "pub(crate) fn stage_ordinary_base(" in RUST or "pub(crate) fn stage_ordinary_base<" in RUST
    assert "struct PendingOrdinaryBase" in RUST
    assert "transaction: Transaction" in RUST and "pub(crate) transaction:" not in RUST
    assert "pub(crate) fn commit" not in RUST and "into_transaction" not in RUST
    compact="".join(RUST.split())
    assert "stage_subset(&muttransaction)" in compact
    assert "transaction.rollback()" in compact
    assert "stage_ordinary_base(transaction)?.rollback()" in compact
    assert "UnportedBaseTablesAndIndexes" not in RUST
    for gap in ("AuthOwnerBootstrapAndLegacyProof","RemainingAdditivePolicyAndDerivedSourcePhases","PostBaseConstructorAndWritableCustody"):
        assert "MissingBasePhase::"+gap in RUST
