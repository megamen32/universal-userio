"""Synthetic actual ChatGPT Web read callsite; no credentials, provider or DB."""
import ast
import json
from collections.abc import Mapping
from pathlib import Path
from types import SimpleNamespace
from typing import Any
import unittest
import urllib.parse
import uuid

ROOT = Path(__file__).resolve().parents[1]
ADAPTER = ROOT / "src/universal_userio/adapters.py"
BINDING = ROOT / "src/universal_userio/rust_core_binding.py"


def fixture_export():
    def node(role, created, parts):
        return {"message": {"author": {"role": role}, "create_time": created,
                            "content": {"parts": parts}}}
    return {"title": "Synthetic", "mapping": {
        "later": node("assistant", 3, [" \x1cAlpha", {"content_type": "image"}, "tail\u0085"]),
        "system": node("system", 0, ["not displayed"]),
        "early": node("user", 1, ["😀" * 8001]),
        "invalid-node": None,
        "empty": node("assistant", 4, [" \x1d\u0085 "]),
        "placeholder": node("assistant", 2, [{}, {"content_type": False}]),
    }}


def load_caller(export, evaluator):
    calls = []
    def request(user, slug, url):
        assert (user, slug) == ("fixture-user", "fixture-account")
        assert url.endswith("/fixture-chat")
        calls.append("read")
        return export
    namespace = dict(json=json, uuid=uuid, urllib=urllib, Mapping=Mapping, Any=Any,
                     AdapterNotSupported=RuntimeError,
                     _chatgpt_request=request,
                     _chatgpt_require_configured=lambda _: None,
                     _chatgpt_resolve_account=lambda *_: "fixture-account")
    binding = ast.parse(BINDING.read_text())
    defs = [node for node in binding.body if getattr(node, "name", None) in
            {"CoreBindingError", "evaluate_result", "store_read_evaluator"}]
    exec(compile(ast.Module(body=defs,type_ignores=[]), str(BINDING), "exec"),namespace)
    source = ast.parse(ADAPTER.read_text())
    cls = next(node for node in source.body if isinstance(node,ast.ClassDef)
               and node.name=="ChatGPTWebChannelAdapter")
    read = next(node for node in cls.body if isinstance(node,ast.FunctionDef) and node.name=="read")
    read.name = "read_chat"
    functions = [node for node in source.body if getattr(node,"name",None) in
                 {"_chatgpt_conversation","_chatgpt_project_body"}]
    exec(compile(ast.Module(body=[*functions,read],type_ignores=[]),str(ADAPTER),"exec"),namespace)
    holder = SimpleNamespace(_username="fixture-user",
                             _store=SimpleNamespace(_core_read_evaluator=evaluator))
    return lambda: namespace["read_chat"](holder,chat_id="fixture-chat"), calls, namespace["CoreBindingError"]


class Runtime(unittest.TestCase):
    def test_selected_body_projection_matches_actual_legacy_read(self):
        export=fixture_export()
        read,legacy_calls,_=load_caller(export,None)
        legacy=read()
        self.assertEqual(legacy_calls,["read"])
        self.assertIs(legacy["chat"]["mapping"],export["mapping"])
        self.assertEqual([m["node_id"] for m in legacy["chat"]["messages"]],
                         ["early","placeholder","later"])
        self.assertEqual([m["text"] for m in legacy["chat"]["messages"]],
                         ["😀"*8000,"[None] [False]","Alpha [image] tail"])
        seen=[]
        def evaluate(raw):
            request=json.loads(raw)
            self.assertEqual(request["operation"],"chatgpt.project_body")
            self.assertEqual(set(request["input"]),{"parts"})
            parts=request["input"]["parts"]
            self.assertTrue(all(set(p) in ({"text"},{"content_type"}) for p in parts))
            seen.append(parts)
            body=" ".join(p["text"] if "text" in p else "["+p["content_type"]+"]" for p in parts).strip()[:8000]
            return json.dumps(dict(version=1,request_id=request["request_id"],ok=True,
                                   result=body)).encode()
        selected,selected_calls,_=load_caller(export,evaluate)
        actual=selected()
        self.assertEqual(actual,legacy)
        self.assertEqual(selected_calls,["read"])
        self.assertEqual(len(seen),4)
        self.assertEqual(seen[0],[{"text":" \x1cAlpha"},{"content_type":"image"},{"text":"tail\u0085"}])

    def test_invalid_selected_result_has_no_python_fallback(self):
        for result in (None,{"text":"invented"},"x"*8001):
            def evaluate(raw):
                request=json.loads(raw)
                return json.dumps(dict(version=1,request_id=request["request_id"],ok=True,
                                       result=result)).encode()
            read,calls,error=load_caller(fixture_export(),evaluate)
            with self.assertRaises(error):
                read()
            self.assertEqual(calls,["read"])

    def test_selected_exception_propagates_without_extra_effect(self):
        def evaluate(_):
            raise RuntimeError("fixture rejection")
        read,calls,error=load_caller(fixture_export(),evaluate)
        with self.assertRaises(error):
            read()
        self.assertEqual(calls,["read"])


if __name__ == "__main__":
    unittest.main()
