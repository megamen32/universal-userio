"""Existing raw normalizer + legacy fuzzy score on fictional live text."""
import json
from pathlib import Path
from functools import lru_cache

from universal_userio.search import normalize, _fuzzy_score, _distance

FIXTURE = Path(__file__).resolve().parents[1] / "rust/userio-read-store/tests/fixtures/search_fuzzy_revalidation.json"


def test_current_live_fuzzy_score_reference():
    for case in json.loads(FIXTURE.read_text()):
        normalized = normalize(case["body"] + " " + case["message_sender"])
        assert normalized == case["normalized"], case["name"]
        score = _fuzzy_score(case["terms"], normalized, normalized.split(),
                             evaluator=None, near=lru_cache(maxsize=32768)(_distance))
        # The shared compiled scorer excludes the legacy 99 sentinel and
        # exact zero; these ordinary synthetic cases don't rely on that gap.
        got = score not in (None, 0, 99) and score == case["selected_distance"]
        assert got == case["expected"], case["name"]
