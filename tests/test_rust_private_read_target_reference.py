"""Old Python URL/form grammar on wholly synthetic already-received targets."""
import json
from pathlib import Path
from urllib.parse import parse_qs, parse_qsl, urlparse, urlsplit

FIXTURE = Path(__file__).resolve().parents[1] / "rust/userio-read-store/tests/fixtures/private_read_target.json"


def test_native_private_read_target_reference():
    fixture = json.loads(FIXTURE.read_text())
    for case in fixture["accepted"]:
        split = urlsplit(case["target"])
        parsed = urlparse(case["target"])
        assert split.path == parsed.path == case["path"]
        assert split.query == parsed.query
        pairs = parse_qsl(parsed.query, keep_blank_values=True,
                          encoding="utf-8", errors="replace", separator="&")
        assert [list(pair) for pair in pairs] == case["pairs"]
        # The existing route needs both policies from the same ordered pair list.
        ordinary, folder = {}, {}
        for key, value in pairs:
            folder.setdefault(key, []).append(value)
            if value:
                ordinary.setdefault(key, []).append(value)
        assert ordinary == parse_qs(parsed.query)
        assert folder == parse_qs(parsed.query, keep_blank_values=True)
    # These are explicit conservative refusals, not claimed equivalence with
    # urlparse's normalization of invalid/ambiguous targets.
    assert urlparse("/v1/conversations;ignored").path == "/v1/conversations"
    assert urlsplit("//fixture.invalid/v1/conversations").netloc == "fixture.invalid"
    assert len(fixture["refused"]) >= 10
