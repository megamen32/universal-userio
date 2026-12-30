"""Existing logout/named token revocation on fictional no-write observations.

Legacy methods execute against a recorder or read-only SQL CTE. No actual
credentials, session issuance/deletion, DB mutation, account access, network,
route activation or external effects.
"""
import ast
from contextlib import nullcontext
from pathlib import Path
import sqlite3
from types import SimpleNamespace
from unittest.mock import patch

import pytest

from universal_userio.personal_tokens import PersonalTokens

ROOT = Path(__file__).resolve().parents[1]
HTTP = ast.parse((ROOT / "src/universal_userio/http_api.py").read_text())


def method(name):
    return next(n for n in ast.walk(HTTP) if isinstance(n,ast.FunctionDef) and n.name==name)


def test_actual_logout_clears_cookie_only_and_keeps_redirect_contract():
    post=method("do_POST")
    branch=next(n for n in post.body if isinstance(n,ast.If) and ast.unparse(n.test)=="path == '/auth/logout'")
    # Execute just the unchanged branch and existing cookie/redirect helpers.
    # No actual HTTP response or auto-account side effect is performed.
    post.body=branch.body
    post.name="logout"
    post.decorator_list=[]
    namespace={}
    exec(compile(ast.fix_missing_locations(ast.Module(body=[post,method("_session_cookie"),method("_redirect")],
                                                       type_ignores=[])), "<existing logout>", "exec"),namespace)
    for auto in (False,True):
        for secure in (False,True):
            responses=[]
            request=SimpleNamespace(
                _auto_account_enabled=lambda:auto,
                _base_url=lambda:"https://fixture.invalid" if secure else "http://fixture.invalid",
                send_response=lambda status:responses.append(("status",status)),
                send_header=lambda key,value:responses.append((key,value)),
                end_headers=lambda:responses.append(("end",)),
                _send_auto_account_cookie=lambda:responses.append(("existing-auto-cookie-effect",)),
            )
            request._session_cookie=namespace["_session_cookie"].__get__(request)
            request._redirect=namespace["_redirect"].__get__(request)
            namespace["logout"](request)
            expected="userio_web_session=; Max-Age=0; Path=/; HttpOnly; SameSite=Lax"
            if secure:
                expected+="; Secure"
            assert responses==[
                ("status",302),("Location","/" if auto else "/login"),("Set-Cookie",expected),
                ("existing-auto-cookie-effect",),("Content-Length","0"),("end",),
            ]


class NoWriteConnection:
    def __init__(self,rows,fail_commit=False):
        self.rows=rows
        self.fail_commit=fail_commit
        self.calls=[]
        self.inside=False
        self.committed=False
    def __enter__(self):
        self.inside=True
        return self
    def __exit__(self,*_):
        self.inside=False
        if self.fail_commit:
            raise RuntimeError("fictional commit failure")
        self.committed=True
    def execute(self,sql,args):
        assert self.inside
        self.calls.append((" ".join(sql.split()),args))
        return SimpleNamespace(rowcount=self.rows)


def test_actual_named_token_revoke_exact_transaction_and_idempotent_outcome():
    query=None
    for rows in (0,1,2):
        spy=NoWriteConnection(rows)
        tokens=SimpleNamespace(store=SimpleNamespace(_lock=nullcontext(),_connection=spy))
        with patch("universal_userio.personal_tokens.time.time",return_value=10.0):
            result=PersonalTokens.revoke(tokens,"fictional-owner","fictional-id")
        assert result==(rows==1)
        assert spy.committed and not spy.inside
        assert len(spy.calls)==1
        query,args=spy.calls[0]
        assert args==(10.0,"fictional-id","fictional-owner")
        assert query=="UPDATE api_tokens SET revoked_at=? WHERE id=? AND user_id=? AND kind='personal' AND name<>'' AND revoked_at IS NULL"
    failed=NoWriteConnection(1,fail_commit=True)
    tokens=SimpleNamespace(store=SimpleNamespace(_lock=nullcontext(),_connection=failed))
    with pytest.raises(RuntimeError,match="fictional commit failure"):
        PersonalTokens.revoke(tokens,"fictional-owner","fictional-id")
    assert not failed.committed
    # Compare exact legacy update predicate on read-only synthetic metadata.
    predicate=query.split(" WHERE ",1)[1]
    sql="WITH api_tokens(id,user_id,kind,name,revoked_at) AS (VALUES(?,?,?,?,?)) SELECT count(*) FROM api_tokens WHERE "+predicate
    cases=[
        (("fictional-id","fictional-owner","personal","fixture",None),1),
        (("fictional-id","fictional-owner","personal","fixture",9),0),
        (("fictional-id","other-owner","personal","fixture",None),0),
        (("other-id","fictional-owner","personal","fixture",None),0),
        (("fictional-id","fictional-owner","personal","",None),0),
        (("fictional-id","fictional-owner","oauth","fixture",None),0),
    ]
    with sqlite3.connect(":memory:") as db:
        db.execute("PRAGMA query_only=ON")
        for row,expected in cases:
            assert db.execute(sql,row+("fictional-id","fictional-owner")).fetchone()[0]==expected
