"""Actual Messenger.history and SQLite passive-import transaction, synthetic provider only."""
import copy
import json
from types import SimpleNamespace
import pytest

from universal_userio import connector_live_history, rust_core_binding
from universal_userio.contracts import InboxMessage
from universal_userio.messenger import Messenger
from universal_userio.service import UserIOService
from universal_userio.store import SQLiteUserIOStore

POLL = {"question": "Fixture?", "options": [{"text": "zero", "votes": 0},
        {"text": "unknown", "votes": None}], "total_voters": None}
NEWER = {"question": "Fixture?", "options": [{"text": "zero", "votes": 2},
         {"text": "unknown", "votes": 0}], "total_voters": 2}


def test_selected_poll_survives_passive_history_and_scoped_cached_read(monkeypatch, tmp_path):
    # The actual SQLite store and its legacy caller run; only the transport
    # and pre-existing Rust pure ABI are stand-ins (no credentials or provider).
    monkeypatch.setenv("USERIO_CORE_READ_VALIDATION", "python")
    store = SQLiteUserIOStore(tmp_path / "synthetic-polls.sqlite")
    owner = store.owner()
    service = UserIOService(store, None, None)
    a, b = "telegram:fixture-a", "telegram:fixture-b"
    peer = "123"
    for account in (a, b):
        store.register_account(account_id=account, provider="telegram", display_name="fixture",
                               can_read=True, can_reply=False, credential_ref="fixture")
    chats = {}
    for account in (a, b):
        chats[account], _ = service.receive(
            InboxMessage("telegram", f"{account}|{peer}:99", peer, "seed", 100, peer_id=peer),
            route_id="telegram", account_ref=account, user_id=owner.user_id)
    states = {"account": a, "poll": POLL, "time": 300.0, "cache": None}

    def item(account, poll):
        return {"source": {"account_ref": account, "conversation_id": chats[account],
                "peer_id": peer, "channel": "telegram", "message_id": f"{account}|{peer}:77",
                "provider_message_id": "77", "direction": "incoming"},
                "author": {"id": peer}, "text": "fixture message", "media": [],
                "at": 200.0, "edited_at": 0, "poll": copy.deepcopy(poll)}

    class Registry:
        def has_account(self, user_id, account):
            return user_id == owner.user_id and account in chats

        def execute(self, user_id, account, operation, target):
            assert user_id == owner.user_id and operation == "history.refresh"
            assert target["conversation_id"] == chats[account]
            return {"messages": [item(states["account"], states["poll"])],
                    "next_cursor": "", "partial": True, "more_stored": False, "page_limit": 1}

        def history(self, user_id, account, target):
            assert user_id == owner.user_id and target["conversation_id"] == chats[account]
            return states["cache"]

    def evaluate(raw):
        request = json.loads(raw)
        op, payload = request["operation"], request["input"]
        # The existing selected caller has separate independent scope checks.
        # This stand-in only acknowledges the existing pure ABI shape.
        if op == "history.project_poll_observation":
            assert payload["scope"]["user_id"] == owner.user_id
            result = {"poll": payload["item"]["poll"]}
        else:
            assert op in {"history.validate_refresh_header_shape", "history.validate_refresh_identities",
                          "history.validate_refresh_item_shape"}
            result = {"valid": True}
        return json.dumps({"version": 1, "request_id": request["request_id"],
                           "ok": True, "result": result}).encode()

    monkeypatch.setattr(connector_live_history, "store_read_evaluator", lambda _: evaluate)
    monkeypatch.setattr(rust_core_binding, "store_read_evaluator", lambda _: evaluate)
    monkeypatch.setattr(connector_live_history, "time", SimpleNamespace(time=lambda: states["time"]))
    service.connector_registry = Registry()
    api = Messenger(store, service, owner)
    try:
        # Fresh aggregate survives passive import and ordinary retained read.
        fresh = api.history(a, chats[a], limit=1, refresh=True)
        assert fresh["messages"][0]["poll"] == POLL
        retained = api.history(a, chats[a], limit=1)
        assert retained["messages"][0]["poll"] == POLL
        assert api.history(b, chats[b], limit=1)["messages"][0].get("poll") is None
        # A foreign account page must not create/replace either observation.
        states["account"] = b
        with pytest.raises(ValueError):
            api.history(a, chats[a], limit=1, refresh=True)
        assert api.history(a, chats[a], limit=1)["messages"][0]["poll"] == POLL

        # The poll write is part of the actual same passive message transaction.
        with store._connection:
            store._connection.execute("CREATE TRIGGER reject_poll BEFORE INSERT ON poll_observations_v1 "
                "WHEN NEW.account_ref='telegram:fixture-b' BEGIN SELECT RAISE(ABORT,'fixture poll failure'); END")
        states.update(account=b, poll=NEWER, time=320.0)
        import sqlite3
        with pytest.raises(sqlite3.IntegrityError, match="fixture poll failure"):
            api.history(b, chats[b], limit=1, refresh=True)
        assert store.message(f"{b}|{peer}:77",source="telegram",user_id=owner.user_id) is None
        with store._connection:
            store._connection.execute("DROP TRIGGER reject_poll")
        assert api.history(b, chats[b], limit=1, refresh=True)["messages"][0]["poll"] == NEWER
        assert api.history(b, chats[b], limit=1)["messages"][0]["poll"] == NEWER
        assert api.history(a, chats[a], limit=1)["messages"][0]["poll"] == POLL

        states.update(account=a, poll=NEWER, time=400.0)
        api.history(a, chats[a], limit=1, refresh=True)
        assert api.history(a, chats[a], limit=1)["messages"][0]["poll"] == NEWER
        states.update(poll=POLL, time=350.0)
        # An older provider response must not overwrite the retained observation.
        assert api.history(a, chats[a], limit=1, refresh=True)["messages"][0]["poll"] == NEWER
        assert api.history(a, chats[a], limit=1)["messages"][0]["poll"] == NEWER
        retained = api.history(a, chats[a], limit=1)
        cache = copy.deepcopy(retained)
        cache["messages"][0]["poll"] = copy.deepcopy(POLL)
        states["cache"] = cache
        assert api.history(a, chats[a], limit=1)["messages"][0]["poll"] == NEWER
        wrong_cache = copy.deepcopy(cache)
        wrong_cache["messages"][0]["source"]["peer_id"] = "999"
        states["cache"] = wrong_cache
        assert "poll" not in api.history(a, chats[a], limit=1)["messages"][0]
        states["cache"] = cache
        # Deleted rows no longer disclose retained aggregate even from cache.
        store._connection.execute("UPDATE messages SET deleted_at=500 WHERE user_id=? AND source='telegram' AND message_id=?",
                                  (owner.user_id, f"{a}|{peer}:77"))
        store._connection.commit()
        assert "poll" not in api.history(a, chats[a], limit=1)["messages"][0]
        states["cache"] = None
        assert "poll" not in api.history(a, chats[a], limit=1)["messages"][0]
    finally:
        store.close()
