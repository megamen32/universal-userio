"""Existing stored-token authentication contract; only fictional in-memory records.

The source-only native candidate is unactivated. This checks its SQL against
the actual legacy verifier and restriction metadata without opening a socket
or reading real credentials. Token ID is checked only after a matched receipt.
"""
import hashlib
import json
import os
from pathlib import Path
import re
from unittest.mock import patch

from universal_userio.personal_tokens import PersonalTokens
from universal_userio.store import SQLiteUserIOStore

ROOT = Path(__file__).resolve().parents[1]
SOURCE = (ROOT / "rust/userio-read-store/src/private_stored_token.rs").read_text()


def query(name):
    return re.search(rf'const {name}: &str =\s*"([^"]+)";', SOURCE).group(1)


def test_actual_personal_bearer_matches_exact_metadata_and_current_state():
    with patch.dict(os.environ, {"USERIO_CORE_READ_VALIDATION":"python", "USERIO_INBOUND_CONNECTORS":"[]",
                                 "USERIO_AUTO_ACCOUNT_HOSTS":""}, clear=True):
        store = SQLiteUserIOStore(":memory:")
        try:
            owner = store.owner()
            named = PersonalTokens(store)
            for scope in ("full_access", "read_only", "meeting_recording"):
                issued = named.create(owner.user_id, "fictional-test", scope=scope)
                principal = store.authenticate_token(issued["token"])
                assert principal is not None
                assert principal.user_id == owner.user_id
                assert principal.read_only == (scope == "read_only")
                assert principal.meeting_recorder == (scope == "meeting_recording")
                assert principal.messenger_grants is None
                assert principal.token_id == issued["id"]
                assert store.authenticate_token_id(principal.token_id) == principal
                digest = hashlib.sha256(issued["token"].encode()).digest()
                row = store._connection.execute(query("MATCH_DIGEST"), (digest,10)).fetchone()
                assert tuple(row)[:6] == (owner.user_id, owner.username, owner.role, issued["id"], "personal",scope)
                rechecked = store._connection.execute(query("RECHECK_ID"), (principal.token_id,10,digest)).fetchone()
                assert tuple(rechecked) == tuple(row)
                assert named.revoke(owner.user_id, issued["id"])
                assert store.authenticate_token(issued["token"]) is None
                assert store._connection.execute(query("MATCH_DIGEST"),(digest,10)).fetchone() is None
                assert store._connection.execute(query("RECHECK_ID"),(principal.token_id,10,digest)).fetchone() is None
        finally:
            store.close()


def test_actual_fictional_scoped_and_expiring_token_metadata():
    with patch.dict(os.environ, {"USERIO_CORE_READ_VALIDATION":"python","USERIO_INBOUND_CONNECTORS":"[]",
                                 "USERIO_AUTO_ACCOUNT_HOSTS":""}, clear=True):
        store = SQLiteUserIOStore(":memory:")
        try:
            owner=store.owner()
            grants=[{"account_ref":"fictional-account","access":"read_only","chats":[
                {"conversation_id":"fictional-chat","access":"read_only"}],"telegram_admin":False}]
            # The fixture records exercise only the existing read verifier.
            # No real grants are issued and no authorization action follows.
            store._connection.execute("INSERT INTO oauth_connections(id,user_id,client_id,created_at,legacy)"
                                      " VALUES ('fixture-family',?,'fictional-client',0,0)", (owner.user_id,))
            store._connection.execute("INSERT INTO oauth_connections(id,user_id,client_id,created_at,legacy)"
                                      " VALUES ('fixture-foreign-family','fictional-foreign-owner','fictional-client',0,0)")
            cases=[
                ("fixture-actions","personal","access","messenger_actions",["fictional-account"],None),
                ("fixture-legacy","personal","access","telegram_admin",["fictional-account"],None),
                ("fixture-scoped","personal","access","scoped_messenger",grants,None),
                ("fixture-oauth","oauth","access","userio",None,20.0),
                ("fixture-orphan","oauth","access","userio",None,20.0),
                ("fixture-foreign","oauth","access","userio",None,20.0),
                ("fixture-other-client","oauth","access","userio",None,20.0),
                ("fixture-refresh","oauth","refresh","userio",None,None),
                ("fixture-mandate","task_mandate","access",None,None,None),
            ]
            for name,kind,token_type,scope,refs,expiry in cases:
                digest=hashlib.sha256(name.encode()).digest()
                client = ("other-fixture-client" if name == "fixture-other-client" else "fictional-client") if kind == "oauth" else None
                family = ({"fixture-orphan": None, "fixture-foreign": "fixture-foreign-family"}.get(name, "fixture-family")
                          if kind == "oauth" else None)
                store._connection.execute(
                    "INSERT INTO api_tokens(id,user_id,token_hash,created_at,kind,token_type,scope,account_refs,expires_at,"
                    "oauth_client_id,oauth_connection_id) VALUES(?,?,?,?,?,?,?,?,?,?,?)",
                    ("id-"+name,owner.user_id,digest,0,kind,token_type,scope,None if refs is None else json.dumps(refs),
                     expiry,client,family),
                )
                with patch("universal_userio.store.time.time",return_value=10.0):
                    principal=store.authenticate_token(name)
                row=store._connection.execute(query("MATCH_DIGEST"),(digest,10)).fetchone()
                if token_type!="access" or kind=="task_mandate" or name in {
                    "fixture-orphan", "fixture-foreign", "fixture-other-client"
                }:
                    assert principal is None and row is None
                else:
                    assert principal is not None and row is not None
                    assert tuple(row)[:6]==(owner.user_id,owner.username,owner.role,"id-"+name,kind,scope)
                    if kind == "oauth":
                        assert principal.oauth_connection_id == family and principal.oauth_client_id == client
                        assert tuple(row)[8:10] == (client, family)
                    if scope in {"telegram_admin","messenger_actions","scoped_messenger"}:
                        assert principal.messenger_accounts==("fictional-account",)
                    if scope=="scoped_messenger":
                        assert principal.messenger_grants==tuple(grants)
                    if scope=="telegram_admin":
                        assert principal.read_only
                if expiry is not None:
                    with patch("universal_userio.store.time.time",return_value=expiry):
                        assert store.authenticate_token(name) is None
                    assert store._connection.execute(query("MATCH_DIGEST"),(digest,expiry)).fetchone() is None
        finally:
            store.close()

def test_effective_visibility_uses_current_family_or_legacy_token_policy():
    with patch.dict(os.environ, {"USERIO_CORE_READ_VALIDATION": "python", "USERIO_INBOUND_CONNECTORS": "[]",
                                 "USERIO_AUTO_ACCOUNT_HOSTS": ""}, clear=True):
        store = SQLiteUserIOStore(":memory:")
        try:
            owner = store.owner()
            digest = store._token_hash("fictional-family-bearer")
            store._connection.execute("INSERT INTO oauth_connections(id,user_id,client_id,created_at,legacy,hidden_chats)"
                                      " VALUES ('fixture-family',?,'fictional-client',0,0,?)",
                                      (owner.user_id, json.dumps(["fictional-family-hidden"])))
            store._connection.execute("INSERT INTO api_tokens(id,user_id,token_hash,created_at,kind,token_type,scope,"
                                      "oauth_client_id,oauth_connection_id,hidden_chats)"
                                      " VALUES ('fixture-token',?,?,0,'oauth','access','userio','fictional-client',"
                                      "'fixture-family',?)", (owner.user_id, digest, json.dumps(["fictional-legacy-hidden"])))
            for legacy, expected in ((0, "fictional-family-hidden"), (1, "fictional-legacy-hidden")):
                store._connection.execute("UPDATE oauth_connections SET legacy=?", (legacy,))
                principal = store.authenticate_token("fictional-family-bearer")
                assert principal.hidden_chats == (expected,)
                match = store._connection.execute(query("MATCH_DIGEST"), (digest, 10)).fetchone()
                recheck = store._connection.execute(query("RECHECK_ID"), ("fixture-token", 10, digest)).fetchone()
                assert tuple(match) == tuple(recheck)
                assert json.loads(match[10]) == [expected]
            # This SQL is metadata-only; the native verifier must refuse a
            # hidden/malformed policy rather than return an unrestricted scope.
        finally:
            store.close()


def test_recheck_requires_previous_digest_and_current_user_row():
    with patch.dict(os.environ, {"USERIO_CORE_READ_VALIDATION": "python",
                                 "USERIO_INBOUND_CONNECTORS": "[]",
                                 "USERIO_AUTO_ACCOUNT_HOSTS": ""}, clear=True):
        store = SQLiteUserIOStore(":memory:")
        try:
            owner = store.owner()
            issued = PersonalTokens(store).create(owner.user_id, "fixture-recheck", scope="read_only")
            token_id = issued["id"]
            digest = hashlib.sha256(issued["token"].encode()).digest()
            old = store._connection.execute(query("MATCH_DIGEST"), (digest, 10)).fetchone()
            assert old is not None
            assert store.authenticate_token_id(token_id) == store.authenticate_token(issued["token"])
            store._connection.execute("UPDATE users SET role='user' WHERE id=?", (owner.user_id,))
            changed = store._connection.execute(query("RECHECK_ID"), (token_id, 10, digest)).fetchone()
            assert changed is not None and tuple(changed) != tuple(old)
            assert store.authenticate_token_id(token_id).role == "user"
            replacement = hashlib.sha256(b"fictional-replacement").digest()
            store._connection.execute("UPDATE api_tokens SET token_hash=? WHERE id=?", (replacement, token_id))
            assert store.authenticate_token(issued["token"]) is None
            assert store._connection.execute(query("RECHECK_ID"), (token_id, 10, digest)).fetchone() is None
            store._connection.execute("DELETE FROM users WHERE id=?", (owner.user_id,))
            assert store._connection.execute(query("RECHECK_ID"), (token_id, 10, replacement)).fetchone() is None
        finally:
            store.close()
