"""Real legacy personal token metadata list oracle. All rows are synthetic."""
from pathlib import Path
from types import SimpleNamespace
import json
import sqlite3
import threading

from universal_userio.personal_tokens import PersonalTokens
from universal_userio.token_permissions import read_only_http_allowed


def test_personal_token_list_legacy_reference():
    fixture = json.loads((Path(__file__).resolve().parents[1] /
        "rust/userio-read-store/src/native_raw_configured_transport_tests/personal_tokens_fixture.json").read_text())
    with sqlite3.connect(":memory:") as db:
        db.row_factory = sqlite3.Row
        db.execute("""CREATE TABLE api_tokens (
            id TEXT PRIMARY KEY, user_id TEXT, name TEXT DEFAULT '',
            created_at REAL, revoked_at REAL, expires_at REAL,
            kind TEXT, token_type TEXT, scope TEXT, account_refs TEXT,
            token_hash BLOB, hidden_chats TEXT
        )""")
        db.executemany("INSERT INTO api_tokens VALUES (?,?,?,?,?,?,?,?,?,?,x'00',NULL)", fixture["rows"])
        # Legacy metadata now has an owner-scoped hidden-chat list. Native
        # token admission does not yet have parity for nonempty restrictions.
        hidden_id = "fixture-scoped-named"
        hidden_chats = ["fictional-hidden-conversation"]
        db.execute("UPDATE api_tokens SET hidden_chats=? WHERE id=?",
                   (json.dumps(hidden_chats), hidden_id))
        store = SimpleNamespace(_connection=db, _lock=threading.RLock())
        tokens = PersonalTokens(store)
        before = list(db.iterdump())
        actual = {"tokens": tokens.list("fictional-other-owner")}
        expected = {"tokens": [row | {"hidden_chats": hidden_chats if row["id"] == hidden_id else []}
                               for row in fixture["expected"]["tokens"]]}
        assert actual == expected
        assert all("token_hash" not in row for row in actual["tokens"])
        other = tokens.list("fictional-configured-owner")
        assert [row["id"] for row in other] == ["fixture-foreign-named"]
        assert other[0]["hidden_chats"] == []
        assert list(db.iterdump()) == before
    assert not read_only_http_allowed("GET", "/v1/personal-tokens")
