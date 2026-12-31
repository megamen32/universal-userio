"""Element sends its MatrixRTC media key as an Olm to-device message.

Two real matrix-nio devices talk through a small homeserver on localhost: the
called account must get the caller's key, and the caller must get ours.
"""
import asyncio
import base64
import json
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import parse_qs, unquote, urlsplit

import pytest

pytest.importorskip("nio")
from nio import ToDeviceMessage

from universal_userio import matrix_to_device_keys as to_device
from universal_userio.matrix_crypto import AccountCrypto

ROOM = "!call:example.org"
BOT, CALLER = "@bot:example.org", "@caller:example.org"
MEMBER = "org.matrix.msc3401.call.member"
OUR_KEY = base64.b64encode(b"b" * 16).decode().rstrip("=")
CALLER_KEY = base64.b64encode(b"c" * 16).decode().rstrip("=")


class Homeserver:
    """Just the endpoints two encrypted devices need."""

    def __init__(self):
        self.tokens = {"bot-token": (BOT, "BOTDEV"), "caller-token": (CALLER, "PHONE")}
        self.devices, self.one_time, self.inbox, self.room_events = {}, {}, {}, []
        self.lock = threading.Lock()
        self.batch = 0

    def state(self):
        now = int(time.time() * 1000)
        def event(kind, key, sender, content):
            return {"type": kind, "state_key": key, "sender": sender, "content": content,
                    "event_id": "$" + kind + key, "origin_server_ts": now - 5000, "room_id": ROOM}
        events = [event("m.room.encryption", "", BOT, {"algorithm": "m.megolm.v1.aes-sha2"})]
        for user, device in self.tokens.values():
            events.append(event("m.room.member", user, user, {"membership": "join"}))
            events.append(event(MEMBER, "_" + user + "_" + device + "_m.call", user, {
                "application": "m.call", "call_id": "", "device_id": device, "expires": 14_400_000,
                "membershipID": user + ":" + device}))
        return events

    def handle(self, token, method, path, payload):
        user, device = self.tokens[token]
        parts = [unquote(part) for part in urlsplit(path).path.split("/")]
        payload = payload or {}
        with self.lock:
            if parts[-1] == "whoami":
                return {"user_id": user, "device_id": device}
            if parts[-2:] == ["keys", "upload"]:
                if "device_keys" in payload:
                    self.devices.setdefault(user, {})[device] = payload["device_keys"]
                self.one_time.setdefault((user, device), {}).update(payload.get("one_time_keys", {}))
                return {"one_time_key_counts": {"signed_curve25519": len(self.one_time[(user, device)])}}
            if parts[-2:] == ["keys", "query"]:
                return {"device_keys": {name: self.devices.get(name, {}) for name in payload["device_keys"]},
                        "failures": {}}
            if parts[-2:] == ["keys", "claim"]:
                claimed = {}
                for name, wanted in payload["one_time_keys"].items():
                    for target in wanted:
                        stock = self.one_time[(name, target)]
                        key = next(iter(stock))
                        claimed.setdefault(name, {})[target] = {key: stock.pop(key)}
                return {"one_time_keys": claimed, "failures": {}}
            if "sendToDevice" in parts:
                kind = parts[parts.index("sendToDevice") + 1]
                for name, messages in payload["messages"].items():
                    for target, content in messages.items():
                        self.inbox.setdefault((name, target), []).append(
                            {"type": kind, "sender": user, "content": content})
                return {}
            if parts[-1] == "state":
                return self.state()
            if parts[-1] == "joined_members":
                return {"joined": {name: {} for name, _ in self.tokens.values()}}
            if "send" in parts:
                self.room_events.append(payload)
                return {"event_id": "$sent%d" % len(self.room_events)}
            if parts[-1] == "sync":
                self.batch += 1
                return {"next_batch": "s%d" % self.batch,
                        "to_device": {"events": self.inbox.pop((user, device), [])}, "rooms": {}}
        raise AssertionError("unexpected request " + method + " " + path)


@pytest.fixture
def server():
    home = Homeserver()

    class Handler(BaseHTTPRequestHandler):
        def serve(self):
            query = parse_qs(urlsplit(self.path).query)
            header = self.headers.get("Authorization", "")
            token = header.removeprefix("Bearer ") or query["access_token"][0]
            size = int(self.headers.get("Content-Length") or 0)
            body = json.loads(self.rfile.read(size)) if size else None
            data = json.dumps(home.handle(token, self.command, self.path, body)).encode()
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(data)))
            self.end_headers()
            self.wfile.write(data)

        do_GET = do_POST = do_PUT = serve

        def log_message(self, *args):
            pass

    listener = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    threading.Thread(target=listener.serve_forever, daemon=True).start()
    home.url = "http://127.0.0.1:%d" % listener.server_address[1]
    yield home
    listener.shutdown()


def crypto(server, root, user, token):
    device = server.tokens[token][1]
    return AccountCrypto(
        {"user_id": "test", "account_id": "matrix:" + device, "homeserver": server.url,
         "matrix_user_id": user, "access_token": token, "device_id": device},
        root=root, api=lambda method, path, payload=None: server.handle(token, method, path, payload))


def test_media_keys_cross_both_ways_as_to_device_messages(server, tmp_path):
    bot = crypto(server, tmp_path / "bot", BOT, "bot-token")
    caller = crypto(server, tmp_path / "caller", CALLER, "caller-token")
    bot.transaction(bot._sync)  # publishes the device keys, as a running account has
    caller.transaction(caller._sync)
    bot.exchange(ROOM, CALLER)  # the answering side reads the call first, as the voice does

    async def send_like_element(client, db):
        client.olm.add_changed_users({BOT})
        await client.keys_query()
        await client.keys_claim({BOT: ["BOTDEV"]})
        device = client.device_store[BOT]["BOTDEV"]
        item = {"index": 3, "key": CALLER_KEY}
        content = {"room_id": ROOM, "member_id": CALLER + ":PHONE", "media_key": item, "keys": item,
                   "member": {"claimed_device_id": "PHONE", "id": CALLER + ":PHONE"}}
        sealed = client.olm._olm_encrypt(client.olm.session_store.get(device.curve25519), device,
                                         "io.element.call.encryption_keys", content)
        await client.to_device(ToDeviceMessage("m.room.encrypted", BOT, "BOTDEV", sealed))

    caller.transaction(send_like_element)
    result = bot.exchange(ROOM, CALLER, key=OUR_KEY, index=0, transaction_id="t1")

    assert [(k["identity"], k["index"], k["key"]) for k in result["keys"]] == [
        (CALLER + ":PHONE", 3, CALLER_KEY)]

    async def receive(client, db):
        await caller._sync(client, db)
        return db.execute("SELECT sender,device,idx,key FROM rtc_keys").fetchall()

    assert (BOT, "BOTDEV", 0, OUR_KEY) in caller.transaction(receive)


def test_media_key_reads_only_well_formed_call_keys():
    good = {"type": "io.element.call.encryption_keys", "content": {
        "room_id": ROOM, "member": {"claimed_device_id": "PHONE"}, "keys": {"index": 1, "key": CALLER_KEY}}}
    assert to_device.media_key(good) == (ROOM, "PHONE", 1, CALLER_KEY)
    assert to_device.media_key(dict(good, type="m.room_key")) is None
    for change in ({"room_id": ""}, {"member": {}}, {"keys": {"index": 1, "key": "c2hvcnQ"}},
                   {"keys": {"index": "1", "key": CALLER_KEY}}, {"keys": []}):
        assert to_device.media_key(dict(good, content=dict(good["content"], **change))) is None


def test_our_key_is_addressed_by_room_member_and_device():
    content = to_device.key_content(ROOM, BOT, "BOTDEV", 2, OUR_KEY, 10)
    assert content["room_id"] == ROOM and content["sent_ts"] == 10
    assert content["keys"] == content["media_key"] == {"index": 2, "key": OUR_KEY}
    assert content["member"] == {"claimed_device_id": "BOTDEV", "id": BOT + ":BOTDEV"}


def test_a_delayed_key_keeps_the_age_its_sender_gave_it():
    import sqlite3
    db = sqlite3.connect(":memory:")
    db.execute("CREATE TABLE rtc_keys (room TEXT, sender TEXT, device TEXT, idx INTEGER, key TEXT, "
               "ts INTEGER, sender_key TEXT, PRIMARY KEY(room,sender,device,idx))")

    def arrive(key, sent_ts):
        to_device.record(db, [(CALLER, "curve", {"type": "io.element.call.encryption_keys", "content": {
            "room_id": ROOM, "member": {"claimed_device_id": "PHONE"}, "sent_ts": sent_ts,
            "keys": {"index": 0, "key": key}}})])
        return db.execute("SELECT key,ts FROM rtc_keys").fetchone()

    assert arrive(OUR_KEY, 2000) == (OUR_KEY, 2000)
    assert arrive(CALLER_KEY, 1000) == (OUR_KEY, 2000)  # an older key never replaces a newer one
    assert to_device.sent_at({"content": {}}, 9) == 9
    assert to_device.sent_at({"content": {"sent_ts": 50}}, 9) == 9  # a clock ahead of ours
