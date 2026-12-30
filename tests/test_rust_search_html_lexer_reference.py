"""Existing Python rendering contract for extra supported native lexical cases."""
import json
from pathlib import Path
from universal_userio.channels.gmail import html_to_accessible_text

FIXTURE = Path(__file__).resolve().parents[1] / "rust/userio-core/tests/fixtures/search_html_lexer.json"


def test_native_search_html_lexer_reference():
    for case in json.loads(FIXTURE.read_text()):
        assert html_to_accessible_text(case["body"]) == case["rendered"], case["body"]
