"""Actual legacy OAuth authorization-code decision on no-write fictional data.

No real code, bearer, client secret, token generation, credential or DB write.
The actual provider and Store methods run with synthetic proof markers and a
transaction recorder. A deliberate boundary stops before token issuance.
"""
from contextlib import nullcontext
import hashlib
from types import SimpleNamespace
from unittest.mock import patch

import pytest

from universal_userio.oauth import OAuthError, OAuthProvider
from universal_userio.store import SQLiteUserIOStore

CLIENT="fictional-client"
URI="https://fixture.invalid/callback"
NOW=100.0
CODE_MARKER="fictional-code-marker"
VERIFIER_MARKER="fictional-verifier-marker"
CHALLENGE=OAuthProvider._pkce_challenge(VERIFIER_MARKER)


class IssuanceBoundary(Exception):
    pass


def provider(method,client_verified=True):
    calls=[]
    def authenticate(client_id,_secret):
        calls.append(("client",client_id))
        if not client_verified:
            return None
        return {"redirect_uris":[URI],"token_endpoint_auth_method":method}
    def redeem(**kwargs):
        calls.append(("redeem",kwargs))
        return ("fictional-owner","userio")
    def stop(**kwargs):
        calls.append(("next-plan",kwargs))
        raise IssuanceBoundary
    return OAuthProvider(SimpleNamespace(authenticate_oauth_client=authenticate,
                                         redeem_oauth_code=redeem,issue_oauth_tokens=stop)),calls


def test_actual_client_redirect_and_verifier_preconditions_before_code_lookup():
    data={"grant_type":"authorization_code","client_id":CLIENT,"code":CODE_MARKER,"redirect_uri":URI}
    for method,valid,payload,error in [
        ("none",False,data,"invalid_client"),
        ("none",True,data,"invalid_grant"),
        ("none",True,dict(data,redirect_uri=URI+"/",code_verifier=VERIFIER_MARKER),"invalid_grant"),
        ("client_secret_basic",True,dict(data,code=""),"invalid_grant"),
    ]:
        oauth,calls=provider(method,valid)
        with pytest.raises(OAuthError) as err:
            oauth.token(payload,None)
        assert err.value.error==error
        assert err.value.status==(401 if error=='invalid_client' else 400)
        assert calls==[("client",CLIENT)]
    for method,payload,challenge in [
        ("none",dict(data,code_verifier=VERIFIER_MARKER),CHALLENGE),
        ("client_secret_basic",data,None),
        ("client_secret_post",dict(data,code_verifier=VERIFIER_MARKER),CHALLENGE),
    ]:
        oauth,calls=provider(method)
        with pytest.raises(IssuanceBoundary):
            oauth.token(payload,None)
        assert calls==[("client",CLIENT),
                       ("redeem",{"code":CODE_MARKER,"client_id":CLIENT,"redirect_uri":URI,"code_challenge":challenge}),
                       ("next-plan",{"user_id":"fictional-owner","client_id":CLIENT,"scope":"userio"})]


class NoWriteConnection:
    def __init__(self,row,consumed_rows=1,fail_commit=False):
        self.row=row
        self.consumed_rows=consumed_rows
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
        if query.startswith("SELECT "):
            assert query=="SELECT * FROM oauth_authorization_codes WHERE code_hash=?"
            return SimpleNamespace(fetchone=lambda:self.row)
        assert query=="UPDATE oauth_authorization_codes SET used_at=? WHERE code_hash=? AND used_at IS NULL"
        return SimpleNamespace(rowcount=self.consumed_rows)


def redeem(spy,challenge=CHALLENGE):
    fixture=SimpleNamespace(_lock=nullcontext(),_connection=spy,_token_hash=SQLiteUserIOStore._token_hash)
    with patch("universal_userio.store.time.time",return_value=NOW):
        return SQLiteUserIOStore.redeem_oauth_code(fixture,code=CODE_MARKER,client_id=CLIENT,
                                                  redirect_uri=URI,code_challenge=challenge)


def test_actual_legacy_one_use_code_strict_expiry_and_exact_proof_before_consumption():
    row={"user_id":"fictional-owner","scope":"userio","client_id":CLIENT,
         "redirect_uri":URI,"expires_at":101.0,"used_at":None,"code_challenge":CHALLENGE}
    for invalid in [None,dict(row,used_at=99.0),dict(row,expires_at=100.0),
                    dict(row,client_id="other-client"),dict(row,redirect_uri=URI+"/"),
                    dict(row,code_challenge="different-fixture-proof")]:
        spy=NoWriteConnection(invalid)
        assert redeem(spy) is None
        assert len(spy.calls)==1
    for consumed in (0,1):
        spy=NoWriteConnection(row,consumed_rows=consumed)
        assert redeem(spy)==(("fictional-owner","userio") if consumed else None)
        assert spy.committed and not spy.inside
        digest=hashlib.sha256(CODE_MARKER.encode()).digest()
        assert spy.calls[0][1]==(digest,)
        assert spy.calls[1][1]==(NOW,digest)
    # Confidential legacy absent proof matches NULL/empty stored challenge,
    # never a present one. No real verifier or authorization is involved.
    assert redeem(NoWriteConnection(dict(row,code_challenge=None)),None)==("fictional-owner","userio")
    assert redeem(NoWriteConnection(row),None) is None
    with pytest.raises(RuntimeError,match="fictional commit failure"):
        redeem(NoWriteConnection(row,fail_commit=True))
