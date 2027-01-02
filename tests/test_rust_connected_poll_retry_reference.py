"""Actual legacy due/pop/set snippets only; no provider, vault, jobs or clock."""
import ast
import copy
import json
from pathlib import Path
from types import SimpleNamespace

ROOT = Path(__file__).resolve().parents[1]
FIXTURE = ROOT / "rust/userio-native-server/tests/fixtures/connected_poll_retry.json"


def snippets():
    tree = ast.parse((ROOT / "src/universal_userio/account_connections.py").read_text())
    worker = next(n for n in tree.body if isinstance(n, ast.ClassDef) and n.name == "UserAccountPoller")
    method = next(n for n in worker.body if isinstance(n, ast.FunctionDef) and n.name == "poll_registered")
    key, guard, attempt = method.body[:3]
    assert isinstance(guard, ast.If) and isinstance(attempt, ast.Try)
    success_branch = next(n for n in attempt.body if isinstance(n, ast.If)
                          and any(isinstance(c, ast.Expr) and isinstance(c.value, ast.Call)
                                  and isinstance(c.value.func, ast.Attribute)
                                  and c.value.func.attr == "pop" for c in n.body))
    clear = next(n for n in success_branch.body if isinstance(n, ast.Expr)
                 and isinstance(n.value, ast.Call) and isinstance(n.value.func, ast.Attribute)
                 and n.value.func.attr == "pop")
    failure = attempt.handlers[0].body[0]
    assert isinstance(failure, ast.If)
    def function(name, body):
        result = copy.deepcopy(method)
        result.name = name
        result.body = body
        return result
    functions = [
        function("due", [key, guard, ast.Return(ast.Constant(True))]),
        function("complete", [key, ast.If(test=success_branch.test, body=[clear], orelse=[])]),
        function("failure", [key, failure]),
    ]
    namespace = {"Mapping":dict}
    code = ast.fix_missing_locations(ast.Module(body=functions,type_ignores=[]))
    exec(compile(code, "<legacy>", "exec"), namespace)
    return namespace


def reference():
    actions = [
        ("due","a","same","max",0.0),
        ("failure","a","same","max",0.25),
        ("due","b","same","max",0.5),
        ("failure","b","same","max",0.5),
        ("due","a","different","max",1.0),
        ("due","a","same","email",1.0),
        ("complete","a","same","email",1.0),
        ("failure","a","same","matrix",1.0),
        ("due","a","same","max",1.0),
        ("due","a","same","MAX",1.0),
        ("due","a","same","max",60.249),
        ("due","a","same","max",60.25),
        ("due","b","same","max",60.49),
        ("due","b","same","max",60.5),
        ("complete","b","same","max",60.5),
        ("failure","a","same","max",70.0),
        ("due","a","same","max",129.99),
        ("due","a","same","max",130.0),
        ("complete","a","same","max",130.0),
        ("due","a","same","max",130.0),
    ]
    owner = SimpleNamespace(_max_retry_after={})
    namespace = snippets()
    steps = []
    for action,user,account,provider,now in actions:
        namespace["time"] = SimpleNamespace(monotonic=lambda: now)
        facts = {"user_id":user,"id":account,"provider":provider}
        result=namespace[action](owner,facts)
        step={"action":action,"owner":user,"account":account,"provider":provider,"now":now,
              "deadlines":[[u,a,d] for (u,a),d in sorted(owner._max_retry_after.items())]}
        if action=="due":
            step["due"]=result is True
        steps.append(step)
    return steps


def test_exact_legacy_retry_reference():
    assert reference() == json.loads(FIXTURE.read_text())
