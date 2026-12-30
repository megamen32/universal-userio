"""One exact Rust SQL batch vs existing Python per-row scoped routing, fictional data."""
import json
from pathlib import Path
import re
import sqlite3
from threading import RLock

from universal_userio.source_projection import _routing_lexemes, routing_for
from universal_userio.store import SQLiteUserIOStore

ROOT = Path(__file__).resolve().parents[1]
FIXTURE = ROOT / "rust/userio-read-store/tests/fixtures/search_routing.sql"
SOURCE = ROOT / "rust/userio-read-store/src/search_routing.rs"


def batch_query():
    return re.search(r'const BATCH_QUERY: &str = "(.*?)";', SOURCE.read_text(), re.S)[1]


def test_native_routing_batch_reference_and_query_count():
    store = SQLiteUserIOStore.__new__(SQLiteUserIOStore)
    store._lock = RLock()
    store._connection = sqlite3.connect(":memory:")
    db = store._connection
    db.row_factory = sqlite3.Row
    try:
        db.executescript(FIXTURE.read_text())
        db.execute("""INSERT INTO message_attachments(user_id,source,message_id,idx,kind,content_type,filename,provider_ref)
            VALUES ('owner-a','telegram','message',100,'telegram_routing','','','{bad}')""")
        keys = [("vk","message"),("telegram","unknown-first"),("telegram","message"),
                ("telegram","foreign-only"),("telegram","duplicate"),("telegram","other-message"),
                ("telegram","nonexistent"),("telegram","numeric-zero"),("telegram","missing")]
        for owner in ("owner-a","owner-b"):
            queries = []
            db.set_trace_callback(queries.append)
            old = [_routing_lexemes(routing_for(store.attachments_for_message(
                source=source,message_id=message,user_id=owner))) for source,message in keys]
            assert len(queries) == len(keys)
            queries.clear()
            rows = db.execute(batch_query(),(owner,json.dumps(keys),8193,262144,8388608,4097)).fetchall()
            assert len(queries) == 1
            db.set_trace_callback(None)
            groups = [[] for _ in keys]
            for slot,kind,length,raw in rows:
                assert 0 <= slot < len(keys)
                assert kind in ("text","null")
                groups[slot].append({"kind":"telegram_routing","provider_ref":raw})
            actual = [_routing_lexemes(routing_for(group)) for group in groups]
            assert actual == old

        # Test the actual SQL bounds on this tiny fixture, not large/live data.
        query = batch_query()
        key = json.dumps([["telegram","message"]])
        rows = db.execute(query,("owner-a",key,2,262144,8388608,4097)).fetchall()
        assert len(rows) == 2  # bounded total candidate locators
        rows = db.execute(query,("owner-a",key,8193,262144,8388608,2)).fetchall()
        assert len(rows) == 2  # bounded exact per-key index locators
        rows = db.execute(query,("owner-a",key,8193,262144,1,4097)).fetchall()
        assert all(raw is None for _,_,_,raw in rows)  # byte budget never emits payload
    finally:
        db.set_trace_callback(None)
        db.close()
