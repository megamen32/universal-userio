"""Synthetic tests of the public dispatcher entry and optional presentation URL."""
import importlib
import importlib.util
import os
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[1]
ENTRY = ROOT / "scripts/userio_hermes_dispatcher.py"


def load_entry():
    spec = importlib.util.spec_from_file_location("fixture_hermes_dispatcher", ENTRY)
    module = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = module
    with patch("urllib.request.urlopen", side_effect=AssertionError("network not allowed")):
        spec.loader.exec_module(module)
    return module


dispatcher = load_entry()


class PublicDispatcherSourceTest(unittest.TestCase):
    def test_existing_entry_and_module_exports(self):
        with patch("urllib.request.urlopen", side_effect=AssertionError("network not allowed")):
            module = importlib.import_module("scripts.userio_hermes_dispatcher")
        for entry in (dispatcher, module):
            self.assertTrue(callable(entry.build_dispatcher))
            self.assertTrue(callable(entry.main))
            self.assertTrue(callable(entry.Dispatcher.run_once))
            self.assertTrue(callable(entry.Dispatcher.poll_pending))
            self.assertTrue(callable(entry.Dispatcher.poll_secretary_deep_jobs))
            self.assertTrue(callable(entry.Dispatcher._process_secretary_job))
            self.assertTrue(callable(entry.PendingRequestStore.set_secretary_session))

    def test_optional_session_url_and_durable_identity(self):
        with tempfile.TemporaryDirectory() as d:
            path = str(Path(d) / "fixture.sqlite3")
            store = dispatcher.PendingRequestStore(path)
            store.add_secretary_job(dict(job_id="fixture-job", conversation_id="fixture-chat",
                                         event_seq=1, triage_request_id="fixture-request",
                                         actor="fixture"))
            with patch.dict(os.environ, {"USERIO_HERMES_SESSION_URL_PREFIX": ""}):
                url = dispatcher.AgentHerderFastAgent.session_url("fixture-session")
                self.assertEqual(url, "")
                state = store.set_secretary_session("fixture-job", session_id="fixture-session",
                                                    session_url=url)
            self.assertEqual((state.session_id, state.session_url), ("fixture-session", ""))
            store._connection.close()

            store = dispatcher.PendingRequestStore(path)
            state = store.secretary_job("fixture-job")
            self.assertEqual((state.session_id, state.session_url), ("fixture-session", ""))
            with patch.dict(os.environ, {"USERIO_HERMES_SESSION_URL_PREFIX":
                                         "https://example.invalid/sessions/"}):
                url = dispatcher.AgentHerderFastAgent.session_url("fixture-session")
                self.assertEqual(url, "https://example.invalid/sessions/fast-agent%3Afixture-session")
            state = store.set_secretary_session("fixture-job", session_id="fixture-session",
                                                session_url=url)
            self.assertEqual(state.session_url, url)
            self.assertEqual(store.set_secretary_session("fixture-job", session_id="fixture-session",
                                                        session_url="").session_url, url)
            with self.assertRaises(RuntimeError):
                store.set_secretary_session("fixture-job", session_id="different-session", session_url="")
            with self.assertRaises(RuntimeError):
                store.set_secretary_session("fixture-job", session_id="fixture-session",
                                            session_url="https://example.invalid/different")
            with self.assertRaises(ValueError):
                store.set_secretary_session("fixture-job", session_id="", session_url=url)
            self.assertEqual(store.secretary_job("fixture-job").session_url, url)
            store._connection.close()

    def test_empty_presentation_is_omitted_from_existing_progress_payload(self):
        class FakeHttp:
            def __init__(self):
                self.calls = []
            def request(self, method, path, payload):
                self.calls.append((method, path, payload))
                return {"ok": True, "job": {"job_id": "fixture-job", "status": "running",
                                             "worker_id": "fixture-worker",
                                             "session_id": "fixture-session"}}
        http = FakeHttp()
        client = dispatcher.UserIOSecretaryDeepJobs(http)
        result = client.progress("fixture-job", "running", worker_id="fixture-worker",
                                 session_id="fixture-session", session_url="")
        self.assertTrue(result["ok"])
        self.assertEqual(http.calls[0][2], {"phase": "running", "worker_id": "fixture-worker",
                                            "session_id": "fixture-session"})
        self.assertEqual(len(http.calls), 1)


    def test_running_secretary_job_with_revoked_chat_reconciles_without_result(self):
        from types import SimpleNamespace
        from unittest.mock import Mock
        with tempfile.TemporaryDirectory() as d:
            store = dispatcher.PendingRequestStore(str(Path(d) / "fixture.sqlite3"))
            job = dict(job_id="fixture-job", conversation_id="fixture-chat", event_seq=1,
                       triage_request_id="fixture-request", actor="fixture", status="running",
                       worker_id="fixture-worker", session_id="fixture-session",
                       session_url="https://example.invalid/session")
            store.add_secretary_job(job)
            claims = Mock()
            claims.worker_id = "fixture-worker"
            claims.claim.return_value = None
            triage = Mock()
            triage.deep.side_effect = PermissionError("private source detail")
            jobs = Mock()
            jobs.get.return_value = job
            herder = Mock()
            herder.poll.side_effect = [None, SimpleNamespace(
                session_id="fixture-session", text="private analysis")]
            worker = dispatcher.Dispatcher(claims, triage, Mock(), store, herder, deep_jobs=jobs)

            worker.run_once()
            self.assertEqual(store.deep_lane_owner(), ("web", "fixture-job"))
            self.assertEqual(herder.poll.call_count, 1)
            worker.run_once()
            self.assertEqual(herder.poll.call_count, 2)
            self.assertIsNone(store.deep_lane_owner())
            self.assertIsNone(store.secretary_job("fixture-job"))
            herder.start.assert_not_called()
            self.assertEqual(jobs.progress.call_args.args[1], "failed")
            self.assertFalse(jobs.progress.call_args.kwargs["result"])
            self.assertNotIn("private", str(jobs.progress.call_args))
            store._connection.close()


    def test_running_secretary_job_reconciles_actual_http_policy_refusal_only(self):
        from http.server import ThreadingHTTPServer
        from threading import Thread
        from types import SimpleNamespace
        from unittest.mock import Mock
        from universal_userio.contracts import InboxMessage
        from universal_userio.http_api import handler
        from universal_userio.service import UserIOService
        from universal_userio.store import SQLiteUserIOStore

        with tempfile.TemporaryDirectory() as d:
            user_store = SQLiteUserIOStore(Path(d) / "userio.sqlite3")
            pending = dispatcher.PendingRequestStore(str(Path(d) / "pending.sqlite3"))
            generator = Mock()
            generator.generate.return_value = []
            outbox = Mock()
            outbox.send_reply.side_effect = AssertionError("provider effects forbidden")
            service = UserIOService(user_store, generator, outbox)
            conversation, _ = service.receive(
                InboxMessage("telegram", "42:1", "fixture-sender", "private source",
                             1.0, conversation_kind="direct"), route_id="telegram",
            )
            event_seq = user_store.workspace_events()["events"][0]["seq"]
            user_store.set_workspace_chat_rule(
                conversation_id=conversation, action="ignore", reason="fixture revocation",
            )
            server = ThreadingHTTPServer(("127.0.0.1", 0), handler(service, token="fixture-service-token"))
            thread = Thread(target=server.serve_forever, daemon=True)
            thread.start()
            try:
                triage = dispatcher.UserIOTriage(dispatcher.JsonHttp(
                    f"http://127.0.0.1:{server.server_port}", token="fixture-service-token",
                ))
                with self.assertRaises(dispatcher.JsonHttpError) as caught:
                    triage.deep(event_seq, "fixture-request", "fixture")
                self.assertEqual(caught.exception.status, 409)
                self.assertIn("workspace policy no longer allows this chat", str(caught.exception))

                job = dict(job_id="fixture-job", conversation_id=conversation, event_seq=event_seq,
                           triage_request_id="fixture-request", actor="fixture", status="running",
                           worker_id="fixture-worker", session_id="fixture-session",
                           session_url="https://example.invalid/session")
                pending.add_secretary_job(job)
                claims = Mock()
                claims.worker_id = "fixture-worker"
                claims.claim.return_value = None
                jobs = Mock()
                jobs.get.return_value = job
                herder = Mock()
                herder.poll.side_effect = [None, SimpleNamespace(
                    session_id="fixture-session", text="private analysis")]
                worker = dispatcher.Dispatcher(claims, triage, Mock(), pending, herder, deep_jobs=jobs)

                # Other 409 from the same real HTTP handler is not a revocation.
                for detail in ("fixture unrelated conflict",
                               "workspace policy no longer allows this chat: unrelated"):
                    with self.subTest(detail=detail), patch.object(
                        service, "deep_workspace_triage", side_effect=PermissionError(detail),
                    ):
                        worker.run_once()
                        herder.poll.assert_not_called()
                        jobs.progress.assert_not_called()
                        self.assertEqual(pending.deep_lane_owner(), ("web", "fixture-job"))

                worker.run_once()
                self.assertEqual(pending.deep_lane_owner(), ("web", "fixture-job"))
                self.assertEqual(herder.poll.call_count, 1)
                worker.run_once()
                self.assertEqual(herder.poll.call_count, 2)
                self.assertIsNone(pending.deep_lane_owner())
                self.assertIsNone(pending.secretary_job("fixture-job"))
                herder.start.assert_not_called()
                self.assertEqual(jobs.progress.call_args.args[1], "failed")
                self.assertFalse(jobs.progress.call_args.kwargs["result"])
                self.assertNotIn("private", str(jobs.progress.call_args))
                outbox.send_reply.assert_not_called()
            finally:
                server.shutdown()
                server.server_close()
                thread.join(timeout=2)
                pending._connection.close()
                user_store.close()


if __name__ == "__main__":
    unittest.main()
