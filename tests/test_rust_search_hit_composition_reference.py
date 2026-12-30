"""Actual Python full-hit reference for privately composed native search display."""
import json
from pathlib import Path
from universal_userio.search import _hit
from universal_userio.source_projection import _routing_lexemes

FIXTURES = Path(__file__).resolve().parents[1] / "rust/userio-core/tests/fixtures"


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


def test_native_search_hit_composition_reference():
    for name in ("search_hit_projection.json", "search_hit_composition.json"):
        for case in json.loads((FIXTURES / name).read_text()):
            assert _routing_lexemes(case["routing"]) == case["prepared_routing"]
            assert json.dumps(actual(case), sort_keys=True, ensure_ascii=False) == json.dumps(
                case["expected"], sort_keys=True, ensure_ascii=False), case["name"]
