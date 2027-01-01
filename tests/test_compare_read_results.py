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


def _capture_reply(revision, body, **metadata):
    import json
    payload = {"text": body, **metadata}
    reply = {"jsonrpc": "2.0", "id": 1, "result": {
        "content": [{"type": "text", "text": json.dumps(payload)}],
        "structuredContent": payload, "isError": False}}
    return {"revision": revision, "calls": [
        {"tool": "fetch", "case": "new", "arguments": {}, "reply": reply}]}


def test_message_json_is_not_transport_metadata(monkeypatch):
    monkeypatch.syspath_prepend(str(Path(__file__).resolve().parents[1] / "scripts"))
    from compare_read_results import compare_captures

    before = _capture_reply("before", '{"age_seconds":1}')
    after = _capture_reply("after", '{"age_seconds":2}')
    with pytest.raises(AssertionError, match="fetch"):
        compare_captures(before, after, expected_count=1)
    assert compare_captures(_capture_reply("before", "{not-json"),
                            _capture_reply("after", "{not-json"), expected_count=1) == 1


def test_only_actual_coverage_age_can_differ(monkeypatch):
    monkeypatch.syspath_prepend(str(Path(__file__).resolve().parents[1] / "scripts"))
    from compare_read_results import compare_captures

    before = _capture_reply("before", "plain", coverage={"age_seconds": 1, "messages": 3},
                            data={"age_seconds": 10, "reused": True})
    after = _capture_reply("after", "plain", coverage={"age_seconds": 2, "messages": 3},
                           data={"age_seconds": 10, "reused": True})
    assert compare_captures(before, after, expected_count=1) == 1
    import json
    result = after["calls"][0]["reply"]["result"]
    result["structuredContent"]["data"]["age_seconds"] = 11
    result["content"][0]["text"] = json.dumps(result["structuredContent"])
    with pytest.raises(AssertionError, match="fetch"):
        compare_captures(before, after, expected_count=1)


def test_comparison_rejects_reordering_under_optimized_python(monkeypatch):
    import os
    import subprocess
    import sys

    scripts = str(Path(__file__).resolve().parents[1] / "scripts")
    src = str(Path(__file__).resolve().parents[1] / "src")
    code = """
from compare_read_results import compare_captures
left = {"revision":"a","calls":[{"tool":"search","case":"new","reply":{"rows":[1,2]}}]}
right = {"revision":"b","calls":[{"tool":"search","case":"new","reply":{"rows":[2,1]}}]}
compare_captures(left,right,expected_count=1)
"""
    result = subprocess.run([sys.executable, "-O", "-c", code],
                            env={**os.environ, "PYTHONPATH": scripts + os.pathsep + src},
                            capture_output=True, text=True)
    assert result.returncode != 0
    assert "result mismatch for search" in result.stderr
