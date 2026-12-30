"""Offline legacy OAuth code read/PKCE prefix, before its consume effect."""
import ast
import hmac
import json
from pathlib import Path
import sqlite3
from threading import RLock
from types import SimpleNamespace

from universal_userio.oauth import OAuthProvider
from universal_userio.store import SQLiteUserIOStore

ROOT = Path(__file__).resolve().parents[1]
FIXTURE = ROOT / "rust/userio-read-store/tests/fixtures/oauth_code_read.json"


class LegacyProofUnavailable(Exception):
    """The actual legacy constant-time comparison refused non-ASCII text."""


def observe_compare_digest(left, right):
    try:
        return hmac.compare_digest(left, right)
    except TypeError as error:
        # Only the documented non-ASCII text rejection is a proof refusal.
        # Tuple indexing, malformed instrumentation or unrelated TypeErrors
        # must fail the test, not become protocol outcomes.
        if isinstance(left, str) and isinstance(right, str) and (
            not left.isascii() or not right.isascii()
        ):
            raise LegacyProofUnavailable from error
        raise


def actual_read_prefix():
    tree = ast.parse((ROOT / "src/universal_userio/store.py").read_text())
    method, = [node for node in ast.walk(tree)
               if isinstance(node, ast.FunctionDef) and node.name == "redeem_oauth_code"]
    # Preserve the actual SQL selection and denial predicate, deliberately
    # stop prior to the legacy UPDATE. This is a read witness, never redeem.
    transaction = method.body[1]
    assert isinstance(transaction, ast.With)
    assert isinstance(transaction.body[0], ast.Assign)
    assert isinstance(transaction.body[1], ast.If)
    assert "UPDATE oauth_authorization_codes" in ast.unparse(transaction.body[2])
    transaction.body = transaction.body[:2] + [
        ast.parse('return (str(row["user_id"]), str(row["scope"]))').body[0]
    ]
    method.body = method.body[:2]
    scope = {"hmac": SimpleNamespace(compare_digest=observe_compare_digest),
             "time": SimpleNamespace(time=lambda: 10.0)}
    exec(compile(ast.fix_missing_locations(ast.Module(body=[method], type_ignores=[])),
                 "<legacy read-only code prefix>", "exec"), scope)
    return scope["redeem_oauth_code"]


def reference():
    good = "https://fixture.invalid/callback"
    original_verifier = "fictional-é"
    challenge = OAuthProvider._pkce_challenge(original_verifier)
    rows = []
    # Inputs are fictional. No actual code generation or client auth occurs.
    for name, changes in [
        ("short_utf8_verifier", {}),
        ("wrong_verifier", {"attempt_verifier": "other-fictional"}),
        ("wrong_code", {"attempt_code": "other-fictional-code"}),
        ("wrong_client", {"row_client": "other-fixture-client"}),
        ("wrong_redirect", {"row_redirect": good + "?other=1"}),
        ("used", {"used_at": 9}),
        ("expired_boundary", {"expires": 10}),
        ("confidential_no_verifier", {"public": False, "attempt_verifier": "", "challenge": None}),
        ("confidential_empty_stored", {"public": False, "attempt_verifier": "", "challenge": ""}),
        ("confidential_missing_proof", {"public": False, "attempt_verifier": ""}),
        ("present_proof_no_stored", {"challenge": None}),
        ("public_missing_verifier", {"attempt_verifier": ""}),
        ("unregistered_redirect", {"requested_redirect": good + "?unknown=1"}),
        ("nonascii_stored_challenge", {"challenge": "fictional-é"}),
        ("unknown_scope", {"scope": "unknown-fictional-scope"}),
    ]:
        case = dict(name=name, code="fictional-code", attempt_code="fictional-code",
                    attempt_verifier=original_verifier, challenge=challenge, public=True,
                    row_client="fixture-client", row_redirect=good, requested_redirect=good,
                    used_at=None, expires=20, scope="userio")
        case.update(changes)
        db = sqlite3.connect(":memory:")
        # Match SQLiteUserIOStore's actual named-row access contract.
        db.row_factory = sqlite3.Row
        try:
            db.execute("CREATE TABLE oauth_authorization_codes (code_hash BLOB PRIMARY KEY,"
                       "user_id TEXT, client_id TEXT, redirect_uri TEXT, code_challenge TEXT,"
                       "scope TEXT, expires_at REAL, used_at REAL)")
            db.execute("INSERT INTO oauth_authorization_codes VALUES (?,?,?,?,?,?,?,?)", (
                SQLiteUserIOStore._token_hash(case["code"]), "fixture-owner", case["row_client"],
                case["row_redirect"], case["challenge"], case["scope"], case["expires"], case["used_at"],
            ))
            db.commit()
            db.execute("PRAGMA query_only=ON")
            assert db.execute("PRAGMA query_only").fetchone()[0] == 1
            before = [tuple(row) for row in db.execute("SELECT * FROM oauth_authorization_codes")]
            changes_before = db.total_changes
            # Actual token() preconditions, no client authentication or code
            # consume. Public missing verifier and unregistered redirect refuse
            # before the read-only prefix.
            if case["requested_redirect"] != good:
                outcome = "invalid_grant"
            elif case["public"] and not case["attempt_verifier"]:
                outcome = "verifier_required"
            else:
                computed = OAuthProvider._pkce_challenge(case["attempt_verifier"]) if case["attempt_verifier"] else None
                store = SimpleNamespace(_connection=db, _lock=RLock(), _token_hash=SQLiteUserIOStore._token_hash)
                try:
                    result = actual_read_prefix()(store, code=case["attempt_code"], client_id="fixture-client",
                                                  redirect_uri=case["requested_redirect"], code_challenge=computed)
                except LegacyProofUnavailable:
                    outcome = "unavailable"
                else:
                    outcome = "consume_required" if result is not None else "invalid_grant"
            assert db.execute("SELECT used_at FROM oauth_authorization_codes").fetchone()[0] == case["used_at"]
            assert db.total_changes == changes_before
            assert [tuple(row) for row in db.execute("SELECT * FROM oauth_authorization_codes")] == before
            case["legacy_read"] = outcome
            case["expected"] = "unavailable" if name == "unknown_scope" else outcome
            rows.append(case)
        finally:
            db.close()
    return rows


def test_only_actual_nonascii_comparison_maps_to_unavailable():
    import pytest

    with pytest.raises(LegacyProofUnavailable):
        observe_compare_digest("é", "x")
    with pytest.raises(TypeError):
        observe_compare_digest(None, "x")
    assert observe_compare_digest("x", "x")
    assert not observe_compare_digest("x", "y")


def test_actual_oauth_code_read_prefix_and_pkce_fixture():
    assert json.loads(FIXTURE.read_text()) == reference()


if __name__ == "__main__":
    FIXTURE.write_text("[\n" + ",\n".join(json.dumps(c, ensure_ascii=False) for c in reference()) + "\n]\n")
