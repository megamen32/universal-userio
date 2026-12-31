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


if __name__ == "__main__":
    unittest.main()
