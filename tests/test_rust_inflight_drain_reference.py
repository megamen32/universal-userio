"""Actual legacy request ownership/drain reference without network/workers."""
import ast
import contextlib
import threading
from collections.abc import Iterator
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
MODULE = ROOT / "rust/userio-native-server/src/request_inflight.rs"


def test_legacy_nested_request_and_abandoned_counts():
    ast_tree=ast.parse((ROOT/"src/universal_userio/graceful_stop.py").read_text())
    node=next(n for n in ast_tree.body if isinstance(n,ast.ClassDef) and n.name=="InFlight")
    scope={"threading":threading,"contextlib":contextlib,"Iterator":Iterator}
    exec(compile(ast.Module(body=[node],type_ignores=[]),"legacy InFlight","exec"),scope)
    inflight=scope["InFlight"]()
    assert inflight.drain(0)==0
    with inflight.track():
        assert inflight.drain(0)==1
        with inflight.track():
            assert inflight.drain(-1)==2
        assert inflight.drain(0)==1
    assert inflight.drain(0)==0


def test_native_raii_and_monotonic_bounded_drain_source():
    source=MODULE.read_text()
    assert "Mutex<" in source and "Condvar" in source
    assert "impl Drop for RequestInFlight" in source
    assert "checked_add(1)" in source and "checked_sub(1)" in source
    assert "notify_all()" in source and "wait_timeout" in source
    assert "checked_duration_since" in source and "Instant::now()" in source
    assert "select_current_process_shutdown_drain()" in source
    listener=(ROOT/"rust/userio-native-server/src/configured_raw_listener.rs").read_text()
    assert "InFlightRequests::new()" in listener
    assert "inflight.track()" in "".join(listener.split())
    assert "drain_current_process_shutdown()" in listener
    assert "serve_one(&runtime, stream)" in listener
    main=(ROOT/"rust/userio-native-server/src/main.rs").read_text()
    assert "drain_current_process_shutdown" not in main
    assert "runtime.route(request.method().as_str(), request.url())" in main
