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
            result = []
            for cid in ["max-group", "empty", "sms-detail", "history-alias", "matrix-audio", "phone", "foreign"]:
                record = store.conversation(cid, user_id="owner-a")
                case = {"id": cid}
                if record is None:
                    case["outcome"] = "missing"
                elif record["source"] == "phone":
                    case["outcome"] = "phone"
                else:
                    missing = []
                    if record["drafts"]:
                        missing.append("drafts")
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
                        record.pop("drafts")
                        case.update(outcome="partial", header=record, messages=messages, missing=missing)
                    else:
                        case.update(outcome="complete", body=record)
                result.append(case)
            # Proposed-only list is empty, while the actual detail has kept
            # approved/rejected/expired rows. It cannot certify drafts == [].
            assert store.pending_drafts(user_id="owner-a") == []
            return result
        finally:
            store.close()


def test_exact_ordinary_completion_and_partial_dependencies():
    cases = reference()
    assert cases == json.loads(CASES.read_text())
    by_id = {case["id"]: case for case in cases}
    for cid in ["max-group", "empty"]:
        assert by_id[cid]["outcome"] == "complete"
        assert by_id[cid]["body"]["drafts"] == []
    assert by_id["sms-detail"]["missing"] == ["drafts"]
    assert by_id["history-alias"]["missing"] == ["drafts", "can_edit", "call_audio"]
    assert by_id["matrix-audio"]["missing"] == ["call_audio"]
    assert by_id["phone"]["outcome"] == "phone"
    assert by_id["foreign"]["outcome"] == "missing"


if __name__ == "__main__":
    CASES.write_text(json.dumps(reference(), ensure_ascii=False, indent=2) + "\n")
