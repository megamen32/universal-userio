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
from universal_userio.search import _distance, _fuzzy_score, _fts_terms, search_conversations, search_messages
from universal_userio.service import UserIOService
from universal_userio.store import SQLiteUserIOStore
from universal_userio.source_projection import canonical_author, canonical_source

ROWS = json.loads((Path(__file__).resolve().parents[1] /
    "rust/userio-core/tests/fixtures/search_distance_v1.json").read_text())


FUZZY_ROWS = json.loads((Path(__file__).resolve().parents[1] /
    "rust/userio-core/tests/fixtures/search_fuzzy_score_v1.json").read_text())


FTS_ROWS = json.loads((Path(__file__).resolve().parents[1] /
    "rust/userio-core/tests/fixtures/search_fts_terms_v1.json").read_text())


def legacy_fts_terms(tokens):
    # Original duplicated lexical parameter construction. SQL scope and
    # instr(token) predicates remain at the existing caller.
    quoted = lambda token: '"' + token.replace('"', '""') + '"'
    indexed = [token for token in tokens if len(token) >= 3]
    trigrams = set()
    for token in tokens:
        if len(token) >= 6:
            trigrams.update(token[index:index + 3] for index in range(len(token) - 2))
    return ' AND '.join(map(quoted, indexed)), ' OR '.join(map(quoted, sorted(trigrams)))


def legacy_score(tokens, exact, words):
    # Independent frozen pre-cutover candidate scoring, not the new wrapper.
    score = 0
    for token, matched in zip(tokens, exact):
        if matched:
            continue
        maximum = 2 if len(token) >= 9 else 1
        if len(token) < 4:
            score = 99
            break
        best = min((_distance(token, word, maximum) for word in set(words)
                    if abs(len(word) - len(token)) <= maximum), default=99)
        if best > maximum:
            score = 99
            break
        score += best
    return score if score not in (0, 99) else None


def reference_evaluator(seen):
    def evaluate(raw):
        req = json.loads(raw)
        seen.append(req)
        operation, value = req["operation"], req["input"]
        if operation == "search.edit_distance":
            result = {"distance": _distance(value["a"], value["b"], value["maximum"])}
        elif operation == "search.fts_terms":
            exact, fuzzy = legacy_fts_terms(value["tokens"])
            result = {"exact":exact,"fuzzy":fuzzy}
        elif operation == "search.fuzzy_score":
            result = {"score": legacy_score(value["tokens"], value["exact"], value["words"])}
        elif operation == "limits.resolve":
            # The combined semantic coverage path resolves its default limits
            # through the same selected binder, separately from ranking.
            from universal_userio.limits import Limits
            assert value == {"saved":{},"environment":{}}
            defaults = Limits()
            result = {"limits":{name:hex(getattr(defaults,name)) for name in defaults.__dataclass_fields__}}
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

    def check_fts_goldens(self, evaluate=None):
        for row in FTS_ROWS:
            expected = row["exact"], row["fuzzy"]
            self.assertEqual(legacy_fts_terms(row["tokens"]), expected, row["id"])
            self.assertEqual(_fts_terms(row["tokens"], evaluator=evaluate), expected, row["id"])

    def test_fts_terms_reference_and_selected_goldens(self):
        self.check_fts_goldens()
        seen = []
        self.check_fts_goldens(reference_evaluator(seen))
        self.assertEqual(len(seen), len(FTS_ROWS))
        self.assertEqual({row["operation"] for row in seen}, {"search.fts_terms"})

    def test_invalid_fts_result_does_not_fallback_or_drop_match(self):
        from universal_userio.rust_core_binding import CoreBindingError
        for result in ({"exact":"","fuzzy":"nonempty"}, {"exact":"nonempty","fuzzy":""},
                       {"exact":True,"fuzzy":"nonempty"}, {"exact":"nonempty","fuzzy":10},
                       {"exact":"nonempty","fuzzy":"nonempty","extra":0}, {},
                       {"exact":None,"fuzzy":None}):
            def invalid(raw):
                req = json.loads(raw)
                return json.dumps({"version":1,"request_id":req["request_id"],"ok":True,
                                   "result":result}).encode()
            with self.subTest(result=result), self.assertRaises(CoreBindingError):
                _fts_terms(["abcdef"], evaluator=invalid)
        for result in ({"exact":"nonempty","fuzzy":""},{"exact":"","fuzzy":"nonempty"}):
            def invalid(raw):
                req = json.loads(raw)
                return json.dumps({"version":1,"request_id":req["request_id"],"ok":True,
                                   "result":result}).encode()
            with self.subTest(result=result), self.assertRaises(CoreBindingError):
                _fts_terms(["ab"], evaluator=invalid)

    def check_fuzzy_goldens(self, evaluate=None):
        for row in FUZZY_ROWS:
            self.assertEqual(_fuzzy_score(row["tokens"], row["text"], row["words"], evaluator=evaluate),
                             row["score"], row["id"])
            self.assertEqual(legacy_score(row["tokens"], [t in row["text"] for t in row["tokens"]],
                                          row["words"]), row["score"], row["id"])

    def test_fuzzy_candidate_reference_and_selected_goldens(self):
        self.check_fuzzy_goldens()
        seen = []
        self.check_fuzzy_goldens(reference_evaluator(seen))
        self.assertEqual(len(seen), len(FUZZY_ROWS))
        self.assertEqual({row["operation"] for row in seen}, {"search.fuzzy_score"})

    def test_single_candidate_command_replaces_per_word_distance_crossings(self):
        words = ["alpha"[:-1] + chr(code) for code in range(ord("b"), ord("z") + 1)]
        words += ["unrelated-long-private-fixture", "alpah", "alpah"]
        seen = []
        self.assertEqual(_fuzzy_score(["alpha"], " ".join(words), words,
                                     evaluator=reference_evaluator(seen)), 1)
        self.assertEqual(len(seen), 1)
        self.assertEqual(seen[0]["operation"], "search.fuzzy_score")
        candidates = seen[0]["input"]["words"]
        self.assertEqual(len(candidates), 26)
        self.assertNotIn("unrelated-long-private-fixture", candidates)

    def test_invalid_fuzzy_score_rejected_without_fallback(self):
        from universal_userio.rust_core_binding import CoreBindingError
        for result in ({"score": True}, {"score": 0}, {"score": 99}, {"score": 3},
                       {"score": -1}, {"score": "1"}, {}, {"score": 1, "extra": 0}):
            def invalid(raw):
                req = json.loads(raw)
                return json.dumps({"version":1,"request_id":req["request_id"],"ok":True,
                                   "result":result}).encode()
            with self.subTest(result=result), self.assertRaises(CoreBindingError):
                _fuzzy_score(["alpha"], "alpah", ["alpah"], evaluator=invalid)

    def check_actual_searches(self, evaluate):
        with TemporaryDirectory() as tmp, patch.dict(os.environ, {"USERIO_CORE_READ_VALIDATION":"python",
                "USERIO_CONNECTORS_V1":"[]"}, clear=True):
            store = SQLiteUserIOStore(Path(tmp) / "fixture.sqlite")
            service = UserIOService(store, object(), object())
            for i, text in enumerate(("АРХИПИЛАГ!", "архипелаг", "архипеалг", "не связано")):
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
            # The ranked index matches normalized text, not the raw body;
            # selected scoring must preserve the new long-history behavior.
            self.assertTrue(any(item["match_type"] == "fuzzy"
                                and "АРХИПИЛАГ!" in item["snippet"] for item in baseline[1]))
            self.assertEqual(baseline[2:], ([], []))
            cid = baseline[0][0]["id"]
            def scoped():
                return (search_messages(store,"архипелаг",conversation_ids=(cid,))["results"],
                        search_messages(store,"архипелаг",conversation_ids=("unowned-fixture",))["results"],
                        search_messages(store,"архипелаг",account_ref="nonexistent-fixture")["results"])
            expected_scope = scoped()
            self.assertTrue(expected_scope[0])
            self.assertEqual(expected_scope[1:], ([], []))
            with patch.dict(os.environ, {"USERIO_CORE_READ_VALIDATION":"rust"}), \
                 patch.dict(sys.modules, {"_userio_core":SimpleNamespace(evaluate=evaluate)}):
                native = UserIOService(store, object(), object())
            self.assertIs(native.connector_registry.read_evaluator, evaluate)
            self.assertEqual(searches(), baseline)
            self.assertEqual(scoped(), expected_scope)
            store.close()

    def test_real_searches_use_selected_evaluator(self):
        seen = []
        self.check_actual_searches(reference_evaluator(seen))
        operations = [req["operation"] for req in seen]
        self.assertEqual(operations.count("search.fts_terms"), 7)
        self.assertIn("search.fuzzy_score", operations)
        self.assertNotIn("search.edit_distance", operations)
        self.assertIn("message.project_author", operations)
        self.assertIn("limits.resolve", operations)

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
        from universal_userio.search import _selected_query_native_fuzzy_score
        self.assertIsNotNone(_selected_query_native_fuzzy_score(_userio_core.evaluate))
        for row in ROWS:
            self.assertEqual(_distance(row["a"], row["b"], row["maximum"], evaluator=_userio_core.evaluate),
                             row["distance"], row["id"])
        self.check_fts_goldens(_userio_core.evaluate)
        self.check_fuzzy_goldens(_userio_core.evaluate)
        self.check_actual_searches(_userio_core.evaluate)
