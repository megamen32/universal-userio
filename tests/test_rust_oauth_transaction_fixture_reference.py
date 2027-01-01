"""Disposable legacy OAuth transaction prerequisites; no token mint/issuance."""
import ast
import hmac
from pathlib import Path
import sqlite3
from threading import RLock
from types import SimpleNamespace
from unittest.mock import patch

import pytest

from universal_userio.oauth import OAuthProvider
from universal_userio.store import SQLiteUserIOStore

ROOT = Path(__file__).resolve().parents[1]
URI = "https://fixture.invalid/callback"
CODE = "fictional-transaction-code"
VERIFIER = "fictional-transaction-verifier"
REFRESH = "fictional-transaction-refresh"


class RollbackFixture(Exception):
    pass


def code_store():
    db = sqlite3.connect(":memory:")
    db.row_factory = sqlite3.Row
    db.execute("CREATE TABLE oauth_authorization_codes (code_hash BLOB PRIMARY KEY,user_id TEXT,"
               "client_id TEXT,redirect_uri TEXT,code_challenge TEXT,scope TEXT,expires_at REAL,used_at REAL)")
    db.execute("INSERT INTO oauth_authorization_codes VALUES (?,?,?,?,?,?,?,NULL)", (
        SQLiteUserIOStore._token_hash(CODE), "fixture-owner", "fixture-client", URI,
        OAuthProvider._pkce_challenge(VERIFIER), "userio", 20,
    ))
    db.commit()
    return db, SimpleNamespace(_connection=db, _lock=RLock(), _token_hash=SQLiteUserIOStore._token_hash)


def legacy_code_prefix_rollback():
    # The actual legacy function's row selection, guard and conditional update
    # run against a fictional database; force an exception before its commit.
    tree = ast.parse((ROOT / "src/universal_userio/store.py").read_text())
    node, = [n for n in ast.walk(tree) if isinstance(n, ast.FunctionDef) and n.name == "redeem_oauth_code"]
    block = node.body[1]
    assert isinstance(block, ast.With)
    assert "UPDATE oauth_authorization_codes" in ast.unparse(block.body[2])
    block.body = block.body[:3] + [ast.parse("raise RollbackFixture()").body[0]]
    node.body = node.body[:2]
    scope = {"hmac": hmac, "time": SimpleNamespace(time=lambda: 10.0), "RollbackFixture": RollbackFixture}
    exec(compile(ast.fix_missing_locations(ast.Module(body=[node], type_ignores=[])), "<code rollback>", "exec"), scope)
    return scope["redeem_oauth_code"]


def test_actual_legacy_code_commit_and_rollback_on_disposable_store():
    db, store = code_store()
    args = dict(code=CODE, client_id="fixture-client", redirect_uri=URI,
                code_challenge=OAuthProvider._pkce_challenge(VERIFIER))
    try:
        # Legacy exact used/expiry/client/redirect/proof guards refuse first.
        with patch("universal_userio.store.time.time", return_value=10.0):
            for changes in ({"client_id": "other-fixture"}, {"redirect_uri": URI + "/"},
                            {"code_challenge": "fictional-wrong"}):
                assert SQLiteUserIOStore.redeem_oauth_code(store, **{**args, **changes}) is None
        assert db.execute("SELECT used_at FROM oauth_authorization_codes").fetchone()[0] is None
        with pytest.raises(RollbackFixture):
            legacy_code_prefix_rollback()(store, **args)
        assert db.execute("SELECT used_at FROM oauth_authorization_codes").fetchone()[0] is None
        with patch("universal_userio.store.time.time", return_value=20.0):
            assert SQLiteUserIOStore.redeem_oauth_code(store, **args) is None
        with patch("universal_userio.store.time.time", return_value=10.0):
            assert SQLiteUserIOStore.redeem_oauth_code(store, **args) == ("fixture-owner", "userio")
            assert SQLiteUserIOStore.redeem_oauth_code(store, **args) is None
        assert db.execute("SELECT used_at FROM oauth_authorization_codes").fetchone()[0] == 10.0
    finally:
        db.close()


def refresh_prefix(rollback=False, *, read_only=False):
    # Execute every actual precondition, including the grant-family identity
    # and legacy restriction guards. Stop before mutation for read-only mode,
    # or immediately after the conditional revoke for the rollback witness.
    tree = ast.parse((ROOT / "src/universal_userio/store.py").read_text())
    node, = [n for n in ast.walk(tree) if isinstance(n, ast.FunctionDef) and n.name == "rotate_oauth_refresh"]
    block = node.body[1]
    assert isinstance(block, ast.With)
    index, = [i for i, stmt in enumerate(block.body)
              if "UPDATE api_tokens SET revoked_at" in ast.unparse(stmt)]
    assert isinstance(block.body[index], ast.If)
    assert "secrets.token_urlsafe" in ast.unparse(block.body[index + 1])
    stop = index if read_only else index + 1
    block.body = block.body[:stop] + [
        ast.parse("raise RollbackFixture()" if rollback else "return True").body[0]
    ]
    node.body = node.body[:2]
    scope = {"time": SimpleNamespace(time=lambda: 10.0), "RollbackFixture": RollbackFixture,
             "__name__": "universal_userio.store", "__package__": "universal_userio"}
    exec(compile(ast.fix_missing_locations(ast.Module(body=[node], type_ignores=[])), "<refresh prerequisite>", "exec"), scope)
    return scope["rotate_oauth_refresh"]


def test_actual_legacy_refresh_old_row_prerequisite_and_rollback():
    db = sqlite3.connect(":memory:")
    db.row_factory = sqlite3.Row
    db.executescript("CREATE TABLE api_tokens (id TEXT PRIMARY KEY,user_id TEXT,token_hash BLOB UNIQUE,kind TEXT,"
                     "token_type TEXT,revoked_at REAL,expires_at REAL,oauth_client_id TEXT,"
                     "oauth_connection_id TEXT,hidden_chats TEXT);"
                     "CREATE TABLE oauth_connections (id TEXT PRIMARY KEY,user_id TEXT,client_id TEXT,legacy INTEGER);"
                     "INSERT INTO oauth_connections VALUES ('fixture-family','fixture-owner','fixture-client',0);")
    db.execute("INSERT INTO api_tokens VALUES (?, 'fixture-owner',?, 'oauth','refresh',NULL,20,"
               "'fixture-client','fixture-family',NULL)", ("fixture-old", SQLiteUserIOStore._token_hash(REFRESH)))
    db.commit()
    store = SimpleNamespace(_connection=db, _lock=RLock(), _token_hash=SQLiteUserIOStore._token_hash)
    args = {"refresh_token": REFRESH, "client_id": "fixture-client"}
    try:
        assert refresh_prefix(False)(store, **{**args, "client_id": "other-fixture"}) is None
        assert refresh_prefix(False)(store, **{**args, "refresh_token": "fictional-missing"}) is None
        for column, value, restore in (("user_id", "wrong-owner", "fixture-owner"),
                                        ("client_id", "wrong-client", "fixture-client"),
                                        ("id", "wrong-family", "fixture-family")):
            with db:
                db.execute(f"UPDATE oauth_connections SET {column}=?", (value,))
            assert refresh_prefix(False)(store, **args) is None
            assert db.execute("SELECT revoked_at FROM api_tokens").fetchone()[0] is None
            with db:
                db.execute(f"UPDATE oauth_connections SET {column}=?", (restore,))
        with db:
            db.execute("UPDATE oauth_connections SET legacy=1")
            db.execute("INSERT INTO api_tokens VALUES ('fixture-restricted-access','fixture-owner',?,"
                       "'oauth','access',NULL,20,'fixture-client','fixture-family',?)",
                       (SQLiteUserIOStore._token_hash('fictional-restricted-access'), '["fictional-chat"]'))
        assert refresh_prefix(False)(store, **args) is None
        assert db.execute("SELECT revoked_at FROM api_tokens WHERE id='fixture-old'").fetchone()[0] is None
        with db:
            db.execute("DELETE FROM api_tokens WHERE id='fixture-restricted-access'")
        with pytest.raises(RollbackFixture):
            refresh_prefix(True)(store, **args)
        assert db.execute("SELECT revoked_at FROM api_tokens").fetchone()[0] is None
        assert refresh_prefix(False)(store, **args) is True
        assert refresh_prefix(False)(store, **args) is None
        assert db.execute("SELECT revoked_at FROM api_tokens").fetchone()[0] == 10.0
        assert db.execute("SELECT count(*) FROM api_tokens").fetchone()[0] == 1
    finally:
        db.close()


def test_exact_rust_fixture_metadata_sql_rolls_back_second_receipt_failure():
    # Execute only the candidate's actual fixture SQL with Python SQLite,
    # never the native Rust transaction or a real token store. This tests the
    # row-atomicity contract independently; Rust execution remains pending.
    import re
    source = (ROOT / "rust/userio-read-store/src/oauth_refresh_transaction_fixture_tests.rs").read_text()
    update, = re.findall(r'"(UPDATE main\.api_tokens SET revoked_at=\?1[^"]+?)"', source)
    insert, = re.findall(r'"(INSERT INTO main\.fixture_replacement_metadata VALUES[^"]+?)"', source)
    for collision in (True, False):
        db = sqlite3.connect(":memory:")
        try:
            db.executescript(
                "CREATE TABLE api_tokens (id TEXT PRIMARY KEY,user_id TEXT,token_hash BLOB UNIQUE,"
                "oauth_client_id TEXT,scope TEXT,kind TEXT,token_type TEXT,revoked_at REAL,expires_at REAL);"
                "CREATE TABLE fixture_replacement_metadata (id TEXT PRIMARY KEY,owner_id TEXT,"
                "client_id TEXT,scope TEXT,kind TEXT,token_type TEXT,expires_at REAL,revoked_at REAL);"
            )
            digest = bytes([17] * 32)
            db.execute("INSERT INTO api_tokens VALUES ('fixture-old','fixture-owner',?,"
                       "'fixture-client','userio','oauth','refresh',NULL,20)", (digest,))
            if collision:
                db.execute("INSERT INTO fixture_replacement_metadata VALUES"
                           " ('fixture-refresh-metadata','unrelated','unrelated','userio','oauth','refresh',1,NULL)")
            db.commit()

            def run():
                with db:
                    assert db.execute(update, (10, "fixture-old", digest, 20, "fixture-owner",
                                               "fixture-client", "userio")).rowcount == 1
                    assert db.execute(insert, ("fixture-access-metadata", "fixture-owner",
                                               "fixture-client", "userio", "access", 3610)).rowcount == 1
                    db.execute(insert, ("fixture-refresh-metadata", "fixture-owner",
                                        "fixture-client", "userio", "refresh", 2592010))

            if collision:
                with pytest.raises(sqlite3.IntegrityError):
                    run()
                assert db.execute("SELECT revoked_at FROM api_tokens").fetchone()[0] is None
                assert db.execute("SELECT id,owner_id FROM fixture_replacement_metadata").fetchall() == [
                    ("fixture-refresh-metadata", "unrelated")
                ]
            else:
                run()
                assert db.execute("SELECT revoked_at FROM api_tokens").fetchone()[0] == 10
                assert db.execute("SELECT token_type,expires_at FROM fixture_replacement_metadata ORDER BY token_type").fetchall() == [
                    ("access", 3610), ("refresh", 2592010)
                ]
        finally:
            db.close()
