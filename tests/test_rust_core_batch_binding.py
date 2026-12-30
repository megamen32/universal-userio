"""Focused synthetic tests of the private object batch facade (no providers)."""
import pytest

from universal_userio.rust_core_binding import CoreBindingError, evaluate_batch


CALLS = [("one", {"text": " Cyrillic, العربية 🚀 "}), ("two", {"number": 2})]


def success(requests):
    return [{"version": 1, "request_id": r["request_id"], "ok": True,
             "result": r["input"]} for r in requests]


def test_batch_calls_exact_object_boundary_once_and_preserves_order_types():
    seen = []

    def native(requests):
        seen.append(requests)
        assert type(requests) is list
        assert all(type(row) is dict for row in requests)
        assert all(set(row) == {"version", "request_id", "operation", "input"} for row in requests)
        assert [row["operation"] for row in requests] == ["one", "two", "three"]
        assert [row["input"] for row in requests] == [CALLS[0][1], CALLS[1][1], None]
        assert all(type(row["version"]) is int and row["version"] == 1 for row in requests)
        assert len({row["request_id"] for row in requests}) == 3
        return [{**row, "result": value} for row, value in zip(success(requests), [
            {"valid": False, "values": [True, 1, None]}, 0, None])]

    result = evaluate_batch(native, CALLS + [("three", None)])
    assert len(seen) == 1
    assert result == [{"valid": False, "values": [True, 1, None]}, 0, None]
    assert type(result[0]["values"][0]) is bool
    assert type(result[0]["values"][1]) is int
    assert result[2] is None


@pytest.mark.parametrize("calls", [
    None, (), [], [("one",)], [["one", {}]], [(3, {})],
    [("one", {})] * 4097,
])
def test_bad_calls_never_reach_native(calls):
    seen = []
    with pytest.raises(CoreBindingError, match="^unknown$"):
        evaluate_batch(lambda requests: seen.append(requests), calls)
    assert seen == []


@pytest.mark.parametrize("damage", [
    "exception", "tuple", "short", "long", "bad_row", "swapped", "duplicate",
    "wrong_id", "wrong_version", "wrong_ok", "extra", "missing", "error", "bad_result",
])
def test_entire_batch_fails_closed_without_retry_or_partial_results(damage):
    calls = []

    def native(requests):
        calls.append(requests)
        if damage == "exception":
            raise RuntimeError("PRIVATE")
        rows = success(requests)
        if damage == "tuple":
            return tuple(rows)
        if damage == "short":
            return rows[:1]
        if damage == "long":
            return rows + rows[:1]
        if damage == "bad_row":
            rows[1] = None
        elif damage == "swapped":
            rows.reverse()
        elif damage == "duplicate":
            rows[1] = rows[0]
        elif damage == "wrong_id":
            rows[1]["request_id"] = "unrelated"
        elif damage == "wrong_version":
            rows[1]["version"] = True
        elif damage == "wrong_ok":
            rows[1]["ok"] = 1
        elif damage == "extra":
            rows[1]["extra"] = "PRIVATE"
        elif damage == "missing":
            rows[1].pop("result")
        elif damage == "error":
            rows[1] = {"version": 1, "request_id": requests[1]["request_id"],
                       "ok": False, "error": {"code": "PRIVATE"}}
        elif damage == "bad_result":
            rows[1]["result"] = object()
        return rows

    with pytest.raises(CoreBindingError, match="^unknown$"):
        evaluate_batch(native, CALLS)
    assert len(calls) == 1


def test_response_cannot_rebind_request_id_by_mutating_input():
    def native(requests):
        requests[1]["request_id"] = "mutated"
        return success(requests)

    with pytest.raises(CoreBindingError, match="^unknown$"):
        evaluate_batch(native, CALLS)
