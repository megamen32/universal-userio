"""Run the synthetic benchmark/capture with only the owned loopback socket allowed."""
from __future__ import annotations

import socket
import sys
import urllib.parse

from universal_userio.rust_core_binding import configured_read_evaluator


def main():
    import _userio_core
    if configured_read_evaluator() is not _userio_core.evaluate:
        raise ValueError("benchmark must use the actual native core")
    allowed_ports = set()
    actual_connect = socket.socket.connect

    def guarded_connect(sock, address):
        if not isinstance(address, tuple) or len(address) < 2 or address[0] != "127.0.0.1" or address[1] not in allowed_ports:
            raise OSError("synthetic benchmark: only the owned loopback MCP endpoint is permitted")
        return actual_connect(sock, address)

    def wrap(call):
        def invoke(base, *args, **kwargs):
            allowed_ports.add(urllib.parse.urlsplit(base).port)
            return call(base, *args, **kwargs)
        return invoke

    socket.socket.connect = guarded_connect
    try:
        mode = sys.argv.pop(1)
        if mode == "bench":
            import run_read_bench as runner
            runner.discover_tools = wrap(runner.discover_tools)
            runner.call_http = wrap(runner.call_http)
        elif mode == "capture":
            import compare_read_results as runner
            runner.call = wrap(runner.call)
        else:
            raise ValueError("expected bench or capture")
        runner.main()
    finally:
        socket.socket.connect = actual_connect


if __name__ == "__main__":
    main()
