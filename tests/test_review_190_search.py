"""Review of PR 190: conversation search ordering, scope and time bounds."""
from __future__ import annotations

import time

from universal_userio import search
from universal_userio.contracts import InboxMessage
from universal_userio.search import search_conversations
from universal_userio.service import UserIOService
from universal_userio.store import SQLiteUserIOStore


def _store(tmp_path):
    store = SQLiteUserIOStore(tmp_path / "s.sqlite3")
    return store, UserIOService(store, object(), object())


def _ids(rows):
    return [row["id"] for row in rows]


def test_pages_and_one_big_page_agree_when_a_message_is_newer_than_its_contact(tmp_path):
    store, service = _store(tmp_path)
    a, _ = service.receive(InboxMessage("sms", "a1", "needle-a", "needle talk", 5000.0), route_id="sms")
    b, _ = service.receive(InboxMessage("sms", "b1", "needle-b", "needle talk", 1500.0), route_id="sms")
    with store._connection as db:
        db.execute("UPDATE conversations SET updated_at=100 WHERE id=?", (a,))
        db.execute("UPDATE conversations SET updated_at=2000 WHERE id=?", (b,))
    whole = _ids(search_conversations(store, "needle", limit=2))
    paged = [*_ids(search_conversations(store, "needle", limit=1, offset=0)),
             *_ids(search_conversations(store, "needle", limit=1, offset=1))]
    assert whole == [b, a]
    assert paged == whole
    store.close()


def test_the_scope_is_applied_before_the_candidate_limit(tmp_path):
    store, service = _store(tmp_path)
    mine, _ = service.receive(InboxMessage("sms", "m1", "anna", "archipelagp", 1.0), route_id="sms")
    uid = store.create_user('someone-else', 'pw-123456789')[0].user_id
    _flood(store, uid, 5001)
    found = search_conversations(store, "archipelago", source="sms", match_type="fuzzy")
    assert _ids(found) == [mine]
    store.close()


def _flood(store, uid, count):
    """5001 messages of another user that rank above the one real hit."""
    with store._connection as db:
        for i in range(count):
            cid = f"flood-{i}"
            db.execute("INSERT INTO conversations(id,user_id,source,sender,updated_at,conversation_key,route_id) VALUES (?,?,?,?,?,?,?)",
                       (cid, uid, "telegram", f"s{i}", float(i), cid, "telegram"))
            db.execute(
                "INSERT INTO messages(user_id,source,message_id,conversation_id,sender,body,received_at)"
                " VALUES (?,?,?,?,?,?,?)", (uid, "telegram", f"f{i}", cid, f"s{i}", "archipelago", float(i)))


def test_fuzzy_python_ranking_stops_at_the_deadline(tmp_path, monkeypatch):
    store, service = _store(tmp_path)
    chat, _ = service.receive(InboxMessage("sms", "first", "anna", "привет", 1.0), route_id="sms")
    uid = store._user(None)
    with store._connection as db:
        for i in range(300):
            db.execute(
                "INSERT INTO messages(user_id,source,message_id,conversation_id,sender,body,received_at)"
                " VALUES (?,'sms',?,?,'anna',?,?)", (uid, f"m{i}", chat, f"слово {i}", float(10 + i)))
    calls = []

    def slow(*args, **kwargs):
        calls.append(1)
        time.sleep(0.01)
        return None

    monkeypatch.setattr(search, "_fuzzy_score", slow)
    monkeypatch.setattr(search, "FUZZY_SECONDS", 0.2)
    started = time.monotonic()
    search_conversations(store, "zzzz", match_type="fuzzy")
    assert time.monotonic() - started < 1.0
    assert 0 < len(calls) < 100
    store.close()


def test_read_bench_measures_the_old_case_on_the_old_chat(tmp_path, monkeypatch, capsys):
    import json
    from pathlib import Path
    from types import SimpleNamespace

    monkeypatch.syspath_prepend(str(Path(__file__).resolve().parents[1] / "scripts"))
    import run_read_bench

    store, service = _store(tmp_path)
    old, _ = service.receive(InboxMessage("sms", "o1", "old", "first", 1.0), route_id="sms")
    new, _ = service.receive(InboxMessage("sms", "n1", "new", "second", 9.0), route_id="sms")
    largest, _ = service.receive(InboxMessage("sms", "l1", "largest", "third", 4.0), route_id="sms")
    service.receive(InboxMessage("sms", "l2", "largest", "fourth", 5.0), route_id="sms")
    with store._connection as db:
        db.execute("UPDATE conversations SET updated_at=1 WHERE id=?", (old,))
        db.execute("UPDATE conversations SET updated_at=9 WHERE id=?", (new,))
        db.execute("UPDATE conversations SET updated_at=5 WHERE id=?", (largest,))

    names = {"userio.conversation.get", "userio.diagnostic.get", "userio.channels.export"}
    calls = {name: [] for name in names}

    def call_http(_base, name, arguments, **_kw):
        calls[name].append(arguments["conversation_id"])
        return {"ok": True, "elapsed": 0.0, "bytes": 0}

    def noop():
        pass

    monkeypatch.setattr(run_read_bench, "parse_args", lambda: SimpleNamespace(db=tmp_path / "s.sqlite3"))
    monkeypatch.setattr(run_read_bench, "build_service", lambda _: service)
    monkeypatch.setattr(run_read_bench, "handler", lambda *_a, **_kw: None)
    monkeypatch.setattr(run_read_bench, "ThreadingHTTPServer", lambda *_: SimpleNamespace(
        server_port=0, serve_forever=noop, shutdown=noop, server_close=noop,
    ))
    from read_bench_fixture import MARKER
    with store._connection as db:
        db.execute("INSERT OR REPLACE INTO settings(key,value) VALUES (?,?)", (MARKER, "1"))
    monkeypatch.setattr(run_read_bench, "discover_tools", lambda _, **_kw: [
        {"name": name, "annotations": {"readOnlyHint": True}} for name in names
    ])
    monkeypatch.setattr(run_read_bench, "call_http", call_http)
    monkeypatch.setattr(run_read_bench, "search_split", lambda _: {})
    run_read_bench.main()
    for tool in json.loads(capsys.readouterr().out)["tools"]:
        assert [row["case"] for row in tool["runs"]] == [case for case in ("new", "old", "largest", "deep") for _ in range(3)]
        assert set(tool["case_medians"]) == {"new", "old", "largest", "deep"}
    assert calls == {name: [new]*3 + [old]*3 + [largest]*6 for name in names}
