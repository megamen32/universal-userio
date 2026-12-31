"""Actual legacy run-loop shutdown semantics with only fictional effects."""
import ast
from pathlib import Path
from types import SimpleNamespace

import pytest

ROOT = Path(__file__).resolve().parents[1]


def legacy_run(owner, *, fail_poll):
    source = (ROOT / "src/universal_userio/container_runtime.py").read_text()
    tree = ast.parse(source)
    supervisor = next(n for n in tree.body if isinstance(n, ast.ClassDef) and n.name == "Supervisor")
    run = next(n for n in supervisor.body if isinstance(n, ast.FunctionDef) and n.name == "run")
    actions = []
    def sleep(seconds):
        actions.append(("sleep", seconds))
        if seconds == 3:
            owner.stopping = True
    def poll(name):
        actions.append(("poll", name))
        if fail_poll:
            raise OSError("fictional status unavailable")
        return None if name == "primary" else 1
    def start(spec):
        name = spec["name"]
        actions.append(("start", name))
        owner.children[name] = SimpleNamespace(poll=lambda: poll(name))
    def close():
        assert owner.stopping
        actions.append(("close", None))
        return True
    owner.start = start
    owner.close = close
    owner.save = lambda: actions.append(("save", None))
    namespace = {"signal": SimpleNamespace(signal=lambda *_: None,SIGTERM=1,SIGINT=2),
                 "time": SimpleNamespace(monotonic=lambda: 0,sleep=sleep),
                 "ready": lambda _: True}
    exec(compile(ast.Module(body=[run], type_ignores=[]), "<legacy>", "exec"), namespace)
    return namespace["run"], actions


def fixture():
    return SimpleNamespace(primary="primary",stopping=False,children={},
                           config={"processes":[{"name":"primary"},{"name":"edge"}],
                                   "ready_url":"fictional-not-requested"},
                           stop=lambda *_:None)


def test_legacy_fatal_poll_error_enters_shutdown_and_does_not_restart():
    owner=fixture()
    run, actions=legacy_run(owner,fail_poll=True)
    with pytest.raises(OSError,match="fictional status unavailable"):
        run(owner)
    assert owner.stopping
    assert actions == [("start","primary"),("start","edge"),("poll","primary"),("close",None)]
    assert set(owner.children)=={"primary","edge"}


def test_legacy_stop_during_backoff_prevents_next_worker_launch():
    owner=fixture()
    run, actions=legacy_run(owner,fail_poll=False)
    assert run(owner)
    assert owner.stopping
    assert actions == [("start","primary"),("start","edge"),("poll","primary"),("poll","edge"),
                       ("sleep",3),("save",None),("sleep",1),("close",None)]
    assert set(owner.children)=={"primary","edge"}
