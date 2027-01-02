"""Public MCP history.refresh against a verified synthetic Telegram owner.

The fixture uses only loopback, disposable SQLite and canned GetHistory replies.
No real provider, credentials, sends, or read acknowledgments are involved.
"""
import os
from pathlib import Path
import subprocess
import tempfile
from unittest.mock import patch

from universal_userio.contracts import InboxMessage
from universal_userio.connector_contract import ConnectorRegistry, HttpConnector
from universal_userio.mcp_surface import UserIOMcpSurface
from universal_userio.service import UserIOService
from universal_userio.store import SQLiteUserIOStore

with tempfile.TemporaryDirectory() as directory:
    root = Path(directory)
    db, token, calls = root / "store.sqlite", root / "token", root / "invocations"
    updated = root / "updated"
    token.write_text("synthetic-history-token")
    store = SQLiteUserIOStore(db)
    service = UserIOService(store, None, None)
    owner = store.owner().user_id
    account = "telegram:123"
    store.register_account(account_id=account, provider="telegram", display_name="Test owner",
                           can_read=True, can_reply=False, credential_ref="unused")
    chat, _ = service.receive(InboxMessage("telegram", "99:1", "99", "stale", 1, peer_id="99"),
                              route_id="telegram", account_ref=account)
    unrelated = "telegram:456"
    store.register_account(account_id=unrelated, provider="telegram", display_name="Another",
                           can_read=True, can_reply=False, credential_ref="unused")
    foreign_chat, _ = service.receive(InboxMessage("telegram", "88:1", "88", "foreign", 1, peer_id="88"),
                                      route_id="telegram", account_ref=unrelated)
    env = dict(os.environ, USERIO_CONNECTOR_DB=str(db), USERIO_CONNECTOR_USER=owner,
               USERIO_CONNECTOR_ACCOUNT=account, USERIO_CONNECTOR_TOKEN_FILE=str(token),
               USERIO_CONNECTOR_ADDR="127.0.0.1:0", USERIO_TEST_INVOCATIONS=str(calls),
               USERIO_TEST_HISTORY_PAGE="1", USERIO_TEST_HISTORY_COLD="1", USERIO_TEST_HISTORY_SEND_AS="1",
               USERIO_TEST_HISTORY_UPDATED=str(updated))
    process = subprocess.Popen([os.environ["TELEGRAM_VERIFIED_FIXTURE_BINARY"]],
                               stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, env=env)
    try:
        address = process.stdout.readline().strip()
        assert address, process.stderr.read()
        connector = HttpConnector("http://" + address, token=token.read_text())
        service.connector_registry = ConnectorRegistry({(owner, account): [connector]})
        surface = UserIOMcpSurface(store, service)
        # Actual public consumer path: channels.read (not the new history operation).
        legacy = surface.dispatch("userio.channels.read", {"channel":"telegram","chat_id":chat,
                                                           "history_limit":1,"include_images":False})
        assert legacy.get("ok"), legacy
        assert legacy["chat"]["messages"][-1]["body"] == "latest native message"
        print("PASS: actual public channels.read with restored cold peer")
        args = {"account_ref":account, "conversation_id":chat, "limit":1, "refresh":True}

        def refresh_at(observed_at):
            # The service stamps the selected connector response when seen.
            with patch("universal_userio.connector_live_history.time", return_value=observed_at):
                result = surface.dispatch("userio.messenger.history", args)
            assert result.get("ok"), result
            return result

        def snapshot(message):
            return message["poll"], message["poll_observed_at"]

        first = refresh_at(1700000010)
        assert first.get("ok"), first
        assert first["fresh"] is True and first["mode"] == "provider"
        assert first["provider_read_acknowledged"] is False
        assert [x["source"]["provider_message_id"] for x in first["messages"]] == ["8"]
        assert first["messages"][0]["text"] == "latest native message"
        assert first["messages"][0]["source"]["account_ref"] == account
        assert first["messages"][0]["source"]["conversation_id"] == chat
        assert first["messages"][0]["author"]["id"] == "99"
        initial = ({"question":"Choose a season?", "options":[
            {"text":"Spring","votes":0}, {"text":"Autumn","votes":None}], "total_voters":None},
            1700000010)
        assert snapshot(first["messages"][0]) == initial
        assert "314159" not in repr(first), "synthetic voter identity reached history"
        assert first["next_cursor"]
        second = surface.dispatch("userio.messenger.history", {**args,"cursor":first["next_cursor"]})
        assert second.get("ok"), second
        assert [x["source"]["provider_message_id"] for x in second["messages"]] == ["7"]
        assert second["messages"][0]["source"]["direction"] == "outgoing"
        assert second["messages"][0]["author"]["id"] == "-1000000000042"
        assert second["next_cursor"]
        terminal = surface.dispatch("userio.messenger.history", {**args,"cursor":second["next_cursor"]})
        assert terminal.get("ok") and terminal["messages"] == [] and terminal["next_cursor"] == "", terminal
        before = calls.read_text()
        assert "synthetic-unrelated-dialog-never-exposed" not in repr((legacy,first,second,terminal))
        assert not store.message(account+"|177:900",source="telegram",user_id=owner)
        assert "synthetic-unrelated-dialog-never-exposed" not in before
        cross=connector.execute({"version":1,"request_id":"cross-account-read","operation":"channels.read",
                                 "account_ref":unrelated,"input":{"chat_id":foreign_chat}})
        assert not cross.get("ok") and cross["error"]["code"]=="forbidden"
        assert not surface.dispatch("userio.messenger.history", {**args,"conversation_id":foreign_chat}).get("ok")
        for refresh in (True, False):
            assert not surface.dispatch("userio.messenger.history", {
                **args, "account_ref":unrelated, "refresh":refresh}).get("ok")
        assert not surface.dispatch("userio.messenger.history", {**args,"cursor":"forged"}).get("ok")
        assert calls.read_text() == before, "invalid scope/cursor reached native provider"
        cached = surface.dispatch("userio.messenger.history", {**args,"refresh":False,"limit":10})
        assert cached.get("ok") and cached["fresh"] is False
        assert {"7","8"}.issubset({x["source"]["provider_message_id"] for x in cached["messages"]})
        cached_out=next(x for x in cached["messages"] if x["source"]["provider_message_id"]=="7")
        assert cached_out["author"]["id"]=="-1000000000042", cached_out
        assert "poll" not in cached_out
        cached_poll = next(x for x in cached["messages"] if x["source"]["provider_message_id"]=="8")
        assert snapshot(cached_poll) == initial
        assert calls.read_text() == before, "cached read reached native provider"

        updated.touch()
        newer = ({"question":"Choose a season?", "options":[
            {"text":"Spring","votes":4}, {"text":"Autumn","votes":5}], "total_voters":9},
            1700000020)
        assert snapshot(refresh_at(1700000020)["messages"][0]) == newer
        updated.unlink()
        assert snapshot(refresh_at(1700000015)["messages"][0]) == newer

        # A new store and no connector distinguish retention from a response cache.
        before = calls.read_text()
        reopened = SQLiteUserIOStore(db)
        try:
            retained = UserIOMcpSurface(reopened, UserIOService(reopened, None, None))
            stored = retained.dispatch("userio.messenger.history", {**args,"refresh":False})
            assert stored.get("ok") and stored["mode"] == "stored", stored
            assert snapshot(stored["messages"][0]) == newer
            assert reopened._connection.execute("SELECT COUNT(*) FROM poll_observations_v1").fetchone()[0] == 1
        finally:
            reopened.close()
        assert calls.read_text() == before
        print("PASS: fresh, cached, reopened and cross-account poll history; no provider read ACK")
    except BaseException:
        process.terminate()
        process.wait(timeout=5)
        print("Synthetic native constructor trace:", calls.read_text() if calls.exists() else "(none)")
        print("Synthetic fixture stderr:", process.stderr.read())
        raise
    finally:
        if process.poll() is None:
            process.terminate()
            process.wait(timeout=5)
