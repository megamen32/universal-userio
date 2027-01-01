"""Synthetic legacy password comparison witnesses; no login/session issuance."""
import json
from pathlib import Path
from unittest.mock import patch

from universal_userio.store import SQLiteUserIOStore

ROOT = Path(__file__).resolve().parents[1]
FIXTURE = ROOT / "rust/userio-read-store/tests/fixtures/password_verification.json"


def reference():
    # Test the real stored metadata path in an isolated in-memory database.
    # No real user, password, token or hash is read or printed.
    salt = b"fictional-salt"
    password = "fictional-example-é"
    base = SQLiteUserIOStore(":memory:")
    cases = []
    try:
        # Fixed fictional row; credential validation itself does not issue tokens.
        for name, attempt, known, kind, iterations, stored_length in [
            ("correct", password, True, "password", 310000, 32),
            ("wrong", "fictional-other", True, "password", 310000, 32),
            ("historical_rounds", password, True, "password", 9, 32),
            ("empty_legacy_kind", password, True, "", 9, 32),
            ("passwordless_rejected", password, True, "anonymous", 9, 32),
            ("wrong_hash_length", password, True, "password", 9, 7),
            ("absent_user", password, False, "password", 9, 32),
            ("zero_iterations", password, True, "password", 0, 32),
            ("negative_iterations", password, True, "password", -1, 32),
            ("out_of_range_iterations", password, True, "password", 2147483648, 32),
        ]:
            _, expected = base._digest(password, salt, 310000 if iterations == 310000 else 9)
            expected = expected[:stored_length]
            base._connection.execute("DELETE FROM users WHERE id=?", ("fictional-row",))
            if known:
                base._connection.execute(
                    "INSERT INTO users (id,username,password_salt,password_hash,password_iterations,"
                    "role,created_at,updated_at,auth_kind) VALUES (?,?,?,?,?,?,?,?,?)",
                    ("fictional-row", "fixture-person", salt, expected, iterations,
                     "user", 0, 0, kind),
                )
            try:
                match = base.authenticate_credentials("  FIXTURE-PERSON  ", attempt)
            except (ValueError, OverflowError):
                outcome = "error"
            else:
                outcome = "none" if match is None else "match"
                if match is not None:
                    assert match.user_id == "fictional-row"
            cases.append(dict(name=name, salt=list(salt), expected=list(expected),
                              absent=not known, auth_kind=kind, iterations=iterations,
                              attempt=attempt, outcome=outcome))
    finally:
        base.close()
    return cases


def test_actual_legacy_password_fixture():
    assert json.loads(FIXTURE.read_text()) == reference()



def test_absent_username_still_derives_legacy_dummy():
    base = SQLiteUserIOStore(":memory:")
    try:
        # Capture parameters to the real digest (never its result).
        with patch.object(base, "_digest", wraps=base._digest) as digest:
            assert base.authenticate_credentials("missing-fictional-user", "fictional") is None
            assert digest.call_count == 1
            assert digest.call_args.args[1:] == (bytes(16), 310000)
    finally:
        base.close()


if __name__ == "__main__":
    FIXTURE.write_text("[\n" + ",\n".join(json.dumps(c, ensure_ascii=False) for c in reference()) + "\n]\n")


def test_actual_legacy_password_lookup_contract():
    cases = json.loads((ROOT / "rust/userio-read-store/tests/fixtures/"
                        "password_lookup_contract.json").read_text())
    witnesses = json.loads(FIXTURE.read_text())
    witness = next(case for case in witnesses if case["name"] == "historical_rounds")
    store = SQLiteUserIOStore(":memory:")
    try:
        # All rows, usernames and password witnesses are explicitly fictional.
        for case in cases:
            with store._connection:
                store._connection.execute("DELETE FROM users WHERE id=?", ("fictional-lookup",))
                store._connection.execute(
                    "INSERT INTO users (id,username,password_salt,password_hash,password_iterations,"
                    "role,created_at,updated_at,auth_kind) VALUES (?,?,?,?,?,?,?,?,?)",
                    ("fictional-lookup", case["stored_username"], bytes(witness["salt"]),
                     bytes(witness["expected"]), witness["iterations"], case["role"],
                     0, 0, case["auth_kind"]),
                )
            matched = store.authenticate_credentials(case["requested_username"], case["attempt"])
            if case["outcome"] == "match":
                assert matched is not None, case["name"]
                assert matched.user_id == "fictional-lookup"
                assert matched.username == case["stored_username"]
                assert matched.role == case["role"]
                assert not matched.service_account and not matched.read_only
            else:
                assert matched is None, case["name"]

        # Current role and auth_kind are selected again, not cached.
        with store._connection:
            store._connection.execute(
                "UPDATE users SET role=?,auth_kind=? WHERE id=?",
                ("owner", "password", "fictional-lookup"),
            )
        matched = store.authenticate_credentials("fictional-person", witness["attempt"])
        assert matched.role == "owner"
        with store._connection:
            store._connection.execute(
                "UPDATE users SET role=?,auth_kind=? WHERE id=?",
                ("user", "anonymous", "fictional-lookup"),
            )
        assert store.authenticate_credentials("fictional-person", witness["attempt"]) is None
    finally:
        store.close()


def test_password_login_stops_before_effect_with_exact_current_fictional_user():
    """Observe the genuine legacy effect boundary; never issue a token."""
    import pytest
    class StopBeforeIssue(Exception):
        pass
    witnesses = json.loads(FIXTURE.read_text())
    witness = next(case for case in witnesses if case["name"] == "historical_rounds")
    store = SQLiteUserIOStore(":memory:")
    try:
        with store._connection:
            store._connection.execute(
                "INSERT INTO users (id,username,password_salt,password_hash,password_iterations,"
                "role,created_at,updated_at,auth_kind) VALUES (?,?,?,?,?,?,?,?,?)",
                ("fictional-lookup", "Fictional-Person", bytes(witness["salt"]),
                 bytes(witness["expected"]), witness["iterations"], "owner", 0, 0, "password"),
            )
            store._connection.execute("UPDATE users SET role='user' WHERE id='fictional-lookup'")
        store._connection.execute("PRAGMA query_only=ON")
        with patch.object(store, "_issue_token", side_effect=StopBeforeIssue) as effect:
            assert store.login("missing-fictional-user", witness["attempt"]) is None
            assert store.login("fictional-person", "fictional-wrong") is None
            effect.assert_not_called()
            observed = store.authenticate_credentials("  FICTIONAL-PERSON  ", witness["attempt"])
            assert (observed.user_id, observed.username, observed.role) == (
                "fictional-lookup", "Fictional-Person", "user")
            assert not observed.service_account and not observed.read_only
            with pytest.raises(StopBeforeIssue):
                store.login("  FICTIONAL-PERSON  ", witness["attempt"])
            effect.assert_called_once_with(observed.user_id)
        assert store._connection.execute("SELECT COUNT(*) FROM api_tokens").fetchone()[0] == 0
        assert store._connection.execute("SELECT COUNT(*) FROM oauth_sessions").fetchone()[0] == 0
    finally:
        store.close()


def test_inert_issuance_metadata_sql_has_legacy_shape_and_real_rollback():
    """Run exact Rust fixture SQL, not any credential/session generator."""
    import re
    import sqlite3
    import pytest
    source = (ROOT / "rust/userio-read-store/src/password_issuance_transaction_fixture.rs").read_text()
    fixture = json.loads((ROOT / "rust/userio-read-store/tests/fixtures/private_issuance_plan.json").read_text())
    schema = re.search(r'store\.connection\.execute_batch\("(.*?)"\)\.unwrap\(\);',
                       source, re.S).group(1)
    legacy = SQLiteUserIOStore(":memory:")
    db = sqlite3.connect(":memory:")
    try:
        # Inert tables are in a distinct disposable database.
        db.execute("CREATE TABLE users(role TEXT)")
        db.executescript(schema)
        for table, actual, digest_column in [
            ("fixture_access", "api_tokens", "token_hash"),
            ("fixture_session", "oauth_sessions", "session_hash"),
        ]:
            columns = lambda conn, name: [tuple(row)[1:] for row in conn.execute(
                f"PRAGMA table_info({name})")]
            fixture_columns = [(digest_column if name == "digest" else name, *rest)
                               for name, *rest in columns(db, table)]
            assert fixture_columns == columns(legacy._connection, actual)
            assert legacy._connection.execute(f"SELECT count(*) FROM {actual}").fetchone()[0] == 0
        for const, table, params, expected in [
            ("INSERT_ACCESS", "fixture_access",
             (fixture["token_id"], fixture["identity"]["id"], bytes(fixture["token_digest"]), fixture["now"]),
             (fixture["token_id"], fixture["identity"]["id"], bytes(fixture["token_digest"]),
              fixture["now"], None, "personal", "access", None, None, None, "", None, None, None, None)),
            ("INSERT_SESSION", "fixture_session",
             (bytes(fixture["session_digest"]), fixture["identity"]["id"], fixture["now"]+43200),
             (bytes(fixture["session_digest"]), fixture["identity"]["id"], fixture["now"]+43200, None)),
        ]:
            sql = re.search(r'const '+const+r': &str =\s*"(.*?)";', source, re.S).group(1)
            db.execute(f"CREATE TRIGGER fixture_fail AFTER INSERT ON {table} "
                       "BEGIN INSERT INTO fixture_child VALUES (404); END;")
            assert db.execute(sql, params).rowcount == 1
            assert db.in_transaction and db.execute(f"SELECT * FROM {table}").fetchone() == expected
            with pytest.raises(sqlite3.IntegrityError, match="FOREIGN KEY"):
                db.commit()
            db.rollback()
            assert not db.in_transaction
            assert db.execute(f"SELECT count(*) FROM {table}").fetchone()[0] == 0
            assert db.execute("SELECT count(*) FROM fixture_child").fetchone()[0] == 0
            db.execute("DROP TRIGGER fixture_fail")
            with db:
                assert db.execute(sql, params).rowcount == 1
            assert not db.in_transaction
            assert db.execute(f"SELECT * FROM {table}").fetchone() == expected
            with pytest.raises(sqlite3.IntegrityError):
                with db:
                    db.execute(sql, params)
            assert not db.in_transaction
            assert db.execute(f"SELECT count(*) FROM {table}").fetchone()[0] == 1
    finally:
        db.close()
        legacy.close()
