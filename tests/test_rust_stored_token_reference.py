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
            cases=[
                ("fixture-actions","personal","access","messenger_actions",["fictional-account"],None),
                ("fixture-legacy","personal","access","telegram_admin",["fictional-account"],None),
                ("fixture-scoped","personal","access","scoped_messenger",grants,None),
                ("fixture-oauth","oauth","access","userio",None,20.0),
                ("fixture-refresh","oauth","refresh","userio",None,None),
                ("fixture-mandate","task_mandate","access",None,None,None),
            ]
            for name,kind,token_type,scope,refs,expiry in cases:
                digest=hashlib.sha256(name.encode()).digest()
                store._connection.execute(
                    "INSERT INTO api_tokens(id,user_id,token_hash,created_at,kind,token_type,scope,account_refs,expires_at)"
                    " VALUES(?,?,?,?,?,?,?,?,?)",
                    ("id-"+name,owner.user_id,digest,0,kind,token_type,scope,None if refs is None else json.dumps(refs),expiry),
                )
                with patch("universal_userio.store.time.time",return_value=10.0):
                    principal=store.authenticate_token(name)
                row=store._connection.execute(query("MATCH_DIGEST"),(digest,10)).fetchone()
                if token_type!="access" or kind=="task_mandate":
                    assert principal is None and row is None
                else:
                    assert principal is not None and row is not None
                    assert tuple(row)[:6]==(owner.user_id,owner.username,owner.role,"id-"+name,kind,scope)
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
