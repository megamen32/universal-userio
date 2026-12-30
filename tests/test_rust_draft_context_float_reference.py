"""Exact Python stored timestamp JSON bytes for synthetic formatter cases."""
import json
import struct
from test_rust_draft_context_detail_reference import stored_context,FIXTURES


def test_frozen_python_float_bytes_include_boundaries_and_rounding():
    cases=json.loads((FIXTURES/"draft_context_float_values.json").read_text())
    for case in cases:
        value=struct.unpack(">d",bytes.fromhex(case["bits"]))[0]
        assert json.dumps(value)==case["python"]
    assert any(case["supported"] and case["python"]=="1234567890.123456" for case in cases)
    assert any(not case["supported"] and case["python"]=="1e-05" for case in cases)
    assert any(not case["supported"] and case["python"]=="1700000000.1234567" for case in cases)


def test_actual_ordinary_fractional_context_snapshot():
    current=stored_context(anchor_at=1234567890.123456,latest_at=1700000000.0)
    stale=stored_context(stale=True,anchor_at=1234567890.123456,latest_at=1700000000.0)
    assert current["context_status"]=="current" and stale["context_status"]=="stale"
    assert {"current":current,"stale":stale}==json.loads((FIXTURES/"draft_context_float_snapshot.json").read_text())
