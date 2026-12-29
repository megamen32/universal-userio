"""Focused compiled private ABI checks; no sessions, network or effect adapters."""
import json
import math

import pytest

import _userio_core


def request(index=1, operation="search.fts_terms", input=None):
    if input is None:
        input = {"tokens": ["café", "cafe\u0301", "测试😀", "literal\x00quote", "Ж" * 8192]}
    return {"version": 1, "request_id": f"fixture-{index}", "operation": operation, "input": input}


def wire(request):
    return json.loads(_userio_core.evaluate(json.dumps(
        request, ensure_ascii=False, allow_nan=False).encode("utf-8")))


def typed_equal(actual, expected):
    assert type(actual) is type(expected)
    if isinstance(expected, dict):
        assert actual.keys() == expected.keys()
        for key in expected:
            typed_equal(actual[key], expected[key])
    elif isinstance(expected, list):
        assert len(actual) == len(expected)
        for left, right in zip(actual, expected):
            typed_equal(left, right)
    else:
        assert actual == expected
        if isinstance(expected, float) and expected == 0:
            assert math.copysign(1, actual) == math.copysign(1, expected)


def test_batch_exact_wire_semantics_order_and_errors():
    rows = [
        request(),
        request(2, "question.complete_ready",
                {"delivery_state": "sent", "has_receipt": True, "has_result": False}),
        request(3, "read.normalize_error", {"code": None, "effect": "none"}),
        request(4, "search.fts_terms", {"tokens": ("alpha", "beta")}),
        request(5, "invalid.unregistered.operation", {}),
        {**request(6), "version": True},
        {**request(7), "version": 1.0},
        {**request(8), "request_id": 2**64 - 1},
        {**request(9), "request_id": -(2**63)},
        {**request(10), "request_id": 2**64},
        {**request(11), "request_id": -0.0},
        {**request(12), "request_id": 0.12345678901234567},
    ]
    expected = [wire(row) for row in rows]
    typed_equal(_userio_core.evaluate_batch(rows), expected)
    assert expected[0]["ok"] is True
    assert expected[4]["ok"] is False
    assert expected[5]["ok"] is False
    assert expected[6]["ok"] is False


class NotPlainInt(int):
    def __int__(self):
        raise AssertionError("subclass conversion must not be called")


class NotPlainDict(dict):
    def items(self):
        raise AssertionError("subclass iteration must not be called")


@pytest.mark.parametrize("bad", [
    NotPlainInt(1), NotPlainDict(), {1: "not a string key"}, {"x": b"bytes"},
    {"x": float("nan")}, {"x": float("inf")}, {"x": "\ud800"},
])
def test_bad_object_graph_is_sanitized_and_has_no_partial_result(bad):
    with pytest.raises(ValueError, match="^invalid_core_request$"):
        _userio_core.evaluate_batch([request(), request(2, input=bad)])


def test_batch_shape_size_and_cycles_fail_closed():
    for invalid in ([], (request(),), [None], [NotPlainDict(request())],
                    [request()] * 4097):
        with pytest.raises(ValueError, match="^invalid_core_request$"):
            _userio_core.evaluate_batch(invalid)
    cyclic = []
    cyclic.append(cyclic)
    with pytest.raises(ValueError, match="^invalid_core_request$"):
        _userio_core.evaluate_batch([request(input={"tokens": cyclic})])
