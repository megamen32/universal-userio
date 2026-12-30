"""Actual legacy state decisions on fictional metadata only.

No OTP validation, secret generation, mail, db mutation, account creation,
network or authentication. Effect calls are captured by in-memory recorders.
"""
import ast
import logging
import sqlite3
from pathlib import Path
from types import SimpleNamespace

import pytest

from universal_userio.login_codes import normalize_email, _CODE

ROOT = Path(__file__).resolve().parents[1]
LOGIN = ast.parse((ROOT / "src/universal_userio/login_codes.py").read_text())
STORE = ast.parse((ROOT / "src/universal_userio/store.py").read_text())
DESTINATION = "fictional@example.invalid"


def method(tree, name):
    return next(node for node in ast.walk(tree)
                if isinstance(node, ast.FunctionDef) and node.name == name)


def compile_method(name, **extras):
    node = method(LOGIN, name)
    namespace = {"CHANNEL_EMAIL": "email", "UserPrincipal": object,
                 "LOG": logging.getLogger(__name__),
                 "normalize_email": normalize_email,
                 **extras}
    exec(compile(ast.Module(body=[node], type_ignores=[]), "<unchanged legacy>", "exec"), namespace)
    return namespace[name]


def test_rate_limit_order_and_no_creation_before_both_counts():
    class Boundary(Exception):
        pass

    def stop_before_generation(*args):
        raise Boundary

    service = compile_method("request_email_code",
                             secrets=SimpleNamespace(choice=stop_before_generation),
                             CODE_DIGITS=1)
    calls = []
    counts = [2, 0]
    def destination_count(**kwargs):
        calls.append(("destination", kwargs))
        return counts[0]
    def ip_count(**kwargs):
        calls.append(("ip", kwargs))
        return counts[1]
    fixture = SimpleNamespace(
        _settings=SimpleNamespace(email_enabled=True, destination_window_seconds=10,
                                  ip_window_seconds=20, requests_per_destination=2, requests_per_ip=3),
        _clock=lambda: 50,
        _store=SimpleNamespace(login_challenge_count=destination_count,
                               login_challenge_count_from_ip=ip_count),
    )
    assert service(fixture, DESTINATION, request_ip="fictional-address") is False
    assert calls == [("destination", {"channel": "email", "destination": DESTINATION, "since": 40})]
    calls.clear()
    counts[:] = [1, 3]
    assert service(fixture, DESTINATION, request_ip="fictional-address") is False
    assert calls[-1] == ("ip", {"request_ip": "fictional-address", "since": 30})
    counts[:] = [1, 2]
    with pytest.raises(Boundary):
        service(fixture, DESTINATION, request_ip="fictional-address")


def test_actual_normalization_and_malformed_shape_refuse_before_candidate_effect():
    # Real normalization/shape validation, no OTP or valid code supplied.
    assert normalize_email("  FICTIONAL@EXAMPLE.INVALID  ") == DESTINATION
    for value in ("not-an-address", "fictional@example invalid", "x" * 255):
        assert normalize_email(value) == ""
    def must_not_query(**_kwargs):
        raise AssertionError("invalid input must not reach candidate read")
    verify = compile_method("verify_email_code", _CODE=_CODE)
    fixture = SimpleNamespace(
        _settings=SimpleNamespace(enabled=True,max_attempts=2),
        _store=SimpleNamespace(login_challenge_candidates=must_not_query),
        _clock=lambda: 8,
    )
    for malformed in ("", "fictional-proof-marker", "not-a-code"):
        assert verify(fixture, "  FICTIONAL@EXAMPLE.INVALID  ", malformed) is None


def test_actual_candidate_select_is_inclusive_scoped_newest_and_read_only():
    # Extract the real SELECT from the legacy store method. A CTE supplies
    # fictional rows; no DDL or writes, not even into the transient connection.
    fn = method(STORE, "login_challenge_candidates")
    query = next(n.value for n in ast.walk(fn)
                 if isinstance(n, ast.Constant) and isinstance(n.value, str)
                 and "SELECT id,code_hash" in n.value)
    columns = "id,channel,destination,code_hash,salt,created_at,expires_at,consumed_at,attempts"
    rows = [
        ("new", "email", DESTINATION, b"", b"", 3, 8, None, 0),
        ("old", "email", DESTINATION, b"", b"", 2, 8, None, 2),
        ("expired", "email", DESTINATION, b"", b"", 4, 7, None, 0),
        ("consumed", "email", DESTINATION, b"", b"", 4, 9, 6, 0),
        ("other", "email", "other@example.invalid", b"", b"", 4, 9, None, 0),
        ("different-channel", "other", DESTINATION, b"", b"", 4, 9, None, 0),
    ]
    placeholders = ",".join(["(" + ",".join(["?"] * 9) + ")"] * len(rows))
    with sqlite3.connect(":memory:") as connection:
        found = connection.execute(
            f"WITH login_challenges({columns}) AS (VALUES {placeholders}) " + query,
            tuple(v for row in rows for v in row) + ("email", DESTINATION, 8),
        ).fetchall()
        assert [row[0] for row in found] == ["new", "old"]
    consume = ast.get_source_segment(
        (ROOT / "src/universal_userio/store.py").read_text(),
        method(STORE, "consume_login_challenge"),
    )
    assert "consumed_at IS NULL" in consume and "cursor.rowcount == 1" in consume


def test_comparison_and_commit_observation_order_no_identity_inference():
    events = []
    fictional_rows = [
        {"id": "new", "attempts": 0, "salt": b"", "code_hash": b""},
        {"id": "exhausted", "attempts": 2, "salt": b"", "code_hash": b""},
    ]
    committed = [False]
    def candidates(**kwargs):
        assert kwargs == {"channel": "email", "destination": DESTINATION, "now": 8}
        return fictional_rows
    def consume(row_id):
        events.append(("consume", row_id))
        return committed[0]
    def resolve(**kwargs):
        events.append(("lookup", kwargs))
        return "fictional-lookup-result"
    verify = compile_method(
        "verify_email_code",
        _CODE=SimpleNamespace(fullmatch=lambda _: True),
        verify_code=lambda *_: True,  # verified-comparison observation only
    )
    fixture = SimpleNamespace(
        _settings=SimpleNamespace(enabled=True, max_attempts=2),
        _clock=lambda: 8,
        _store=SimpleNamespace(login_challenge_candidates=candidates,
                               consume_login_challenge=consume,
                               bump_login_challenge_attempts=lambda ids: events.append(("bump", ids))),
        _resolve=resolve,
    )
    assert verify(fixture, DESTINATION, "fictional-observation") is None
    assert events == [("consume", "new"), ("bump", ["new", "exhausted"])]
    events.clear()
    committed[0] = True
    assert verify(fixture, DESTINATION, "fictional-observation") == "fictional-lookup-result"
    assert events[0] == ("consume", "new")
    assert events[1] == ("lookup", {"channel": "email", "identifier": DESTINATION,
                                    "display_name": "fictional"})
    # No externally asserted identity can construct the private pure fact.
    source = (ROOT / "rust/userio-read-store/src/login_challenge_plan.rs").read_text()
    assert "pub " not in source and "pub(crate)" not in source
    assert "IdentityLookupRequired" in source and "Consumption::Committed" in source
