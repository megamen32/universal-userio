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


def test_read_bench_measures_the_old_case_on_the_old_chat(tmp_path):
    import sys
    from pathlib import Path
    sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "scripts"))
    import run_read_bench

    store, service = _store(tmp_path)
    old, _ = service.receive(InboxMessage("sms", "o1", "old", "first", 1.0), route_id="sms")
    new, _ = service.receive(InboxMessage("sms", "n1", "new", "second", 9.0), route_id="sms")
    store.upsert_attachment(source="sms", message_id="o1", attachment={"idx": 0, "kind": "doc", "content_type": "text/plain", "filename": "old.txt", "attachment_id": "old-att"})
    store.upsert_attachment(source="sms", message_id="n1", attachment={"idx": 0, "kind": "doc", "content_type": "text/plain", "filename": "new.txt", "attachment_id": "new-att"})
    cases = run_read_bench.base_arguments(store, old, new)
    assert cases["old"]["fetch"]["id"] != cases["new"]["fetch"]["id"]
    assert cases["old"]["userio.channels.read"]["chat_id"] == old
    assert cases["new"]["userio.channels.read"]["chat_id"] == new
    assert cases["old"]["userio.messenger.attachments.get"]["message_id"] == "o1"
    assert cases["new"]["userio.messenger.attachments.get"]["message_id"] == "n1"
    for name, key in [("userio.conversation.get", "conversation_id"),
                      ("userio.diagnostic.get", "conversation_id"),
                      ("userio.channels.export", "conversation_id")]:
        assert cases["old"][name][key] == old
        assert cases["new"][name][key] == new
    store.close()
