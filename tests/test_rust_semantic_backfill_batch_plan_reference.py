"""Exact legacy semantic backfill candidate/counter decisions only.

All indexing effects are replaced by explicit fictional result observations.
"""
import ast
import json
import sqlite3
from contextlib import nullcontext
from pathlib import Path
from types import SimpleNamespace
from typing import Any, Sequence

ROOT=Path(__file__).resolve().parents[1]
LEGACY=ast.parse((ROOT/"src/universal_userio/semantic_index.py").read_text())
FIXTURE=json.loads((ROOT/"rust/userio-read-store/tests/fixtures/semantic_backfill_batch.json").read_text())


def legacy_fixture(f=FIXTURE,priority_result=None,tail_result=None):
    db=sqlite3.connect(":memory:")
    db.row_factory=sqlite3.Row
    db.executescript("""
      CREATE TABLE messages(user_id TEXT NOT NULL,conversation_id TEXT NOT NULL,
        message_id TEXT NOT NULL,body TEXT NOT NULL,deleted_at REAL);
      CREATE TABLE search_vector_state_v2(user_id TEXT NOT NULL,fingerprint TEXT NOT NULL,
        message_rowid INTEGER NOT NULL,state TEXT NOT NULL,
        PRIMARY KEY(user_id,fingerprint,message_rowid));
    """)
    body={"nonempty":"toy","spaces":"   ","tab":"\t"}
    db.executemany("INSERT INTO messages(rowid,user_id,conversation_id,message_id,body,deleted_at) VALUES(?,?,?,?,?,?)",[
        (m["rowid"],m["owner"],m["conversation"],str(m["rowid"]),body[m["body_kind"]],1 if m["deleted"] else None)
        for m in f["messages"]
    ])
    db.executemany("INSERT INTO search_vector_state_v2 VALUES(?,?,?,?)",[
        (s["owner"],s["fingerprint"],s["rowid"],s["state"]) for s in f["states"]
    ])
    calls=[]

    def index_rows(_store,_settings,rows,uid,deadline=None,advance=False):
        assert uid==f["owner"]
        calls.append((advance,[r["rowid"] for r in rows]))
        result=tail_result if advance else priority_result
        assert result is not None, "indexing is outside fixture unless a result is explicitly supplied"
        return dict(result)

    method=next(n for n in LEGACY.body if isinstance(n,ast.FunctionDef) and n.name=="backfill_step")
    limit=next(ast.literal_eval(n.value) for n in LEGACY.body if isinstance(n,ast.Assign)
               and any(isinstance(t,ast.Name) and t.id=="MAX_CHUNK_ROWS" for t in n.targets))
    scope={"Any":Any,"Sequence":Sequence,"SemanticSettings":object,"MAX_CHUNK_ROWS":limit,
           "ensure_namespace":lambda *_:f["fingerprint"],"scope_checkpoint":lambda *_:f["checkpoint"],"index_rows":index_rows}
    exec(compile(ast.Module(body=[method],type_ignores=[]),"exact legacy semantic backfill","exec"),scope)
    store=SimpleNamespace(_user=lambda _:f["owner"],_read_connection=lambda: nullcontext(db))
    return scope["backfill_step"],store,calls


def test_exact_legacy_priority_tail_budget_order_and_counters():
    backfill,store,calls=legacy_fixture(priority_result=FIXTURE["priority_result"],tail_result=FIXTURE["tail_result"])
    result=backfill(store,None,user_id=FIXTURE["owner"],limit=FIXTURE["limit"],priority_conversation_ids=FIXTURE["priority_ids"])
    assert calls==[(False,FIXTURE["expected_priority"]),(True,FIXTURE["expected_tail"])]
    assert result==FIXTURE["expected_result"]


def test_exact_legacy_exhausted_priority_omits_tail_and_resets_other_counters():
    backfill,store,calls=legacy_fixture(priority_result=FIXTURE["exhausted_priority_result"])
    result=backfill(store,None,user_id=FIXTURE["owner"],limit=2,priority_conversation_ids=FIXTURE["priority_ids"])
    assert calls==[(False,[1,5])]
    assert result==FIXTURE["exhausted_result"]


def test_actual_first_hundred_priority_items_and_limit_clamp():
    f={**FIXTURE,"messages":[
        {"owner":FIXTURE["owner"],"conversation":"q" if rowid==0 else "p","rowid":rowid,
         "body_kind":"nonempty","deleted":False}
        for rowid in reversed(range(405))
    ],"states":[],"checkpoint":0}
    ids=["p"]*100+["q"]
    for limit,count in [(0,1),(1000,400)]:
        result={"indexed":count,"chunks":count,"failed":0,"partial":0,"complete_through":count,"stopped":0}
        backfill,store,calls=legacy_fixture(f,priority_result=result)
        backfill(store,None,user_id=f["owner"],limit=limit,priority_conversation_ids=ids)
        assert calls==[(False,list(range(1,count+1)))]
