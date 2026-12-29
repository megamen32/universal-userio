"""Golden Python context budget and actual selected store/service boundaries."""
import json
import os
import sys
import time
from types import SimpleNamespace
from unittest.mock import patch
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

from universal_userio.store import (SQLiteUserIOStore, _estimated_tokens, _prefix_for_tokens,
                                    _allocate_context_tokens, _select_context_suffix)
from universal_userio.service import UserIOService

ROWS = json.loads((Path(__file__).resolve().parents[1] /
    "rust/userio-core/tests/fixtures/context_budget_v1.json").read_text())
ALLOCATION_ROWS = json.loads((Path(__file__).resolve().parents[1] /
    "rust/userio-core/tests/fixtures/context_allocation_v1.json").read_text())


SUFFIX_ROWS = json.loads((Path(__file__).resolve().parents[1] /
    "rust/userio-core/tests/fixtures/context_suffix_v1.json").read_text())


def legacy_suffix(metadata, token_limit):
    # Frozen pre-cutover metadata eviction and repeated list-framing estimate.
    tokens = [_estimated_tokens(value) for value in metadata]
    start = 0
    while tokens and sum(tokens) + _estimated_tokens("[" + "," * max(0, len(tokens) - 1) + "]") >= token_limit:
        tokens.pop(0)
        start += 1
    available = token_limit - sum(tokens) - _estimated_tokens("[" + "," * max(0, len(tokens) - 1) + "]") if tokens else 0
    return start, available


def golden_evaluator(seen):
    def evaluate(raw):
        req = json.loads(raw)
        seen.append(req)
        operation, value = req["operation"], req["input"]
        if operation == "context.estimate_tokens":
            result = {"tokens": _estimated_tokens(value["text"])}
        elif operation == "context.prefix_tokens":
            result = {"prefix": _prefix_for_tokens(value["text"], value["limit"])}
        elif operation == "context.allocate_tokens":
            result = {"allocations": _allocate_context_tokens(value["needs"], value["available"])}
        elif operation == "context.select_suffix":
            start, available = legacy_suffix(value["metadata"], value["token_limit"])
            result = {"start": start, "available": available}
        else:
            raise AssertionError(operation)
        return json.dumps({"version": 1, "request_id": req["request_id"], "ok": True,
                           "result": result}, ensure_ascii=False).encode()
    return evaluate


class TestContextBudgetNative(unittest.TestCase):
    def test_python_golden(self):
        for row in ROWS:
            self.assertEqual(_estimated_tokens(row["estimate_text"]), row["estimated"], row["id"])
            self.assertEqual(_prefix_for_tokens(row["value"], row["limit"]), row["prefix"], row["id"])

    def test_selected_golden(self):
        seen = []
        evaluate = golden_evaluator(seen)
        for row in ROWS:
            self.assertEqual(_estimated_tokens(row["estimate_text"], evaluator=evaluate), row["estimated"], row["id"])
            self.assertEqual(_prefix_for_tokens(row["value"], row["limit"], evaluator=evaluate), row["prefix"], row["id"])
        self.assertTrue(any(r["operation"] == "context.prefix_tokens" for r in seen))

    def test_allocation_golden_preserves_leftover_rule(self):
        seen = []
        evaluate = golden_evaluator(seen)
        for row in ALLOCATION_ROWS:
            self.assertEqual(_allocate_context_tokens(row["needs"], row["available"]),
                             row["allocations"], row["id"])
            self.assertEqual(_allocate_context_tokens(row["needs"], row["available"], evaluator=evaluate),
                             row["allocations"], row["id"])
        self.assertTrue(any(r["operation"] == "context.allocate_tokens" for r in seen))

    def check_suffix_goldens(self, evaluate=None):
        for row in SUFFIX_ROWS:
            expected = row["start"], row["available"]
            self.assertEqual(legacy_suffix(row["metadata"], row["token_limit"]), expected, row["id"])
            self.assertEqual(_select_context_suffix(row["metadata"], row["token_limit"],
                                                   evaluator=evaluate), expected, row["id"])

    def test_suffix_goldens_and_one_metadata_dispatch(self):
        self.check_suffix_goldens()
        seen = []
        self.check_suffix_goldens(golden_evaluator(seen))
        expected_calls = sum(bool(row["metadata"]) and row["token_limit"] > 0 for row in SUFFIX_ROWS)
        self.assertEqual(len(seen), expected_calls)
        self.assertEqual({r["operation"] for r in seen}, {"context.select_suffix"})
        seen.clear()
        metadata = ['{"body":"","filename":"файл"}'] * 150
        self.assertEqual(_select_context_suffix(metadata, 200, evaluator=golden_evaluator(seen)),
                         legacy_suffix(metadata, 200))
        self.assertEqual(len(seen), 1)
        self.assertEqual(seen[0]["input"]["metadata"], metadata)

    def test_invalid_suffix_reply_does_not_fallback(self):
        from universal_userio.rust_core_binding import CoreBindingError
        for result in (
            {"start": True, "available": 1}, {"start": 0, "available": True},
            {"start": -1, "available": 1}, {"start": 2, "available": 1},
            {"start": 1, "available": 1}, {"start": 0, "available": 0},
            {"start": 0, "available": 3}, {"start": 0, "available": -1},
            {"start": 0, "available": 1, "extra": 0}, {},
        ):
            def invalid(raw):
                req = json.loads(raw)
                return json.dumps({"version":1,"request_id":req["request_id"],"ok":True,
                                   "result":result}).encode()
            with self.subTest(result=result), self.assertRaises(CoreBindingError):
                _select_context_suffix(["abc"], 3, evaluator=invalid)

    def check_store_suffix_boundaries(self, evaluate):
        with TemporaryDirectory() as tmp:
            store = SQLiteUserIOStore(Path(tmp) / "synthetic-boundary.sqlite")
            uid = store.default_user_id
            with store._connection:
                store._connection.execute("""INSERT INTO conversations
                    (user_id,id,conversation_key,route_id,source,sender,updated_at,conversation_kind)
                    VALUES(?,?,?,?,?,?,?,?)""", (uid,"chat","chat","telegram","telegram","fixture",0,"direct"))
                store._connection.executemany("""INSERT INTO messages
                    (user_id,source,message_id,conversation_id,sender,body,received_at)
                    VALUES(?,?,?,?,?,?,?)""", [(uid,"telegram",str(i),"chat","fixture",
                        "synthetic body " + ("abcяé界 " * (40+i)),i) for i in range(3)])
            store.upsert_attachment(source="telegram", message_id="2",
                attachment={"idx":0,"kind":"file","filename":"пример.pdf",
                            "content_type":"application/pdf","size":42}, user_id=uid)
            full = store.bounded_conversation_context("chat", token_limit=8000, message_limit=3)
            self.assertEqual([row["message_id"] for row in full], ["0","1","2"])
            self.assertIn("attachments", full[-1])
            metadata = [json.dumps(row | {"body":"","body_truncated":False},
                ensure_ascii=False,separators=(",",":")) for row in full]
            budgets = {0,1}
            for n in range(1,4):
                strict_boundary = sum(map(_estimated_tokens,metadata[-n:])) + _estimated_tokens("[" + ","*(n-1) + "]")
                budgets.update((strict_boundary-1,strict_boundary,strict_boundary+1))
            baseline = {limit:store.bounded_conversation_context("chat", token_limit=limit, message_limit=3)
                        for limit in sorted(budgets)}
            for limit, rows in baseline.items():
                start, _ = legacy_suffix(metadata,limit)
                self.assertEqual([row["message_id"] for row in rows], [row["message_id"] for row in full[start:]])
            with patch.dict(os.environ, {"USERIO_CORE_READ_VALIDATION":"rust",
                                        "USERIO_CONNECTORS_V1":"[]"},clear=True), \
                 patch.dict(sys.modules, {"_userio_core":SimpleNamespace(evaluate=evaluate)}):
                service = UserIOService(store,object(),object())
            self.assertIs(service.connector_registry.read_evaluator,evaluate)
            for limit, rows in baseline.items():
                self.assertEqual(store.bounded_conversation_context("chat", token_limit=limit, message_limit=3), rows)
            store.close()

    def test_actual_store_suffix_boundary_and_metadata_only_dispatch(self):
        seen = []
        self.check_store_suffix_boundaries(golden_evaluator(seen))
        suffixes = [r for r in seen if r["operation"] == "context.select_suffix"]
        self.assertTrue(suffixes)
        for request in suffixes:
            metadata = [json.loads(item) for item in request["input"]["metadata"]]
            self.assertEqual([row["message_id"] for row in metadata],["0","1","2"])
            self.assertTrue(all(row["body"] == "" and row["body_truncated"] is False for row in metadata))
            self.assertEqual(metadata[-1]["attachments"][0]["filename"],"пример.pdf")

    def check_consumers(self, evaluate):
        with TemporaryDirectory() as tmp:
            store = SQLiteUserIOStore(Path(tmp) / "fixture.sqlite")
            uid = store.default_user_id
            with store._connection:
                store._connection.execute("""INSERT INTO conversations
                    (user_id,id,conversation_key,route_id,source,sender,updated_at,conversation_kind)
                    VALUES(?,?,?,?,?,?,?,?)""", (uid,"chat","chat","telegram","telegram","fixture",0,"direct"))
                store._connection.executemany("""INSERT INTO messages
                    (user_id,source,message_id,conversation_id,sender,body,received_at)
                    VALUES(?,?,?,?,?,?,?)""", [(uid,"telegram",str(i),"chat","fixture","abcяé界 "*250,i) for i in range(3)])
            baseline = store.bounded_conversation_context("chat", token_limit=500, message_limit=2)
            self.assertTrue(baseline)
            with patch.dict(os.environ, {"USERIO_CORE_READ_VALIDATION": "rust",
                                          "USERIO_CONNECTORS_V1": "[]"}, clear=True), \
                 patch.dict(sys.modules, {"_userio_core": SimpleNamespace(evaluate=evaluate)}):
                service = UserIOService(store, object(), object())
            self.assertIs(service.connector_registry.read_evaluator, evaluate)
            self.assertEqual(store.bounded_conversation_context("chat", token_limit=500, message_limit=2), baseline)
            events = [{"seq": 1,"source":"telegram","message_id":"1","sender":"fixture","received_at":0,
                       "body":"abв "*1000}]
            self.assertEqual(UserIOService._bounded_batch(events,500,evaluator=evaluate),
                             UserIOService._bounded_batch(events,500))
            # Maintenance uses the selected evaluator after service composition;
            # initial store construction still has no evaluator.
            store.set_context_settings(summary_token_budget=64)
            long_text = "abcяé界 " * 150
            with store._connection:
                store._connection.execute("""INSERT INTO conversation_summaries
                    (user_id,conversation_id,summary,updated_at) VALUES(?,?,?,?)""",
                    (uid, "chat", long_text, time.time()))
            self.assertEqual(store.maintain_conversation_summaries(), 0)
            retained = store._connection.execute("SELECT summary FROM conversation_summaries").fetchone()[0]
            self.assertEqual(retained, _prefix_for_tokens(long_text, 64))
            store.close()

    def test_real_consumers_use_selected_evaluator(self):
        seen = []
        self.check_consumers(golden_evaluator(seen))
        operations = [r["operation"] for r in seen]
        self.assertEqual(operations.count("context.select_suffix"), 1)
        self.assertIn("context.estimate_tokens", operations)
        self.assertIn("context.prefix_tokens", operations)
        self.assertEqual(operations.count("context.allocate_tokens"), 1)

    def test_malformed_selected_reply_is_not_python_fallback(self):
        from universal_userio.rust_core_binding import CoreBindingError
        def invalid(raw):
            req = json.loads(raw)
            return json.dumps({"version":1,"request_id":req["request_id"],"ok":True,
                "result":{"tokens":True,"prefix":"different"}}).encode()
        with self.assertRaises(CoreBindingError):
            _estimated_tokens("a", evaluator=invalid)
        with self.assertRaises(CoreBindingError):
            _prefix_for_tokens("abc", 1, evaluator=invalid)
        with self.assertRaises(CoreBindingError):
            _allocate_context_tokens([1], 1, evaluator=invalid)

    @unittest.skipUnless(os.environ.get("USERIO_TEST_NATIVE_CORE") == "1", "compiled extension gate")
    def test_compiled_extension_parity(self):
        import _userio_core
        for row in ROWS:
            self.assertEqual(_estimated_tokens(row["estimate_text"], evaluator=_userio_core.evaluate), row["estimated"])
            self.assertEqual(_prefix_for_tokens(row["value"], row["limit"], evaluator=_userio_core.evaluate), row["prefix"])
        for row in ALLOCATION_ROWS:
            self.assertEqual(_allocate_context_tokens(row["needs"], row["available"], evaluator=_userio_core.evaluate),
                             row["allocations"], row["id"])
        self.check_suffix_goldens(_userio_core.evaluate)
        self.check_store_suffix_boundaries(_userio_core.evaluate)
        self.check_consumers(_userio_core.evaluate)
