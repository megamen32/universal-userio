"""Text search over a long history: what a page of the answer may and may not cost."""
from __future__ import annotations

import pytest

from universal_userio import search
from universal_userio.contracts import InboxMessage
from universal_userio.search import search_coverage_payload, search_messages
from universal_userio.service import UserIOService
from universal_userio.store import SQLiteUserIOStore


@pytest.fixture
def history(tmp_path):
    store = SQLiteUserIOStore(tmp_path / "userio.sqlite3")
    service = UserIOService(store, object(), object())
    chat, _ = service.receive(InboxMessage("sms", "first", "anna", "привет", 1.0), route_id="sms")

    def add(bodies, start):
        uid = store._user(None)
        with store._connection as db:
            db.executemany(
                "INSERT INTO messages(user_id,source,message_id,conversation_id,sender,body,received_at)"
                " VALUES (?,'sms',?,?,'anna',?,?)",
                [(uid, f"m{start + i}", chat, body, float(start + i)) for i, body in enumerate(bodies)])

    return store, add


def test_a_fresh_typo_is_found_behind_many_older_candidates(history):
    store, add = history
    add((f"машинально {i}" for i in range(8_100)), 10)
    add(["ремонт машыны завтра"], 100_000)
    found = search_messages(store, "ремонт машины", match_type="fuzzy", limit=10)["results"]
    assert [row["message_id"] for row in found] == ["m100000"]


def test_short_words_are_compared_with_the_newest_messages(history):
    store, add = history
    add((f"слово {i}" for i in range(8_100)), 10)
    add(["старый домм"], 100_000)
    found = search_messages(store, "дома", match_type="fuzzy", limit=10)["results"]
    assert [row["message_id"] for row in found] == ["m100000"]


def test_a_full_page_of_exact_hits_does_not_look_for_typos(history, monkeypatch):
    store, add = history
    add(["ремонт"] * 3, 10)
    calls = []
    real = search._fuzzy_message_rows
    monkeypatch.setattr(search, "_fuzzy_message_rows",
                        lambda *args, **kwargs: calls.append(1) or real(*args, **kwargs))
    assert len(search_messages(store, "ремонт", limit=3)["results"]) == 3
    assert not calls
    assert len(search_messages(store, "ремонт", limit=4)["results"]) == 3
    assert calls


@pytest.mark.parametrize("attachments", [False, True])
def test_the_exact_pass_never_walks_all_messages(history, attachments):
    store, add = history
    add(["ремонт машины"], 10)
    uid = store._user(None)
    where, args = search._message_scope(store, user_id=uid, source=None, account_ref=None, conversation_ids=())
    plans = []

    class Explained:
        def execute(self, sql, values):
            plans.extend(str(row[3]) for row in store._connection.execute("EXPLAIN QUERY PLAN " + sql, values))
            return store._connection.execute(sql, values)

    rows = search._exact_message_rows(store, where, args, ["ремонт"], offset=0, limit=5,
                                      db=Explained(), include_attachments=attachments)
    assert [row["message_id"] for row in rows] == ["m10"]
    assert not [step for step in plans if step.startswith("SCAN m") or step.endswith("(user_id=?)")
                and step.startswith(("SEARCH m ", "SEARCH d ", "SEARCH t "))]


def test_an_answer_keeps_the_counts_for_a_short_time(history, monkeypatch):
    store, add = history
    uid = store._user(None)
    assert search_coverage_payload(store, user_id=uid)["text"]["messages"] == 1
    add(["ещё"], 10)
    kept = search_coverage_payload(store, user_id=uid)["text"]
    assert (kept["messages"], kept["age_seconds"]) == (1, 0)
    monkeypatch.setattr(search, "COVERAGE_SECONDS", 0.0)
    assert search_coverage_payload(store, user_id=uid)["text"]["messages"] == 2


def test_the_pass_for_typos_stops_in_time_and_keeps_the_connection_usable(history, monkeypatch):
    store, add = history
    add((f"ремонт машыны {i}" for i in range(3_000)), 10)
    monkeypatch.setattr(search, "FUZZY_SECONDS", 0.0)
    assert search_messages(store, "ремонт машины", match_type="fuzzy", limit=10)["results"] == []
    monkeypatch.undo()
    assert len(search_messages(store, "ремонт машины", match_type="fuzzy", limit=10)["results"]) == 10
