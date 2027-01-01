"""Exact legacy OAuth registered client lookup/credential selection, offline."""
import json
from pathlib import Path
import sqlite3
from threading import RLock
from types import SimpleNamespace

from universal_userio.oauth import OAuthError, OAuthProvider
from universal_userio.store import SQLiteUserIOStore

ROOT = Path(__file__).resolve().parents[1]
FIXTURE = ROOT / "rust/userio-read-store/tests/fixtures/oauth_client_read.json"
REDIRECTS = ["https://fixture.invalid/callback?a=1", "https://fixture.invalid/callback"]


def fixture(case):
    db = sqlite3.connect(":memory:")
    db.row_factory = sqlite3.Row
    db.execute("CREATE TABLE oauth_clients (id TEXT PRIMARY KEY, secret_hash BLOB,"
               "redirect_uris TEXT NOT NULL, token_endpoint_auth_method TEXT NOT NULL,"
               "created_at REAL NOT NULL)")
    digest = None if case["stored_secret"] is None else SQLiteUserIOStore._token_hash(case["stored_secret"])
    if case["short_hash"]:
        digest = digest[:7]
    db.execute("INSERT INTO oauth_clients VALUES (?,?,?,?,?)", (
        "fixture-client", digest, case["redirect_json"], case["method"], case["created_at"],
    ))
    db.commit()
    db.execute("PRAGMA query_only=ON")
    store = SimpleNamespace(_connection=db, _lock=RLock(), _token_hash=SQLiteUserIOStore._token_hash)
    return db, store


def reference():
    good = "fictional-client-check-é"
    rows = []
    for name, changes in [
        ("basic_correct", {"basic": ["fixture-client", good]}),
        ("post_correct", {"method": "client_secret_post", "form_secret": good}),
        ("basic_registered_form_legacy", {"form_secret": good}),
        ("post_registered_basic_legacy", {"method": "client_secret_post", "basic": ["fixture-client", good]}),
        ("basic_precedence", {"basic": ["fixture-client", good], "form_secret": "fictional-wrong"}),
        ("basic_conflicting_id", {"basic": ["fixture-client", good], "form_id": "other-fixture"}),
        ("missing_form_id", {"form_id": ""}),
        ("wrong_case_id", {"form_id": "Fixture-client", "form_secret": good}),
        ("wrong_secret", {"form_secret": "fictional-wrong"}),
        ("missing_secret", {}),
        ("empty_secret", {"form_secret": ""}),
        ("short_hash", {"form_secret": good, "short_hash": True}),
        ("public_no_secret", {"method": "none", "stored_secret": None}),
        ("public_empty_secret", {"method": "none", "stored_secret": None, "form_secret": ""}),
        ("public_basic_empty_legacy", {"method": "none", "stored_secret": None, "basic": ["fixture-client", ""]}),
        ("public_secret_denied", {"method": "none", "stored_secret": None, "form_secret": good}),
        ("old_created_at_no_client_expiry", {"form_secret": good, "created_at": -1000000}),
        ("confidential_missing_hash", {"form_secret": good, "stored_secret": None}),
        ("unknown_method", {"method": "fictional-unknown", "form_secret": good}),
        ("malformed_redirect_json", {"form_secret": good, "redirect_json": "{"}),
        ("malformed_public_hash", {"method": "none"}),
    ]:
        case = dict(name=name, method="client_secret_basic", stored_secret=good,
                    form_id="fixture-client", form_secret=None, basic=None,
                    redirect_json=json.dumps(REDIRECTS), short_hash=False, created_at=1)
        case.update(changes)
        db, store = fixture(case)
        try:
            values = {"client_id": case["form_id"]}
            if case["form_secret"] is not None:
                values["client_secret"] = case["form_secret"]
            basic = tuple(case["basic"]) if case["basic"] is not None else None
            try:
                client_id, secret = OAuthProvider._client_credentials(values, basic)
                result = SQLiteUserIOStore.authenticate_oauth_client(store, client_id, secret)
            except OAuthError:
                observed = "invalid_client"
            except (TypeError, ValueError):
                observed = "unavailable"
            else:
                observed = "verified_metadata" if result is not None else "invalid_client"
                if result is not None:
                    assert result["client_id"] == "fixture-client"
                    assert result["redirect_uris"] == REDIRECTS
                    assert result["token_endpoint_auth_method"] == case["method"]
            case["legacy"] = observed
            case["expected"] = "unavailable" if name in {"unknown_method", "malformed_public_hash"} else observed
            rows.append(case)
        finally:
            db.close()
    return rows


def test_actual_legacy_oauth_client_read_fixture():
    assert json.loads(FIXTURE.read_text()) == reference()


def test_client_refusal_precedes_code_or_refresh_delegate():
    class StopBeforeCode(Exception):
        pass
    class StopBeforeRefresh(Exception):
        pass
    public = dict(stored_secret=None, short_hash=False, redirect_json=json.dumps(REDIRECTS),
                  method="none", created_at=1)
    db, store = fixture(public)
    try:
        # Real legacy client verification, only synthetic code/refresh delegate
        # sentinels. No actual code, refresh token, write or grant is issued.
        store.authenticate_oauth_client = lambda client, secret: SQLiteUserIOStore.authenticate_oauth_client(store, client, secret)
        def code(**kwargs):
            raise StopBeforeCode()
        def refresh(**kwargs):
            raise StopBeforeRefresh()
        store.redeem_oauth_code = code
        store.rotate_oauth_refresh = refresh
        provider = OAuthProvider(store)
        import pytest
        data = {"client_id": "fixture-client", "grant_type": "authorization_code",
                "code": "fictional-code", "redirect_uri": REDIRECTS[0]}
        with pytest.raises(OAuthError, match="code_verifier is required"):
            provider.token(data, None)
        with pytest.raises(StopBeforeCode):
            provider.token({**data, "code_verifier": "fictional-é"}, None)
        refresh_data = {"client_id": "fixture-client", "grant_type": "refresh_token",
                        "refresh_token": "fictional-refresh"}
        with pytest.raises(StopBeforeRefresh):
            provider.token(refresh_data, None)
        for values in (data, refresh_data):
            try:
                provider.token({**values, "client_secret": "fictional-unexpected"}, None)
            except OAuthError as error:
                assert (error.error, error.status) == ("invalid_client", 401)
            else:
                raise AssertionError("client rejection did not stop operation")
    finally:
        db.close()


if __name__ == "__main__":
    FIXTURE.write_text("[\n" + ",\n".join(json.dumps(c, ensure_ascii=False) for c in reference()) + "\n]\n")
