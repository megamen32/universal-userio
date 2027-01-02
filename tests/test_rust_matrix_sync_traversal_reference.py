"""Execute legacy MatrixReader.poll outer room iteration, fake projections only."""
import json
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch

from universal_userio.channels.matrix import MatrixReader
from universal_userio import matrix_yandex_projection

ROOT = Path(__file__).resolve().parents[1]
FIXTURE = ROOT / "rust/userio-core/tests/fixtures/matrix_sync_traversal.json"


def reference():
    # Exercise the actual reader with captured data, avoiding HTTP and
    # native bindings. Only gap and room projection are synthetic.
    poll = MatrixReader.poll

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
                        selected = {"*"} if wildcard else {k for k,r in zip(ids,rooms) if r["listed"]}
                        reader = SimpleNamespace(homeserver="https://fixture.invalid", token="fictional",
                                                 room_ids=selected, projection_evaluator=object(),
                                                 own_user_id="fictional", include_own=True, _gap=gap)
                        error = ""
                        try:
                            with patch.object(matrix_yandex_projection, "matrix_project_room", project):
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
