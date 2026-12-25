"""Synthetic whole-process failure retirement must close the listener before
waiting, preserve the ownership fence, and not spend the supervisor storm budget.
"""
from pathlib import Path
import selectors
import socket
import tempfile
import time
import unittest
from provider_watchdog_http import Stand, until


def listener_closed(stand):
    host, port = stand.address.rsplit(":", 1)
    try:
        with socket.create_connection((host, int(port)), timeout=0.1):
            return False
    except OSError:
        return True


class FailureLifetime(unittest.TestCase):
    def test_actor_dies_listener_closes_before_minimum_process_lifetime(self):
        with tempfile.TemporaryDirectory() as root:
            stand = Stand(Path(root))
            try:
                stand.start()
                assert stand.read().get("ok")
                stand.set_mode("dead")
                assert not stand.read().get("ok")
                until(lambda: listener_closed(stand), timeout=1.0)
                time.sleep(0.15)
                self.assertIsNone(stand.process.poll(), "failed owner exited before its minimum lifetime")
                stand.assert_fence(True)
                stand.require_exit("lifetime delay", timeout=4)
                self.assertGreaterEqual(time.monotonic()-stand.started_at, 1.8)
                print("PASS: dead listener closed promptly, ownership pinned until minimum process uptime")
            finally:
                stand.close()

    def test_failed_first_connection_remains_fenced_without_listener(self):
        with tempfile.TemporaryDirectory() as root:
            stand = Stand(Path(root))
            try:
                stand.set_mode("startup_fail")
                stand.spawn()
                until(lambda: stand.mode.read_text()=="startup_failed")
                time.sleep(0.15)
                self.assertIsNone(stand.process.poll(), "initial connection failure exited before minimum lifetime")
                stand.assert_fence(True)
                stand.address=(stand.root/"bound-address").read_text()
                until(lambda: listener_closed(stand), timeout=1.0)
                with selectors.DefaultSelector() as ready:
                    ready.register(stand.process.stdout, selectors.EVENT_READ)
                    self.assertFalse(ready.select(timeout=0.1), "unverified startup exposed a listener")
                self.assertNotEqual(stand.process.wait(timeout=4), 0)
                self.assertGreaterEqual(time.monotonic()-stand.started_at, 1.8)
                stand.assert_fence(False)
                print("PASS: failed initial provider connection delayed without serving or reopening ownership")
            finally:
                stand.close()

    def test_sigterm_interrupts_failure_wait(self):
        with tempfile.TemporaryDirectory() as root:
            stand = Stand(Path(root))
            try:
                stand.start()
                stand.set_mode("dead")
                assert not stand.read().get("ok")
                until(lambda: listener_closed(stand), timeout=1.0)
                time.sleep(0.15)
                self.assertIsNone(stand.process.poll(), "fixture did not enter lifetime delay")
                start = time.monotonic()
                stand.process.terminate()
                self.assertEqual(stand.process.wait(timeout=1), 0)
                self.assertLess(time.monotonic()-start, 0.9)
                stand.assert_fence(False)
                print("PASS: explicit SIGTERM interrupts failure wait and exits normally")
            finally:
                stand.close()


if __name__ == "__main__":
    unittest.main()
