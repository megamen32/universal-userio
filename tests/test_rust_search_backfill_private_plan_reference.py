"""Actual legacy candidate SELECT trace; fictional in-memory setup only.

Intercept mutation and commit calls. No FTS, index backfill, marker update,
actual store, or external provider is used.
"""
import ast
import json
import re
import sqlite3
import threading
import unicodedata
from pathlib import Path
from typing import Any
from types import SimpleNamespace

ROOT = Path(__file__).resolve().parents[1]
FIXTURE = ROOT / "rust/userio-read-store/tests/fixtures/search_backfill_private_plan.json"


def legacy():
    tree = ast.parse((ROOT / "src/universal_userio/search.py").read_text())
    functions = [n for n in tree.body if isinstance(n, ast.FunctionDef)
                 and n.name in {"normalize", "backfill_search"}]
    namespace = {"Any": Any, "SEARCH_BACKFILL_BATCH": 1000, "re": re, "unicodedata": unicodedata}
    exec(compile(ast.Module(body=functions, type_ignores=[]), "<legacy>", "exec"), namespace)
    return namespace


class CandidateCapture:
    def __init__(self, marker):
        self.db = sqlite3.connect(":memory:")
        self.db.create_function("userio_search_text", 1, legacy()["normalize"])
        self.db.executescript("""
        CREATE TABLE conversations(user_id TEXT,id TEXT,source TEXT,sender TEXT,identity_id TEXT,account_ref TEXT,peer_id TEXT, PRIMARY KEY(user_id,id));
        CREATE TABLE contact_names(user_id TEXT,source TEXT,sender TEXT,name TEXT,PRIMARY KEY(user_id,source,sender));
        CREATE TABLE search_profiles(user_id TEXT,conversation_id TEXT,username TEXT,first_name TEXT,last_name TEXT,phone TEXT,PRIMARY KEY(user_id,conversation_id));
        CREATE TABLE messages(user_id TEXT,conversation_id TEXT,sender TEXT,body TEXT,deleted_at REAL);
        CREATE TABLE search_documents(user_id TEXT,conversation_id TEXT,kind TEXT,message_rowid INTEGER UNIQUE,text TEXT);
        CREATE UNIQUE INDEX contact_doc ON search_documents(user_id,conversation_id) WHERE kind='contact';
        CREATE TABLE search_index_state(key TEXT PRIMARY KEY,value TEXT);
        INSERT INTO conversations VALUES ('a','c2','max','@Alias','Ё','acct','peer'), ('a','c1','sms','Other',NULL,'',''), ('a','c0','sms','Already',NULL,'','');
        INSERT INTO contact_names VALUES ('a','max','@Alias','Wrong key'), ('a','max','chat:acct:peer','Nick'), ('a','sms','Other','Local name'), ('foreign','max','chat:acct:peer','Foreign name');
        INSERT INTO search_profiles VALUES ('a','c2','Ｓ','First','Last',''), ('foreign','c2','Foreign profile','','','');
        INSERT INTO messages(rowid,user_id,conversation_id,sender,body,deleted_at) VALUES (8,'a','c2','Second','Body',NULL), (3,'a','c1','First','Straße',NULL), (7,'a','c0','No','Deleted',123), (9,'a','c2','Indexed','Already',NULL);
        INSERT INTO search_documents VALUES ('a','c0','contact',NULL,'already'), ('a','c2','message',9,'already');
        """)
        if marker is not None:
            self.db.execute("INSERT INTO search_index_state VALUES ('text_backfill_complete',?)", (marker,))
        self.rows = []
        self.changes = 0
        self.limits = []

    def execute(self, sql, args=()):
        stripped = sql.strip()
        if stripped.startswith("INSERT INTO search_documents"):
            select = re.search(r"SELECT\s", stripped)
            assert select
            self.limits.append(args[0])
            raw = self.db.execute(stripped[select.start():], args).fetchall()
            self.changes = len(raw)
            for row in raw:
                assert row[0] == "a"
                self.rows.append([row[1], row[2], None, row[3]] if len(row) == 4 else list(row[1:]))
            return None
        if stripped == "SELECT changes()":
            return SimpleNamespace(fetchone=lambda: (self.changes,))
        if stripped.startswith("UPDATE search_index_state"):
            # Never advance the marker in this read-only reference trace.
            return None
        assert stripped.startswith("SELECT value FROM search_index_state")
        return self.db.execute(sql, args)

    def commit(self):
        pass


def reference():
    cases = []
    for marker, limit in [(None, 0), ("0", 1), ("0", 2), ("0", 3), ("0", 4), ("0", 10001), ("1", 10)]:
        capture = CandidateCapture(marker)
        result = legacy()["backfill_search"](SimpleNamespace(_lock=threading.Lock(), _connection=capture), limit=limit)
        assert result["inserted"] == len(capture.rows)
        assert capture.limits == ([] if marker == "1" else [max(1, min(limit, 10000))] + ([max(1, min(limit, 10000)) - 2] if limit > 2 else []))
        expected = "marker" if marker == "1" else capture.rows
        assert capture.db.execute("SELECT COUNT(*) FROM search_documents").fetchone()[0] == 2
        capture.db.close()
        cases.append({"marker": marker, "limit": limit, "expected": expected})
    return cases


def test_exact_legacy_candidate_reference():
    assert reference() == json.loads(FIXTURE.read_text())
