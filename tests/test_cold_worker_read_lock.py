"""Cold background scans cannot hold the request authentication lock."""
import os
import sqlite3
import threading
from contextlib import contextmanager
from concurrent.futures import ThreadPoolExecutor
import unittest
from http.server import ThreadingHTTPServer
from tempfile import TemporaryDirectory
from pathlib import Path
from urllib.request import ProxyHandler, Request, build_opener
from unittest.mock import patch

from universal_userio.delivery_reconciliation import TelegramDeliveryReconciliationWorker
from universal_userio.http_api import handler
from universal_userio.service import UserIOService
from universal_userio.store import SQLiteUserIOStore
from universal_userio.webhooks import WebhookDeliveryWorker


class ColdWorkerReadLock(unittest.TestCase):
    def check_worker(self, kind):
        with TemporaryDirectory() as tmp, patch.dict(os.environ, {}, clear=True):
            store = SQLiteUserIOStore(Path(tmp) / "fixture.sqlite")
            owner = store.owner().user_id
            access = store.issue_access_token(owner)
            service = UserIOService(store, object(), object())
            if kind == "webhook":
                store.save_webhook_settings(endpoint="https://example.invalid/", secret_ref="fixture",
                    include_message_text=False, enabled=True, user_id=owner)
                worker = WebhookDeliveryWorker(store, vault=object(),
                    sender=lambda *args: self.fail("no webhook effect expected"))
                needle = "FROM workspace_events AS e"
            else:
                worker = TelegramDeliveryReconciliationWorker(service)
                if kind == "mutation":
                    from universal_userio.messenger import Messenger
                    Messenger(store, service, store.owner())._init_actions()
                    needle = "FROM messenger_mutation_readback r"
                else:
                    needle = "FROM drafts d JOIN conversations c"
            entered, release = threading.Event(), threading.Event()
            errors = []
            results = []

            def trace(sql):
                if needle in sql:
                    entered.set()
                    release.wait(10)

            # Trace both the original write connection (RED) and every actual
            # dedicated read connection (GREEN), without changing SQL semantics.
            original_connect = sqlite3.connect
            store._connection.set_trace_callback(trace)
            def connect(*args, **kwargs):
                conn = original_connect(*args, **kwargs)
                if kwargs.get("uri"):
                    conn.set_trace_callback(trace)
                return conn

            def run():
                try:
                    results.append(worker.run_once())
                except BaseException as exc:
                    errors.append(exc)

            server = ThreadingHTTPServer(("127.0.0.1", 0), handler(service, token="fixture-service"))
            server_thread = threading.Thread(target=server.serve_forever, daemon=True)
            server_thread.start()
            with patch("universal_userio.store.sqlite3.connect", connect):
                thread = threading.Thread(target=run, daemon=True)
                thread.start()
                try:
                    self.assertTrue(entered.wait(5), "worker never reached its real SQL")
                    def get_accounts(token):
                        request = Request(f"http://127.0.0.1:{server.server_port}/v1/accounts",
                            headers={"Authorization": "Bearer " + token})
                        # This synthetic loopback request must not inherit a cached
                        # process proxy after the fixture clears NO_PROXY.
                        with build_opener(ProxyHandler({})).open(request, timeout=2) as response:
                            return response.status
                    with ThreadPoolExecutor(max_workers=2) as pool:
                        requests = [pool.submit(get_accounts, token) for token in ("fixture-service", access)]
                        self.assertEqual([request.result() for request in requests], [200, 200])
                    self.assertTrue(thread.is_alive(), "barrier did not hold worker")
                finally:
                    release.set()
                    thread.join(5)
                    server.shutdown()
                    server.server_close()
            self.assertFalse(errors)
            self.assertEqual(results, [0])
            store._connection.close()

    def test_webhook(self):
        self.check_worker("webhook")

    def test_draft(self):
        self.check_worker("draft")

    def test_idle_direct_mutation_scan(self):
        self.check_worker("mutation")

    def test_draft_candidate_revalidation(self):
        """A fetched candidate is not authority to claim if its generation,
        due state, schedule or lease changed before the write transaction."""
        for mutation in ("generation", "status", "due", "schedule", "lease", "none"):
            with self.subTest(mutation=mutation), TemporaryDirectory() as tmp:
                store = SQLiteUserIOStore(Path(tmp) / "fixture.sqlite")
                user = store.owner().user_id
                with store._connection:
                    store._connection.execute(
                        """INSERT INTO conversations(user_id,id,conversation_key,route_id,source,sender,updated_at)
                        VALUES(?,?,?,?,?,?,?)""", (user, "chat", "chat", "telegram", "telegram", "fixture", 0))
                    store._connection.execute(
                        """INSERT INTO drafts(user_id,id,conversation_id,body,status,created_at,
                           delivery_attempt_generation) VALUES(?,?,?,?,?,?,?)""",
                        (user, "draft", "chat", "fixture", "sending", 0, 2))
                original = store._read_connection

                @contextmanager
                def race():
                    with original() as connection:
                        yield connection
                    with store._connection:
                        changes = {"generation": "delivery_attempt_generation=3", "status": "status='sent'",
                                   "due": "delivery_next_check_at=101", "schedule": "schedule_date=101"}
                        if mutation in changes:
                            store._connection.execute("UPDATE drafts SET " + changes[mutation] +
                                " WHERE user_id=? AND id=?", (user, "draft"))
                        elif mutation == "lease":
                            store._connection.execute(
                                "INSERT INTO draft_delivery_reconciliation_leases VALUES(?,?,?,?)",
                                (user, "draft", "other", 101))
                with patch.object(store, "_read_connection", race):
                    rows = store.claim_due_telegram_delivery_reconciliations(worker_id="worker", now=100)
                lease = store._connection.execute(
                    "SELECT worker_id FROM draft_delivery_reconciliation_leases WHERE user_id=? AND draft_id=?",
                    (user, "draft")).fetchone()
                if mutation == "none":
                    self.assertEqual([(row["id"], row["delivery_attempt_generation"]) for row in rows], [("draft", 2)])
                    self.assertEqual(lease[0], "worker")
                else:
                    self.assertEqual(rows, [])
                    self.assertEqual(lease[0] if lease else None, "other" if mutation == "lease" else None)
                store._connection.close()
