"""Execute legacy MatrixReader.poll outer room iteration, fake projections only."""
import ast
import json
from pathlib import Path
from types import SimpleNamespace

ROOT = Path(__file__).resolve().parents[1]
FIXTURE = ROOT / "rust/userio-core/tests/fixtures/matrix_sync_traversal.json"


def reference():
    tree = ast.parse((ROOT / "src/universal_userio/channels/matrix.py").read_text())
    cls = next(n for n in tree.body if isinstance(n, ast.ClassDef) and n.name == "MatrixReader")
    fn = next(n for n in cls.body if isinstance(n, ast.FunctionDef) and n.name == "poll")
    start = next(i for i, n in enumerate(fn.body) if isinstance(n, ast.Assign)
                 and isinstance(n.targets[0], ast.Name) and n.targets[0].id == "nxt")
    fn.body = fn.body[start:]
    # Use the actual native-projection branch but substitute its imported
    # projector with a metadata-only test double. No runner or actual events.
    class RemoveProjectionImport(ast.NodeTransformer):
        def visit_ImportFrom(self, node):
            assert node.names[0].name == "matrix_project_room"
            return None
    RemoveProjectionImport().visit(fn)
    scope = {"MatrixMessage": object}
    exec(compile(ast.fix_missing_locations(ast.Module(body=[fn], type_ignores=[])),
                 "<legacy Matrix sync tail>", "exec"), scope)
    poll = scope["poll"]

    base = [{"listed": True, "shape": "limited", "consumed": 2},
            {"listed": False, "shape": "limited", "consumed": 1},
            {"listed": True, "shape": "ordinary", "consumed": 0},
            {"listed": True, "shape": "nonobject", "consumed": 0},
            {"listed": True, "shape": "limited_number", "consumed": 1},
            {"listed": True, "shape": "limited", "consumed": 1}]
    variants = [base, [{**r, "shape": "invalid"} if i == 1 else r
                       for i, r in enumerate(base)],
                [{**r, "shape": "invalid"} if i == 2 else r
                 for i,r in enumerate(base)], []]
    cases = []
    for rooms in variants:
        for cursor in (None, "", "fictional"):
            for wildcard in (False, True):
                for limit in (0, 2, 4, 8):
                    for next_batch_valid, join_valid in ((True, True),(False, True),(True, False)):
                        ids = [f"room-{i}" for i in range(len(rooms))]
                        joined = {}
                        for key, row in zip(ids, rooms):
                            shape = row["shape"]
                            joined[key] = (None if shape == "nonobject" else {"timeline":
                                None if shape == "invalid" else {"events": [],
                                "limited": True if shape == "limited" else 1 if shape == "limited_number" else False}})
                        steps = []
                        called_gap = []
                        def gap(room_id, _start, _stop, remaining, budget):
                            called_gap.append((room_id, remaining))
                            return []
                        def project(_, *, room_id, events, own_sender, include_own, limit):
                            i = ids.index(room_id)
                            had_gap = bool(called_gap and called_gap[-1][0] == room_id)
                            if had_gap:
                                assert called_gap[-1][1] == limit
                            steps.append([i, had_gap, limit])
                            consumed = rooms[i]["consumed"]
                            if consumed > limit:
                                raise RuntimeError("Matrix batch exceeds limit")
                            return [], consumed
                        scope["matrix_project_room"] = project
                        scope["time"] = SimpleNamespace(monotonic=lambda: 0)
                        selected = {"*"} if wildcard else {k for k,r in zip(ids,rooms) if r["listed"]}
                        reader = SimpleNamespace(room_ids=selected, projection_evaluator=object(),
                                                 own_user_id="fictional", include_own=True, _gap=gap)
                        error = ""
                        try:
                            poll(reader, cursor, limit=limit, data={
                                "next_batch": "" if next_batch_valid else 7,
                                "rooms": {"join": joined if join_valid else []}})
                        except AttributeError:
                            error = "timeline"
                        except RuntimeError as err:
                            error = {"invalid Matrix sync response": "sync",
                                     "Matrix batch exceeds limit": "limit"}[str(err)]
                        cases.append(dict(rooms=rooms, cursor=cursor, wildcard=wildcard, limit=limit,
                                          next_batch_valid=next_batch_valid, join_valid=join_valid,
                                          steps=steps, error=error))
    return cases


def test_exact_legacy_matrix_outer_sync_reference():
    assert reference() == json.loads(FIXTURE.read_text())
