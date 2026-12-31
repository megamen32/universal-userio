"""Run the actual legacy timer class against the recorded Rust trace."""
import ast
from pathlib import Path
from typing import Callable

ROOT = Path(__file__).resolve().parents[1]

def test_actual_summary_maintenance_schedule():
    module = ast.parse((ROOT / "src/universal_userio/runtime.py").read_text())
    cls = next(node for node in module.body if isinstance(node, ast.ClassDef)
               and node.name == "SummaryCacheMaintenance")
    # The fixture supplies every clock value; no time or I/O is performed.
    namespace = {"Callable": Callable, "time": __import__("time")}
    exec(compile(ast.Module(body=[cls], type_ignores=[]), "legacy runtime", "exec"), namespace)
    clock = [0.0]
    failures = [False]
    calls = []
    def callback():
        calls.append(clock[0])
        if failures[0]:
            raise RuntimeError("fictional callback failure")
        return 3
    timer = None
    fixture = ROOT / "rust/userio-native-server/tests/fixtures/summary_maintenance_schedule.txt"
    for line in fixture.read_text().splitlines():
        fields = line.split()
        if fields[0] == "case":
            interval, clock[0] = (int(value) / 1000 for value in fields[1:])
            timer = namespace["SummaryCacheMaintenance"](
                callback, interval_seconds=interval, clock=lambda: clock[0])
            continue
        clock[0], expected = int(fields[0]) / 1000, fields[1]
        failures[0] = expected == "fail"
        before = len(calls)
        try:
            assert timer.run_if_due() == (0 if expected == "skip" else 3)
            assert expected != "fail"
        except RuntimeError:
            assert expected == "fail"
        assert len(calls) == before + (expected != "skip"), line
