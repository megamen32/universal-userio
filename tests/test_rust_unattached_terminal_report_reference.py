"""Legacy supervisor close's terminal-exit accounting; fictional handles only."""
import ast
import json
from pathlib import Path
from types import SimpleNamespace

import pytest

ROOT = Path(__file__).resolve().parents[1]


def legacy_close():
    tree = ast.parse((ROOT / "src/universal_userio/container_runtime.py").read_text())
    supervisor = next(n for n in tree.body if isinstance(n, ast.ClassDef) and n.name == "Supervisor")
    close = next(n for n in supervisor.body if isinstance(n, ast.FunctionDef) and n.name == "close")
    def forbidden(*args, **kwargs):
        raise AssertionError("no stop signal to a terminal fictional child")
    namespace = {"os": SimpleNamespace(killpg=forbidden),
                 "time": SimpleNamespace(monotonic=lambda: 0.0),
                 "json": json}
    exec(compile(ast.Module(body=[close], type_ignores=[]), "<legacy>", "exec"), namespace)
    return namespace["close"]


class ReapedFixture:
    def __init__(self, returncode):
        self.returncode = returncode

    def poll(self):
        return self.returncode

    def wait(self, *, timeout):
        assert timeout > 0
        return self.returncode


@pytest.mark.parametrize("returncodes,clean", [((), True), ((0,), True), ((1,), False), ((1, 0), False)])
def test_legacy_clean_depends_on_actual_terminal_owned_exit(returncodes, clean):
    primary = "primary"
    children = {f"worker{i}": ReapedFixture(code) for i, code in enumerate(returncodes)}
    observed = []
    owner = SimpleNamespace(primary=primary, children=children, save=lambda: observed.append("saved"))
    assert legacy_close()(owner) is clean
    assert observed == ["saved"]
