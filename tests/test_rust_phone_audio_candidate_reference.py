"""Exact old call_audio.enrich candidate calls, synthetic-only recording spy."""
import ast
import copy
import json
from pathlib import Path
import runpy

ROOT = Path(__file__).resolve().parents[1]
FIXTURES = ROOT / "rust/userio-read-store/tests/fixtures"


def test_existing_phone_audio_candidate_reference():
    helpers = runpy.run_path(str(FIXTURES / "generate_call_audio_projection.py"))
    tree = helpers["source"]()
    matrix = ast.parse((ROOT / "src/universal_userio/matrix_archive_history.py").read_text())
    cases = json.loads((FIXTURES / "phone_audio_candidate.json").read_text())
    calls = []

    def recording(conversation, message, *, user_id, store):
        assert user_id == "fixture-owner" and store is None
        assert conversation["id"] == message["conversation_id"] == "canonical"
        calls.append(message["message_id"])
        return None  # Spy eligibility only; not evidence of recording availability.

    enrich = helpers["pure_enrich"](tree, {
        "EVENT_PREFIX": helpers["literal"](matrix, "EVENT_PREFIX"),
        "BODY": helpers["literal"](matrix, "BODY"),
        "recording": recording,
    })
    messages = [copy.deepcopy(case["message"]) for case in cases]
    result = enrich({"id":"canonical", "source":"phone", "messages":messages},
                    user_id="fixture-owner", store=None)
    assert calls == [case["message"]["message_id"] for case in cases if case["archive_candidate"]]
    assert result["messages"] == [case["message"] for case in cases]


if __name__ == "__main__":
    test_existing_phone_audio_candidate_reference()
    print("phone audio candidate legacy reference PASS")
