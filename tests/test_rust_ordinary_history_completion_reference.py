"""Actual fictional legacy ordinary detail completion and missing-effect facts.

No real store, provider, audio lookup, ACK, download or listener. A complete
envelope is compared only where legacy has no required dynamic enrichment.
"""
import ast
import json
import os
from pathlib import Path
from unittest.mock import patch

from universal_userio import call_audio, http_api
from universal_userio.store import SQLiteUserIOStore

ROOT = Path(__file__).resolve().parents[1]
FIXTURES = ROOT / "rust/userio-read-store/tests/fixtures"
CASES = FIXTURES / "ordinary_history_completion.json"
DRAFTS = FIXTURES / "ordinary_history_draft_details.json"


def reference():
    tree = ast.parse(Path(http_api.__file__).read_text())
    # Use the actual legacy handler condition, without evaluating any
    # provider or edit capability calls.
    condition = next(node.test for node in ast.walk(tree) if isinstance(node, ast.If)
                     and ast.unparse(node.test) ==
                     "record and record.get('source') == 'telegram' and record.get('messages')")
    edit_required = compile(ast.Expression(condition), "<legacy edit gate>", "eval")
    with patch.dict(os.environ, {"USERIO_CORE_READ_VALIDATION": "python"}, clear=True):
        store = SQLiteUserIOStore(":memory:")
        try:
            with store._connection:
                for file in ("ordinary_history_enrichment.sql", "ordinary_history_completion.sql"):
                    store._connection.executescript((FIXTURES / file).read_text())
            # Actual legacy owner-wide expiry removes old proposed rows, not
            # any retained statuses; Rust fixture starts after that effect.
            with store._connection:
                store._connection.execute("INSERT INTO drafts(user_id,id,conversation_id,body,status,created_at) VALUES ('owner-a','old-proposal','sms-detail','Expired proposal','proposed',1)")
            store.expire_proposed_drafts(user_id="owner-a", now=1800000000)
            assert store._connection.execute("SELECT id FROM drafts WHERE id='old-proposal'").fetchone() is None
            result = []
            details = {}
            for cid in ["max-group", "empty", "sms-detail", "history-alias", "matrix-audio", "phone", "foreign"]:
                record = store.conversation(cid, user_id="owner-a")
                case = {"id": cid}
                if record is None:
                    case["outcome"] = "missing"
                elif record["source"] == "phone":
                    case["outcome"] = "phone"
                else:
                    missing = []
                    details[cid] = record.pop("drafts")
                    if eval(edit_required, {"record": record}):
                        missing.append("can_edit")
                    # Execute the existing eligibility branch with an effect
                    # observer only. Never invoke the recording implementation.
                    calls = []
                    with patch.object(call_audio, "recording", side_effect=lambda *a, **k: calls.append(1)):
                        call_audio.enrich(record, user_id="owner-a", store=store)
                    if calls:
                        missing.append("call_audio")
                    if missing:
                        messages = record.pop("messages")
                        case.update(outcome="partial", header=record, messages=messages, missing=missing)
                    else:
                        case.update(outcome="complete", body=record)
                result.append(case)
            # Proposed-only list does not include any retained details.
            assert [d["id"] for d in store.pending_drafts(user_id="owner-a")] == ["fixture-fresh"]
            return result, details
        finally:
            store.close()


def test_exact_ordinary_completion_and_partial_dependencies():
    cases, details = reference()
    assert cases == json.loads(CASES.read_text())
    assert details == json.loads(DRAFTS.read_text())
    by_id = {case["id"]: case for case in cases}
    for cid in ["max-group", "empty"]:
        assert by_id[cid]["outcome"] == "complete"
        assert details[cid] == []
    assert by_id["sms-detail"]["outcome"] == "complete"
    sms = details["sms-detail"]
    assert {d["status"] for d in sms} == {"approved", "rejected", "expired", "sending", "proposed"}
    scheduled = next(d for d in sms if d["id"] == "fixture-scheduled")
    assert scheduled["sent"] is False
    assert scheduled["context_status"] == "stale"
    assert [e["reason"] for e in scheduled["delivery_history"]] == [f"event {i}" for i in range(21, 1, -1)]
    assert details["history-alias"][0]["context_status"] == "current"
    assert [d["id"] for d in details["history-alias"]] == ["fixture-tg-draft", "fixture-tg-stale"]
    assert details["history-alias"][1]["context_status"] == "stale"
    assert by_id["history-alias"]["missing"] == ["can_edit", "call_audio"]
    assert by_id["matrix-audio"]["missing"] == ["call_audio"]
    assert by_id["phone"]["outcome"] == "phone"
    assert by_id["foreign"]["outcome"] == "missing"


def test_fractional_context_is_current_in_legacy_not_assumed_stale():
    with patch.dict(os.environ, {"USERIO_CORE_READ_VALIDATION": "python"}, clear=True):
        store = SQLiteUserIOStore(":memory:")
        try:
            with store._connection:
                for file in ("ordinary_history_enrichment.sql", "ordinary_history_completion.sql",
                             "ordinary_history_fractional_context.sql"):
                    store._connection.executescript((FIXTURES / file).read_text())
            record = store.conversation("history-alias", user_id="owner-a")
            assert record["drafts"][0]["context_status"] == "current"
        finally:
            store.close()


if __name__ == "__main__":
    cases, details = reference()
    CASES.write_text(json.dumps(cases, ensure_ascii=False, indent=2) + "\n")
    DRAFTS.write_text(json.dumps(details, ensure_ascii=False, indent=2) + "\n")
