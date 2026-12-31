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
    ("Messages", ("messages",)),
    ("PollObservations", ("poll_observations_v1",)),
    ("MessageIndexes", ("messages_conversation_idx", "messages_source_freshness_idx")),
    ("WorkspaceEvents", ("workspace_events", "workspace_events_user_seq_idx")),
    ("SecretaryJobs", ("conversation_secretary_jobs", "conversation_secretary_jobs_status_idx")),
    ("ContactDraft", ("contact_names", "drafts")),
    ("ReconciliationEvents", ("draft_delivery_reconciliation_events", "draft_delivery_reconciliation_events_idx")),
    ("DraftContext", ("draft_context_snapshots", "draft_reply_origins")),
    ("ProviderAccounts", ("provider_accounts",)),
    ("MessageAttachments", ("message_attachments",)),
    ("UserPreferences", ("user_preferences",)),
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
    assert [name for name,_ in legacy_statements() if name in expected]==expected
    assert "transaction.rollback()" in "".join(RUST.split())
    assert "stage_telegram_state_schema(" not in RUST
    assert "stage_workspace_policy_base(" not in RUST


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
    assert not {"workspace_policy_defaults","workspace_claims","contact_address_aliases","telegram_read_state","search_index_state"} & actual
    assert db.execute("PRAGMA user_version").fetchone()==(7,)
    db.rollback()
    assert db.execute("SELECT name,sql FROM sqlite_schema").fetchall()==before
    assert db.execute("PRAGMA user_version").fetchone()==(7,)
