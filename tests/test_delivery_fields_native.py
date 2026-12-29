"""Frozen receipt presentation plus actual prepare/replayed approval paths."""
import json
import os
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

from universal_userio.contracts import InboxMessage
from universal_userio.delivery_receipt import delivery_fields
from universal_userio.mcp_dispatch import UserIOToolDispatcher
from universal_userio.mcp_surface import UserIOMcpSurface
from universal_userio.service import UserIOService
from universal_userio.store import SQLiteUserIOStore

ROWS = json.loads((Path(__file__).resolve().parents[1] /
    "rust/userio-core/tests/fixtures/delivery_fields_v1.json").read_text())
GMAIL = "himalaya:test:draft_web_1:example@fixture.invalid:saved"

def reference_evaluator(seen):
    def evaluate(raw):
        request = json.loads(raw)
        seen.append(request)
        assert request["operation"] == "delivery.present_receipt"
        result = delivery_fields(request["input"]["receipt"])
        return json.dumps({"version":1,"request_id":request["request_id"],
                           "ok":True,"result":result}).encode()
    return evaluate

class Generator:
    def propose(self, *_args, **_kwargs):
        return ""

class ForbiddenOutbox:
    def send(self, *_args, **_kwargs):
        raise AssertionError("receipt presentation cannot send")
    send_reply = send

class DeliveryFieldsNative(unittest.TestCase):
    def test_frozen_python_results(self):
        for row in ROWS:
            self.assertEqual(delivery_fields(row["receipt"]), row["expected"], row["id"])

    def check_selected(self, evaluator):
        for row in ROWS:
            self.assertEqual(delivery_fields(row["receipt"], evaluator=evaluator),
                             row["expected"], row["id"])

    def test_selected_boundary(self):
        seen = []
        self.check_selected(reference_evaluator(seen))
        self.assertTrue(seen)

    def test_malformed_native_result_is_unknown(self):
        def bad(_):
            return b"invalid"
        self.assertEqual(delivery_fields(GMAIL, evaluator=bad), delivery_fields(""))

    def check_consumers(self, evaluator, *, accepted=True):
        with TemporaryDirectory() as path:
            store = SQLiteUserIOStore(Path(path) / "userio.sqlite3")
            service = UserIOService(store, Generator(), ForbiddenOutbox())
            user = store.default_user_id
            store.register_account(account_id="gmail-test", provider="gmail", display_name="owner@fixture.invalid",
                enabled=True, can_read=True, can_reply=True, credential_ref="himalaya:test", user_id=user)
            conversation, _ = service.receive(InboxMessage("gmail:test","gmail-fixture",
                "person@fixture.invalid","fixture",10.0),route_id="gmail",account_ref="gmail-test")
            surface = UserIOMcpSurface(store, service)
            store._core_read_evaluator = evaluator
            prepared = surface.dispatch("userio.messages.prepare", {
                "conversation_id":conversation,"text":"prepared fixture",
                "request_id":"delivery-native-fixture-0001"})
            self.assertTrue(prepared["ok"], prepared)
            self.assertEqual(prepared["delivery_status"], "unknown")
            draft = prepared["draft_id"]
            # An exact stored receipt simulates a previously approved draft.
            # Both outer paths must replay it without calling any sender.
            store.approve(draft,GMAIL,user_id=user)
            arguments = {"draft_id":draft,"confirm":True,"expected_text":"prepared fixture",
                         "expected_chat_id":conversation,"expected_attachments":[]}
            native_dispatcher = UserIOToolDispatcher(store, service)
            for result in (surface.dispatch("userio.messages.send", arguments),
                native_dispatcher.dispatch("userio.messages.send", arguments,principal=surface._principal)):
                self.assertTrue(result["ok"], result)
                self.assertFalse(result["sent"])
                self.assertEqual(result["delivery_status"], "smtp_accepted" if accepted else "unknown")
                self.assertEqual(result["message_id"], "example@fixture.invalid" if accepted else None)
                self.assertFalse(result["retry_allowed"])
                self.assertEqual(result["receipt"],GMAIL)

    def test_actual_consumers_use_selected_core(self):
        calls = []
        self.check_consumers(reference_evaluator(calls))
        self.assertEqual([req["input"]["receipt"] for req in calls],["",GMAIL,GMAIL])

    def test_bad_presentation_never_retries_an_existing_approval(self):
        self.check_consumers(lambda _: b"invalid", accepted=False)

    @unittest.skipUnless(os.environ.get("USERIO_TEST_NATIVE_CORE")=="1","compiled extension gate")
    def test_compiled_parity(self):
        import _userio_core
        self.check_selected(_userio_core.evaluate)
        self.check_consumers(_userio_core.evaluate)
