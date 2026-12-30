"""Existing Telegram stored page reference on the same Rust synthetic fixture."""
import sqlite3
from pathlib import Path
from threading import RLock

import pytest

from universal_userio.store import SQLiteUserIOStore


def test_native_stored_telegram_history_reference():
    store = SQLiteUserIOStore.__new__(SQLiteUserIOStore)
    store._lock = RLock()
    store._connection = sqlite3.connect(":memory:")
    store._connection.row_factory = sqlite3.Row
    fixture = Path(__file__).resolve().parents[1] / "rust/userio-read-store/tests/fixtures/telegram_history.sql"
    try:
        store._connection.executescript(fixture.read_text())
        page = store.telegram_history_page("alias-a", before_id=12, limit=2, user_id="owner-a")
        assert [m["message_id"] for m in page] == ["msg-9", "msg-10"]
        assert [page[0][key] for key in ("received_at", "seen_at", "edited_at", "provider_read")] == [30.0, 31.0, 32.0, 1]
        assert page[1]["body"] == "ten"
        assert [a["idx"] for a in page[0]["attachments"]] == [0, 2]
        assert page[0]["attachments"][0]["provider_media_id"] == "provider-media"
        assert page[0]["attachments"][0]["transcript"] == "fixture text"
        assert "provider_media_id" not in page[0]["attachments"][1]
        assert "attachments" not in page[1]
        assert [m["message_id"] for m in store.telegram_history_page("chat-a", before_id=9, limit=100, user_id="owner-a")] == ["msg-2"]
        assert store.telegram_history_page("chat-a", before_id=1, limit=100, user_id="owner-a") == []
        assert store.telegram_history_page("chat-a", before_id=12, user_id="owner-b")[0]["body"] == "other owner"
        assert store.telegram_history_page("chat-b", before_id=12, user_id="owner-a")[0]["body"] == "other account"
        for chat in ("missing", "sms-chat"):
            with pytest.raises(KeyError, match="Telegram chat not found"):
                store.telegram_history_page(chat, before_id=12, user_id="owner-a")
        for before, limit in ((0,1), (2_147_483_648,1), (12,0), (12,101)):
            with pytest.raises(ValueError, match="invalid Telegram history page"):
                store.telegram_history_page("chat-a", before_id=before, limit=limit, user_id="owner-a")
    finally:
        store._connection.close()
