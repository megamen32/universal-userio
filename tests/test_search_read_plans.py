from universal_userio.contracts import InboxMessage
from universal_userio.search import _conversation_context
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
