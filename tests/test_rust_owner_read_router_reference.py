"""Python route grammar and actual local list/query/placeholder reference only.

This is not an HTTP or workspace-policy authorization acceptance test. The
production lifecycle/enrichment/principal adapters are still unimplemented.
"""
from pathlib import Path
import sqlite3
from threading import RLock
from urllib.parse import parse_qs, unquote

from universal_userio.store import SQLiteUserIOStore


def test_phone_path_reference_matches_existing_get_order():
    for path, expected in [
        ("/v1/conversations//old%2Fpart+%FF//phone-history", "old/part+�"),
        ("/v1/conversations/%252F/phone-history", "%2F"),
        ("/v1/conversations/%GZ/phone-history", "%GZ"),
        ("/v1/conversations/phone-history", "phone-history"),
    ]:
        assert path.startswith("/v1/conversations/") and path.endswith("/phone-history")
        assert unquote(path.removeprefix("/v1/conversations/").removesuffix("/phone-history").strip("/")) == expected


def test_owner_conversation_list_and_placeholder_reference():
    raw = "source=&source=%20Mail%20&exact_source=YES&account_ref=%20account%20&conversation_ids=a,b,a"
    ordinary = parse_qs(raw)
    folder = parse_qs(raw, keep_blank_values=True)
    assert ordinary["source"][0].strip().lower() == "mail"
    assert ordinary["exact_source"][0].strip().lower() in {"1", "true", "yes"}
    assert ordinary["account_ref"][0].strip() == "account"
    assert list(dict.fromkeys(folder["conversation_ids"][0].split(","))) == ["a", "b"]
    fixture = Path(__file__).resolve().parents[1] / "rust/userio-read-store/tests/fixtures/owner_read_router.sql"
    store = SQLiteUserIOStore.__new__(SQLiteUserIOStore)
    store._lock = RLock()
    store._connection = sqlite3.connect(":memory:")
    store._connection.row_factory = sqlite3.Row
    try:
        store._connection.executescript(fixture.read_text())
        rows = store.conversations(source="telegram", account_ref="telegram:10", conversation_ids=["same"], user_id="fixture-a")
        assert len(rows) == 1 and rows[0]["id"] == "same" and rows[0]["sender"] == "local"
        assert rows[0]["preview"] == "[image]" and rows[0]["account_last_at"] == 3.0
        assert store.last_text_bodies_for(["same"], user_id="fixture-a") == {"same":"fixture replacement"}
    finally:
        store._connection.close()
