"""Offline regression for the current public MAX Web transport.

Public web.max.ru page (2026-12-28) preloads:
- /_app/immutable/chunks/D-sTw9jf.js (dcfc585ec1f24fc3c950fb7e7c48f06ed9fd1a0aeccde2fed90b20710c951dd3)
  endpoint wss://api.oneme.ru/websocket, app version 26.12.10.
- /_app/immutable/chunks/CsPBrgo1.js (c954d1d0370abfa853b67e00d14485a9b1f4a51516e2f381bb75601797f3a3bd)
  10-byte big-endian header / version 10 / MessagePack / raw LZ4;
  INIT 6, LOGIN 19, DISPATCH 128. Fixtures contain only invented data.

No network, provider login, credentials, or message writes.
"""
import json
import logging
import struct
from collections import deque

import msgpack
import websocket

from universal_userio.channels.max_client import MaxTransport
from universal_userio.max_ingress import _client_from_env, run_loop


def _reply(seq, opcode, payload):
    """Independent synthetic reply per public decoder, not production encode."""
    body = msgpack.packb(payload, use_bin_type=True)
    return struct.pack(">BBhhB", 10, 1, seq, opcode, 0) + len(body).to_bytes(3, "big") + body


def test_ingress_dials_current_web_host_and_sends_binary_frames(monkeypatch):
    class Socket:
        connected = True

        def __init__(self):
            self.frames = []
            self.replies = deque()

        def send(self, raw, *, opcode):
            assert opcode == websocket.ABNF.OPCODE_BINARY
            version, cmd, seq, op, factor = struct.unpack(">BBhhB", raw[:7])
            assert (version, cmd, factor) == (10, 0, 0)
            assert int.from_bytes(raw[7:10], "big") == len(raw) - 10
            payload = msgpack.unpackb(raw[10:], raw=False)
            self.frames.append((op, payload))
            self.replies.append(_reply(seq, op, {"profile": {"contact": {"id": 73}}}
                                       if op == 19 else {"fixture": True}))

        def settimeout(self, timeout):
            pass

        def recv(self):
            return self.replies.popleft()

        def close(self):
            self.connected = False

    ws = Socket()

    def connect(url, *, timeout, **options):
        assert url == "wss://api.oneme.ru/websocket"
        assert options == {"origin": "https://web.max.ru"}
        return ws

    monkeypatch.setattr(websocket, "create_connection", connect)
    client = _client_from_env({"USERIO_MAX_TOKEN": "fixture-only",
                               "USERIO_MAX_DEVICE_ID": "fixture-device"})
    try:
        assert client.connect()["profile"]["contact"]["id"] == 73
        assert [op for op, _ in ws.frames] == [6, 19]
        assert ws.frames[0][1]["userAgent"]["appVersion"] == "26.12.10"
        assert ws.frames[0][1]["deviceId"] == "fixture-device"
        assert ws.frames[1][1]["token"] == "fixture-only"
    finally:
        client.close()


def test_public_binary_header_fixture_is_not_legacy_json():
    class Socket:
        def send(self, payload, **kw):
            self.payload = payload
            self.kw = kw

    ws = Socket()
    MaxTransport().send(ws, json.dumps({"ver": 11, "cmd": 0, "seq": 1,
                                       "opcode": 1, "payload": {}}))
    # Header proto=10, cmd=0, seq=1, opcode=1, no compression, size=1, empty map.
    assert ws.payload == bytes.fromhex("0a00000100010000000180")
    assert ws.kw == {"opcode": websocket.ABNF.OPCODE_BINARY}


def test_dns_unreachable_logs_once_and_retries_until_recovered(caplog):
    class Stop:
        stopped = False

        def __init__(self):
            self.delays = []

        def is_set(self):
            return self.stopped

        def wait(self, delay):
            self.delays.append(delay)
            return self.stopped

    stop = Stop()

    class Client:
        profile = {"profile": {"contact": {"id": 73}}}

        def __init__(self):
            self.attempts = 0

        def connect(self):
            self.attempts += 1
            if self.attempts in {1, 2, 3, 5, 6}:
                raise websocket.WebSocketAddressException("fixture DNS failure")
            return self.profile

        def chats(self, **kw):
            return []

        def dispatch(self, **kw):
            if self.attempts == 4:
                raise websocket.WebSocketAddressException("fixture second outage")
            stop.stopped = True

        def close(self):
            pass

    class Sink:
        def register_account(self, **kw):
            pass

    caplog.set_level(logging.INFO, logger="userio.max_ingress")
    client = Client()
    run_loop(Sink(), client, depth=0, stop=stop)
    assert client.attempts == 7 and stop.delays == [3, 6, 12, 3, 6, 12]
    warnings = [r.getMessage() for r in caplog.records if r.levelno == logging.WARNING]
    assert warnings == ["MAX is unreachable (DNS/address resolution); retrying"] * 2
    assert caplog.messages.count("MAX identity and history ready") == 2
