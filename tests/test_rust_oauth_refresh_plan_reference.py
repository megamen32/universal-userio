"""Existing OAuth refresh decisions on no-write fictional observations only.

The actual legacy methods run, but no SQL writes, credentials, actual token
minting, network or provider activity are performed. The generated marker is
supplied by the test and only replacement record metadata is recorded.
"""
from contextlib import nullcontext
import hashlib
import sqlite3
from types import SimpleNamespace
from unittest.mock import patch

import pytest

from universal_userio.oauth import OAuthError, OAuthProvider
from universal_userio.store import SQLiteUserIOStore

NOW=100.0
CLIENT="fictional-client"
FAMILY="fictional-family"
ROW={"id":"fictional-refresh-record","user_id":"fictional-owner","oauth_client_id":CLIENT,"scope":"userio","oauth_connection_id":FAMILY}


class NoWriteConnection:
    def __init__(self,row,revoked_rows=1,fail_commit=False, family=None, restricted=False):
        self.row=row
        self.family={"legacy":0} if family is None else family
        self.restricted=restricted
        self.revoked_rows=revoked_rows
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
    def execute(self,query,args):
        assert self.inside
        query=" ".join(query.split())
        self.calls.append((query,args))
        if query.startswith("SELECT * FROM api_tokens"):
            return SimpleNamespace(fetchone=lambda:self.row)
        if query == "SELECT legacy FROM oauth_connections WHERE id=? AND user_id=? AND client_id=?":
            assert args == (FAMILY, "fictional-owner", CLIENT)
            return SimpleNamespace(fetchone=lambda:self.family or None)
        if query.startswith("SELECT 1 FROM api_tokens"):
            assert args == (FAMILY,)
            return SimpleNamespace(fetchone=lambda: (1,) if self.restricted else None)
        assert query=="UPDATE api_tokens SET revoked_at=? WHERE id=? AND revoked_at IS NULL"
        return SimpleNamespace(rowcount=self.revoked_rows)


def rotate(spy,client=CLIENT):
    replacements=[]
    def record(_marker,owner,client_id,scope,token_type,expires_at,connection_id):
        assert spy.inside
        replacements.append((owner,client_id,scope,token_type,expires_at,connection_id))
    fixture=SimpleNamespace(_lock=nullcontext(),_connection=spy,
                            _token_hash=SQLiteUserIOStore._token_hash,_insert_oauth_token=record)
    with patch("universal_userio.store.time.time",return_value=NOW), \
         patch("universal_userio.store.secrets.token_urlsafe",return_value="fictional-generated-marker"):
        result=SQLiteUserIOStore.rotate_oauth_refresh(fixture,refresh_token="fictional-input-marker",client_id=client)
    return result,replacements


def test_actual_refresh_rotation_requires_bound_client_and_successful_cas():
    for row,client,cas in ((None,CLIENT,1),(ROW,"other-client",1),(ROW,CLIENT,0)):
        spy=NoWriteConnection(row,cas)
        result,replacements=rotate(spy,client)
        assert result is None and replacements==[]
        assert len(spy.calls)==(3 if row is ROW and client==CLIENT else 1)
    missing=NoWriteConnection(ROW, family={})
    assert rotate(missing)==(None,[])
    assert len(missing.calls)==2
    restricted=NoWriteConnection(ROW, family={"legacy":1}, restricted=True)
    assert rotate(restricted)==(None,[])
    assert len(restricted.calls)==3
    spy=NoWriteConnection(ROW)
    result,replacements=rotate(spy)
    assert result is not None and result["scope"]=="userio" and result["expires_in"]==3600
    assert spy.committed and not spy.inside
    assert replacements==[
        ("fictional-owner",CLIENT,"userio","access",NOW+3600,FAMILY),
        ("fictional-owner",CLIENT,"userio","refresh",NOW+30*86400,FAMILY),
    ]
    assert spy.calls[1][1]==(FAMILY,"fictional-owner",CLIENT)
    assert spy.calls[2][1]==(NOW,ROW["id"])
    query,args=spy.calls[0]
    assert args==(hashlib.sha256(b"fictional-input-marker").digest(),NOW)
    # Execute exact legacy SELECT with a read-only synthetic CTE to confirm
    # expiration, refresh-only, OAuth-only and revoked-state eligibility.
    cases=[("oauth","refresh",None,101,1),("oauth","refresh",None,100,0),
           ("oauth","refresh",99,101,0),("oauth","access",None,101,0),
           ("personal","refresh",None,101,0)]
    with sqlite3.connect(":memory:") as db:
        db.execute("PRAGMA query_only=ON")
        sql="WITH api_tokens(token_hash,kind,token_type,revoked_at,expires_at) AS (VALUES(?,?,?,?,?)) "+query
        for kind,token_type,revoked,expiry,count in cases:
            assert len(db.execute(sql,(args[0],kind,token_type,revoked,expiry)+args).fetchall())==count
    with pytest.raises(RuntimeError,match="fictional commit failure"):
        rotate(NoWriteConnection(ROW,fail_commit=True))


def test_actual_oauth_client_gate_precedes_refresh_lookup():
    calls=[]
    def refused(client_id,secret):
        calls.append(("client",client_id))
        return None
    def forbidden(*_args,**_kwargs):
        raise AssertionError("unverified client must not reach refresh decision")
    store=SimpleNamespace(authenticate_oauth_client=refused,rotate_oauth_refresh=forbidden)
    provider=OAuthProvider(store)
    with pytest.raises(OAuthError) as err:
        provider.token({"grant_type":"refresh_token","client_id":CLIENT,"refresh_token":"fictional-input-marker"},None)
    assert err.value.error=="invalid_client" and calls==[("client",CLIENT)]
