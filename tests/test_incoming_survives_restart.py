import json
import os
import signal
import subprocess
import sys
import textwrap
import threading
from http.server import ThreadingHTTPServer

import pytest

from universal_userio.contracts import InboxMessage
from universal_userio.gmail_ingress import (
    GmailMessage,
    UserIOIngressClient,
    poll_once as gmail_poll,
)
from universal_userio.max_ingress import MaxIngressClient, message_envelope, run_loop
from universal_userio.sms_ingress import poll_once as sms_poll


class RealCore:
    def __init__(self, tmp_path, monkeypatch):
        import universal_userio.http_api as http_api
        import universal_userio.runtime as runtime

        monkeypatch.setattr(
            runtime,
            "FastAgentDraftGenerator",
            lambda **kwargs: object(),
        )
        environment = {
            "USERIO_DB_PATH": str(tmp_path / "userio.sqlite3"),
            "USERIO_AI_ENDPOINT": "http://127.0.0.1:4000/v1",
            "USERIO_AI_TOKEN": "synthetic-ai-token",
            "USERIO_AI_MODEL": "synthetic-model",
        }
        self.service = runtime.build_service(environment)
        accounts = (
            ("sms", "sms", "SMS", "sms-native:default"),
            ("gmail-test", "gmail", "Gmail", "himalaya:test"),
            ("max", "max", "MAX", "env:USERIO_MAX_TOKEN"),
            ("telegram-test", "telegram", "Telegram", "telegram-qr:account-1"),
        )
        for account_id, provider, display_name, credential_ref in accounts:
            self.service._store.register_account(
                account_id=account_id,
                provider=provider,
                display_name=display_name,
                can_read=True,
                can_reply=True,
                credential_ref=credential_ref,
            )
        self.token = "synthetic-owner-token"
        self._handler_factory = lambda: http_api.handler(
            self.service,
            token=self.token,
        )
        self.server = None
        self.thread = None
        self.url = ""
        self.start_http()

    def start_http(self):
        self.server = ThreadingHTTPServer(
            ("127.0.0.1", 0),
            self._handler_factory(),
        )
        self.url = f"http://127.0.0.1:{self.server.server_port}"
        self.thread = threading.Thread(
            target=self.server.serve_forever,
            daemon=True,
        )
        self.thread.start()

    def stop_http(self):
        if self.server is None:
            return
        self.server.shutdown()
        self.server.server_close()
        self.thread.join(timeout=2)
        self.server = None

    def count_messages(self):
        row = self.service._store._connection.execute(
            "SELECT COUNT(*) FROM messages"
        ).fetchone()
        return int(row[0])

    def count_conversations(self):
        row = self.service._store._connection.execute(
            "SELECT COUNT(*) FROM conversations"
        ).fetchone()
        return int(row[0])

    def close(self):
        self.stop_http()
        self.service._store.close()


class HistoryGateway:
    def __init__(self, messages):
        self.messages = list(messages)

    def history(self, **kwargs):
        return {
            "messages": self.messages,
            "next_after_id": len(self.messages),
            "snapshot_id": 0,
            "has_more": False,
            "pending_ids": [],
        }


class GmailReader:
    def __init__(self, messages):
        self.messages = list(messages)

    def poll(self, cursor, *, limit, known_message_ids):
        return self.messages, "next-cursor"


class FakeMax:
    def __init__(self, stop=None):
        self.stop = stop
        self.dispatch_calls = 0
        self.profile = {
            "profile": {
                "contact": {
                    "id": "me",
                    "names": [{"name": "Synthetic MAX"}],
                }
            }
        }

    def connect(self):
        return {
            "profile": self.profile["profile"],
            "chats": [{"id": "chat", "type": "DIALOG"}],
        }

    def chats(self, count=50):
        return [{"id": "chat", "type": "DIALOG"}]

    def contacts(self, ids):
        return []

    def dispatch(self, timeout=1):
        self.dispatch_calls += 1
        payload = {
            "message": {
                "chatId": "chat",
                "id": "max-1",
                "sender": "peer",
                "text": "same text",
                "time": 1000,
            }
        }
        if self.stop is not None:
            self.stop.set()
        return payload

    def close(self):
        return None


def test_real_pollers_preserve_identity_and_same_second_messages(
    tmp_path,
    monkeypatch,
):
    core = RealCore(tmp_path, monkeypatch)
    try:
        sms = UserIOIngressClient(core.url, core.token)
        messages = [
            InboxMessage("sms", "sms-1", "peer", "same text", 1000.0),
            InboxMessage("sms", "sms-2", "peer", "same text", 1000.0),
        ]
        assert sms_poll(sms, HistoryGateway(messages)) == 2
        assert core.count_messages() == 2

        assert sms_poll(
            sms,
            HistoryGateway([messages[0]]),
        ) == 1
        assert core.count_messages() == 2

        gmail = UserIOIngressClient(core.url, core.token)
        gmail._mail_account_bindings = {"gmail:test": "gmail-test"}
        mail = GmailMessage(
            "gmail-1",
            "1",
            "sender@example.test",
            "same text",
        )
        assert gmail_poll(
            gmail,
            {"test": GmailReader([mail])},
            limit=10,
        ) == 1
        assert gmail_poll(
            gmail,
            {"test": GmailReader([mail])},
            limit=10,
        ) == 1
        assert core.count_messages() == 3
        assert core.count_conversations() == 2
    finally:
        core.close()


def test_core_unavailable_does_not_advance_then_recovers(
    tmp_path,
    monkeypatch,
):
    core = RealCore(tmp_path, monkeypatch)
    try:
        sink = UserIOIngressClient(core.url, core.token)
        message = InboxMessage("sms", "sms-down", "peer", "body", 1000.0)
        core.stop_http()
        with pytest.raises(Exception):
            sms_poll(sink, HistoryGateway([message]))
        assert core.count_messages() == 0

        core.start_http()
        sink.base_url = core.url
        assert sms_poll(sink, HistoryGateway([message])) == 1
        assert core.count_messages() == 1
    finally:
        core.close()


def _run_sms_signal_child(core_url, signum):
    script = textwrap.dedent(
        """
        import os
        import signal
        import threading

        from universal_userio.contracts import InboxMessage
        from universal_userio.gmail_ingress import UserIOIngressClient
        from universal_userio.graceful_stop import Stopped, install_stop_signals
        from universal_userio.sms_ingress import poll_once

        class Gateway:
            def history(self, **kwargs):
                return {
                    "messages": [
                        InboxMessage(
                            "sms", "signal-sms", "peer", "same text", 1000.0
                        )
                    ],
                    "next_after_id": 1,
                    "snapshot_id": 0,
                    "has_more": False,
                    "pending_ids": [],
                }

        class KillingSink(UserIOIngressClient):
            def send_message(self, **kwargs):
                super().send_message(**kwargs)
                os.kill(
                    os.getpid(),
                    getattr(signal, os.environ["TEST_SIGNAL"]),
                )

        sink = KillingSink(os.environ["CORE_URL"], "synthetic-owner-token")
        stop = threading.Event()
        interruptible = install_stop_signals(stop)
        try:
            with interruptible():
                poll_once(sink, Gateway())
        except Stopped:
            raise SystemExit(0)
        """
    )
    environment = os.environ.copy()
    environment.update(
        CORE_URL=core_url,
        TEST_SIGNAL=signum,
        PYTHONPATH="src",
    )
    return subprocess.run(
        [sys.executable, "-c", script],
        cwd=".",
        env=environment,
        timeout=10,
    )


@pytest.mark.parametrize(
    ("signum", "returncode"),
    (("SIGTERM", 0), ("SIGKILL", -signal.SIGKILL)),
)
def test_sms_restart_after_signal_between_delivery_and_cursor_write(
    tmp_path,
    monkeypatch,
    signum,
    returncode,
):
    core = RealCore(tmp_path, monkeypatch)
    try:
        before = UserIOIngressClient(core.url, core.token).cursor("sms-native-history:sms")
        owner_id = core.service._store.owner().user_id
        original_cursor = core.service._store.user_preference("source_cursor:sms", user_id=owner_id)
        child = _run_sms_signal_child(core.url, signum)
        assert child.returncode == returncode
        assert core.service._store.user_preference("source_cursor:sms", user_id=owner_id) == original_cursor

        retry = UserIOIngressClient(core.url, core.token)
        # The child stopped between delivery and the cursor write: the cursor
        # must still be where it was, otherwise the retry proves nothing.
        assert core.count_messages() == 1
        assert retry.cursor("sms-native-history:sms") == before
        assert sms_poll(
            retry,
            HistoryGateway(
                [InboxMessage("sms", "signal-sms", "peer", "same text", 1000.0)]
            ),
        ) == 1
        assert core.count_messages() == 1
    finally:
        core.close()


def _run_gmail_signal_child(core_url, signum):
    script = textwrap.dedent(
        """
        import os
        import signal
        import threading

        from universal_userio.gmail_ingress import (
            GmailMessage,
            UserIOIngressClient,
            poll_once,
        )
        from universal_userio.graceful_stop import Stopped, install_stop_signals

        class Reader:
            def poll(self, cursor, *, limit, known_message_ids):
                return [
                    GmailMessage(
                        "signal-gmail",
                        "1",
                        "sender@example.test",
                        "same text",
                    )
                ], "next-cursor"

        class KillingSink(UserIOIngressClient):
            def send(self, account, message):
                super().send(account, message)
                os.kill(
                    os.getpid(),
                    getattr(signal, os.environ["TEST_SIGNAL"]),
                )

        sink = KillingSink(os.environ["CORE_URL"], "synthetic-owner-token")
        sink._mail_account_bindings = {"gmail:test": "gmail-test"}
        stop = threading.Event()
        interruptible = install_stop_signals(stop)
        try:
            with interruptible():
                poll_once(sink, {"test": Reader()}, limit=10)
        except Stopped:
            raise SystemExit(0)
        """
    )
    environment = os.environ.copy()
    environment.update(
        CORE_URL=core_url,
        TEST_SIGNAL=signum,
        PYTHONPATH="src",
    )
    return subprocess.run(
        [sys.executable, "-c", script],
        cwd=".",
        env=environment,
        timeout=10,
    )


@pytest.mark.parametrize(
    ("signum", "returncode"),
    (("SIGTERM", 0), ("SIGKILL", -signal.SIGKILL)),
)
def test_gmail_restart_after_signal_between_delivery_and_cursor_write(
    tmp_path,
    monkeypatch,
    signum,
    returncode,
):
    core = RealCore(tmp_path, monkeypatch)
    try:
        before = UserIOIngressClient(core.url, core.token).cursor("gmail:test")
        owner_id = core.service._store.owner().user_id
        original_cursor = core.service._store.user_preference("source_cursor:gmail", user_id=owner_id)
        child = _run_gmail_signal_child(core.url, signum)
        assert child.returncode == returncode
        assert core.service._store.user_preference("source_cursor:gmail", user_id=owner_id) == original_cursor

        retry = UserIOIngressClient(core.url, core.token)
        retry._mail_account_bindings = {"gmail:test": "gmail-test"}
        assert core.count_messages() == 1
        assert retry.cursor("gmail:test") == before
        assert gmail_poll(
            retry,
            {"test": GmailReader([
                GmailMessage(
                    "signal-gmail",
                    "1",
                    "sender@example.test",
                    "same text",
                )
            ])},
            limit=10,
        ) == 1
        assert core.count_messages() == 1
    finally:
        core.close()


def _run_max_signal_child(core_url, signum):
    script = textwrap.dedent(
        """
        import os
        import signal
        import threading

        from universal_userio.graceful_stop import Stopped, install_stop_signals
        from universal_userio.max_ingress import MaxIngressClient, run_loop

        class FakeMax:
            def __init__(self):
                self.profile = {
                    "profile": {
                        "contact": {
                            "id": "me",
                            "names": [{"name": "Synthetic MAX"}],
                        }
                    }
                }

            def connect(self):
                return {
                    "profile": self.profile["profile"],
                    "chats": [{"id": "chat", "type": "DIALOG"}],
                }

            def chats(self, count=50):
                return [{"id": "chat", "type": "DIALOG"}]

            def contacts(self, ids):
                return []

            def dispatch(self, timeout=1):
                return {
                    "message": {
                        "chatId": "chat",
                        "id": "max-1",
                        "sender": "peer",
                        "text": "same text",
                        "time": 1000,
                    }
                }

            def close(self):
                return None

        class KillingSink(MaxIngressClient):
            def send_max_message(self, **kwargs):
                super().send_max_message(**kwargs)
                os.kill(
                    os.getpid(),
                    getattr(signal, os.environ["TEST_SIGNAL"]),
                )

        sink = KillingSink(
            os.environ["CORE_URL"],
            "synthetic-owner-token",
        )
        stop = threading.Event()
        interruptible = install_stop_signals(stop)
        try:
            with interruptible():
                run_loop(
                    sink,
                    FakeMax(),
                    depth=0,
                    stop=stop,
                )
        except Stopped:
            raise SystemExit(0)
        """
    )
    environment = os.environ.copy()
    environment.update(
        CORE_URL=core_url,
        TEST_SIGNAL=signum,
        PYTHONPATH="src",
    )
    return subprocess.run(
        [sys.executable, "-c", script],
        cwd=".",
        env=environment,
        timeout=10,
    )


def test_max_real_poll_restart_deduplicates_after_delivery(tmp_path, monkeypatch):
    core = RealCore(tmp_path, monkeypatch)
    try:
        child = _run_max_signal_child(core.url, "SIGKILL")
        assert child.returncode == -signal.SIGKILL

        stop = threading.Event()
        retry = MaxIngressClient(core.url, core.token)
        answers = []
        send = retry.send_max_message

        def recorded(**kwargs):
            answer = send(**kwargs)  # raises on any non-2xx answer of /v1/messages
            answers.append(answer)
            return answer

        retry.send_max_message = recorded
        retry_max = FakeMax(stop)
        run_loop(
            retry,
            retry_max,
            depth=0,
            stop=stop,
        )
        # run_loop swallows a failed send, so a count alone cannot show that
        # the repeated request was answered and deduplicated.
        assert len(answers) == 1
        assert retry_max.dispatch_calls >= 1
        assert core.count_messages() == 1
        envelope = message_envelope(
            {
                "id": "max-1",
                "time": 1000,
                "sender": "peer",
                "text": "same text",
            },
            chat_id="chat",
            own_id="me",
        )
        assert envelope["message_id"] == "max-chat-max-1"
    finally:
        core.close()
