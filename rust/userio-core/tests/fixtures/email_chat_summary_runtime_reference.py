"""Synthetic actual EmailChannel.list_chats caller, no provider or compiled module."""
import ast
import asyncio
from dataclasses import dataclass
from pathlib import Path
import unittest

ROOT = Path(__file__).resolve().parents[4]
SOURCE = ROOT / "src/universal_userio/channels/email.py"

@dataclass
class ChatSummary:
    id: str
    title: str
    username: None
    kind: str
    unread_count: int

class CoreBindingError(Exception):
    pass

class FakeTransport:
    def __init__(self, rows):
        self.rows, self.calls = rows, []
    def fetch(self, *, limit):
        self.calls.append(limit)
        return self.rows

def summary(sender):
    return dict(id=sender, title=sender, username=None, kind="dm", unread_count=0)

DEFAULT = object()

def invoke(rows, evaluator, evaluate, select=None):
    tree = ast.parse(SOURCE.read_text())
    cls = next(node for node in tree.body if isinstance(node, ast.ClassDef)
               and node.name == "EmailChannel")
    method = next(node for node in cls.body if isinstance(node, ast.AsyncFunctionDef)
                  and node.name == "list_chats")
    helpers = [node for node in tree.body if isinstance(node, ast.FunctionDef)
               and node.name == "_native_email_chat_summaries"]
    marker = object()
    ns = dict(asyncio=asyncio, ChatSummary=ChatSummary, _CONFIGURED_PROJECTION=marker,
              CoreBindingError=CoreBindingError, evaluate_result=evaluate,
              configured_read_evaluator=select)
    # The helper imports the real ABI bridge in production; replace only this
    # import in the isolated AST with the synthetic equivalent.
    for node in ast.walk(method):
        if isinstance(node, ast.If):
            node.body = [part for part in node.body if not isinstance(part, ast.ImportFrom)]
    for helper in helpers:
        helper.body = [node for node in helper.body if not isinstance(node, ast.ImportFrom)]
    exec(compile(ast.Module(body=helpers+[method],type_ignores=[]),str(SOURCE),"exec"),ns)
    class Holder: pass
    holder=Holder()
    holder._transport=FakeTransport(rows)
    holder._projection_evaluator=marker if evaluator is DEFAULT else evaluator
    result=asyncio.run(ns["list_chats"](holder))
    assert holder._transport.calls==[100]
    return result

class Runtime(unittest.TestCase):
    def test_selected_list_matches_legacy_and_calls_once(self):
        rows=[{"sender":"first@example.invalid","body":"not projected"},
              {"sender":""},{"sender":"second@example.invalid"},
              {"sender":"first@example.invalid"},{"sender":None},{}]
        baseline=invoke(rows,None,lambda *a: self.fail("unexpected native call"))
        marker=object()
        calls=[]
        def execute(evaluator, operation, payload):
            self.assertIs(evaluator,marker)
            self.assertEqual(operation,"adapter.email.list_chats")
            self.assertEqual(payload,{"senders":["first@example.invalid","","second@example.invalid","first@example.invalid","",""]})
            calls.append(operation)
            return [summary("first@example.invalid"),summary("second@example.invalid")]
        self.assertEqual(invoke(rows,marker,execute),baseline)
        self.assertEqual(calls,["adapter.email.list_chats"])

    def test_empty_input_calls_selected_evaluator(self):
        calls=[]
        def execute(evaluator,operation,payload):
            calls.append(payload)
            return []
        self.assertEqual(invoke([],object(),execute),[])
        self.assertEqual(calls,[{"senders":[]}])

    def test_default_selects_existing_evaluator_and_rollback(self):
        rows=[{"sender":"fixture@example.invalid"}]
        marker=object()
        calls=[]
        def select():
            calls.append("selected")
            return marker
        def execute(evaluator,operation,payload):
            self.assertIs(evaluator,marker)
            calls.append(operation)
            return [summary("fixture@example.invalid")]
        self.assertEqual(invoke(rows,DEFAULT,execute,select),
                         invoke(rows,None,lambda *a: self.fail("unexpected native call")))
        self.assertEqual(calls,["selected","adapter.email.list_chats"])
        self.assertEqual(invoke(rows,DEFAULT,lambda *a: self.fail("unexpected native call"),lambda:None),
                         [ChatSummary(**summary("fixture@example.invalid"))])

    def test_bad_selected_result_never_falls_back(self):
        rows=[{"sender":"fixture@example.invalid"}]
        for result in [None, [], [summary("different@example.invalid")],
                       [dict(summary("fixture@example.invalid"),unread_count=True)]]:
            with self.assertRaises(CoreBindingError):
                invoke(rows,object(),lambda *a:result)

if __name__ == "__main__":
    unittest.main()
