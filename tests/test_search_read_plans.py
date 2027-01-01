import sqlite3

import pytest

from universal_userio.contracts import InboxMessage
from universal_userio.search import _conversation_context, _found_cte_prefix
from universal_userio.service import UserIOService
from universal_userio.store import SQLiteUserIOStore


class _Generator:
    pass


class _Outbox:
    pass


def test_conversation_context_batches_latest_and_unread(tmp_path):
    store = SQLiteUserIOStore(tmp_path / "context.sqlite3")
    service = UserIOService(store, _Generator(), _Outbox())
    one, _ = service.receive(InboxMessage("sms", "one-old", "one", "one", 1.0), route_id="sms")
    service.receive(InboxMessage("sms", "one-new", "one", "one", 2.0), route_id="sms")
    two, _ = service.receive(InboxMessage("sms", "two-new", "two", "two", 3.0), route_id="sms")
    latest, unread = _conversation_context(store, store._user(None), [one, two])
    assert latest[one]["message_id"] == "one-new"
    assert latest[two]["message_id"] == "two-new"
    assert unread == {one: 2, two: 1}
    store.close()


def test_conversation_context_uses_unread_index(tmp_path):
    store = SQLiteUserIOStore(tmp_path / "index.sqlite3")
    plan = store._connection.execute(
        "EXPLAIN QUERY PLAN SELECT COUNT(*) FROM messages "
        "WHERE user_id=? AND conversation_id=? AND deleted_at IS NULL "
        "AND seen_at IS NULL",
        (store._user(None), "missing"),
    ).fetchone()[3]
    assert "messages_unread_conversation_idx" in plan
    store.close()


def test_conversation_context_uses_two_queries_not_one_per_chat(tmp_path):
    from contextlib import contextmanager

    store = SQLiteUserIOStore(tmp_path / "query-count.sqlite3")
    service = UserIOService(store, _Generator(), _Outbox())
    one, _ = service.receive(InboxMessage("sms", "one", "one", "one", 1.0), route_id="sms")
    two, _ = service.receive(InboxMessage("sms", "two", "two", "two", 2.0), route_id="sms")
    original = store._read_connection
    executed = []

    @contextmanager
    def traced_connection():
        with original() as connection:
            class Proxy:
                def execute(self, sql, parameters=()):
                    executed.append(str(sql))
                    return connection.execute(sql, parameters)

                def __getattr__(self, name):
                    return getattr(connection, name)

            yield Proxy()

    store._read_connection = traced_connection
    _conversation_context(store, store._user(None), [one, two])
    assert len(executed) == 2
    store.close()


@pytest.mark.parametrize(("version", "prefix"), [
    ((3, 31, 0), "WITH found AS ("),
    ((3, 34, 1), "WITH found AS ("),
    ((3, 35, 0), "WITH found AS MATERIALIZED ("),
])
def test_found_cte_prefix_respects_sqlite_version(version, prefix):
    assert _found_cte_prefix(version) == prefix


@pytest.mark.parametrize("legacy", [False, True])
@pytest.mark.parametrize("download", [False, True])
def test_conversation_exact_search_emits_one_match_per_enabled_fts_index(
    tmp_path, monkeypatch, download, legacy
):
    from universal_userio.search import search_conversations

    store = SQLiteUserIOStore(tmp_path / "exact-query-count.sqlite3")
    service = UserIOService(store, _Generator(), _Outbox())
    chat, _ = service.receive(InboxMessage("sms", "old", "peer", "common", 1.0), route_id="sms")
    service.receive(InboxMessage("sms", "new", "peer", "common", 1.0), route_id="sms")
    try:
        store.set_user_capability("download", download)
        if legacy:
            monkeypatch.setattr(sqlite3, "sqlite_version_info", (3, 31, 0))
        queries = []
        store._connection.set_trace_callback(queries.append)
        rows = search_conversations(store, "common", match_type="exact")
        assert [(row["id"], row["match_message_id"]) for row in rows] == [(chat, "new")]
        assert sum(sql.count(" search_fts MATCH ") for sql in queries) == 1
        assert sum(sql.count(" attachment_search_fts MATCH ") for sql in queries) == int(download)
        if legacy:
            assert not any(" AS MATERIALIZED " in sql for sql in queries)
    finally:
        store.close()
