"""Existing Python link classifier, synthetic nullable text only.

Production CPython 3.12 uses Unicode 15.0; older local interpreters need
not classify newly assigned characters identically. The exhaustive category
equivalence test verifies the native data assumption on the actual interpreter.
"""
import json
import unicodedata
from pathlib import Path

from universal_userio.search import provider_link

FIXTURE = Path(__file__).resolve().parents[1] / "rust/userio-core/tests/fixtures/search_provider_link.json"


def cases():
    return json.loads(FIXTURE.read_text())


def test_existing_provider_link_reference():
    for case in cases():
        actual = provider_link({"source": case["source"], "peer_username": case["username"]})
        if unicodedata.unidata_version == "15.0.0" or "older_expected" not in case:
            expected = case["expected_python312"]
        elif unicodedata.unidata_version in {"13.0.0", "14.0.0"}:
            expected = case["older_expected"]
        else:
            # The Unicode data version is an explicit contract, not inferred
            # from an arbitrary newer interpreter.
            continue
        assert actual == expected, case["name"]


def test_python_isalnum_matches_letter_number_categories():
    # CPython's isalnum includes decimal/digit/numeric, not the broader
    # derived Unicode Alphabetic property. All Unicode scalar values.
    for cp in range(0x110000):
        if 0xD800 <= cp <= 0xDFFF:
            continue
        char = chr(cp)
        assert char.isalnum() == (unicodedata.category(char)[0] in "LN"), hex(cp)
