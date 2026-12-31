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
            token_hash BLOB
        )""")
        db.executemany("INSERT INTO api_tokens VALUES (?,?,?,?,?,?,?,?,?,?,x'00')", fixture["rows"])
        store = SimpleNamespace(_connection=db, _lock=threading.RLock())
        tokens = PersonalTokens(store)
        before = list(db.iterdump())
        actual = {"tokens": tokens.list("fictional-other-owner")}
        assert actual == fixture["expected"]
        assert all("token_hash" not in row for row in actual["tokens"])
        assert [row["id"] for row in tokens.list("fictional-configured-owner")] == ["fixture-foreign-named"]
        assert list(db.iterdump()) == before
    assert not read_only_http_allowed("GET", "/v1/personal-tokens")
