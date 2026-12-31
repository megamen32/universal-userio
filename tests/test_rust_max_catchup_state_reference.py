"""Actual legacy inner catch-up AST; fictional timestamp positions only."""
import ast
import json
from pathlib import Path
from types import SimpleNamespace

ROOT = Path(__file__).resolve().parents[1]
FIXTURE = ROOT / "rust/userio-max-adapter/tests/fixtures/max_catchup_state.json"


def snippets():
    tree = ast.parse((ROOT / "src/universal_userio/max_accounts.py").read_text())
    worker = next(n for n in tree.body if isinstance(n, ast.FunctionDef) and n.name == "poll_personal_max")
    reached = next(n for n in ast.walk(worker) if isinstance(n, ast.Assign)
                   and isinstance(n.targets[0],ast.Name) and n.targets[0].id=="reached"
                   and isinstance(n.value,ast.BoolOp))
    loop = next(n for n in ast.walk(worker) if isinstance(n,ast.For)
                and isinstance(n.iter,ast.Call) and isinstance(n.iter.func,ast.Name)
                and n.iter.func.id=="range")
    ordering = next(n.iter for n in ast.walk(worker) if isinstance(n,ast.For)
                    and isinstance(n.iter,ast.Call) and isinstance(n.iter.func,ast.Name)
                    and n.iter.func.id=="sorted")
    update = next(n for n in ast.walk(worker) if isinstance(n,ast.Call)
                  and isinstance(n.func,ast.Attribute) and n.func.attr=="set_user_preference")
    candidate=update.args[1] # legacy str(max(cursor, max(timestamp...)))
    return (compile(ast.Module(body=[reached,loop],type_ignores=[]),"<legacy>","exec"),
            compile(ast.Expression(ordering),"<legacy>","eval"),
            compile(ast.Expression(candidate),"<legacy>","eval"))


def reference():
    code,order,candidate=snippets()
    vectors=[
        (None,[30,10],[],[]),
        (100,[],[],[]),
        (100,[100,102],[],[]),
        (100,[300,200],[[100,150]],[1.0]),
        (100,[300,200],[[]],[1.0]),
        (100,[300,200],[],[25.1]),
        (100,[300,200],[[100]],[25.0]),
        (100,[1000],[[900],[800],[700],[600],[500],[400],[100]],[1,2,3,4,5,6,7]),
        (100,[1000],[[900],[800],[700],[600],[500],[100]],[1,2,3,4,5,6]),
        (100,[1000],[[900],[800],[700],[600],[500],[400],[]],[1,2,3,4,5,6,7]),
        (0,[50,50],[[50,0]],[1.0]),
        (0,[-1,-5],[],[]),
        (None,[],[],[]),
        (0,[10],[[5]],[1.0,26.0]),
    ]
    cases=[]
    for previous,initial,pages,elapsed in vectors:
        position=0
        def observations(times):
            nonlocal position
            result=[{"time":t,"position":position+i} for i,t in enumerate(times)]
            position+=len(times)
            return result
        requested=[]
        fixture_pages=iter(pages)
        elapsed_times=iter(elapsed)
        def history(_peer,*,backward,before):
            requested.append([before,backward])
            return observations(next(fixture_pages))
        namespace={"previous":None if previous is None else str(previous),
                   "cursor":previous or 0,"rows":observations(initial),"peer":"fixture-peer","started":0.0,
                   "time":SimpleNamespace(monotonic=lambda:next(elapsed_times)),
                   "client":SimpleNamespace(history=history)}
        exec(code,namespace)
        result=eval(order,namespace)
        reached=namespace["reached"]
        cursor=int(eval(candidate,namespace)) if result and reached else None
        cases.append({"previous":previous,"initial":initial,"pages":pages,"elapsed":elapsed,
                      "requests":requested,"ordered_positions":[r["position"] for r in result],
                      "candidate_cursor":cursor,"reached":reached})
    return cases


def test_exact_legacy_max_catchup_state_reference():
    assert reference()==json.loads(FIXTURE.read_text())
