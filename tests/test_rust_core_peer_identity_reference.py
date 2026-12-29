"""Freeze persisted contact identity behavior before replacing its branching."""
import json
from pathlib import Path

from universal_userio.contact_keys import peer_conversation_key


def test_peer_identity_reference():
    fixture = Path(__file__).resolve().parents[1] / "rust/userio-core/tests/fixtures/peer_identity_v1.json"
    cases = json.loads(fixture.read_text(encoding="utf-8"))
    for row in cases:
        raw = row["raw"]
        clean = {k: v.strip() for k, v in raw.items() if isinstance(v, str)}
        lexemes = {
            **clean,
            "sender_folded": clean["sender"].casefold(),
            "telegram_numeric_peer": clean["peer_id"].lstrip("-").isdigit(),
            "native_sms": raw["native_sms"],
        }
        assert lexemes == row["lexemes"], row["id"]
        assert peer_conversation_key(**raw) == row["expected"], row["id"]
    # Python casefold != Rust/Python lowercase, and isdigit != ASCII digit.
    assert "Straße".casefold() == "strasse" != "Straße".lower()
    assert "²".isdigit() and not "²".isascii()
    assert not "Ⅷ".isdigit()  # Rust is_numeric would accept a Roman numeral.


if __name__ == "__main__":
    test_peer_identity_reference()
    print("peer identity reference cases passed")
