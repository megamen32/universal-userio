"""Synthetic in-memory SQL effect fixture for the proposed Rust poll record.

No production migration, runtime, provider, or on-disk database is modified.
The input records mirror PollObservation::record after its pure validation;
the fixture exercises only parameter binding and persistence semantics.
"""
import json
from pathlib import Path

import pytest

from universal_userio.store import SQLiteUserIOStore


SQL = (Path(__file__).resolve().parents[1] / "rust/userio-read-store/tests/fixtures"
       / "poll_observations_v1.sql").read_text()
SCHEMA, statements = SQL.split("-- upsert\n")
UPSERT, READ = statements.split("-- read\n")
SCOPE = {
    "user_id": "synthetic-owner", "channel": "telegram",
    "message_id": "legacy:77", "conversation_id": "synthetic-room",
    "account_ref": "telegram:123", "peer_id": "67890",
    "provider_message_id": "77",
}
FIRST = {"question": " Какой сезон? ", "options": [
    {"text": " Весна ", "votes": 0}, {"text": "秋", "votes": 5}],
    "total_voters": 5}
UNKNOWN = {"question": FIRST["question"], "options": [
    {"text": " Весна ", "votes": None}, {"text": "秋", "votes": None}],
    "total_voters": None}


def seed(db, scope):
    db.execute("""INSERT INTO conversations
        (user_id,id,conversation_key,route_id,source,sender,updated_at,account_ref,peer_id)
        VALUES (:user_id,:conversation_id,:conversation_id,:account_ref,:channel,
                :peer_id,1700000077,:account_ref,:peer_id)""", scope)
    db.execute("""INSERT INTO messages
        (user_id,source,message_id,conversation_id,sender,body,received_at)
        VALUES (:user_id,:channel,:message_id,:conversation_id,:peer_id,
                'fixture',1700000077)""", scope)


def insert(db, scope, aggregate, observed_at=1700000090.125, message_at=1700000077):
    return db.execute(UPSERT, {**scope, "message_at": message_at,
                      "observed_at": observed_at,
                      "aggregate_json": json.dumps(aggregate, ensure_ascii=False)}).rowcount


def read(db, scope):
    row = db.execute(READ, scope).fetchone()
    if row is None:
        return None
    data = dict(row)
    result = {"scope": {key: data.pop(key) for key in SCOPE},
              "poll": json.loads(data.pop("aggregate_json")), **data}
    return result


@pytest.fixture
def database():
    store = SQLiteUserIOStore(":memory:")
    db = store._connection
    try:
        # Exercise the actual migrated legacy schema, not a copied lookalike.
        assert all(not row[2] for row in db.execute("PRAGMA database_list"))
        seed(db, SCOPE)
        db.commit()
        yield db
    finally:
        store.close()


def install(db):
    db.executescript(SCHEMA)


def test_additive_schema_leaves_existing_legacy_records_and_read_state_unchanged(database):
    db = database
    old_messages = [tuple(row) for row in db.execute("SELECT * FROM messages")]
    old_conversations = [tuple(row) for row in db.execute("SELECT * FROM conversations")]
    old_events = [tuple(row) for row in db.execute("SELECT * FROM workspace_events")]
    install(db)
    install(db)
    assert read(db, SCOPE) is None
    assert insert(db, SCOPE, FIRST) == 1
    assert read(db, SCOPE) == {
        "scope": SCOPE, "poll": FIRST,
        "message_at": 1700000077, "observed_at": 1700000090.125,
    }
    assert [tuple(row) for row in db.execute("SELECT * FROM messages")] == old_messages
    assert [tuple(row) for row in db.execute("SELECT * FROM conversations")] == old_conversations
    assert [tuple(row) for row in db.execute("SELECT * FROM workspace_events")] == old_events


def test_newest_observation_wins_without_merging_unknown_or_changing_order(database):
    db = database
    install(db)
    assert insert(db, SCOPE, FIRST) == 1
    assert insert(db, SCOPE, UNKNOWN, 1700000091.125) == 1
    # Delayed result, then conflicting result at equal observation time.
    assert insert(db, SCOPE, FIRST, 1700000089.125) == 0
    assert insert(db, SCOPE, FIRST, 1700000091.125) == 0
    result = read(db, SCOPE)
    assert result["poll"] == UNKNOWN
    assert result["message_at"] == 1700000077
    assert result["observed_at"] == 1700000091.125
    assert "voters" not in result["poll"] and "recent_voters" not in result["poll"]
    assert db.execute("SELECT count(*) FROM poll_observations_v1").fetchone()[0] == 1


def test_scope_and_current_message_time_are_checked_on_write_and_read(database):
    db = database
    install(db)
    assert insert(db, SCOPE, FIRST) == 1
    for key in SCOPE:
        foreign = {**SCOPE, key: "foreign-" + key}
        assert insert(db, foreign, UNKNOWN, 1700000091.125) == 0
        assert read(db, foreign) is None
    assert insert(db, SCOPE, UNKNOWN, 1700000091.125, 1700000076) == 0
    assert read(db, SCOPE)["poll"] == FIRST
    # A legitimate second principal may have the same local/provider ID.
    other = {**SCOPE, "user_id": "another-owner"}
    seed(db, other)
    assert insert(db, other, UNKNOWN) == 1
    assert read(db, other)["poll"] == UNKNOWN
    assert read(db, SCOPE)["poll"] == FIRST


def test_moved_or_deleted_message_does_not_expose_prior_poll(database):
    db = database
    install(db)
    assert insert(db, SCOPE, FIRST) == 1
    db.execute("UPDATE conversations SET account_ref = 'new-account' WHERE user_id = ?",
               (SCOPE["user_id"],))
    moved = {**SCOPE, "account_ref": "new-account"}
    assert read(db, SCOPE) is None
    assert read(db, moved) is None
    assert insert(db, moved, UNKNOWN, 1700000092) == 0
    db.execute("UPDATE conversations SET account_ref = ? WHERE user_id = ?",
               (SCOPE["account_ref"], SCOPE["user_id"]))
    assert read(db, SCOPE)["poll"] == FIRST
    db.execute("UPDATE messages SET deleted_at = 1700000092 WHERE user_id = ?",
               (SCOPE["user_id"],))
    assert read(db, SCOPE) is None
    assert insert(db, SCOPE, UNKNOWN, 1700000093) == 0


def test_later_page_failure_rolls_back_observation_with_passive_data(database):
    db = database
    install(db)
    with pytest.raises(RuntimeError, match="synthetic later item"):
        with db:
            assert insert(db, SCOPE, FIRST) == 1
            db.execute("UPDATE messages SET body = 'changed' WHERE user_id = ?",
                       (SCOPE["user_id"],))
            raise RuntimeError("synthetic later item")
    assert read(db, SCOPE) is None
    assert db.execute("SELECT body FROM messages").fetchone()[0] == "fixture"


def test_changed_message_timestamp_hides_stale_observation_until_fresh_read(database):
    db = database
    install(db)
    assert insert(db, SCOPE, FIRST) == 1
    db.execute("UPDATE messages SET received_at=1700000078 WHERE user_id = ?",
               (SCOPE["user_id"],))
    # A corrected legacy timestamp means the retained poll evidence is stale.
    assert read(db, SCOPE) is None
    assert insert(db, SCOPE, UNKNOWN, 1700000091, 1700000078) == 1
    result = read(db, SCOPE)
    assert result["message_at"] == 1700000078
    assert result["poll"] == UNKNOWN
    assert result["observed_at"] == 1700000091
