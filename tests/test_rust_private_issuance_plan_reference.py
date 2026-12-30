"""Existing login/session lifecycle on an isolated fictional store.

The generated values are fixed fixture values supplied only by the synthetic
generator. No real auth state, external provider, account creation request,
or public route is used. Actual legacy Store methods run in memory.
"""
import hashlib
import json
import os
from pathlib import Path
import sqlite3
import uuid
from unittest.mock import patch

import pytest

from universal_userio.store import SQLiteUserIOStore

ROOT=Path(__file__).resolve().parents[1]
F=json.loads((ROOT/"rust/userio-read-store/tests/fixtures/private_issuance_plan.json").read_text())
ENV={"USERIO_CORE_READ_VALIDATION":"python","USERIO_INBOUND_CONNECTORS":"[]",
     "USERIO_AUTO_ACCOUNT_HOSTS":""}
@pytest.fixture
def synthetic_password():
    # Generate a distinct fictional value for this in-memory test only.
    return uuid.uuid4().hex


@pytest.fixture
def synthetic_access_nonce():
    # Match the Rust fixture generator without storing a bearer value.
    return "A" * 43


def synthetic_store(synthetic_password):
    store=SQLiteUserIOStore(":memory:")
    # Seed only the existing fictional in-memory owner; no real user or
    # account is created, and no credentials leave the test.
    principal=store.seed_owner(F["identity"]["username"],synthetic_password)
    assert (principal.user_id,principal.username,principal.role)==(
        F["identity"]["id"],F["identity"]["username"],F["identity"]["role"])
    return store


def test_actual_login_issues_exact_one_committed_access_record_after_verified_password(
    synthetic_password, synthetic_access_nonce,
):
    expected_access = "uio_" + synthetic_access_nonce
    assert hashlib.sha256(expected_access.encode()).digest() == bytes(F["token_digest"])
    with patch.dict(os.environ,ENV,clear=True):
        store=synthetic_store(synthetic_password)
        try:
            assert store.login(F["identity"]["username"],"fictional-wrong-password") is None
            assert store._connection.execute("SELECT COUNT(*) FROM api_tokens").fetchone()[0]==0
            with patch("universal_userio.store.secrets.token_urlsafe",return_value=synthetic_access_nonce), \
                 patch("universal_userio.store.uuid.uuid4",return_value=uuid.UUID(hex=F["token_id"][6:])), \
                 patch("universal_userio.store.time.time",return_value=F["now"]):
                principal,value=store.login(F["identity"]["username"],synthetic_password)
                assert value==expected_access
                assert not principal.service_account and not principal.read_only and not principal.meeting_recorder
                assert principal.messenger_accounts is None and principal.messenger_grants is None and principal.token_id is None
                row=store._connection.execute(
                    "SELECT id,user_id,token_hash,created_at,revoked_at,expires_at,scope,kind,token_type FROM api_tokens"
                ).fetchone()
                assert tuple(row)==(F["token_id"],principal.user_id,bytes(F["token_digest"]),F["now"],
                                    None,None,None,"personal","access")
                assert not store._connection.in_transaction
                # A fixture uniqueness conflict fails the insertion; it must
                # not return another successful credential receipt.
                with pytest.raises(sqlite3.IntegrityError):
                    store.login(F["identity"]["username"],synthetic_password)
                assert store._connection.execute("SELECT COUNT(*) FROM api_tokens").fetchone()[0]==1
                assert not store._connection.in_transaction
        finally:
            store.close()


@pytest.mark.parametrize("lifetime",[None,12*60*60])
def test_actual_session_committed_record_and_exact_expiry(lifetime, synthetic_password):
    with patch.dict(os.environ,ENV,clear=True):
        store=synthetic_store(synthetic_password)
        try:
            principal=store.authenticate_credentials(F["identity"]["username"],synthetic_password)
            assert principal is not None
            with patch("universal_userio.store.secrets.token_urlsafe",return_value=F["session"]), \
                 patch("universal_userio.store.time.time",return_value=F["now"]):
                kwargs={} if lifetime is None else {"lifetime":lifetime}
                value=store.create_oauth_session(principal.user_id,**kwargs)
                assert value==F["session"]
                row=store._connection.execute("SELECT session_hash,user_id,expires_at FROM oauth_sessions").fetchone()
                assert tuple(row)==(bytes(F["session_digest"]),principal.user_id,F["now"]+(lifetime or 600))
                assert not store._connection.in_transaction
                assert store.oauth_session_user(value)==principal
                with pytest.raises(sqlite3.IntegrityError):
                    store.create_oauth_session(principal.user_id,**kwargs)
                assert not store._connection.in_transaction
            with patch("universal_userio.store.time.time",return_value=F["now"]+(lifetime or 600)):
                assert store.oauth_session_user(value) is None
        finally:
            store.close()

@pytest.mark.parametrize("operation,table", [
    ("login", "api_tokens"), ("session", "oauth_sessions"),
])
def test_actual_issuance_does_not_return_on_commit_failure(
    operation, table, synthetic_password, synthetic_access_nonce,
):
    """Deferred FK forces commit failure after the INSERT, not before it."""
    with patch.dict(os.environ, ENV, clear=True):
        store = synthetic_store(synthetic_password)
        try:
            db = store._connection
            db.execute("PRAGMA foreign_keys=ON")
            assert db.execute("PRAGMA foreign_keys").fetchone()[0] == 1
            db.executescript(f"""
                CREATE TABLE fixture_commit_parent(id INTEGER PRIMARY KEY);
                CREATE TABLE fixture_commit_child(
                    parent_id INTEGER REFERENCES fixture_commit_parent(id)
                        DEFERRABLE INITIALLY DEFERRED);
                CREATE TRIGGER fixture_fail_commit AFTER INSERT ON {table}
                BEGIN
                    INSERT INTO fixture_commit_child VALUES (404);
                END;
            """)
            principal = store.authenticate_credentials(F["identity"]["username"], synthetic_password)
            assert principal is not None
            raw_fixture = synthetic_access_nonce if operation == "login" else F["session"]
            with patch("universal_userio.store.secrets.token_urlsafe", return_value=raw_fixture),                  patch("universal_userio.store.uuid.uuid4", return_value=uuid.UUID(hex=F["token_id"][6:])),                  patch("universal_userio.store.time.time", return_value=F["now"]):
                with pytest.raises(sqlite3.IntegrityError, match="FOREIGN KEY"):
                    if operation == "login":
                        store.login(F["identity"]["username"], synthetic_password)
                    else:
                        store.create_oauth_session(principal.user_id)
            assert not db.in_transaction
            assert db.execute(f"SELECT COUNT(*) FROM {table}").fetchone()[0] == 0
            assert db.execute("SELECT COUNT(*) FROM fixture_commit_child").fetchone()[0] == 0
        finally:
            store.close()
