"""Actual Rust HTTP owner lifecycle with disposable state and fake provider only.

No real provider, account, messages, call, or provider read ACK. A child exits
naturally after failing; cleanup only terminates the child owned by this fixture.
"""
from concurrent.futures import ThreadPoolExecutor
from contextlib import contextmanager
import os
import fcntl
import hashlib
from pathlib import Path
import selectors
import sqlite3
import subprocess
import tempfile
import time

from universal_userio.contracts import InboxMessage
from universal_userio.connector_contract import ConnectorRegistry, HttpConnector
from universal_userio.mcp_surface import UserIOMcpSurface
from universal_userio.service import UserIOService
from universal_userio.store import SQLiteUserIOStore


class Stand:
    def __init__(self, root):
        self.root = root
        self.db, self.token, self.mode, self.effects = (root / name for name in
            ("store.sqlite", "token", "mode", "effects"))
        self.token.write_text("synthetic-watch-token")
        self.mode.write_text("up")
        self.store = SQLiteUserIOStore(self.db)
        self.service = UserIOService(self.store, None, None)
        self.user = self.store.owner().user_id
        self.account, self.peer = "telegram:123", "-1000000000042"
        self.store.register_account(account_id=self.account, provider="telegram",
            display_name="Watch fixture", can_read=True, can_reply=True, credential_ref="unused")
        self.chat, _ = self.service.receive(InboxMessage("telegram", self.peer+":1",
            "fixture", "stored synthetic", 1, peer_id=self.peer),
            route_id="telegram", account_ref=self.account)
        self.process = None

    def set_mode(self, mode):
        pending=self.root/"mode-next"
        pending.write_text(mode)
        pending.replace(self.mode)

    def assert_fence(self, held):
        lock=self.root/("account-"+hashlib.sha256(self.account.encode()).hexdigest()+".lock")
        with lock.open("rb") as handle:
            try:
                fcntl.flock(handle, fcntl.LOCK_EX|fcntl.LOCK_NB)
            except BlockingIOError:
                actual=True
            else:
                actual=False
                fcntl.flock(handle, fcntl.LOCK_UN)
        assert actual==held, "unexpected synthetic generation fence state"

    def spawn(self):
        assert self.process is None or self.process.poll() is not None, "prior owner is still alive"
        env = dict(os.environ, USERIO_CONNECTOR_DB=str(self.db), USERIO_CONNECTOR_USER=self.user,
            USERIO_CONNECTOR_ACCOUNT=self.account, USERIO_CONNECTOR_TOKEN_FILE=str(self.token),
            USERIO_CONNECTOR_ADDR="127.0.0.1:0", USERIO_CONNECTOR_REACT_JOURNAL_DIR=str(self.root),
            USERIO_TEST_DRAFT="1", USERIO_TEST_DRAFT_EFFECTS=str(self.effects),
            USERIO_TEST_WATCH_STATE=str(self.mode), USERIO_TEST_WATCH_BOUND_ADDR=str(self.root/"bound-address"))
        self.started_at = time.monotonic()
        self.process = subprocess.Popen([os.environ["TELEGRAM_VERIFIED_FIXTURE_BINARY"]],
            stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, env=env)
    def start(self):
        self.spawn()
        with selectors.DefaultSelector() as ready:
            ready.register(self.process.stdout, selectors.EVENT_READ)
            assert ready.select(timeout=10), "fixture did not start"
        address = self.process.stdout.readline().strip()
        assert address, "fixture returned no address"
        self.address = address
        self.connector = HttpConnector("http://"+address, token=self.token.read_text(), timeout=5)
        self.service.connector_registry = ConnectorRegistry({(self.user, self.account): [self.connector]})
        self.surface = UserIOMcpSurface(self.store, self.service)
        assert "download" in self.connector.capabilities()
        self.assert_fence(True)

    def read(self):
        return self.surface.dispatch("userio.channels.read", {"channel":"telegram",
            "chat_id":self.chat,"history_limit":1,"include_images":False})

    def require_exit(self, label, timeout=4):
        try:
            code = self.process.wait(timeout=timeout)
        except subprocess.TimeoutExpired:
            # This is the defect on the pre-fix server: it still looks like a
            # verified owner long after its actual provider actor disappeared.
            caps = self.connector.capabilities()
            assert "download" not in caps, f"{label}: stale HTTP listener still advertises verified capability download"
            raise AssertionError(f"{label}: old process did not exit")
        assert code != 0, f"{label}: failure was incorrectly reported as normal shutdown"
        self.assert_fence(False)

    def close(self):
        if self.process and self.process.poll() is None:
            self.process.terminate()
            try:
                self.process.wait(timeout=5)
            except subprocess.TimeoutExpired:
                self.process.kill()
                self.process.wait(timeout=5)
        self.store.close()

    def draft_request(self):
        with sqlite3.connect(self.db) as db:
            db.execute("INSERT INTO drafts(user_id,id,conversation_id,body,status,created_at,delivery_state,delivery_attempt_generation) VALUES(?,?,?,?,?,?,?,?)",
                (self.user,"watch-draft",self.chat,"synthetic reply","sending",0,"claimed",1))
        return {"version":1,"request_id":"watch-draft:1","operation":"reply","account_ref":self.account,
            "input":{"kind":"draft","conversation_id":self.chat,"peer_ref":self.peer,
            "text":"synthetic reply","reply_to":None,"attachments":[]}}

    def count(self):
        return self.effects.read_text().splitlines() if self.effects.exists() else []

    def claim(self):
        with sqlite3.connect(self.root/"reaction-claims.sqlite") as db:
            return db.execute("SELECT receipt FROM claims WHERE user=? AND account=? AND request=?",
                (self.user,self.account,"draft:watch-draft:1")).fetchone()


@contextmanager
def fixture():
    with tempfile.TemporaryDirectory() as directory:
        stand=Stand(Path(directory))
        try:
            stand.start()
            assert stand.read().get("ok"), "initial native read failed"
            yield stand
        finally:
            stand.close()


def until(condition, timeout=4):
    deadline=time.monotonic()+timeout
    while not condition():
        assert time.monotonic() < deadline, "fixture state did not advance"
        time.sleep(0.01)


if __name__ == "__main__":
    with fixture() as stand:
        stand.set_mode("dead")
        assert not stand.read().get("ok"), "failed actor incorrectly returned a native read"
        stand.require_exit("actor ended")
        stand.set_mode("up")
        stand.start()  # only after the old process and its guard have gone
        assert stand.read().get("ok"), "new supervised owner did not read"
        print("PASS: actor death no stale listener, sequential replacement reads")

    with fixture() as stand:
        stand.set_mode("one_timeout")
        until(lambda: stand.mode.read_text()=="up")
        time.sleep(0.15)
        assert stand.process.poll() is None and stand.read().get("ok"), "one timeout caused restart"
        stand.set_mode("silent")
        assert not stand.read().get("ok"), "silent provider incorrectly returned a read"
        stand.require_exit("sustained silence")
        stand.set_mode("up")
        stand.start()
        assert stand.read().get("ok"), "new supervised owner did not read after silence"
        print("PASS: transient timeout tolerated; sustained silence exits and sequential replacement reads")

    with fixture() as stand:
        request=stand.draft_request()
        stand.set_mode("blocked_write")
        with ThreadPoolExecutor(max_workers=1) as pool:
            pending=pool.submit(stand.connector.execute,request)
            until(lambda: stand.count()==["effect"])
            # Longer than the deliberately short synthetic watchdog window.
            time.sleep(1.2)
            assert stand.process.poll() is None and not pending.done(), "watchdog interrupted an admitted mutation"
            assert stand.claim()==(None,), "pending write is not durably claimed"
            stand.assert_fence(True)
            stand.set_mode("release_unknown")
            result=pending.result(timeout=5)
        assert not result["ok"] and result["error"]["code"]=="unknown", result
        stand.require_exit("actor ended after admission")
        assert stand.claim()==(None,) and stand.count()==["effect"]
        stand.set_mode("up")
        stand.start()
        recovered=stand.connector.execute(request)  # same synthetic key, only durable claim readback
        assert not recovered["ok"] and recovered["error"]["code"]=="unknown", recovered
        assert stand.claim()==(None,) and stand.count()==["effect"], "unknown mutation was replayed"
        assert stand.read().get("ok")
        print("PASS: in-flight write settled UNKNOWN and durable claim survived sequential restart without replay")

    with fixture() as stand:
        stand.process.terminate()
        assert stand.process.wait(timeout=5)==0, "normal SIGTERM changed semantics"
        print("PASS: normal SIGTERM exits cleanly")
