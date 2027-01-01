from pathlib import Path
import pytest


def test_comparison_requires_distinct_revisions_and_rejects_reordering(monkeypatch):
    monkeypatch.syspath_prepend(str(Path(__file__).resolve().parents[1] / "scripts"))
    from compare_read_results import compare_captures

    rows = [{"tool": "search", "case": "new", "arguments": {}, "reply": {"rows": [1, 2]}}]
    left = {"revision": "before", "calls": rows}
    with pytest.raises(ValueError, match="distinct"):
        compare_captures(left, left)
    right = {"revision": "after", "calls": [{**rows[0], "reply": {"rows": [2, 1]}}]}
    with pytest.raises(AssertionError, match="search"):
        compare_captures(left, right, expected_count=1)
    assert compare_captures(left, {"revision": "after", "calls": rows}, expected_count=1) == 1
