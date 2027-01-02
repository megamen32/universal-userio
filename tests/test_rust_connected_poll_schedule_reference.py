"""Actual legacy account-worker selection AST; fictional positions only."""
import ast
import json
from pathlib import Path
from types import SimpleNamespace

ROOT = Path(__file__).resolve().parents[1]
FIXTURE = ROOT / "rust/userio-native-server/tests/fixtures/connected_poll_schedule.json"


def reference():
    tree = ast.parse((ROOT / "src/universal_userio/account_connections.py").read_text())
    worker = next(n for n in tree.body if isinstance(n, ast.ClassDef) and n.name == "UserAccountPoller")
    run = next(n for n in worker.body if isinstance(n, ast.FunctionDef) and n.name == "run")
    selection = next(n for n in ast.walk(run) if isinstance(n, ast.If)
                     and isinstance(n.test, ast.Name) and n.test.id == "accounts")
    executor = next(n for n in ast.walk(run) if isinstance(n, ast.Call)
                    and isinstance(n.func, ast.Name) and n.func.id == "ThreadPoolExecutor")
    wait = next(n for n in ast.walk(run) if isinstance(n, ast.Call)
                and isinstance(n.func, ast.Attribute) and n.func.attr == "wait")
    max_concurrent = ast.literal_eval(next(k.value for k in executor.keywords if k.arg == "max_workers"))
    wait_seconds = ast.literal_eval(wait.args[0])
    owner = SimpleNamespace(_account_cursor=0)
    steps = []
    code = compile(ast.Module(body=[selection],type_ignores=[]), "<legacy>", "exec")
    for size in (0, 1, 16, 17, 17, 17, 33, 3, 33, 0, 20, 20, 31, 31, 31, 2):
        namespace = {"self":owner, "accounts":list(range(size))}
        exec(code, namespace)
        selected = namespace["selected"]
        assert len(selected) == min(size, 16)
        assert len(set(selected)) == len(selected)
        steps.append({"size":size,"selected":selected,"cursor":owner._account_cursor})
    return {"max_concurrent":max_concurrent,"wait_seconds":wait_seconds,"steps":steps}


def test_exact_legacy_schedule_reference():
    assert reference() == json.loads(FIXTURE.read_text())
