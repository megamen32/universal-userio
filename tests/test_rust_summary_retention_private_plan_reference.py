"""Actual legacy stale-selection trace; no summary bodies, writes or models."""
import ast
import json
import sqlite3
from pathlib import Path
from types import SimpleNamespace

ROOT = Path(__file__).resolve().parents[1]
FIXTURE = ROOT / "rust/userio-read-store/tests/fixtures/summary_retention_private_plan.json"


def legacy():
    tree = ast.parse((ROOT / "src/universal_userio/store.py").read_text())
    func = next(n for n in tree.body if isinstance(n, ast.FunctionDef) and n.name == "_cache_channel")
    clazz = next(n for n in tree.body if isinstance(n, ast.ClassDef) and n.name == "SQLiteUserIOStore")
    methods = [n for n in clazz.body if isinstance(n, ast.FunctionDef)
               and n.name in {"_summary_cache_enabled_for", "_purge_conversation_summaries"}]
    namespace = {"time": SimpleNamespace(time=lambda: 1000000.0)}
    exec(compile(ast.fix_missing_locations(ast.Module(body=[func, ast.ClassDef(name="FixtureLegacy", bases=[], keywords=[], body=methods, decorator_list=[], **({"type_params": []} if "type_params" in ast.ClassDef._fields else {}))], type_ignores=[])), "<legacy>", "exec"), namespace)
    return namespace["FixtureLegacy"]


class Capture:
    def __init__(self):
        self.db = sqlite3.connect(":memory:")
        self.db.row_factory = sqlite3.Row
        self.db.executescript("""
        CREATE TABLE conversation_summaries(user_id TEXT,conversation_id TEXT,updated_at REAL,PRIMARY KEY(user_id,conversation_id));
        CREATE TABLE conversations(user_id TEXT,id TEXT,source TEXT,conversation_kind TEXT,PRIMARY KEY(user_id,id));
        INSERT INTO conversation_summaries VALUES
          ('a','boundary',913600),('a','stale',913599),('a','gone',999999),('a','group',999999),
          ('a','mail',999999),('a','matrix',999999),('a','bot',999999),('a','unknown',999999),
          ('a','blank',999999),('foreign','boundary',0);
        INSERT INTO conversations VALUES
          ('a','boundary',' Telegram ',' Direct '),('a','stale','telegram','direct'),
          ('a','group','telegram','group'),('a','mail',' EMAIL:fixture ','direct'),
          ('a','matrix','Matrix:fixture','direct'),('a','bot','CHATGPT:fixture','direct'),
          ('a','unknown','telegram',NULL),('a','blank','telegram',' '),
          ('foreign','gone','telegram','direct');
        """)
        self.ids = []
        self.order = []

    def execute(self, sql, args=()):
        stripped = sql.strip()
        if stripped.startswith("SELECT s.conversation_id"):
            assert args == ("a",)
            cursor = self.db.execute(sql, args)
            rows = cursor.fetchall()
            self.order = [row["conversation_id"] for row in rows]
            return SimpleNamespace(fetchall=lambda: rows)
        if stripped.startswith("SELECT conversation_id,summary"):
            # Trace only metadata; no summary field exists in fictional schema,
            # and the legacy truncation loop must receive no bodies.
            return SimpleNamespace(fetchall=lambda: [])
        if stripped.startswith("DELETE FROM conversation_summaries"):
            assert args[0] == "a"
            self.ids = list(args[1:])
            return SimpleNamespace(rowcount=len(self.ids))
        raise AssertionError("Unexpected effect")


def reference():
    settings = [
        {"summary_retention_days":1,"cache_channels":{"telegram":True},"cache_conversation_kinds":{"direct":True}},
        {"summary_retention_days":0,"cache_channels":{"telegram":True},"cache_conversation_kinds":{"direct":True}},
        {"summary_retention_days":1,"cache_channels":{"telegram":True,"gmail":True,"matrix":True,"chatgpt":True},"cache_conversation_kinds":{"direct":True,"group":True,"unknown":True,"":True}},
        {"summary_retention_days":0,"cache_channels":{},"cache_conversation_kinds":{"direct":True}},
        {"summary_retention_days":3650,"cache_channels":{"telegram":True,"gmail":True},"cache_conversation_kinds":{"direct":True,"unknown":True}},
    ]
    cases = []
    for context in settings:
        capture = Capture()
        store = legacy()()
        store._connection = capture
        store.context_settings = lambda **kwargs: context
        assert store._purge_conversation_summaries(user_id="a") == len(capture.ids)
        # Exact observation order for this fictional SELECT, not globally
        # guaranteed by the legacy query. Native consumes this observed order.
        expected = list(capture.ids)
        assert capture.db.execute("SELECT COUNT(*) FROM conversation_summaries").fetchone()[0] == 10
        capture.db.close()
        cases.append({"projection":{"context":context},"observed_order":capture.order,"expected":expected})
    return cases


def test_exact_legacy_stale_candidates():
    assert reference() == json.loads(FIXTURE.read_text())
