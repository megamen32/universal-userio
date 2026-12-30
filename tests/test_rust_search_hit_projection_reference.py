"""Actual existing full search._hit JSON reference, synthetic prepared rows."""
import json
from pathlib import Path

from universal_userio.search import _hit
from universal_userio.source_projection import _routing_lexemes

FIXTURE = Path(__file__).resolve().parents[1] / "rust/userio-core/tests/fixtures/search_hit_projection.json"


class SyntheticStore:
    _core_read_evaluator = None

    def __init__(self, case):
        self.case = case

    def attachments_for_message(self, *, source, message_id, user_id):
        row = self.case["row"]
        assert (source, message_id, user_id) == (row["source"], row["message_id"], "fixture-owner")
        return [{"kind": "telegram_routing", "provider_ref": json.dumps(self.case["routing"])}]


def actual(case):
    return _hit(SyntheticStore(case), "fixture-owner", case["row"],
                kind=case["match_type"], score=case["raw_score"], base_url=case["base_url"])


def test_native_search_hit_projection_reference():
    for case in json.loads(FIXTURE.read_text()):
        result = actual(case)
        assert _routing_lexemes(case["routing"]) == case["prepared_routing"]
        assert result["score"] == case["rounded_score"]
        assert result["provider_link"] == case["prepared_provider_link"]
        assert case["rendered_snippet"] == case["row"]["body"]
        # Exact JSON types and keys, including full public field shape.
        assert json.dumps(result, sort_keys=True, ensure_ascii=False) == json.dumps(
            case["expected"], sort_keys=True, ensure_ascii=False), case["name"]
