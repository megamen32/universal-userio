"""Frozen formatting behavior and the real selected draft/forward boundaries."""
import json
import os
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

from universal_userio import draft_formatting
from universal_userio.delivery_receipt import delivery_fields

ROWS = json.loads((Path(__file__).resolve().parents[1] /
    "rust/userio-core/tests/fixtures/draft_formatting_v1.json").read_text())


def reference_evaluator(seen):
    def evaluate(raw):
        req = json.loads(raw)
        seen.append(req)
        data = req["input"]
        if req["operation"] == "draft.normalize_spans":
            result = {"spans": draft_formatting.normalize(data["text"], data["entities"])}
        elif req["operation"] == "delivery.present_receipt":
            result = delivery_fields(data["receipt"])
        else:
            raise AssertionError(f"unexpected pure operation: {req['operation']}")
        return json.dumps({"version": 1, "request_id": req["request_id"], "ok": True,
                           "result": result}, ensure_ascii=False).encode()
    return evaluate


class DraftFormattingNative(unittest.TestCase):
    def test_frozen_python_results(self):
        for row in ROWS:
            self.assertEqual(draft_formatting.normalize(row["text"], row["entities"], shift=row["shift"]),
                             row["expected"], row["id"])

    def check_selected(self, evaluator):
        for row in ROWS:
            self.assertEqual(draft_formatting.normalize(row["text"], row["entities"], shift=row["shift"],
                                                       evaluator=evaluator), row["expected"], row["id"])

    def test_selected_results_and_wire(self):
        calls = []
        self.check_selected(reference_evaluator(calls))
        # Invalid shapes may be rejected at the Python serialization boundary.
        self.assertTrue(calls)
        self.assertTrue(any(req["input"]["text"] == "😀a" for req in calls))
        self.assertEqual(draft_formatting.for_body("\t\u00a0😀a", "😀a",
            [{"type":"bold","offset":4,"length":1}], evaluator=reference_evaluator([])),
            [{"type":"bold","offset":2,"length":1}])
        for req in calls:
            self.assertTrue(any(req["input"] == {"text": row["text"], "entities": row["native_entities"]}
                                for row in ROWS), req["input"])

    def test_optional_style_never_turns_binding_failure_into_failed_draft(self):
        def malformed(_):
            return b"invalid"
        self.assertEqual(draft_formatting.normalize("abc", [{"type":"bold","offset":0,"length":1}],
                                                   evaluator=malformed), [])

    def check_consumers(self, evaluator):
        # Existing real MCP surface and fake provider tests; no actual provider or sender.
        from test_draft_formatting import world, send, SPANS, TEXT, GROUP
        calls = []

        def observed(raw):
            calls.append(json.loads(raw))
            return evaluator(raw)

        with TemporaryDirectory() as path:
            surface, connector, chat = world(Path(path), ["history_page","reply","reconcile","forward","formatting"])
            surface._store._core_read_evaluator = observed
            draft = send(surface, chat, entities=SPANS)
            self.assertEqual(draft["entities"], SPANS)
            self.assertEqual(connector.sent[0]["entities"], SPANS)
            self.assertEqual(connector.sent[0]["peer_ref"], GROUP)
            stored = surface._store.draft(draft["draft_id"])
            self.assertEqual((stored.status, stored.receipt), ("approved", "10540"))
            result = surface.dispatch("userio.messenger.account_write", {
                "account_ref":"telegram:1","operation":"forward","confirm":True,"peer_ref":GROUP,
                "request_id":"r"*32,"text":TEXT,"entities":SPANS,
                "original":{"peer_ref":GROUP,"message_ref":"10320"}})
            self.assertTrue(result["ok"])
            self.assertEqual(connector.sent[-1]["entities"], SPANS)
            self.assertEqual(len(connector.sent), 2)
        self.assertEqual(
            [call["input"] for call in calls if call["operation"] == "draft.normalize_spans"],
            [{"text": TEXT, "entities": SPANS}] * 2,
        )
        self.assertEqual(
            [call["input"] for call in calls if call["operation"] == "delivery.present_receipt"],
            [{"receipt": ""}, {"receipt": "10540"}],
        )

    def test_real_consumers_use_selected_core(self):
        self.check_consumers(reference_evaluator([]))

    @unittest.skipUnless(os.environ.get("USERIO_TEST_NATIVE_CORE")=="1","compiled extension gate")
    def test_compiled_extension_parity(self):
        import _userio_core
        self.check_selected(_userio_core.evaluate)
        self.check_consumers(_userio_core.evaluate)
