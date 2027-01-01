"""One disposable read-only store: actual OAuth client + code/refresh prechecks."""
import json
import sqlite3
from threading import RLock
from types import SimpleNamespace

import pytest

from test_rust_oauth_code_read_reference import actual_read_prefix
from test_rust_oauth_transaction_fixture_reference import refresh_prefix
from universal_userio.oauth import OAuthError, OAuthProvider
from universal_userio.store import SQLiteUserIOStore

URI = "https://fixture.invalid/callback?a=1"
CODE = "fictional-combined-code"
VERIFIER = "fictional-combined-verifier-é"
REFRESH = "fictional-combined-refresh"


def test_actual_same_store_client_code_and_refresh_preconditions():
    db = sqlite3.connect(":memory:")
    db.row_factory = sqlite3.Row
    hash_value = SQLiteUserIOStore._token_hash
    db.executescript(
        "CREATE TABLE oauth_clients (id TEXT PRIMARY KEY, secret_hash BLOB, redirect_uris TEXT NOT NULL,"
        " token_endpoint_auth_method TEXT NOT NULL, created_at REAL NOT NULL);"
        "CREATE TABLE oauth_authorization_codes (code_hash BLOB PRIMARY KEY,user_id TEXT,client_id TEXT,"
        " redirect_uri TEXT,code_challenge TEXT,scope TEXT,expires_at REAL,used_at REAL);"
        "CREATE TABLE api_tokens (id TEXT PRIMARY KEY,user_id TEXT,token_hash BLOB UNIQUE,kind TEXT,"
        " token_type TEXT,revoked_at REAL,expires_at REAL,oauth_client_id TEXT,scope TEXT,"
        " oauth_connection_id TEXT,hidden_chats TEXT);"
        "CREATE TABLE oauth_connections (id TEXT PRIMARY KEY,user_id TEXT,client_id TEXT,legacy INTEGER);"
        "INSERT INTO oauth_connections VALUES ('fixture-family','fixture-owner','fixture-client',0);"
    )
    db.execute("INSERT INTO oauth_clients VALUES (?,?,?,?,?)",
               ("fixture-client", None, json.dumps([URI]), "none", 1))
    db.execute("INSERT INTO oauth_authorization_codes VALUES (?,?,?,?,?,?,?,NULL)",
               (hash_value(CODE), "fixture-owner", "fixture-client", URI,
                OAuthProvider._pkce_challenge(VERIFIER), "userio", 20))
    db.execute("INSERT INTO api_tokens VALUES (?,?,?,?,?,NULL,?,?,?,'fixture-family',NULL)",
               ("fixture-refresh-id", "fixture-owner", hash_value(REFRESH), "oauth",
                "refresh", 20, "fixture-client", "userio"))
    db.execute("INSERT INTO api_tokens VALUES (?,?,?,?,?,NULL,?,?,?,'orphan-family',NULL)",
               ("fixture-orphan-id", "fixture-owner", hash_value('fictional-orphan-refresh'), "oauth",
                "refresh", 20, "fixture-client", "userio"))
    db.commit()
    db.execute("PRAGMA query_only=ON")
    store = SimpleNamespace(_connection=db, _lock=RLock(), _token_hash=hash_value)
    reached = []

    class StopBeforeCodeConsume(Exception):
        pass
    class StopBeforeRefreshConsume(Exception):
        pass

    def authenticate(id, secret):
        result = SQLiteUserIOStore.authenticate_oauth_client(store, id, secret)
        reached.append("client")
        return result

    def code(**kwargs):
        reached.append("code_read")
        result = actual_read_prefix()(store, **kwargs)
        if result is None:
            return None
        raise StopBeforeCodeConsume()

    def refresh(**kwargs):
        reached.append("refresh_read")
        result = refresh_prefix(read_only=True)(store, **kwargs)
        if not result:
            return None
        raise StopBeforeRefreshConsume()

    store.authenticate_oauth_client = authenticate
    store.redeem_oauth_code = code
    store.rotate_oauth_refresh = refresh
    provider = OAuthProvider(store)
    code_values = {"grant_type": "authorization_code", "client_id": "fixture-client",
                   "redirect_uri": URI, "code": CODE, "code_verifier": VERIFIER}
    refresh_values = {"grant_type": "refresh_token", "client_id": "fixture-client",
                      "refresh_token": REFRESH}
    try:
        for values, expected, path in (
            (code_values, StopBeforeCodeConsume, "code_read"),
            (refresh_values, StopBeforeRefreshConsume, "refresh_read"),
        ):
            reached.clear()
            with pytest.raises(expected):
                provider.token(values, None)
            assert reached == ["client", path]
            reached.clear()
            with pytest.raises(OAuthError) as error:
                provider.token({**values, "client_secret": "fictional-unexpected"}, None)
            assert error.value.error == "invalid_client"
            assert reached == ["client"]
        reached.clear()
        with pytest.raises(OAuthError) as error:
            provider.token({**code_values, "code_verifier": ""}, None)
        assert error.value.error == "invalid_grant"
        assert reached == ["client"]
        reached.clear()
        with pytest.raises(OAuthError) as error:
            provider.token({**code_values, "code_verifier": "fictional-wrong"}, None)
        assert error.value.error == "invalid_grant"
        assert reached == ["client", "code_read"]
        reached.clear()
        with pytest.raises(OAuthError):
            provider.token({**refresh_values, "refresh_token": "fictional-missing"}, None)
        assert reached == ["client", "refresh_read"]
        reached.clear()
        with pytest.raises(OAuthError):
            provider.token({**refresh_values, "refresh_token": "fictional-orphan-refresh"}, None)
        assert reached == ["client", "refresh_read"]
        assert db.execute("SELECT used_at FROM oauth_authorization_codes").fetchone()[0] is None
        assert all(row[0] is None for row in db.execute("SELECT revoked_at FROM api_tokens"))
    finally:
        db.close()
