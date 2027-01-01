"""Stop a native SMS read without starting a second read or advancing a cursor."""
import os
from pathlib import Path
import signal
import subprocess
import sys
import time

import pytest

ROOT = Path(__file__).resolve().parents[1]
# A pthread mutex wait is a genuine blocking foreign call that does not return
# on SIGTERM, like a native HTTP companion detached from the Python GIL.
CHILD = r"""
import ctypes
import os
from pathlib import Path
import sys
import types

from universal_userio import sms_ingress

libc = ctypes.CDLL(None)
mutex = (ctypes.c_long * 16)()
assert libc.pthread_mutex_init(ctypes.byref(mutex), None) == 0
assert libc.pthread_mutex_lock(ctypes.byref(mutex)) == 0
native = types.ModuleType("_userio_core")
native.evaluate = lambda _: None
def blocked(*args):
    with Path(os.environ["ENTERED"]).open("a") as out:
        out.write("one")
    libc.pthread_mutex_lock(ctypes.byref(mutex))
    raise AssertionError("blocking read unexpectedly ended")
native.sms_history = blocked
native.sms_inbound = blocked
sys.modules["_userio_core"] = native

class Sink:
    def __init__(self, *args):
        pass
    def accounts(self):
        if os.environ["MODE"] == "inbound":
            return []
        return [{"provider":"sms","transport":"native","enabled":True,
                 "capabilities":["read"],"id":"sms:fixture"}]
    def cursor(self, *args):
        return None
    def send_message(self, **kwargs):
        Path(os.environ["WRITTEN"]).write_text("message")
    def set_cursor(self, *args):
        Path(os.environ["WRITTEN"]).write_text("cursor")

sms_ingress.UserIOIngressClient = Sink
raise SystemExit(sms_ingress.main([]))
"""


@pytest.mark.skipif(sys.platform != "linux", reason="Linux worker shutdown")
@pytest.mark.parametrize("mode", ["history", "inbound"])
def test_sigterm_while_native_read_is_blocked(tmp_path, mode):
    entered, written = tmp_path / "entered", tmp_path / "written"
    child = subprocess.Popen([sys.executable, "-c", CHILD], cwd=tmp_path,
        env={"PATH": os.environ["PATH"], "HOME": str(tmp_path),
             "PYTHONPATH": str(ROOT / "src"),
             "USERIO_CORE_READ_VALIDATION": "rust",
             "USERIO_SMS_GATEWAY_URL": "http://fixture.invalid",
             "USERIO_SMS_GATEWAY_TOKEN": "synthetic",
             "USERIO_API_TOKEN": "synthetic",
             "ENTERED": str(entered), "WRITTEN": str(written), "MODE": mode},
        stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    try:
        until = time.monotonic() + 8
        while not entered.exists() and child.poll() is None and time.monotonic() < until:
            time.sleep(.025)
        assert entered.exists(), "the synthetic native read was not entered"
        child.send_signal(signal.SIGTERM)
        assert child.wait(timeout=2) == 0
        assert entered.read_text() == "one"
        assert not written.exists()
    finally:
        if child.poll() is None:
            child.kill()
            child.wait(timeout=5)


def test_read_completion_and_refusal_are_delivered_once():
    from universal_userio.sms_ingress import _wait_native_read

    called = []
    def ok():
        called.append("read")
        return {"messages": []}
    assert _wait_native_read(ok) == {"messages": []}
    assert called == ["read"]

    def refusal():
        called.append("refusal")
        raise RuntimeError("synthetic read refusal")
    with pytest.raises(RuntimeError, match="synthetic read refusal"):
        _wait_native_read(refusal)
    assert called == ["read", "refusal"]
