"""Exact legacy drain_queue decision parity on fictional metadata.

All worker/provider/write effects are captured, never performed.
"""
import ast
import json
import sqlite3
from contextlib import nullcontext
from pathlib import Path
from types import SimpleNamespace
from typing import Any

ROOT=Path(__file__).resolve().parents[1]
LEGACY=ast.parse((ROOT/"src/universal_userio/semantic_index.py").read_text())
FIXTURE=json.loads((ROOT/"rust/userio-read-store/tests/fixtures/semantic_queue_reconcile.json").read_text())


def legacy_drain_fixture(f=FIXTURE):
    db=sqlite3.connect(":memory:")
    db.row_factory=sqlite3.Row
    db.executescript("""
      CREATE TABLE messages(user_id TEXT NOT NULL,conversation_id TEXT NOT NULL,message_id TEXT NOT NULL,
          body TEXT NOT NULL,deleted_at REAL);
      CREATE TABLE search_vector_queue_v2(user_id TEXT NOT NULL,fingerprint TEXT NOT NULL,message_rowid INTEGER NOT NULL,
          operation TEXT NOT NULL,created_at REAL NOT NULL,revision INTEGER NOT NULL,
          PRIMARY KEY(user_id,fingerprint,message_rowid));
    """)
    body={"blank":"","whitespace":" ","nonempty":"toy"}
    db.executemany("INSERT INTO messages(rowid,user_id,conversation_id,message_id,body,deleted_at) VALUES(?,?,?,?,?,?)",[
        (m["rowid"],m["owner"],"fixture-chat",str(m["rowid"]),body[m["body_kind"]],1 if m["deleted"] else None)
        for m in f["messages"]
    ])
    db.executemany("INSERT INTO search_vector_queue_v2 VALUES(?,?,?,?,?,?)",[
        (q["owner"],q["fingerprint"],q["rowid"],q["operation"],q["created_at"],q["revision"]) for q in f["hints"]
    ])
    pending=[]
    upserts=[]
    resets=[]
    deletes=[]
    observed={r["rowid"]:r["revision"] for r in f["current"]}

    def read_all(_store,sql,params):
        rows=db.execute(sql,params).fetchall()
        pending.extend(row["rowid"] for row in rows)
        return rows

    def read_one(_store,sql,key):
        assert key[:2]==(f["owner"],f["fingerprint"])
        if sql.startswith("SELECT revision"):
            revision=observed[key[2]]
            return None if revision is None else {"revision":revision}
        assert sql.startswith("SELECT chunks")
        # No vector receipt/effect, only exact candidate decision observed.
        return None

    def index_rows(_store,_settings,rows,**kwargs):
        assert kwargs["uid"]==f["owner"]
        upserts.extend(row["rowid"] for row in rows)
        return {"indexed":0,"chunks":0,"failed":0,"partial":0,"stopped":0}

    def write(_store,sql,params):
        assert sql.startswith("UPDATE search_vector_queue_v2 SET created_at=0")
        assert params[:2]==(f["owner"],f["fingerprint"])
        resets.append(params[2])

    def execute(sql,params):
        assert sql.startswith("DELETE FROM search_vector_")
        assert params[:2]==(f["owner"],f["fingerprint"])
        if sql.startswith("DELETE FROM search_vector_queue_v2"):
            deletes.append(params[2])
        # Capture only: no mutation is performed.

    def forbidden(*args,**kwargs):
        raise AssertionError("provider or vector operation is outside this fixture")

    method=next(n for n in LEGACY.body if isinstance(n,ast.FunctionDef) and n.name=="drain_queue")
    # Replace the local store_reads import with explicit fictional functions.
    method.body=[n for n in method.body if not isinstance(n,ast.ImportFrom)]
    limit=next(ast.literal_eval(n.value) for n in LEGACY.body if isinstance(n,ast.Assign)
               and any(isinstance(t,ast.Name) and t.id=="MAX_CHUNK_ROWS" for t in n.targets))
    scope={"Any":Any,"SemanticSettings":object,"MAX_CHUNK_ROWS":limit,
           "ensure_namespace":lambda *_:f["fingerprint"],"read_all":read_all,"read_one":read_one,
           "index_rows":index_rows,"write":write,"commit":lambda _:None,
           "qdrant_request":forbidden,"point_id":forbidden,"confirm_vector_write":forbidden}
    exec(compile(ast.Module(body=[method],type_ignores=[]),"exact legacy queue decisions","exec"),scope)
    store=SimpleNamespace(_user=lambda _:f["owner"],_lock=nullcontext(),_connection=SimpleNamespace(execute=execute))
    return scope["drain_queue"],store,pending,upserts,resets,deletes


def test_exact_legacy_pending_order_truthiness_and_revision_dispositions():
    drain,store,pending,upserts,resets,deletes=legacy_drain_fixture()
    result=drain(store,None,user_id=FIXTURE["owner"],limit=FIXTURE["limit"])
    assert pending==FIXTURE["expected_pending"]
    assert upserts==FIXTURE["expected_upserts"]
    assert resets==FIXTURE["expected_reset"]
    assert deletes==FIXTURE["expected_nonupsert_candidates"]
    assert result["deferred"]==FIXTURE["expected_deferred"]
    assert len(upserts)-result["deferred"]==FIXTURE["expected_applied"]


def test_actual_legacy_limit_clamps_to_one():
    drain,store,pending,upserts,resets,deletes=legacy_drain_fixture()
    drain(store,None,user_id=FIXTURE["owner"],limit=0)
    assert pending==FIXTURE["expected_pending"][:1]


def test_actual_legacy_limit_clamps_to_four_hundred():
    f={**FIXTURE,"messages":[],"hints":[
        {"owner":FIXTURE["owner"],"fingerprint":FIXTURE["fingerprint"],"rowid":rowid,
         "operation":"delete","revision":1,"created_at":0}
        for rowid in reversed(range(405))
    ],"current":[{"rowid":rowid,"revision":None} for rowid in range(405)]}
    drain,store,pending,upserts,resets,deletes=legacy_drain_fixture(f)
    drain(store,None,user_id=f["owner"],limit=1000)
    assert pending==list(range(400))
    assert upserts==resets==deletes==[]
