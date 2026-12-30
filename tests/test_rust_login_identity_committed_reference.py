"""Committed fictional challenge to exact current identity; no account creation."""
from types import SimpleNamespace
from unittest.mock import patch

from test_rust_login_challenge_transaction_reference import DEST, MATCH, fixture, state
from universal_userio.login_codes import LoginCodeService
from universal_userio.store import SQLiteUserIOStore


def seed(db, scenario):
    db.executescript(
        "CREATE TABLE users (id TEXT PRIMARY KEY,username TEXT UNIQUE COLLATE NOCASE,role TEXT);"
        "CREATE TABLE login_identities (id TEXT PRIMARY KEY,user_id TEXT,channel TEXT,identifier TEXT,"
        " display_name TEXT,verified_at REAL,created_at REAL);"
        "INSERT INTO users VALUES ('fictional-owner','fictional-owner-name','owner'),"
        " ('fictional-user','fictional-user-name','user'),('fictional-alias','missing-id','user');"
    )
    db.execute("INSERT INTO login_identities VALUES (?,?,?,?,?,?,?)",
               ("identity-a", "fictional-owner", "email", DEST, "stale-display", 1, 1))
    db.execute("INSERT INTO login_identities VALUES (?,?,?,?,?,?,?)",
               ("identity-b", "fictional-user", "telegram", DEST, "other-channel", 1, 1))
    if scenario == "role_changed":
        db.execute("UPDATE users SET username='fictional-renamed',role='user' WHERE id='fictional-owner'")
    if scenario == "orphan_alias":
        db.execute("UPDATE login_identities SET user_id='missing-id' WHERE id='identity-a'")
    if scenario == "unbound":
        db.execute("DELETE FROM login_identities WHERE id='identity-a'")
    db.commit()


def test_actual_legacy_post_commit_identity_read_on_same_owned_store():
    for scenario in ("normal", "role_changed", "unbound", "orphan_alias"):
        db, service, calls = fixture()
        try:
            seed(db, scenario)
            # Actual legacy read methods, no _resolve registration or output
            # principal. The callback observes only fictional metadata.
            store = service._store
            store.login_identity = lambda **kwargs: SQLiteUserIOStore.login_identity(store, **kwargs)
            store.user = lambda ref: SQLiteUserIOStore.user(store, ref)
            observations = []
            def lookup(**kwargs):
                consumed = db.execute(
                    "SELECT channel,destination,consumed_at FROM login_challenges WHERE id='match'"
                ).fetchone()
                assert tuple(consumed) == ("email", DEST, 10.0)
                assert not db.in_transaction
                principal = SQLiteUserIOStore.login_identity_user(
                    store, channel=kwargs["channel"], identifier=kwargs["identifier"])
                observations.append(None if principal is None else
                                    (principal.user_id, principal.username, principal.role))
                return None

            service._resolve = lookup
            with patch("universal_userio.store.time.time", return_value=10.0):
                assert LoginCodeService.verify_email_code(service, DEST, MATCH) is None
            expected = {
                "normal": ("fictional-owner", "fictional-owner-name", "owner"),
                "role_changed": ("fictional-owner", "fictional-renamed", "user"),
                "unbound": None,
                # Existing unsafe ID-or-username alias, conservative Rust
                # candidate must refuse instead of projecting this row.
                "orphan_alias": ("fictional-alias", "missing-id", "user"),
            }[scenario]
            assert observations == [expected]
            assert state(db)["match"][1] == 10.0
        finally:
            db.close()


def test_failed_challenge_never_observes_identity_in_same_store():
    db, service, _ = fixture()
    try:
        seed(db, "normal")
        observed = []
        service._resolve = lambda **kwargs: observed.append(kwargs)
        with patch("universal_userio.store.time.time", return_value=10.0):
            assert LoginCodeService.verify_email_code(service, DEST, "000000") is None
        assert not observed
        assert state(db)["match"][1] is None
    finally:
        db.close()
