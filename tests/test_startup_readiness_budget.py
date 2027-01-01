"""Supervisor readiness contract using a deterministic clock and inert processes."""
import json
from types import SimpleNamespace

import pytest

from universal_userio import container_runtime as runtime


@pytest.mark.parametrize("configured,ready_at,exits_at,expected", [
    (None, 75, None, "ready"),
    (None, 299, None, "ready"),
    (90, 75, None, "ready"),
    (15, 75, None, "timeout"),
    (None, 301, None, "timeout"),
    (None, 75, 4, "exit"),
])
def test_readiness_waits_for_slow_core_but_never_starts_workers_early(
        tmp_path, monkeypatch, configured, ready_at, exits_at, expected):
    config = {"ready_url": "http://fixture.invalid/ready", "processes": [
        {"name": "core", "command": ["fixture-core"]},
        {"name": "edge", "command": ["fixture-edge"]},
    ]}
    if configured is not None:
        config["readiness_timeout_seconds"] = configured
    path = tmp_path / "processes.json"
    path.write_text(json.dumps(config))
    supervisor = runtime.Supervisor(runtime.load_config(path), status=tmp_path / "status")
    clock = [0.0]
    starts = []
    closed = []

    def start(spec):
        starts.append((spec["name"], clock[0]))
        if spec["name"] == "core":
            supervisor.children["core"] = SimpleNamespace(
                poll=lambda: 1 if exits_at is not None and clock[0] >= exits_at else None)
        else:
            supervisor.stop()

    def sleep(seconds):
        clock[0] += seconds

    monkeypatch.setattr(runtime.time, "monotonic", lambda: clock[0])
    monkeypatch.setattr(runtime.time, "sleep", sleep)
    monkeypatch.setattr(runtime.signal, "signal", lambda *_: None)
    monkeypatch.setattr(runtime, "ready", lambda _: clock[0] >= ready_at)
    monkeypatch.setattr(supervisor, "start", start)
    monkeypatch.setattr(supervisor, "close", lambda: closed.append(clock[0]) or True)

    if expected == "ready":
        assert supervisor.run()
        assert starts == [("core", 0), ("edge", ready_at)]
    else:
        with pytest.raises(RuntimeError, match="primary process did not become ready"):
            supervisor.run()
        assert starts == [("core", 0)]
        limit = exits_at if expected == "exit" else configured or 300
        assert limit <= clock[0] <= limit + .25
    assert closed == [clock[0]]


@pytest.mark.parametrize("value", [False, True, 0, -1, 1.5, "300", None, 3601])
def test_invalid_readiness_deadline_rejected_before_launch(tmp_path, value):
    path = tmp_path / "processes.json"
    path.write_text(json.dumps({"ready_url": "http://fixture.invalid/ready",
                                "processes": [{"name": "core", "command": ["fixture"]}],
                                "readiness_timeout_seconds": value}))
    with pytest.raises(ValueError, match="readiness_timeout_seconds"):
        runtime.load_config(path)
