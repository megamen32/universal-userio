"""Existing HTTP draft PATCH glue with fictional body stream and no-write effect.

No actual store, expiry, send, credentials, provider or listening socket. The
adjacent existing fixture independently tests the real legacy store transition
on disposable SQLite and the corresponding native effect source tests.
"""
import ast
import io
import json
from pathlib import Path
from types import SimpleNamespace
from urllib.parse import urlparse

ROOT=Path(__file__).resolve().parents[1]


def handler():
    tree=ast.parse((ROOT/"src/universal_userio/http_api.py").read_text())
    patch=next(n for n in ast.walk(tree) if isinstance(n,ast.FunctionDef) and n.name=="do_PATCH")
    action=next(n for n in patch.body if isinstance(n,ast.Try))
    branch=next(n for n in action.body if isinstance(n,ast.If) and ast.unparse(n.test)=="path.startswith('/v1/drafts/')")
    action.body=[branch,action.body[-1]]
    wrapper=ast.parse("def admitted_patch(self, service, principal, path):\n    pass\n").body[0]
    wrapper.body=[action]
    decoder=next(n for n in ast.walk(tree) if isinstance(n,ast.FunctionDef) and n.name=="_json")
    scope={"json":json}
    exec(compile(ast.fix_missing_locations(ast.Module(body=[wrapper,decoder],type_ignores=[])),"<existing draft PATCH branch>","exec"),scope)
    return scope


def actual(raw,payload=None,failure=None,body_bytes=None):
    methods=handler()
    encoded=body_bytes if body_bytes is not None else json.dumps(payload,ensure_ascii=False).encode()
    calls=[]
    replies=[]
    def update(draft_id,*,body,user_id):
        calls.append((draft_id,body,user_id))
        if failure is not None:
            raise failure
        return SimpleNamespace(id=draft_id,status="proposed",body=body.strip())
    req=SimpleNamespace(headers={"Content-Length":str(len(encoded))},rfile=io.BytesIO(encoded),
                        _reply=lambda status,body:replies.append((status,body)))
    req._json=methods["_json"].__get__(req)
    methods["admitted_patch"](req,SimpleNamespace(_store=SimpleNamespace(update_draft=update)),
                              SimpleNamespace(user_id="fictional-owner"),urlparse(raw).path)
    return replies,calls


def test_actual_legacy_raw_target_body_trim_and_http_envelope():
    for path,id in [("/v1/drafts/fixture-draft/?ignored=1","fixture-draft"),
                    ("/v1/drafts/%66ixture-draft","%66ixture-draft"),
                    ("/v1/drafts/a/b","a/b")]:
        result,calls=actual(path,{"body":" \u001c changed text \n"})
        assert calls==[(id," \u001c changed text \n","fictional-owner")]
        assert result==[(200,{"id":id,"status":"proposed","body":"changed text"})]
    for payload in ({},{"body":None},{"body":False},{"body":0},{"body":[]},{"body":{}},{"body":" \u001c\n"}):
        assert actual("/v1/drafts/fixture",payload)==([(400,{"error":"draft id and body are required"})],[])
    for payload,text in [({"body":True},"True"),({"body":123},"123")]:
        assert actual("/v1/drafts/fixture",payload)==(
            [(200,{"id":"fixture","status":"proposed","body":text})],[("fixture",text,"fictional-owner")])
    assert actual("/v1/drafts/",{"body":"text"})==([(400,{"error":"draft id and body are required"})],[])
    assert actual("/v1/drafts/fixture",[])==([(400,{"error":"JSON object required"})],[])
    # The source candidate intentionally refuses truthy floats/containers
    # rather than substitute JSON encoding for Python's str()/repr().
    for payload in ({"body":1.5},{"body":["fixture"]},{"body":{"x":1}}):
        result,calls=actual("/v1/drafts/fixture",payload)
        assert result[0][0]==200 and calls[0][1]==str(payload["body"])


def test_actual_legacy_edit_failure_http_ordering_and_no_response_success():
    for failure,status,message in [
        (KeyError("draft not found"),404,"'draft not found'"),
        (ValueError("only proposed drafts can be edited"),400,"only proposed drafts can be edited"),
        (RuntimeError("fictional failure"),502,"Не удалось подтвердить изменение. Обновите диалог перед повтором."),
    ]:
        result,calls=actual("/v1/drafts/fixture",{"body":"text"},failure)
        assert calls==[("fixture","text","fictional-owner")]
        assert result==[(status,{"error":message})]
    replies,calls=actual("/v1/drafts/fixture",body_bytes=b"{")
    assert replies[0][0]==400 and calls==[]
