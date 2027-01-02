"""Actual legacy VK history-loop and selected-order AST, fictional ordinals."""
import ast
import json
from pathlib import Path
from types import SimpleNamespace

ROOT = Path(__file__).resolve().parents[1]
FIXTURE = ROOT / "rust/userio-core/tests/fixtures/vk_registered_catchup.json"


def snippets(mode):
    tree=ast.parse((ROOT / "src/universal_userio/account_connections.py").read_text())
    worker=next(n for n in tree.body if isinstance(n,ast.ClassDef) and n.name=="UserAccountPoller")
    method=next(n for n in worker.body if isinstance(n,ast.FunctionDef) and n.name==f"poll_vk_{mode}")
    loop=next(n for n in ast.walk(method) if isinstance(n,ast.While))
    ordering=next(n for n in ast.walk(method) if isinstance(n,ast.For) and isinstance(n.iter,ast.Call)
                  and isinstance(n.iter.func,ast.Name) and n.iter.func.id=="sorted")
    guard=ordering.body[0]
    assert isinstance(guard,ast.If)
    call=next(n for n in ast.walk(ordering) if isinstance(n,ast.Call)
              and isinstance(n.func,ast.Name) and n.func.id==f"vk_{mode}_message")
    reconc=next(k.value for k in call.keywords if k.arg=="reconciled")
    if mode=="personal":
        update=next(n for n in ast.walk(method) if isinstance(n,ast.Call) and
                    isinstance(n.func,ast.Attribute) and n.func.attr=="set_user_preference" and
                    isinstance(n.args[0],ast.Name) and n.args[0].id=="key")
        candidate=update.args[1]
        condition=None
    else:
        highest=next(n for n in ast.walk(method) if isinstance(n,ast.Assign) and
                     isinstance(n.targets[0],ast.Name) and n.targets[0].id=="highest")
        candidate=highest.value
        condition=next(n.test for n in ast.walk(method) if isinstance(n,ast.If) and
                        isinstance(n.test,ast.Compare) and isinstance(n.test.left,ast.Name) and n.test.left.id=="highest")
    def expr(n):return compile(ast.Expression(n),"<legacy>","eval")
    return compile(ast.Module(body=[loop],type_ignores=[]),"<legacy>","exec"),expr(ordering.iter),expr(guard.test),ordering.target.id,expr(candidate),expr(condition) if condition else None,expr(reconc)


def reference():
    cases=[]
    for mode,size,limit in (("personal",40,5),("community",35,4)):
        code,order,guard,row_name,candidate,condition,reconc=snippets(mode)
        def full(start):return list(range(start+size-1,start-1,-1))
        vectors=[
            (0,full(1),[]),
            (10,[12,11,12,False,1.5,None],[]),
            (10,full(100),[[10,9]]),
            (10,full(1000),[full(900-i*100) for i in range(limit-1)]),
            (10,full(1000),[full(900-i*100) for i in range(limit-2)]+[full(100)[:size-1]+[10]]),
            (10,full(100),[[]]),
            (10,[8,7],[]),
            (10,[],[]),
            (10,[False,True,None,0.0]* (size//4)+[None]*(size%4),[]),
            (-1,full(1),[[0]]),
            (10,[11,"unsupported"],[]),
        ]
        for previous,initial,pages in vectors:
            position=0
            def observations(values):
                nonlocal position
                result=[{"id":value,"position":position+i} for i,value in enumerate(values)]
                position+=len(values)
                return result
            requests=[]
            pending=iter(pages)
            def history(_peer,*,count,offset):
                requests.append([offset,count])
                return observations(next(pending))
            ns={"previous":previous,"peer_id":123,"reader":SimpleNamespace(history=history),
                "messages" if mode=="personal" else "items":observations(initial),
                "page_number" if mode=="personal" else "pages":1}
            error=False; positions=None; proposed=None; reconciliation=None
            try:
                exec(code,ns)
                positions=[]
                for row in eval(order,ns):
                    ns[row_name]=row
                    if not eval(guard,ns):
                        positions.append(row["position"])
                highest=int(eval(candidate,ns))
                ns["highest"]=highest
                proposed=highest if condition is None or eval(condition,ns) else None
                reconciliation=eval(reconc,ns)
            except (RuntimeError,TypeError):
                error=True
            cases.append({"mode":mode,"previous":previous,"initial":initial,"pages":pages,"requests":requests,
                          "error":error,"selected_positions":positions,"candidate_cursor":proposed,"reconciliation":reconciliation})
    return cases


def test_exact_legacy_vk_registered_catchup_reference():
    assert reference()==json.loads(FIXTURE.read_text())
