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

def contact_request(result, account="telegram:fixture", requested="Fixture"):
    return request(5, "contact.telegram_projection", {
        "account_ref": account, "requested_username": requested, "result": result,
    })


@pytest.mark.parametrize("name", [None, "", " \x1cfixture\u2007 ", "Фикстура😀", 42, {}])
def test_contact_object_path_has_exact_wire_projection_and_privacy(name):
    result = {"peer_id": "123", "username": "fixture", "name": name,
              "account_ref": "telegram:fixture",
              "incidental": {"ignored": ["not projected", True, None, (1, 2)]}}
    row = contact_request(result)
    value = _userio_core.evaluate_batch([row])[0]
    typed_equal(value, wire(row))
    assert "incidental" not in value.get("result", {})


@pytest.mark.parametrize("result", [
    {}, None, {"peer_id": "0", "username": "fixture"},
    {"peer_id": "123", "username": "bad"},
    {"peer_id": "123", "username": "fixture", "account_id": None},
    {"peer_id": "123", "username": "fixture", "account_ref": "other"},
])
def test_contact_object_path_exact_refusals_and_invalid_request(result):
    rows = [contact_request(result), contact_request(result, account="")]
    typed_equal(_userio_core.evaluate_batch(rows), [wire(row) for row in rows])
    for row in rows:
        typed_equal(_userio_core.evaluate_batch([row])[0], wire(row))


@pytest.mark.parametrize("invalid", [
    object(), {"unsupported": b"bytes"}, {"bad": float("nan")},
    {"surrogate": "\ud800"}, {1: "not-string-key"},
])
def test_contact_object_path_preserves_incidental_graph_refusal(invalid):
    row = contact_request({"peer_id": "123", "username": "fixture",
                           "name": "valid", "incidental": invalid})
    with pytest.raises(ValueError, match="^invalid_core_request$"):
        _userio_core.evaluate_batch([row])
    with pytest.raises(ValueError, match="^invalid_core_request$"):
        _userio_core.evaluate_batch([contact_request({"peer_id": "456", "username": "fixture"}), row])


def test_contact_object_path_preserves_graph_cycles_and_key_hooks():
    cyclic = []
    cyclic.append(cyclic)
    row = contact_request({"peer_id": "123", "username": "fixture", "incidental": cyclic})
    with pytest.raises(ValueError, match="^invalid_core_request$"):
        _userio_core.evaluate_batch([row])

    class NonPlainKey(str):
        __hash__ = str.__hash__

        def __eq__(self, _other):
            raise AssertionError("unsupported key comparison must not be called")

    row = request(1, "contact.telegram_projection", {})
    row = {NonPlainKey(key): value for key, value in row.items()}
    with pytest.raises(ValueError, match="^invalid_core_request$"):
        _userio_core.evaluate_batch([row])

@pytest.mark.parametrize("account_fields", [
    {}, {"account_ref": "telegram:fixture", "account_id": "telegram:fixture"},
    {"account_ref": "telegram:fixture", "account_id": "other"},
    {"account_ref": None, "account_id": "telegram:fixture"},
    {"account_id": 123},
])
def test_direct_contact_exact_wire_parity_for_reordered_fields(account_fields):
    result = {"peer_id": "123", "username": "fixture",
              "name": "  Фикстура😀  ", **account_fields,
              "incidental": {"ignored": [True, None, 42]}}
    for ordered in (result, dict(reversed(list(result.items())))):
        row = contact_request(ordered)
        typed_equal(_userio_core.evaluate_contact(
            row["request_id"], row["input"]["account_ref"],
            row["input"]["requested_username"], ordered), wire(row))
        typed_equal(_userio_core.evaluate_batch([row])[0], wire(row))


def test_direct_contact_never_skips_late_invalid_incidental_graph():
    # The identity is already invalid; graph validation must still refuse the
    # whole object, including malformed metadata encountered after domain fields.
    result = {"peer_id": "0", "username": "fixture",
              "account_ref": "other", "incidental": {"bad": object()}}
    row = contact_request(result)
    with pytest.raises(ValueError, match="^invalid_core_request$"):
        _userio_core.evaluate_contact(row["request_id"], row["input"]["account_ref"],
                                      row["input"]["requested_username"], result)
