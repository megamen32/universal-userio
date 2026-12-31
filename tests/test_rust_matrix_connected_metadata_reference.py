"""Actual legacy Matrix wrapper metadata loop, fictional projected rows only."""
import ast
import json
from pathlib import Path
from types import SimpleNamespace

ROOT = Path(__file__).resolve().parents[1]
FIXTURE = ROOT / "rust/userio-core/tests/fixtures/matrix_connected_metadata.json"


def legacy():
    tree = ast.parse((ROOT / "src/universal_userio/account_connections.py").read_text())
    worker = next(n for n in tree.body if isinstance(n, ast.ClassDef) and n.name == "UserAccountPoller")
    method = next(n for n in worker.body if isinstance(n, ast.FunctionDef) and n.name == "poll_matrix")
    loop = next(n for n in method.body if isinstance(n, ast.For)
                and isinstance(n.iter, ast.Name) and n.iter.id == "messages")
    return compile(ast.Module(body=[loop],type_ignores=[]), "<legacy>", "exec")


def reference():
    cases=[]
    vectors=[
        ("missing",0.0,"incoming",1000.25),
        ("present-empty",0.0,"incoming",1000.5),
        ("present",0.0,"outgoing",1001.0),
        ("missing",123.5,"outgoing",None),
        ("present-empty",123.5,"incoming",None),
        ("present",-1.25,"incoming",None),
        ("missing",-0.0,"incoming",1002.0),
    ]
    for presence,received,direction,fallback in vectors:
        projected={"room_id":"!fixture:example.invalid","event_id":"$fixture:event",
                   "sender":"@fixture:example.invalid","received_at":received,"direction":direction}
        observed=[]
        def inbox(source,message_id,sender,_fictional_body,received_at,**metadata):
            return {"source":source,"message_id":message_id,"sender":sender,"received_at":received_at,**metadata}
        def receive(metadata,*,route_id,user_id,account_ref):
            assert user_id=="fixture-owner"
            observed.append({**metadata,"route_id":route_id,"account_ref":account_ref})
        def wall_time():
            assert fallback is not None, "nonzero timestamp must not read fallback"
            return fallback
        source="matrix:fixture"
        cursor=None if presence=="missing" else "" if presence=="present-empty" else "fictional-present"
        namespace={"self":SimpleNamespace(service=SimpleNamespace(receive=receive)),
                   "messages":[SimpleNamespace(**projected,body="")],
                   "source":source,"uid":"fixture-owner","cursor":cursor,
                   "InboxMessage":inbox,"time":SimpleNamespace(time=wall_time)}
        exec(legacy(),namespace)
        assert len(observed)==1
        cases.append({"source":source,"message":projected,"cursor_presence":presence,
                      "fallback":fallback,"expected":observed[0]})
    return cases


def test_exact_legacy_matrix_connected_metadata():
    assert reference() == json.loads(FIXTURE.read_text())
