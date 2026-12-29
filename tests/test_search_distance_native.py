"""Golden bounded search distance and actual message/conversation ranking."""
import json
import os
import sys
from pathlib import Path
from tempfile import TemporaryDirectory
from types import SimpleNamespace
import unittest
from unittest.mock import patch

from universal_userio.contracts import InboxMessage
from universal_userio.search import _distance, search_conversations, search_messages
from universal_userio.service import UserIOService
from universal_userio.store import SQLiteUserIOStore
from universal_userio.source_projection import canonical_author, canonical_source

ROWS = json.loads((Path(__file__).resolve().parents[1] /
    "rust/userio-core/tests/fixtures/search_distance_v1.json").read_text())


def reference_evaluator(seen):
    def evaluate(raw):
        req = json.loads(raw)
        seen.append(req)
        operation, value = req["operation"], req["input"]
        if operation == "search.edit_distance":
            result = {"distance": _distance(value["a"], value["b"], value["maximum"])}
        elif operation == "message.project_author":
            result = canonical_author(**value["author"], routing=value["routing"])
        elif operation == "message.project_source":
            result = canonical_source(**value["source"], routing=value["routing"])
        else:
            raise AssertionError(operation)
        return json.dumps({"version":1,"request_id":req["request_id"],"ok":True,
            "result":result}, ensure_ascii=False).encode()
    return evaluate


class TestSearchDistanceNative(unittest.TestCase):
    def test_python_reference(self):
        for row in ROWS:
            self.assertEqual(_distance(row["a"], row["b"], row["maximum"]), row["distance"], row["id"])

    def test_selected_goldens(self):
        seen = []
        evaluate = reference_evaluator(seen)
        for row in ROWS:
            self.assertEqual(_distance(row["a"], row["b"], row["maximum"], evaluator=evaluate),
                             row["distance"], row["id"])
        self.assertTrue(any(req["operation"] == "search.edit_distance" for req in seen))

    def check_actual_searches(self, evaluate):
        with TemporaryDirectory() as tmp, patch.dict(os.environ, {"USERIO_CORE_READ_VALIDATION":"python",
                "USERIO_CONNECTORS_V1":"[]"}, clear=True):
            store = SQLiteUserIOStore(Path(tmp) / "fixture.sqlite")
            service = UserIOService(store, object(), object())
            for i, text in enumerate(("архипилаг", "архипелаг", "архипеалг", "не связано")):
                service.receive(InboxMessage("sms", str(i), "contact-"+str(i), text, float(i+1)),
                                route_id="sms")
            other, _ = store.create_user("second-owner-fixture", "fixture-password-123")
            def searches():
                return (
                    search_conversations(store,"архипелаг",match_type="fuzzy"),
                    search_messages(store,"архипелаг",match_type="all")["results"],
                    search_conversations(store,"архипелаг",user_id=other.user_id),
                    search_messages(store,"архипелаг",user_id=other.user_id)["results"],
                )
            baseline = searches()
            self.assertTrue(baseline[0])
            self.assertTrue(any(item["match_type"] == "fuzzy" for item in baseline[1]))
            self.assertEqual(baseline[2:], ([], []))
            with patch.dict(os.environ, {"USERIO_CORE_READ_VALIDATION":"rust"}), \
                 patch.dict(sys.modules, {"_userio_core":SimpleNamespace(evaluate=evaluate)}):
                native = UserIOService(store, object(), object())
            self.assertIs(native.connector_registry.read_evaluator, evaluate)
            self.assertEqual(searches(), baseline)
            store.close()

    def test_real_searches_use_selected_evaluator(self):
        seen = []
        self.check_actual_searches(reference_evaluator(seen))
        operations = [req["operation"] for req in seen]
        self.assertIn("search.edit_distance", operations)
        self.assertIn("message.project_author", operations)

    def test_invalid_selected_result_does_not_fall_back(self):
        from universal_userio.rust_core_binding import CoreBindingError
        def invalid(raw):
            req = json.loads(raw)
            return json.dumps({"version":1,"request_id":req["request_id"],"ok":True,
                "result":{"distance":True}}).encode()
        with self.assertRaises(CoreBindingError):
            _distance("abc", "acb", 1, evaluator=invalid)

    @unittest.skipUnless(os.environ.get("USERIO_TEST_NATIVE_CORE") == "1", "compiled extension gate")
    def test_compiled_extension_parity(self):
        import _userio_core
        for row in ROWS:
            self.assertEqual(_distance(row["a"], row["b"], row["maximum"], evaluator=_userio_core.evaluate),
                             row["distance"], row["id"])
        self.check_actual_searches(_userio_core.evaluate)
