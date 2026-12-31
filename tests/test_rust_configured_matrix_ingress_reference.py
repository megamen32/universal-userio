"""Actual legacy Matrix receive wrapper on fictional projected rows, no effects."""
import ast
from pathlib import Path
from types import SimpleNamespace

ROOT=Path(__file__).resolve().parents[1]

def legacy(rows, cursor, fallback):
    tree=ast.parse((ROOT/"src/universal_userio/account_connections.py").read_text())
    worker=next(x for x in tree.body if isinstance(x,ast.ClassDef) and x.name=="UserAccountPoller")
    method=next(x for x in worker.body if isinstance(x,ast.FunctionDef) and x.name=="poll_matrix")
    loop=next(x for x in method.body if isinstance(x,ast.For) and isinstance(x.iter,ast.Name) and x.iter.id=="messages")
    observed=[]
    def receive(message, **scope): observed.append((message,scope))
    def inbox(*args, **kwargs): return (args,kwargs)
    def clock(): return fallback.pop(0)
    exec(compile(ast.Module(body=[loop],type_ignores=[]),"<legacy>","exec"),
         dict(self=SimpleNamespace(service=SimpleNamespace(receive=receive)),messages=[SimpleNamespace(**r) for r in rows],
              source="matrix:fixture",uid="fixture-owner",cursor=cursor,InboxMessage=inbox,time=SimpleNamespace(time=clock)))
    return observed

def test_matrix_ingress_exact_direct_message_and_bound_source():
    rows=[dict(room_id="!room:fixture.invalid", event_id="$one",sender="@own:fixture.invalid",body="  fictional  ",received_at=0.,direction="outgoing"),
          dict(room_id="!room:fixture.invalid",event_id="$two",sender="@other:fixture.invalid",body="fictional",received_at=-1.,direction="incoming")]
    got=legacy(rows,None,[12.])
    assert got[0]==((("matrix:fixture","!room:fixture.invalid:$one","@own:fixture.invalid","  fictional  ",12.),
                     dict(peer_id="!room:fixture.invalid",conversation_kind="unknown",direction="outgoing",reconciliation=True)),
                    dict(route_id="matrix-read-only",user_id="fixture-owner",account_ref="matrix:fixture"))
    assert got[1][0][0][-1]==-1.
    assert legacy(rows,"",[12.])[0][0][1]["reconciliation"] is False
    core=(ROOT/"rust/userio-core/src/matrix_connected_ingress.rs").read_text()
    runtime=(ROOT/"rust/userio-read-store/src/configured_matrix_poll_ingress.rs").read_text()
    assert "project_connected(" in core and "project_connected_inbox" in runtime
    assert "self.captured.recheck()" in "".join(runtime.split()) and "reader.row.account_id" in runtime
    assert "!reader.reconciliation" in runtime  # durable missing vs present-empty, not effective sync cursor
