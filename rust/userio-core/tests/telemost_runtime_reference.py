"""Source-level synthetic exercise of the real Meetings.list caller."""
import ast
import json
from pathlib import Path
import tempfile
import unittest

ROOT=Path(__file__).resolve().parents[3]
SOURCE=ROOT/"src/universal_userio/telemost/meetings.py"

def run_list(rows, evaluator, evaluate_result):
    tree=ast.parse(SOURCE.read_text())
    meetings=next(n for n in tree.body if isinstance(n,ast.ClassDef) and n.name=="Meetings")
    method=next(n for n in meetings.body if isinstance(n,ast.FunctionDef) and n.name=="list")
    method.name="call_list"
    ns={"json":json,"configured_read_evaluator":lambda:evaluator,
        "evaluate_result":evaluate_result}
    exec(compile(ast.Module(body=[method], type_ignores=[]),str(SOURCE),"exec"),ns)
    with tempfile.TemporaryDirectory() as root:
        path=Path(root)
        for index,row in enumerate(rows):
            folder=path/str(index);folder.mkdir()
            (folder/"meeting.json").write_text(json.dumps(row))
        class Holder: pass
        h=Holder();h.root=path
        return ns["call_list"](h,"fixture-owner")

class Runtime(unittest.TestCase):
    def test_selected_rust_uses_only_admitted_timestamps(self):
        rows=[{"owner":"fixture-owner","started_at":1,"id":"old"},
              {"owner":"other-owner","started_at":100,"id":"outside"},
              {"owner":"fixture-owner","started_at":2,"id":"new"}]
        observed=[]
        def execute(evaluator,operation,payload):
            self.assertIs(evaluator, marker)
            observed.append((operation,payload))
            self.assertEqual(sorted(payload["started_at"]),[1,2])
            return {"indices":sorted(range(len(payload["started_at"])),key=payload["started_at"].__getitem__,reverse=True)}
        marker=object()
        self.assertEqual([row["id"] for row in run_list(rows,marker,execute)],["new","old"])
        self.assertEqual(len(observed),1)
        self.assertEqual(observed[0][0],"telemost.order_metadata_times")
        self.assertEqual(set(observed[0][1]),{"started_at"})

    def test_legacy_rollback_never_calls_native(self):
        rows=[{"owner":"fixture-owner","started_at":1,"id":"old"},
              {"owner":"fixture-owner","started_at":2,"id":"new"}]
        self.assertEqual([row["id"] for row in run_list(rows,None,lambda *a: self.fail("unexpected native call"))],["new","old"])

    def test_selected_failure_does_not_fall_back(self):
        rows=[{"owner":"fixture-owner","started_at":1,"id":"old"}]
        for result in [{"indices":[1]},{"indices":[True]},{"indices":[]},{}]:
            with self.assertRaises((ValueError,RuntimeError)):
                run_list(rows,object(),lambda *args: result)

if __name__=="__main__":
    unittest.main()
