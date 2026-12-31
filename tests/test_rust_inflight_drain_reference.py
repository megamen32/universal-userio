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


def test_legacy_accept_failure_runs_selected_drain_and_native_finally_is_wired():
    from types import SimpleNamespace
    tree=ast.parse((ROOT/"src/universal_userio/runtime.py").read_text())
    main=next(n for n in tree.body if isinstance(n,ast.FunctionDef) and n.name=="main")
    legacy,=[n for n in main.body if isinstance(n,ast.Try) and any(isinstance(c,ast.Attribute) and c.attr=="serve_forever" for b in n.body for c in ast.walk(b))]
    drain=legacy.finalbody[0]
    assert isinstance(drain,ast.Assign) and ast.unparse(drain.value).startswith("inflight.drain(")
    wrapper=ast.parse("def invoke(server,stop,inflight,environment):\n    pass\n").body[0]
    wrapper.body=[ast.Try(body=legacy.body,handlers=[],orelse=[],finalbody=[drain])]
    scope={}
    exec(compile(ast.fix_missing_locations(ast.Module(body=[wrapper],type_ignores=[])),"<legacy accept finally>","exec"),scope)
    for fatal in (False,True):
        seen=[]
        def accept(*,poll_interval):
            seen.append(("accept",poll_interval))
            if fatal: raise OSError("fictional accept failure")
        try:
            scope["invoke"](SimpleNamespace(serve_forever=accept),SimpleNamespace(is_set=lambda:False),SimpleNamespace(drain=lambda timeout:seen.append(("drain",timeout)) or 0),{"USERIO_SHUTDOWN_DRAIN_SECONDS":"1.5"})
        except OSError:
            assert fatal
        else:
            assert not fatal
        assert seen==[("accept",0.2),("drain",1.5)]
    listener=(ROOT/"rust/userio-native-server/src/configured_raw_listener.rs").read_text()
    run=listener.split("pub(super) fn run",1)[1].split("#[cfg(test)]",1)[0]
    assert "receiver_finally::run_accept_and_drain(" in run
    assert run.count("drain_current_process_shutdown()") == 1
    helper=(ROOT/"rust/userio-native-server/src/receiver_finally.rs").read_text()
    assert helper.index("let loop_result = accept();") < helper.index("let drain_result = drain();")


def test_actual_raw_response_write_uses_one_bounded_monotonic_deadline():
    listener=(ROOT/"rust/userio-native-server/src/configured_raw_listener.rs").read_text()
    serve=listener.split("fn serve_one",1)[1].split("pub(super) fn run",1)[0]
    assert "Instant::now().checked_add(Duration::from_secs(2))" in serve
    assert "receiver_write_deadline::write_response_before(" in serve
    assert "stream.set_write_timeout(Some(remaining))?" in serve
    assert "stream.write(bytes)" in serve
    assert "write_all(&response)" not in serve
    helper=(ROOT/"rust/userio-native-server/src/receiver_write_deadline.rs").read_text()
    assert "deadline" in helper and "checked_duration_since(now())" in helper
    assert "bytes = &bytes[n..]" in helper
    assert "io::ErrorKind::Interrupted" in helper and "io::ErrorKind::TimedOut" in helper
