"""Actual fictional legacy ordinary detail completion and missing-effect facts.

No real store, provider, audio lookup, ACK, download or listener. A complete
envelope is compared only where legacy has no required dynamic enrichment.
"""
import ast
import json
import math
import os
import struct
from pathlib import Path
from unittest.mock import patch

from universal_userio import call_audio, http_api
from universal_userio.store import SQLiteUserIOStore

ROOT = Path(__file__).resolve().parents[1]
FIXTURES = ROOT / "rust/userio-read-store/tests/fixtures"
CASES = FIXTURES / "ordinary_history_completion.json"
DRAFTS = FIXTURES / "ordinary_history_draft_details.json"
FLOATS = FIXTURES / "ordinary_history_float_vectors.json"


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


def float_reference():
    # Fixed binary64 fixtures spanning common timestamps, both presentation
    # thresholds and adjacent values, shortest decimal tie/boundary cases,
    # extremes, subnormals and signed zero. No real data or model calls.
    values = [
        0.0, -0.0, 10.1, -10.1, 0.1, 0.3, 0.9999999999999999,
        1700000000.123456, 1700000000.0000002, 1.2345678901234567,
        1e-4, math.nextafter(1e-4, 0.0), math.nextafter(1e-4, math.inf),
        1e-5, -1.2e-6, 9.999999999999999e-5, 1e-12, 1e-100,
        1e15, 999999999999999.9, math.nextafter(1e16, 0.0), 1e16,
        math.nextafter(1e16, math.inf), -1e16, 1.234567890123456e20,
        2.2250738585072014e-308, math.nextafter(2.2250738585072014e-308, 0.0),
        5e-324, 1e-323, -5e-324, 1.7976931348623157e308,
        -1.7976931348623157e308, 9007199254740991.0, 9007199254740992.0,
        1.0000000000000002, 2.675, 1.2345678901234568e-25,
        1.25, 1.5, 2.5, 1.0000000000000001e23,
    ]
    with patch.dict(os.environ, {"USERIO_CORE_READ_VALIDATION": "python"}, clear=True):
        store = SQLiteUserIOStore(":memory:")
        try:
            with store._connection:
                for file in ("ordinary_history_enrichment.sql", "ordinary_history_completion.sql"):
                    store._connection.executescript((FIXTURES / file).read_text())
            result = []
            for value in values:
                token = json.dumps(value, ensure_ascii=False, sort_keys=True, separators=(",", ":"))
                with store._connection:
                    store._connection.execute(
                        "UPDATE messages SET received_at=?,edited_at=? WHERE user_id='owner-a' AND source='telegram' AND message_id='a'",
                        (value, value),
                    )
                snapshot = store.reply_context_snapshot("history-alias", source="telegram",
                                                        message_id="a", user_id="owner-a")
                # Exact fingerprint from the actual legacy source function,
                # not a reimplementation of its hashing/projection rules.
                result.append({"bits": struct.pack(">d", value).hex(), "python_repr": token,
                               "fingerprint": snapshot["fingerprint"]})
            return result
        finally:
            store.close()


def test_actual_legacy_fingerprint_float_vectors():
    assert float_reference() == json.loads(FLOATS.read_text())


if __name__ == "__main__":
    cases, details = reference()
    CASES.write_text(json.dumps(cases, ensure_ascii=False, indent=2) + "\n")
    DRAFTS.write_text(json.dumps(details, ensure_ascii=False, indent=2) + "\n")
    FLOATS.write_text(json.dumps(float_reference(), indent=2) + "\n")
