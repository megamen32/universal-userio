"""Actual legacy password login and native equivalent SQLite token shape."""
import hashlib
from pathlib import Path
from universal_userio.store import SQLiteUserIOStore


def test_actual_legacy_password_login_shape_and_scope(tmp_path):
    store = SQLiteUserIOStore(tmp_path/"fictional-auth.sqlite3")
    phrase = "fictional-phrase"
    try:
        principal, _ = store.create_user("fixture-login",phrase)
        before = store._connection.execute("SELECT COUNT(*) FROM api_tokens WHERE user_id=?",(principal.user_id,)).fetchone()[0]
        assert store.login("fixture-login","wrong-fictional-phrase") is None
        assert store.login("missing-fixture","wrong-fictional-phrase") is None
        matched, issued = store.login(" FIXTURE-LOGIN ",phrase)
        assert matched.user_id==principal.user_id and matched.role=="user"
        assert issued.startswith("uio_") and len(issued)==47
        digest=hashlib.sha256(issued.encode()).digest()
        row=store._connection.execute("SELECT id,user_id,kind,token_type,scope,revoked_at,expires_at,account_refs FROM api_tokens WHERE token_hash=?",(digest,)).fetchone()
        assert row[0].startswith("token_") and len(row[0])==38
        assert tuple(row)[1:]==(principal.user_id,"personal","access",None,None,None,None)
        assert store._connection.execute("SELECT COUNT(*) FROM api_tokens WHERE user_id=?",(principal.user_id,)).fetchone()[0]==before+1
        assert store.authenticate_token(issued).user_id==principal.user_id
    finally:
        store.close()
